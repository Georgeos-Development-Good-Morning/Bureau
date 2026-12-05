//! Task D9, the part that needs this crate's own HTTP doors: no secret in the logs, whatever
//! the integrations meet.
//!
//! Every secret of `bureau_core::secrets::SECRETS` gets a made-up value (`fake_secrets`), kept
//! in an in-memory keychain and handed out the way `main::secret` hands out the real ones. Then
//! each integration feed (the Transit app, STM, GitHub, the uptime checks, the lights) runs
//! inside a real session against an in-process fake board, under the program's own logging
//! filter (`bureau_core::logging::subscriber`) at TRACE for every target, against loopback
//! servers that answer 200, 401, 500, a redirect, and a reply that echoes every secret back.
//! The captured log, and what reached the board, must hold no secret in any of the forms
//! `fake_secrets::variants` knows (as is, percent-encoded, hex, base64...).
//!
//! `tests/secrets_never_appear.rs` does the same for the whole program: `bureau doctor` and
//! `bureau run`, as processes, with the secrets in the environment.
//!
//! Nothing here leaves this computer: every address is 127.0.0.1, and no real credential is
//! read (the keychain is a `MemoryStore`).

use std::io;
use std::net::UdpSocket;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use bureau_core::config::parse;
use bureau_core::feed::{Feed, FeedSet, spec};
use bureau_core::keyring::{Keyring, MemoryStore};
use bureau_core::lights::LightConfig;
use bureau_core::protocol::{Hello, hello};
use bureau_core::secrets::{KEYRING_SERVICE, SECRETS, Token, by_name};
use bureau_core::session::{self, Extras, IgnoreBoard};
use bureau_providers::govee::Ports;
use bureau_providers::lights::{Lights, LightsFeed};
use bureau_providers::uptime::Probe;
use bureau_providers::web::{Clock, Service, SystemClock, WebError, WebGet, WebReply, WebRequest};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::github_http::{HttpClient, build_client};
use crate::web_http::{HttpWeb, fetch_reply};
use bureau_providers::integration::countdowns::CountdownsIntegration;
use bureau_providers::integration::github::GithubIntegration;
use bureau_providers::integration::lights::govee_cloud;
use bureau_providers::integration::transit::TransitIntegration;
use bureau_providers::integration::uptime::UptimeIntegration;
use bureau_providers::integration::{Integration, Internet, Os, Outside};

#[path = "../tests/common/fake_secrets.rs"]
mod fake_secrets;
use fake_secrets::{fake_for, leaks_in, site_key_in_url};

// ---- the capture ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl io::Write for Buf {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Buf {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// The program's logging (`RUST_LOG=trace` and the cap on the HTTP and WebSocket crates), made
/// the process's own subscriber once: the providers log from threads of their own, which no
/// thread-local subscriber would see. Whatever else runs in this test binary logs here too,
/// which can only add lines to search.
fn capture() -> &'static Buf {
    static CAPTURE: OnceLock<Buf> = OnceLock::new();
    CAPTURE.get_or_init(|| {
        let buf = Buf::default();
        let w = buf.clone();
        tracing::subscriber::set_global_default(bureau_core::logging::subscriber(
            Some("trace"),
            move || w.clone(),
        ))
        .expect("no other test in this binary sets a global subscriber");
        // tungstenite logs through the `log` crate.
        let _ = tracing_log::LogTracer::init();
        buf
    })
}

// ---- the made-up keychain ------------------------------------------------------------------

/// A keychain holding every fake, looked up as `main::secret` looks up the real one.
fn keychain() -> Arc<Keyring<MemoryStore>> {
    let k = Keyring::new(MemoryStore::default(), KEYRING_SERVICE);
    for s in SECRETS {
        k.set(s.keyring_user, fake_for(s.name).unwrap_or(""))
            .unwrap();
    }
    Arc::new(k)
}

fn key_from(k: &Arc<Keyring<MemoryStore>>) -> impl Fn(&str) -> Token + use<> {
    let k = k.clone();
    move |name| {
        let secret = by_name(name).expect("a secret of SECRETS");
        Token::new(k.get(secret.keyring_user).unwrap().unwrap_or_default())
    }
}

