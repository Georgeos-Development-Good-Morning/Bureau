//! Task D9: no secret in the output of the program itself. `bureau doctor` and `bureau run` are
//! started as processes (so `take_env_secrets`, the real logging set-up and the real `hello` are
//! what runs) with a made-up value for every secret of `bureau_core::secrets::SECRETS` in the
//! environment, `RUST_LOG=trace`, and a config that has every integration section. Everything
//! they print, and everything the fake board is sent besides `hello`, is searched for each
//! secret in every form `fake_secrets::variants` knows.
//!
//! `run` talks to a fake board on loopback (TLS, pinned) and, as its one integration, checks a
//! site on loopback whose address carries a key; the sections that would reach the internet
//! (`[github]`, `[transit_app]`) are only in the config `doctor` reads, and `doctor` sends
//! nothing. The integrations' feeds meeting 200, 401, 500 and redirects are in the unit-test
//! half of this audit, `src/secrets_audit.rs`. No real credential is read: every secret is in
//! the environment, so the keychain is not asked.

mod common;
#[path = "../../bureau-runtime/tests/common/fake_secrets.rs"]
mod fake_secrets;

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::secrets::SECRETS;
use bureau_core::testing::{fixture_cert, tls_server};
use common::Kill;
use fake_secrets::{base64_padded, fake_for, leaks_in, site_key_in_url};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message as Ws;

/// A config folder with the board's certificate pinned and `config` as config.toml.
fn config_dir(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let der = fixture_cert("test");
    let b64 = base64_padded(der.as_ref());
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).unwrap());
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    std::fs::write(dir.path().join("board-cert.pem"), pem).unwrap();
    std::fs::write(dir.path().join("config.toml"), config).unwrap();
    dir
}

/// The program: where cargo built it, or, for the Windows test executables cross-built in WSL
/// and run on Windows (`scripts/win-test.sh`, run from this crate's folder), the copy it put in
/// `target/win`.
fn program() -> std::path::PathBuf {
    let built = std::path::PathBuf::from(env!("CARGO_BIN_EXE_bureau"));
    if built.exists() {
        built
    } else {
        std::path::PathBuf::from("../../target/win/bureau.exe")
    }
}

/// The program with every secret in the environment, and nothing of the person's own.
fn bureau(dir: &std::path::Path, args: &[&str]) -> Command {
    let mut c = Command::new(program());
    c.args(args)
        .env("BUREAU_CONFIG_DIR", dir)
        .env("RUST_LOG", "trace")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for s in SECRETS {
        c.env(s.env, fake_for(s.name).expect("a fake for every secret"));
    }
    c
}

/// Everything a child writes, read as it comes so that a full pipe never stops it.
fn collect(child: &mut std::process::Child) -> Arc<Mutex<Vec<u8>>> {
    let all: Arc<Mutex<Vec<u8>>> = Arc::default();
    for mut pipe in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let all = all.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                all.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
    }
    all
}

fn all_integrations(site_port: u16) -> String {
    format!(
        "[github]\nrepos = [\"octo/demo\"]\n\
         [transit_app]\n[[transit_app.stops]]\nstop = \"STM:101878\"\nroute = \"117\"\n\
         [transit]\nmetro = true\n\
         [[sites]]\nname = \"status\"\nurl = \"http://127.0.0.1:{site_port}/health?key={}\"\n\
         [[lights]]\nid = \"desk\"\nkind = \"govee\"\nip = \"127.0.0.1\"\n\
         [claude]\nenabled = true\n",
        site_key_in_url()
    )
}

#[test]
fn doctor_prints_no_secret() {
    let dir = config_dir(&all_integrations(1));
    let out = bureau(dir.path(), &["doctor"]).output().unwrap();
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // The run was real: it knew the secrets were there (and said where from, not what).
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Sign-in     ready"), "{text}");
    if cfg!(windows) {
        // Where there is a keychain, doctor lists each secret: from where, never what.
        assert!(text.contains("from $BUREAU_TOKEN"), "{text}");
        assert!(text.contains("from $BUREAU_GITHUB_TOKEN"), "{text}");
    }
    assert!(text.contains("Lights"), "{text}");
    let leaks = leaks_in(&text);
    assert!(
        leaks.is_empty(),
        "secrets in doctor's output: {leaks:?}\n{text}"
    );
}

