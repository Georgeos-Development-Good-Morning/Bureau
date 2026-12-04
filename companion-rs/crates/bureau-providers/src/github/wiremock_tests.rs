//! The GitHub source against a fake GitHub (wiremock on 127.0.0.1), over a real HTTP exchange:
//! ETag and 304, a rate limit, a refused token, and the Actions minutes endpoint. Never the real
//! API: the door below sends what the source asks for (path, headers, body) to the fake server and
//! only to it. (The production door, `bureau-cli`'s `HttpWeb`, refuses anything but https to
//! api.github.com and is tested there; this one stands in for it so the source can be driven by
//! a server that answers like GitHub does.)

use super::repos_tests::{NOW, TOKEN, calendar, repo_reply, runs_reply, usage_reply};
use super::*;
use crate::web::fakes::FakeClock;
use std::io::{Read, Write};
use std::net::TcpStream;
use wiremock::matchers::{body_string_contains, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// `https://api.github.com/<path>` becomes `http://127.0.0.1:<port>/<path>`; nothing else is sent.
struct Door {
    port: u16,
}

impl WebGet for Door {
    fn get(&self, _: &str, _: &[(&str, &str)], _: usize, _: Duration) -> Result<Vec<u8>, WebError> {
        Err(WebError::Failed("tests use call".into()))
    }

    fn call(&self, request: &WebRequest<'_>) -> Result<WebReply, WebError> {
        let path = request
            .url
            .strip_prefix(API)
            .ok_or_else(|| WebError::Failed("not api.github.com".into()))?;
        let verb = match request.method {
            Method::Get => "GET",
            Method::Post => "POST",
        };
        let mut head =
            format!("{verb} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
        for (name, value) in request.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        let body = request.body.unwrap_or_default();
        head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        let failed = |e: std::io::Error| WebError::Failed(e.to_string());
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).map_err(failed)?;
        s.set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(failed)?;
        s.write_all(head.as_bytes()).map_err(failed)?;
        s.write_all(body).map_err(failed)?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).map_err(failed)?;
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| WebError::Failed("no header end".into()))?;
        let text = String::from_utf8_lossy(&raw[..split]).into_owned();
        let mut lines = text.lines();
        let code = lines
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| WebError::Failed("no status".into()))?;
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned()))
            .collect();
        Ok(WebReply {
            status: code,
            headers,
            body: raw[split + 4..].to_vec(),
        })
    }
}

fn source(server: &MockServer, clock: &Arc<FakeClock>) -> Arc<Github> {
    source_with(server, clock, false)
}

fn source_with(server: &MockServer, clock: &Arc<FakeClock>, minutes: bool) -> Arc<Github> {
    Arc::new(Github::new(
        GithubConfig {
            token: Token::new(TOKEN),
            repos: vec!["me/app".into()],
            detail: true,
            minutes,
            ..GithubConfig::default()
        },
        Arc::new(Door {
            port: server.address().port(),
        }),
        clock.clone(),
    ))
}

/// `Github::read` blocks (it is called from a worker thread in the program).
async fn read(gh: &Arc<Github>) -> Value {
    let gh = gh.clone();
    Value::Object(
        tokio::task::spawn_blocking(move || gh.read())
            .await
            .unwrap(),
    )
}

async fn the_usual(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("repository(owner"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_reply()))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(calendar()))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"total_count": 1})))
        .mount(server)
        .await;
}