#[test]
fn every_secret_has_a_fake() {
    for s in SECRETS {
        assert!(
            fake_for(s.name).is_some_and(|v| v.len() >= 20),
            "the secrets audit has no fake value for `{}`: add one in tests/common/fake_secrets.rs",
            s.name
        );
    }
    let k = keychain();
    let get = key_from(&k);
    for s in SECRETS {
        assert_eq!(get(s.name).expose(), fake_for(s.name).unwrap());
    }
}

// ---- loopback servers ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Say {
    Ok,
    Unauthorized,
    NotFound,
    ServerError,
    Redirect,
    /// 200 with every secret written into the body and the headers, as a careless service
    /// might echo what it was sent.
    Echo,
}

const SCENARIOS: [Say; 6] = [
    Say::Ok,
    Say::Unauthorized,
    Say::NotFound,
    Say::ServerError,
    Say::Redirect,
    Say::Echo,
];

fn reply(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// What a service answers: `ok` is its good reply to `path`. `own` is the credential it was
/// given, the only secret it could echo.
fn answer(say: Say, path: &str, port: u16, own: &str, ok: &dyn Fn(&str) -> String) -> Vec<u8> {
    let secrets = own.to_string();
    match say {
        Say::Ok => reply("200 OK", "", &ok(path)),
        Say::Unauthorized => reply(
            "401 Unauthorized",
            &format!("X-Debug: {secrets}\r\nWWW-Authenticate: Bearer realm=\"{secrets}\"\r\n"),
            &format!("{{\"message\":\"Bad credentials {secrets}\"}}"),
        ),
        Say::NotFound => reply(
            "404 Not Found",
            &format!("X-Debug: {secrets}\r\n"),
            &format!("no such calendar {secrets}"),
        ),
        Say::ServerError => reply(
            "500 Internal Server Error",
            &format!("X-Debug: {secrets}\r\n"),
            &format!("internal error: key {secrets}"),
        ),
        Say::Redirect if path.starts_with("/moved") => reply("200 OK", "", &ok(path)),
        Say::Redirect => reply(
            "302 Found",
            &format!(
                "Location: http://127.0.0.1:{port}/moved?apikey={}&token={}\r\n",
                fake_secrets::percent(&secrets, true),
                fake_secrets::percent(&secrets, true)
            ),
            "",
        ),
        Say::Echo => reply(
            "200 OK",
            &format!("X-Debug: {secrets}\r\n"),
            &serde_json::json!({
                "message": secrets, "total_count": secrets, "route_departures": secrets,
                "alerts": secrets, "workflow_runs": secrets, "errors": [{"message": secrets}],
                "data": secrets,
            })
            .to_string(),
        ),
    }
}

type Heads = Arc<Mutex<Vec<String>>>;

/// A loopback server; `ok` makes the good body for a path. Returns its port and the request
/// heads it has seen.
async fn serve(
    say: Say,
    own: &'static str,
    ok: impl Fn(&str) -> String + Send + Sync + 'static,
) -> (u16, Heads) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heads: Heads = Arc::default();
    let (log, ok) = (heads.clone(), Arc::new(ok));
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let (log, ok) = (log.clone(), ok.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 4096];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 65536 {
                    match s.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                log.lock().unwrap().push(head);
                let _ = s.write_all(&answer(say, &path, port, own, &*ok)).await;
                let _ = s.shutdown().await;
            });
        }
    });
    (port, heads)
}

/// The real web door of a service (its allowed-address and header rules, its client), with the
/// service's host swapped for a loopback server at the last step.
struct Reroute {
    service: Service,
    client: HttpClient,
    port: u16,
    /// The runtime it was made on, for a caller on a plain thread (the lights' scene fetcher).
    runtime: Option<tokio::runtime::Handle>,
}