/// A loopback web site: answers 200 to anything and keeps the request heads.
async fn site() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heads: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = heads.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = s
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .await;
                let _ = s.shutdown().await;
            });
        }
    });
    (port, heads)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn run_logs_and_sends_no_secret() {
    let (site_port, site_heads) = site().await;
    // What the fake board is sent: the `hello` apart from the rest.
    let hello: Arc<Mutex<String>> = Arc::default();
    let frames: Arc<Mutex<Vec<String>>> = Arc::default();
    let (h, f) = (hello.clone(), frames.clone());
    let board = tls_server("test", move |conn| {
        let (h, f) = (h.clone(), f.clone());
        async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(conn).await else {
                return;
            };
            let Some(Ok(Ws::Text(first))) = ws.next().await else {
                return;
            };
            *h.lock().unwrap() = first.to_string();
            let welcome = r#"{"v":1,"type":"welcome","data":{"firmware":"0.0.0"}}"#;
            let _ = ws.send(Ws::text(welcome)).await;
            let end = tokio::time::Instant::now() + Duration::from_secs(5);
            while let Ok(Some(Ok(m))) = tokio::time::timeout_at(end, ws.next()).await {
                if let Ws::Text(t) = m {
                    f.lock().unwrap().push(t.to_string());
                }
            }
            let _ = ws.close(None).await;
        }
    })
    .await;

    // Only the board and the loopback site: nothing that reaches the internet.
    let dir = config_dir(&format!(
        "[board]\nhost = \"127.0.0.1\"\ntls_port = {}\n\
         [[sites]]\nname = \"status\"\nurl = \"http://127.0.0.1:{site_port}/health?key={}\"\n",
        board.port,
        site_key_in_url()
    ));
    let mut child = bureau(dir.path(), &["run"]).spawn().unwrap();
    let output = collect(&mut child);
    let child = Kill {
        child,
        group: false,
    };
    tokio::time::sleep(Duration::from_secs(7)).await;
    drop(child);
    tokio::time::sleep(Duration::from_millis(300)).await; // the readers finish
    let text = String::from_utf8_lossy(&output.lock().unwrap()).into_owned();

    // The run was real: it signed in with the environment's token, said so, and its uptime
    // check asked the site with the key in the address.
    let hello = hello.lock().unwrap().clone();
    assert!(
        hello.contains(fake_for("token").unwrap()),
        "hello carried the token ({hello:?}) or this run signed in with nothing:\n{text}"
    );
    assert!(text.contains("connected to board"), "{text}");
    assert!(
        site_heads
            .lock()
            .unwrap()
            .iter()
            .any(|h| h.starts_with(&format!("GET /health?key={} ", site_key_in_url()))),
        "the site was never asked, or without its key: {:?}",
        site_heads.lock().unwrap()
    );
    let frames = frames.lock().unwrap().join("\n");
    assert!(
        frames.contains("\"type\":\"uptime\""),
        "no uptime frame:\n{frames}"
    );

    // Control: the search does find the token where it legitimately is, in `hello`.
    assert!(
        leaks_in(&hello).iter().any(|l| l.contains("the token")),
        "the search missed the token in hello"
    );
    // And a leak in the process's output would be found the same way.
    assert!(!leaks_in(&format!("{text}\nleak: {}", fake_for("github").unwrap())).is_empty());

    let leaks = leaks_in(&text);
    assert!(leaks.is_empty(), "secrets in the log: {leaks:?}\n{text}");
    let leaks = leaks_in(&frames);
    assert!(
        leaks.is_empty(),
        "secrets sent to the board: {leaks:?}\n{frames}"
    );
}