fn runs_requests(received: &[wiremock::Request]) -> Vec<&wiremock::Request> {
    received
        .iter()
        .filter(|r| r.url.path() == "/repos/me/app/actions/runs")
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_etag_is_sent_back_and_a_304_keeps_the_value() {
    let server = MockServer::start().await;
    the_usual(&server).await;
    // The conditional request is answered 304 (it has the higher priority), the first with 200.
    Mock::given(method("GET"))
        .and(path("/repos/me/app/actions/runs"))
        .and(header("if-none-match", "\"e1\""))
        .respond_with(ResponseTemplate::new(304))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/me/app/actions/runs"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"e1\"")
                .set_body_json(runs_reply()),
        )
        .mount(&server)
        .await;
    let clock = FakeClock::at(NOW);
    let gh = source(&server, &clock);
    let first = read(&gh).await;
    clock.advance(300.0);
    let second = read(&gh).await;
    let got = server.received_requests().await.unwrap();
    let runs = runs_requests(&got);
    assert_eq!(runs.len(), 2);
    assert!(runs[0].headers.get("if-none-match").is_none());
    assert_eq!(
        runs[1]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"e1\""
    );
    assert_eq!(first["repos"][0]["ci"]["main"], "success");
    // A 304 gives the held runs back; their age is as of now (300 s later).
    let (mut a, mut b) = (
        first["repos"][0]["ci"].clone(),
        second["repos"][0]["ci"].clone(),
    );
    assert_eq!(
        b["age_s"].as_u64().unwrap(),
        a["age_s"].as_u64().unwrap() + 300
    );
    a.as_object_mut().unwrap().remove("age_s");
    b.as_object_mut().unwrap().remove("age_s");
    assert_eq!(a, b, "a 304 gives the held runs back");
    // The token only ever went in the Authorization header.
    for r in &got {
        assert_eq!(
            r.headers.get("authorization").unwrap().to_str().unwrap(),
            format!("Bearer {TOKEN}")
        );
        assert!(!r.url.as_str().contains(TOKEN));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rate_limit_holds_everything_until_the_reset_and_the_values_stay() {
    let server = MockServer::start().await;
    the_usual(&server).await;
    let reset = (NOW + 600.0) as u64;
    Mock::given(method("GET"))
        .and(path("/repos/me/app/actions/runs"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-ratelimit-remaining", "0")
                .insert_header("x-ratelimit-reset", reset.to_string().as_str())
                .set_body_json(runs_reply()),
        )
        .mount(&server)
        .await;
    let clock = FakeClock::at(NOW);
    let gh = source(&server, &clock);
    let first = read(&gh).await;
    let after_first = server.received_requests().await.unwrap().len();
    clock.advance(300.0);
    let second = read(&gh).await;
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        after_first,
        "nothing is asked while the limit holds"
    );
    let mut held = second["repos"][0]["ci"].clone();
    assert_eq!(
        held["age_s"].as_u64().unwrap(),
        first["repos"][0]["ci"]["age_s"].as_u64().unwrap() + 300
    );
    held["age_s"] = first["repos"][0]["ci"]["age_s"].clone();
    assert_eq!(
        held, first["repos"][0]["ci"],
        "the last good values keep showing"
    );
    clock.advance(400.0);
    let _ = read(&gh).await;
    assert!(
        server.received_requests().await.unwrap().len() > after_first,
        "asked again after the reset"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_token_stops_the_feed_after_one_request() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"message": "Bad credentials"})),
        )
        .mount(&server)
        .await;
    let clock = FakeClock::at(NOW);
    let gh = source(&server, &clock);
    let first = read(&gh).await;
    assert!(first.get("minutes").is_none());
    let tile = &first["repos"][0];
    assert!(
        tile.get("ci").is_none() && tile.get("prs_need_you").is_none(),
        "nothing made up: unknown"
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    clock.advance(3600.0);
    let _ = read(&gh).await;
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        1,
        "no retry while the token is refused"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_error_on_one_repository_leaves_the_others_and_the_rest() {
    let server = MockServer::start().await;
    the_usual(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/me/app/actions/runs"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;
    let clock = FakeClock::at(NOW);
    let out = read(&source(&server, &clock)).await;
    let repo = &out["repos"][0];
    assert!(
        repo.get("ci").is_none(),
        "runs unreadable: no CI, not a made-up one"
    );
    assert_eq!(
        repo["prs_need_you"], 3,
        "the repository's own facts are there"
    );
    assert_eq!(out["ci"], json!([{"repo": "app", "status": "unknown"}]));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_minutes_endpoint_is_asked_for_this_month_and_a_404_only_hides_the_meter() {
    let server = MockServer::start().await;
    the_usual(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/me/app/actions/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(runs_reply()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"type": "User"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/me/settings/billing/usage"))
        .and(query_param("year", "2026"))
        .and(query_param("month", "12"))
        .respond_with(ResponseTemplate::new(200).set_body_json(usage_reply()))
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::at(NOW);
    let out = read(&source_with(&server, &clock, true)).await;
    assert_eq!(out["minutes"], json!({"github": {"used": 1240}}));
    server.verify().await;

    // The same, where the billing endpoint is not there for this token.
    let server = MockServer::start().await;
    the_usual(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/me/app/actions/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(runs_reply()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"type": "User"})))
        .mount(&server)
        .await;
    let out = read(&source_with(&server, &FakeClock::at(NOW), true)).await;
    assert!(out.get("minutes").is_none() && out.get("repos").is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_401_or_403_from_billing_hides_the_meter_and_the_tab_stays_on() {
    for code in [401u16, 403] {
        let server = MockServer::start().await;
        the_usual(&server).await;
        Mock::given(method("GET"))
            .and(path("/repos/me/app/actions/runs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(runs_reply()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/users/me"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"type": "User"})))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/users/me/settings/billing/usage"))
            .respond_with(ResponseTemplate::new(code).set_body_json(json!({"message": "no"})))
            .mount(&server)
            .await;
        let clock = FakeClock::at(NOW);
        let gh = source_with(&server, &clock, true);
        let first = read(&gh).await;
        assert!(first.get("minutes").is_none(), "{code}: no meter");
        assert_eq!(
            first["repos"][0]["prs_need_you"], 3,
            "{code}: the repository is still read"
        );
        clock.advance(600.0);
        let later = read(&gh).await;
        assert_eq!(
            later["repos"][0]["prs_need_you"], 3,
            "{code}: and later too"
        );
        let got = server.received_requests().await.unwrap();
        assert!(
            got.iter().filter(|r| r.url.path() == "/graphql").count() > 3,
            "{code}: the feed was not stopped"
        );
    }
}