impl Reroute {
    fn new(service: Service, port: u16) -> Self {
        Self {
            service,
            client: build_client(reqwest::redirect::Policy::none()).unwrap(),
            port,
            runtime: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

impl WebGet for Reroute {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, WebError> {
        let reply = self.call(&WebRequest {
            method: bureau_providers::web::Method::Get,
            url,
            headers,
            body: None,
            max_bytes,
            timeout,
        })?;
        if (200..300).contains(&reply.status) {
            Ok(reply.body)
        } else {
            Err(WebError::Status(reply.status))
        }
    }

    fn call(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        assert!(
            HttpWeb::allowed(self.service, request),
            "the door would refuse {}",
            request.url
        );
        let rest = request.url.split_once("://").unwrap().1;
        let path = rest.find('/').map_or("/", |i| &rest[i..]);
        let url = format!("http://127.0.0.1:{}{path}", self.port);
        let runtime = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| self.runtime.clone())
            .ok_or_else(|| WebError::Failed("no async runtime".into()))?;
        runtime.block_on(fetch_reply(
            &self.client,
            &WebRequest {
                url: &url,
                ..*request
            },
        ))
    }
}

// ---- a short session against an in-process fake board --------------------------------------

/// What the fake board saw besides `hello`.
struct Board {
    hello: String,
    frames: Vec<String>,
}

/// Runs `feeds` in a real session for `secs` seconds, then the board closes.
/// What the settings window reads while the audit's sessions run: one record they all note in,
/// as a running companion's sessions do.
fn window_record() -> &'static Arc<bureau_core::telemetry::Telemetry> {
    static WINDOW: std::sync::OnceLock<Arc<bureau_core::telemetry::Telemetry>> =
        std::sync::OnceLock::new();
    WINDOW.get_or_init(Arc::default)
}

async fn session_for(feeds: FeedSet, token: &str, secs: u64) -> Board {
    let (a, b) = tokio::io::duplex(1 << 20);
    let server = tokio::spawn(async move {
        let mut ws = tokio_tungstenite::accept_async(b).await.unwrap();
        let hello = ws.next().await.unwrap().unwrap().into_text().unwrap();
        ws.send(Ws::text(
            r#"{"v":1,"type":"welcome","data":{"firmware":"0.0.0"}}"#,
        ))
        .await
        .unwrap();
        let mut frames = Vec::new();
        let end = tokio::time::Instant::now() + Duration::from_secs(secs);
        while let Ok(Some(Ok(m))) = tokio::time::timeout_at(end, ws.next()).await {
            if let Ws::Text(t) = m {
                frames.push(t.to_string());
            }
        }
        let _ = ws.close(None).await;
        Board {
            hello: hello.to_string(),
            frames,
        }
    });
    let (ws, _) = tokio_tungstenite::client_async("ws://board.invalid/ws", a)
        .await
        .unwrap();
    let caps = feeds.capabilities();
    let h = hello(&Hello {
        token,
        version: env!("CARGO_PKG_VERSION"),
        os: "windows",
        computer: "PC",
        capabilities: &caps,
        yield_: false,
    });
    let extras = Extras::new(None, Arc::new(IgnoreBoard)).with_telemetry(window_record().clone());
    let _ = session::run(ws, h, token, feeds, extras).await;
    server.await.unwrap()
}

// ---- the integrations ----------------------------------------------------------------------

struct Run {
    what: String,
    board: Board,
    /// The requests the fake servers saw.
    heads: Vec<String>,
}

fn feeds_of(list: &[&dyn Integration]) -> FeedSet {
    FeedSet::with_refreshers(list.iter().flat_map(|i| i.feeds()).collect())
}

fn feed_of(make: impl Fn() -> Box<dyn Feed> + Send + Sync + 'static) -> FeedSet {
    FeedSet::new(vec![spec(make)])
}

/// The Transit app, GitHub and the uptime checks of one scenario in one session.
async fn app_github_uptime(say: Say, keys: &Arc<Keyring<MemoryStore>>) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let token = fake_for("token").unwrap();
    let (transit_port, h1) = serve(say, fake_for("transit").unwrap(), |_| {
        r#"{"route_departures":[]}"#.into()
    })
    .await;
    let (github_port, h2) = serve(say, fake_for("github").unwrap(), |path| {
        if path.contains("graphql") {
            r#"{"data":{"viewer":{"login":"octo","contributionsCollection":{"contributionCalendar":{"totalContributions":3,"weeks":[]}}}}}"#.into()
        } else if path.contains("runs") {
            r#"{"workflow_runs":[{"status":"completed","conclusion":"success"}]}"#.into()
        } else {
            r#"{"total_count":2}"#.into()
        }
    })
    .await;
    let (site_port, h3) = serve(say, fake_secrets::SITE_KEY, |_| "<html>up</html>".into()).await;

    let cfg = parse(&format!(
        "[transit_app]\n[[transit_app.stops]]\nstop = \"STM:101878\"\nroute = \"117\"\n\
         [github]\nrepos = [\"octo/demo\"]\n\
         [[sites]]\nname = \"status\"\nurl = \"http://127.0.0.1:{site_port}/health?key={}\"\n\
         [[sites]]\nurl = \"http://127.0.0.1:{site_port}/up?key={}\"\n",
        site_key_in_url(),
        site_key_in_url()
    ))
    .unwrap();
    let feeds = {
        let clock = || Arc::new(SystemClock::new()) as Arc<dyn Clock>;
        let secret = key_from(keys);
        let outside = Outside {
            dir: dir.path(),
            secret: &secret,
            internet: Internet::offline()
                .with_web(|service| {
                    let port = if service == Service::Github {
                        github_port
                    } else {
                        transit_port
                    };
                    let web: Arc<dyn WebGet> = Arc::new(Reroute::new(service, port));
                    Ok((web, clock()))
                })
                .with_probe(|| {
                    Ok(Arc::new(crate::uptime_http::HttpProbe::new()?) as Arc<dyn Probe>)
                }),
            os: Os::none(),
        };
        let transit = TransitIntegration::open(&cfg, &outside)
            .1
            .expect("the Transit app source is made");
        let github = GithubIntegration::open(&cfg, &outside)
            .1
            .expect("the GitHub source is made");
        let uptime = UptimeIntegration::open(&cfg, &outside)
            .1
            .expect("the uptime source is made");
        feeds_of(&[&transit, &github, &uptime])
    };
    let board = session_for(feeds, token, 3).await;
    let heads = [h1, h2, h3]
        .iter()
        .flat_map(|h| h.lock().unwrap().clone())
        .collect();
    Run {
        what: format!("Transit app + GitHub + uptime, {say:?}"),
        board,
        heads,
    }
}

/// STM (status and trip updates) of one scenario.
async fn stm(say: Say, keys: &Arc<Keyring<MemoryStore>>) -> Run {
    let token = fake_for("token").unwrap();
    let (port, heads) = serve(say, fake_for("stm").unwrap(), |_| r#"{"alerts":[]}"#.into()).await;
    let cfg =
        parse("[transit]\nmetro = true\n[[transit.stops]]\nstop = \"52552\"\nroute = \"165\"\n")
            .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let feeds = {
        let secret = key_from(keys);
        let outside = Outside {
            dir: dir.path(),
            secret: &secret,
            internet: Internet::offline().with_web(|service| {
                assert_eq!(service, Service::Stm);
                let web: Arc<dyn WebGet> = Arc::new(Reroute::new(service, port));
                Ok((web, Arc::new(SystemClock::new()) as Arc<dyn Clock>))
            }),
            os: Os::none(),
        };
        let stm = TransitIntegration::open(&cfg, &outside)
            .1
            .expect("the STM source is made");
        feeds_of(&[&stm])
    };
    let board = session_for(feeds, token, 2).await;
    let heads = heads.lock().unwrap().clone();
    Run {
        what: format!("STM, {say:?}"),
        board,
        heads,
    }
}

/// The calendar feeds of `[countdowns]` of one scenario: the address (the secret) has a key in
/// its path and in its query, like a Google calendar's private address.
async fn calendar(say: Say) -> Run {
    let token = fake_for("token").unwrap();
    let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Launch\r\nDTSTART;VALUE=DATE:29991215\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let (port, heads) = serve(say, fake_secrets::SITE_KEY, move |_| ics.to_string()).await;
    let cfg = parse(&format!(
        "[countdowns]\ndays = 2000000\nurls = [\"http://127.0.0.1:{port}/ical/{}/basic.ics?key={}\"]\n",
        site_key_in_url(),
        site_key_in_url()
    ))
    .unwrap();
    let feeds = {
        let no_secret = |_: &str| Token::new("");
        let outside = Outside {
            dir: std::path::Path::new("."),
            secret: &no_secret,
            internet: Internet::offline().with_calendars(|| {
                Ok((
                    Arc::new(crate::calendar_http::HttpCalendar::new()?) as Arc<dyn WebGet>,
                    Arc::new(SystemClock::new()) as Arc<dyn Clock>,
                ))
            }),
            os: Os::none(),
        };
        let countdowns = CountdownsIntegration::open(&cfg, &outside)
            .1
            .expect("the countdowns source is made");
        feeds_of(&[&countdowns])
    };
    let board = session_for(feeds, token, 2).await;
    let heads = heads.lock().unwrap().clone();
    Run {
        what: format!("calendar feed, {say:?}"),
        board,
        heads,
    }
}

/// A Govee light at 127.0.0.1: one that answers (as far as a fake does) and one with nothing
/// listening, each tapped once.
async fn lights(answers: bool) -> Run {
    let token = fake_for("token").unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let port = sock.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    if answers {
        let (seen, stop) = (seen.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                if let Ok((n, _)) = sock.recv_from(&mut buf) {
                    seen.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                }
            }
        });
    } else {
        drop(sock); // nothing listens: the commands go nowhere
    }
    let light = LightConfig {
        id: "desk".into(),
        name: "desk".into(),
        kind: "govee".into(),
        ip: "127.0.0.1".into(),
        ..LightConfig::default()
    };
    let ports = Ports {
        control: port,
        listen: 0,
        scan: format!("127.0.0.1:{port}").parse().unwrap(),
        poll: Duration::from_millis(200),
    };
    let lights = Arc::new(Lights::with_ports(vec![light], ports));
    lights.start();
    let _ = lights.handle("desk:on", &|| true);
    let _ = lights.handle("desk:rgb:FF7A00", &|| true);
    let l = lights.clone();
    let feeds = feed_of(move || Box::new(LightsFeed::new(l.clone())));
    let board = session_for(feeds, token, 2).await;
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let heads = seen.lock().unwrap().clone();
    Run {
        what: format!(
            "lights, light {}",
            if answers { "answers" } else { "silent" }
        ),
        board,
        heads,
    }
}

/// The scenes of a Govee light (the cloud's list, then a tap on one) of one scenario: the real
/// door and its rules, the Govee host swapped for a loopback server, the key from the keychain.
async fn govee_scenes(say: Say, keys: &Arc<Keyring<MemoryStore>>) -> Run {
    let token = fake_for("token").unwrap();
    let (port, heads) = serve(say, fake_for("govee").unwrap(), |path| {
        if path.ends_with("/device/control") {
            r#"{"code":200,"msg":"success"}"#.into()
        } else {
            r#"{"code":200,"payload":{"capabilities":[{"type":"devices.capabilities.dynamic_scene",
                "instance":"lightScene","parameters":{"options":[{"name":"Sunrise","value":{"id":1,"paramId":2}}]}}]}}"#.into()
        }
    })
    .await;
    let cfg = parse(
        "[[lights]]\nid = \"desk\"\nkind = \"govee\"\ndevice = \"AA:BB:CC:DD:EE:FF:00:11\"\n\
         sku = \"H6008\"\nip = \"127.0.0.1\"\n",
    )
    .unwrap();
    let cloud = {
        let secret = key_from(keys);
        let outside = Outside {
            dir: std::path::Path::new("."),
            secret: &secret,
            internet: Internet::offline().with_web(|service| {
                assert_eq!(service, Service::Govee);
                let web: Arc<dyn WebGet> = Arc::new(Reroute::new(service, port));
                Ok((web, Arc::new(SystemClock::new()) as Arc<dyn Clock>))
            }),
            os: Os::none(),
        };
        govee_cloud(&cfg, &outside).expect("the Govee cloud is made")
    };
    let (configs, _) = bureau_core::lights::lights(&cfg.rest);
    let dead = UdpSocket::bind("127.0.0.1:0").unwrap();
    let control = dead.local_addr().unwrap().port();
    drop(dead); // nothing listens: the LAN commands go nowhere
    let ports = Ports {
        control,
        listen: 0,
        scan: format!("127.0.0.1:{control}").parse().unwrap(),
        poll: Duration::from_millis(200),
    };
    let lights = Arc::new(Lights::with_cloud(configs, ports, Some(cloud)));
    lights.start(); // starts the scene fetcher, which asks at once
    let mut sid = None;
    for _ in 0..40 {
        let payload = lights.payload();
        sid = payload["lights"][0]["scenes"][0]["id"]
            .as_str()
            .map(str::to_owned);
        if sid.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if let Some(sid) = sid {
        let l = lights.clone();
        let _ =
            tokio::task::spawn_blocking(move || l.handle(&format!("desk:scene:{sid}"), &|| true))
                .await;
    }
    let l = lights.clone();
    let feeds = feed_of(move || Box::new(LightsFeed::new(l.clone())));
    let board = session_for(feeds, token, 2).await;
    let heads = heads.lock().unwrap().clone();
    Run {
        what: format!("Govee scenes, {say:?}"),
        board,
        heads,
    }
}

// ---- the audit ------------------------------------------------------------------------------

#[test]
fn no_secret_appears_in_the_logs_or_on_the_board() {
    let buf = capture();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    // What the settings window would be told while the sessions run: the telemetry snapshot,
    // and the status reply built from it, sampled every few milliseconds.
    let window = Buf::default();
    let status_dir = tempfile::tempdir().unwrap();
    let runs: Vec<Run> = rt.block_on(async {
        let keys = keychain();
        let mut tasks = Vec::new();
        let (seen, dir) = (window.clone(), status_dir.path().to_path_buf());
        let sampler = tokio::spawn(async move {
            use std::io::Write as _;
            let mut seen = seen;
            loop {
                let live = window_record().snapshot_now();
                let reply = bureau_core::status::status(bureau_core::status::StatusInput {
                    version: "0.3.0",
                    state: bureau_core::status::RunState::Running,
                    detail: "",
                    paired: true,
                    board_host: "127.0.0.1",
                    dir: &dir,
                    now: 0.0,
                    update: bureau_core::status::UpdateView::unknown(),
                    live: live.clone(),
                    usage: bureau_core::status::UsageView::default(),
                });
                let _ = writeln!(seen, "{live:?}");
                let _ = writeln!(
                    seen,
                    "{}",
                    serde_json::to_string(&reply).unwrap_or_default()
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        for say in SCENARIOS {
            let k = keys.clone();
            tasks.push(tokio::spawn(
                async move { app_github_uptime(say, &k).await },
            ));
            let k = keys.clone();
            tasks.push(tokio::spawn(async move { stm(say, &k).await }));
            tasks.push(tokio::spawn(calendar(say)));
            let k = keys.clone();
            tasks.push(tokio::spawn(async move { govee_scenes(say, &k).await }));
        }
        tasks.push(tokio::spawn(lights(true)));
        tasks.push(tokio::spawn(lights(false)));
        let mut runs = Vec::new();
        for t in tasks {
            runs.push(t.await.unwrap());
        }
        sampler.abort();
        runs
    });
    drop(rt);
    let log = buf.text();

    let shown = window.text();
    assert!(
        shown.contains("last_ok_age_s: Some"),
        "the sampler saw feeds at work, or this check proves nothing:
{}",
        &shown[..shown.len().min(600)]
    );
    let leaks = leaks_in(&shown);
    assert!(
        leaks.is_empty(),
        "secrets in what the settings window gets: {leaks:?}"
    );

    // The audit looked at something: the board signed in, every integration was reached with
    // its credential, and the failing ones said so in the log.
    for run in &runs {
        assert!(
            run.board.hello.contains(fake_for("token").unwrap()),
            "{}: hello carried the token, or this run signed in with nothing",
            run.what
        );
    }
    let heads: String = runs
        .iter()
        .flat_map(|r| r.heads.clone())
        .collect::<Vec<_>>()
        .join("\n");
    let heads_lower = heads.to_ascii_lowercase();
    for (header, secret) in [
        ("apikey: ", "transit"),
        ("apikey: ", "stm"),
        ("authorization: ", "github"),
        ("govee-api-key: ", "govee"),
    ] {
        let value = fake_for(secret).unwrap().to_ascii_lowercase();
        assert!(
            heads_lower.contains(&format!("{header}{value}"))
                || heads_lower.contains(&format!("{header}bearer {value}"))
                || heads_lower.contains(&format!("{header}token {value}")),
            "the {secret} credential never reached its service: the audit would prove nothing"
        );
    }
    for path in ["device/diy-scenes", "device/scenes", "device/control"] {
        assert!(
            heads.contains(&format!("POST /router/api/v1/{path} ")),
            "Govee was never asked for {path}: the scenes audit would prove nothing"
        );
    }
    assert!(
        heads.contains(&format!("key={}", site_key_in_url())),
        "the uptime check never asked for the address with its key"
    );
    assert!(
        heads.contains(&format!("/ical/{}/basic.ics", site_key_in_url())),
        "the calendar feed never asked for its address"
    );
    assert!(
        log.contains("calendar feed 1 (http://127.0.0.1:"),
        "a failing calendar feed is logged by its host:\n{log}"
    );
    assert!(
        log.contains("connected to board"),
        "the log shows the sessions:\n{log}"
    );
    assert!(
        log.contains(" failed: "),
        "the failing feeds said so in the log:\n{log}"
    );

    let leaks = leaks_in(&log);
    assert!(
        leaks.is_empty(),
        "secrets in the log: {leaks:?}\n--- log ---\n{log}"
    );

    // What went to the board: no scenario that echoes the secrets back may count, as a
    // service's own words are passed on; every other one must hold nothing.
    for run in runs.iter().filter(|r| !r.what.contains("Echo")) {
        let sent = run.board.frames.join("\n");
        let leaks = leaks_in(&sent);
        assert!(
            leaks.is_empty(),
            "{}: secrets sent to the board: {leaks:?}\n{sent}",
            run.what
        );
    }
    let all_sent: String = runs.iter().flat_map(|r| r.board.frames.clone()).collect();
    assert!(
        all_sent.contains("\"type\":\"uptime\""),
        "the uptime feed sent nothing"
    );
    assert!(
        all_sent.contains("\"type\":\"countdowns\""),
        "the countdowns feed sent nothing"
    );
}

// ---- the control ----------------------------------------------------------------------------

/// The search must catch a leak when there is one: each secret, in each form it is searched
/// for, written to a log of the same kind on purpose.
#[test]
fn the_control_a_deliberate_leak_is_found() {
    for (what, value) in fake_secrets::all() {
        for (form, v) in fake_secrets::variants(&value) {
            let buf = Buf::default();
            let w = buf.clone();
            let sub = bureau_core::logging::subscriber(Some("trace"), move || w.clone());
            tracing::subscriber::with_default(sub, || {
                tracing::info!("oops, the {what} is {v}");
            });
            let found = leaks_in(&buf.text());
            assert!(
                found.iter().any(|f| f.contains(&what)),
                "a deliberate leak of the {what} ({form}) was not found: {found:?}"
            );
        }
    }
    // A log line on an HTTP crate's target at INFO passes the cap, so it is a leak too.
    let buf = Buf::default();
    let w = buf.clone();
    let sub = bureau_core::logging::subscriber(Some("trace"), move || w.clone());
    tracing::subscriber::with_default(sub, || {
        tracing::info!(target: "reqwest::connect", "sent apikey {}", fake_for("transit").unwrap());
        tracing::trace!(target: "hyper::proto", "capped: {}", fake_for("github").unwrap());
    });
    let found = leaks_in(&buf.text());
    assert!(found.iter().any(|f| f.contains("transit")), "{found:?}");
    assert!(
        !found.iter().any(|f| f.contains("github")),
        "the cap should have dropped the TRACE line: {found:?}"
    );
    // The address of an uptime site with its key.
    let url = format!("https://example.com/health?key={}", site_key_in_url());
    assert!(
        leaks_in(&format!("checking {url}"))
            .iter()
            .any(|f| f.contains("uptime"))
    );
    // And clean text is clean.
    assert!(leaks_in("connected to board; transit failed: timed out").is_empty());
}
