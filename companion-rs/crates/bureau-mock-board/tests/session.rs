//! The board's side of the conversation, in process over plain `ws://` (TLS is covered by the
//! end-to-end tests in bureau-cli): the handshake and its errors, pairing, one companion at a
//! time, the frame limits, and the HTTP side (update, debug pages). Fast and deterministic: what
//! a person would tap on the board is scripted by options.

use std::time::Duration;

use bureau_mock_board::board::Ending;
use bureau_mock_board::{Board, Options, OtaOptions, Shared, serve};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn start(opts: Options) -> (Shared, u16) {
    let board = Board::new(Options {
        quiet: true,
        ..opts
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serve(board.clone(), listener, None));
    (board, port)
}

async fn connect(port: u16) -> Ws {
    tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws"))
        .await
        .unwrap()
        .0
}

fn envelope(kind: &str, data: Value) -> Message {
    Message::text(json!({"v": 1, "type": kind, "data": data}).to_string())
}

fn hello(token: &str, computer: &str, yielding: bool) -> Message {
    let mut data = json!({"token": token, "capabilities": ["stats.cpu", "media"],
                          "companion": {"name": "bureau", "version": "9.9", "os": "test", "computer": computer}});
    if yielding {
        data["yield"] = Value::Bool(true);
    }
    envelope("hello", data)
}

/// The next text message as `(type, data)`, or `None` when the board closed the connection.
async fn next(ws: &mut Ws) -> Option<(String, Value)> {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("a reply")
        {
            Some(Ok(Message::Text(t))) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                return Some((v["type"].as_str().unwrap().into(), v["data"].clone()));
            }
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
            Some(Ok(_)) => {}
        }
    }
}

async fn signed_in(port: u16) -> Ws {
    let mut ws = connect(port).await;
    ws.send(hello("dev", "PC", false)).await.unwrap();
    assert_eq!(next(&mut ws).await.unwrap().0, "welcome");
    ws
}

async fn settle(board: &Shared, want: usize) {
    for _ in 0..100 {
        if board.problems().len() >= want || want == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if want == 0 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn hello_is_answered_with_welcome() {
    let (board, port) = start(Options {
        firmware: "0.3.17".into(),
        diag: Some(bureau_mock_board::board::sample_diag()),
        ..Options::default()
    })
    .await;
    let mut ws = connect(port).await;
    ws.send(hello("dev", "PC", false)).await.unwrap();
    let (kind, data) = next(&mut ws).await.unwrap();
    assert_eq!(kind, "welcome");
    assert_eq!(data["firmware"], "0.3.17");
    assert_eq!(data["art_max"], 352);
    assert_eq!(data["screen"], json!({"w": 800, "h": 480, "on": true}));
    assert_eq!(next(&mut ws).await.unwrap().0, "diag");
    let lines = board.lines().join("\n");
    assert!(lines.contains("hello from bureau 9.9 on test"), "{lines}");
    assert!(lines.contains("capabilities: stats.cpu, media"), "{lines}");
}

#[tokio::test]
async fn an_older_board_leaves_art_max_out() {
    let (_, port) = start(Options {
        art_max: None,
        ..Options::default()
    })
    .await;
    let mut ws = connect(port).await;
    ws.send(hello("dev", "PC", false)).await.unwrap();
    let (_, data) = next(&mut ws).await.unwrap();
    assert!(data.get("art_max").is_none(), "{data}");
}

#[tokio::test]
async fn the_first_message_decides() {
    let (_, port) = start(Options::default()).await;
    let mut ws = connect(port).await;
    ws.send(hello("wrong", "PC", false)).await.unwrap();
    let (kind, data) = next(&mut ws).await.unwrap();
    assert_eq!(
        (kind.as_str(), data["code"].as_str()),
        ("error", Some("bad_token"))
    );
    assert!(
        data.get("message").is_none(),
        "the firmware never sends one: {data}"
    );

    let mut ws = connect(port).await;
    ws.send(envelope("stats", json!({}))).await.unwrap();
    assert_eq!(next(&mut ws).await.unwrap().1["code"], "hello_required");

    let mut ws = connect(port).await;
    ws.send(Message::text(r#"{"v":2,"type":"hello","data":{}}"#))
        .await
        .unwrap();
    assert_eq!(next(&mut ws).await.unwrap().1["code"], "bad_version");

    // Empty frames are ignored, even before hello.
    let mut ws = connect(port).await;
    ws.send(Message::text("")).await.unwrap();
    ws.send(hello("dev", "PC", false)).await.unwrap();
    assert_eq!(next(&mut ws).await.unwrap().0, "welcome");
}

#[tokio::test]
async fn messages_are_checked_and_violations_recorded() {
    let (board, port) = start(Options::default()).await;
    let mut ws = signed_in(port).await;
    ws.send(envelope("stats", json!({"cpu": {"load": 12}})))
        .await
        .unwrap();
    ws.send(envelope("weather", json!({"anything": 1})))
        .await
        .unwrap(); // unknown: ignored
    ws.send(envelope(
        "media",
        json!({"playing": true, "title": "T", "accent": "#112233"}),
    ))
    .await
    .unwrap();
    settle(&board, 0).await;
    assert!(board.problems().is_empty(), "{:?}", board.problems());
    assert_eq!(board.state().accent.as_deref(), Some("#112233"));

    ws.send(envelope("stats", json!({"cpu": {"load": 140}})))
        .await
        .unwrap();
    ws.send(Message::text("not json")).await.unwrap();
    settle(&board, 2).await;
    let lines = board.lines().join("\n");
    assert!(
        lines.contains("PROTOCOL VIOLATION (stats): 'cpu.load' must be a number in range"),
        "{lines}"
    );
    assert!(
        lines.contains("PROTOCOL VIOLATION (message): not a valid JSON message"),
        "{lines}"
    );
    assert!(
        lines.contains("stats   {\"cpu\": {\"load\": 12}}"),
        "printed like the Python board: {lines}"
    );

    ws.send(envelope("media", json!({"playing": false})))
        .await
        .unwrap();
    settle(&board, 0).await;
    assert_eq!(board.state().accent, None, "no accent: back to the default");
}

#[tokio::test]
async fn covers_must_fit_what_the_board_advertised() {
    let (board, port) = start(Options {
        art_max: Some(100),
        ..Options::default()
    })
    .await;
    let mut ws = signed_in(port).await;
    let cover = |w: u16, h: u16, pixels: usize| {
        let mut b = vec![b'B', b'A', 1, 1];
        b.extend_from_slice(&w.to_le_bytes());
        b.extend_from_slice(&h.to_le_bytes());
        b.extend(std::iter::repeat_n(0u8, pixels));
        Message::binary(b)
    };
    ws.send(cover(10, 10, 200)).await.unwrap();
    settle(&board, 0).await;
    assert!(board.problems().is_empty(), "{:?}", board.problems());
    ws.send(cover(101, 1, 202)).await.unwrap();
    ws.send(cover(10, 10, 100)).await.unwrap();
    ws.send(Message::binary(b"XX\x01\x01\x01\x00\x01\x00".to_vec()))
        .await
        .unwrap();
    ws.send(Message::binary(b"BA\x02\x01\x01\x00\x01\x00".to_vec()))
        .await
        .unwrap();
    settle(&board, 4).await;
    let all = board.problems().join("\n");
    assert!(all.contains("bigger than this board takes (100)"), "{all}");
    assert!(all.contains("with 100 bytes of pixels"), "{all}");
    assert!(all.contains("without the BA header"), "{all}");
    assert!(all.contains("kind 2, format 1"), "{all}");
}

#[tokio::test]
async fn a_frame_over_the_limit_drops_the_connection_without_a_word() {
    let (board, port) = start(Options::default()).await;
    // before hello: over 2048 bytes
    let mut ws = connect(port).await;
    ws.send(Message::text("x".repeat(2049))).await.unwrap();
    assert!(next(&mut ws).await.is_none());
    assert!(
        board.problems().iter().any(|p| p.contains("before hello")),
        "{:?}",
        board.problems()
    );
    // before hello: any binary frame
    let mut ws = connect(port).await;
    ws.send(Message::binary(vec![1, 2, 3])).await.unwrap();
    assert!(next(&mut ws).await.is_none());
    // signed in: over 16 KiB of text
    let mut ws = signed_in(port).await;
    ws.send(Message::text("x".repeat(16 * 1024 + 1)))
        .await
        .unwrap();
    assert!(next(&mut ws).await.is_none());
    assert!(
        board
            .problems()
            .iter()
            .any(|p| p.contains("16385-byte text frame")),
        "{:?}",
        board.problems()
    );
}

#[tokio::test]
async fn pairing_works_once_and_five_wrong_codes_burn_it() {
    let (board, port) = start(Options {
        pair_code: Some("482913".into()),
        ..Options::default()
    })
    .await;
    let pair = |code: &str| {
        envelope(
            "pair",
            json!({"code": code, "companion": {"name": "TEST-PC"}}),
        )
    };
    let mut ws = connect(port).await;
    ws.send(pair("000000")).await.unwrap();
    assert_eq!(next(&mut ws).await.unwrap().1["code"], "bad_code");
    let mut ws = connect(port).await;
    ws.send(pair("482913")).await.unwrap();
    let (kind, data) = next(&mut ws).await.unwrap();
    assert_eq!(kind, "paired");
    let token = data["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 64);
    assert_eq!(data["board"]["name"], "mock");
    assert!(board.lines().join("\n").contains("paired with TEST-PC"));
    // once: the code is closed now
    let mut ws = connect(port).await;
    ws.send(pair("482913")).await.unwrap();
    assert_eq!(next(&mut ws).await.unwrap().1["code"], "pair_closed");
    // the new token signs in, the old one no longer does
    let mut ws = connect(port).await;
    ws.send(hello(&token, "PC", false)).await.unwrap();
    assert_eq!(next(&mut ws).await.unwrap().0, "welcome");
    let mut ws2 = connect(port).await;
    ws2.send(hello("dev", "PC", false)).await.unwrap();
    assert_eq!(next(&mut ws2).await.unwrap().1["code"], "bad_token");
}

#[tokio::test]
async fn five_wrong_codes_lock_pairing() {
    let (_, port) = start(Options {
        pair_code: Some("111111".into()),
        ..Options::default()
    })
    .await;
    for n in 1..=5 {
        let mut ws = connect(port).await;
        ws.send(envelope("pair", json!({"code": "222222"})))
            .await
            .unwrap();
        let code = next(&mut ws).await.unwrap().1["code"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            code,
            if n < 5 { "bad_code" } else { "pair_locked" },
            "try {n}"
        );
    }
    let mut ws = connect(port).await;
    ws.send(envelope("pair", json!({"code": "111111"})))
        .await
        .unwrap();
    assert_eq!(
        next(&mut ws).await.unwrap().1["code"],
        "pair_locked",
        "even the right one"
    );
}

#[tokio::test]
async fn pairing_is_closed_with_no_code_on_screen() {
    let (_, port) = start(Options::default()).await;
    let mut ws = connect(port).await;
    ws.send(envelope("pair", json!({"code": "123456"})))
        .await
        .unwrap();
    assert_eq!(next(&mut ws).await.unwrap().1["code"], "pair_closed");
}

#[tokio::test]
async fn the_newest_companion_wins_and_the_old_one_is_told() {
    let (_, port) = start(Options::default()).await;
    let mut first = connect(port).await;
    first.send(hello("dev", "LAPTOP", false)).await.unwrap();
    next(&mut first).await.unwrap();
    let mut second = connect(port).await;
    second.send(hello("dev", "DESKTOP", false)).await.unwrap();
    assert_eq!(next(&mut second).await.unwrap().0, "welcome");
    let (kind, data) = next(&mut first).await.unwrap();
    assert_eq!(
        (kind.as_str(), data["code"].as_str(), data["by"].as_str()),
        ("error", Some("replaced"), Some("DESKTOP"))
    );
    assert!(
        next(&mut first).await.is_none(),
        "and the connection is closed"
    );
}

#[tokio::test]
async fn a_companion_that_offers_to_yield_waits_while_the_other_talks() {
    let (_, port) = start(Options::default()).await;
    let mut main = connect(port).await;
    main.send(hello("dev", "DESKTOP", false)).await.unwrap();
    next(&mut main).await.unwrap();
    let mut other = connect(port).await;
    other.send(hello("dev", "LAPTOP", true)).await.unwrap();
    let (_, data) = next(&mut other).await.unwrap();
    assert_eq!(
        (data["code"].as_str(), data["by"].as_str()),
        (Some("busy"), Some("DESKTOP"))
    );
    // The one in place is untouched: it can still send, and is still the board's companion.
    main.send(envelope("stats", json!({}))).await.unwrap();
}

#[tokio::test]
async fn fake_taps_arrive_when_asked_for() {
    let (_, port) = start(Options {
        tap_every: 0.05,
        ..Options::default()
    })
    .await;
    let mut ws = signed_in(port).await;
    let (kind, data) = next(&mut ws).await.unwrap();
    assert_eq!(kind, "action");
    assert_eq!(data, json!({"kind": "media", "id": "play_pause"}));
}

// ---- the HTTP side -----------------------------------------------------------------------------

/// One request over a fresh connection: `(status, headers, body)`; chunked bodies are joined.
async fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, String, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    s.write_all(body).await.unwrap();
    let mut raw = vec![];
    s.read_to_end(&mut raw).await.unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let mut rest = &raw[split..];
    let body = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        let mut out = vec![];
        loop {
            let eol = rest.windows(2).position(|w| w == b"\r\n").unwrap();
            let n = usize::from_str_radix(std::str::from_utf8(&rest[..eol]).unwrap(), 16).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&rest[eol + 2..eol + 2 + n]);
            rest = &rest[eol + 2 + n + 2..];
        }
        out
    } else {
        rest.to_vec()
    };
    (status, head, body)
}

fn word(body: &[u8]) -> String {
    String::from_utf8_lossy(body).trim().to_string()
}

#[tokio::test]
async fn the_debug_pages_follow_the_boards_rules() {
    let tok = [("X-Bureau-Token", "dev")];
    let (_, port) = start(Options::default()).await;
    let (status, _, body) = http(port, "GET", "/debug/perf", &tok, b"").await;
    assert_eq!(
        (status, word(&body).as_str()),
        (403, "switched off (Settings > Computer)")
    );

    let (_, port) = start(Options {
        debug_pages: true,
        ..Options::default()
    })
    .await;
    let (status, _, body) =
        http(port, "GET", "/debug/perf", &[("X-Bureau-Token", "no")], b"").await;
    assert_eq!((status, word(&body).as_str()), (401, "bad token"));
    let (status, _, body) = http(
        port,
        "GET",
        "/debug/perf",
        &[("X-Bureau-Token", "dev"), ("Origin", "https://evil")],
        b"",
    )
    .await;
    assert_eq!((status, word(&body).as_str()), (403, "not from a web page"));
    let (status, _, body) = http(port, "GET", "/debug/nothing", &tok, b"").await;
    assert_eq!(status, 404, "{}", word(&body));

    let (status, head, body) = http(port, "GET", "/debug/perf", &tok, b"").await;
    assert_eq!(status, 200);
    assert!(head.contains("application/json"));
    let perf: Value = serde_json::from_slice(&body).unwrap();
    assert!(
        perf["frames"]["fps"].is_number() && perf["touch"]["count"].is_number(),
        "{perf}"
    );
    assert!(perf["heap"]["internal_free"].is_number() && perf["lvgl_stack_free"].is_number());

    let (status, head, bmp) = http(port, "GET", "/debug/screenshot", &tok, b"").await;
    assert_eq!(status, 200);
    assert!(head.contains("image/bmp") && head.to_ascii_lowercase().contains("chunked"));
    assert_eq!(bmp.len(), 66 + 800 * 480 * 2);
    assert_eq!(&bmp[..2], b"BM");
    assert_eq!(&bmp[66..68], &0xF800u16.to_le_bytes(), "top-left is red");
}

fn image(version: &str, len: usize) -> Vec<u8> {
    let mut im = vec![0u8; len];
    im[0] = 0xE9;
    im[48..48 + version.len()].copy_from_slice(version.as_bytes());
    im
}

#[tokio::test]
async fn an_update_is_asked_allowed_and_installed() {
    let tok = ("X-Bureau-Token", "dev");
    let (board, port) = start(Options {
        firmware: "0.3.17".into(),
        ota: OtaOptions {
            answer_after: 2,
            ..OtaOptions::default()
        },
        ..Options::default()
    })
    .await;
    let (status, _, _) = http(
        port,
        "POST",
        "/update/request",
        &[("X-Bureau-Token", "no")],
        b"",
    )
    .await;
    assert_eq!(status, 401);
    let (status, _, body) = http(
        port,
        "POST",
        "/update/request",
        &[tok, ("X-Bureau-Version", "0.3.18")],
        b"",
    )
    .await;
    assert_eq!(status, 200);
    let asked: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(asked["state"], "asking");
    let id = asked["id"].as_str().unwrap().to_string();
    let (status, _, _) = http(port, "POST", "/update/request", &[tok], b"").await;
    assert_eq!(status, 409, "one question at a time");
    let state = |body: &[u8]| {
        serde_json::from_slice::<Value>(body).unwrap()["state"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let grant = [tok, ("X-Bureau-Grant", id.as_str())];
    assert_eq!(
        state(&http(port, "GET", "/update/status", &grant, b"").await.2),
        "asking"
    );
    assert_eq!(
        state(&http(port, "GET", "/update/status", &grant, b"").await.2),
        "allowed"
    );
    // an image that is not the one asked about
    let (status, _, body) = http(port, "POST", "/update", &grant, &image("0.3.19", 5000)).await;
    assert_eq!(
        (status, word(&body).as_str()),
        (400, "firmware version differs from the approved version")
    );
    // the grant was spent by that attempt, as the firmware's is: ask again
    let (status, _, _) = http(port, "POST", "/update", &grant, &image("0.3.18", 5000)).await;
    assert_eq!(status, 403);
    assert_eq!(board.state().firmware, "0.3.17");
    let (_, _, body) = http(
        port,
        "POST",
        "/update/request",
        &[tok, ("X-Bureau-Version", "0.3.18")],
        b"",
    )
    .await;
    let id = serde_json::from_slice::<Value>(&body).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    for _ in 0..2 {
        http(
            port,
            "GET",
            "/update/status",
            &[tok, ("X-Bureau-Grant", id.as_str())],
            b"",
        )
        .await;
    }
    let (status, _, body) = http(
        port,
        "POST",
        "/update",
        &[tok, ("X-Bureau-Grant", id.as_str())],
        &image("0.3.18", 5000),
    )
    .await;
    assert_eq!(status, 200, "{}", word(&body));
    assert!(word(&body).contains("restarting"));
    assert_eq!(board.view().firmware, "0.3.18");
    assert_eq!(board.state().ota.installed.len(), 1);
}

#[tokio::test]
async fn updates_refuse_downgrades_unless_approved() {
    let tok = ("X-Bureau-Token", "dev");
    let (board, port) = start(Options {
        firmware: "0.3.17".into(),
        ota: OtaOptions {
            confirm: false,
            legacy: true,
            ..OtaOptions::default()
        },
        ..Options::default()
    })
    .await;
    let (status, _, _) = http(port, "POST", "/update/request", &[tok], b"").await;
    assert_eq!(status, 404, "a board from before the question");
    let (status, _, body) = http(port, "POST", "/update", &[tok], &image("0.3.10", 5000)).await;
    assert_eq!(status, 400);
    assert!(
        word(&body).contains("older than this firmware"),
        "{}",
        word(&body)
    );
    let (status, _, body) = http(port, "POST", "/update", &[tok], b"short").await;
    assert_eq!(
        (status, word(&body).as_str()),
        (400, "wrong size for a firmware file")
    );
    let (status, _, _) = http(port, "POST", "/update", &[tok], &vec![0u8; 5000]).await;
    assert_eq!(status, 400, "no image magic");
    let (status, _, _) = http(
        port,
        "POST",
        "/update",
        &[tok, ("X-Bureau-Force", "1")],
        &image("0.3.10", 5000),
    )
    .await;
    assert_eq!(status, 200, "a forced downgrade goes in");
    assert_eq!(board.view().firmware, "0.3.10");
}

/// What a `hello` that yields finds: `None` when nothing answers (the board is away).
async fn look(port: u16) -> Option<(String, Value)> {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws"))
        .await
        .ok()?;
    ws.send(hello("dev", "LOOKER", true)).await.ok()?;
    let answer = next(&mut ws).await?;
    let _ = ws.close(None).await;
    Some((answer.0, answer.1))
}

async fn install(port: u16, version: &str) {
    let (status, _, body) = http(
        port,
        "POST",
        "/update",
        &[("X-Bureau-Token", "dev")],
        &image(version, 5000),
    )
    .await;
    assert_eq!(status, 200, "{}", word(&body));
}

fn trial_board(ending: Ending) -> Options {
    Options {
        firmware: "0.3.17".into(),
        ota: OtaOptions {
            confirm: false,
            ending,
            away_s: 0.4,
            trial_s: 0.6,
            ..OtaOptions::default()
        },
        ..Options::default()
    }
}

/// What the board says now: `(firmware, trial)`, or `None` when it is away.
async fn says(port: u16) -> Option<(String, Value)> {
    let (_, data) = look(port).await?;
    Some((
        data["firmware"].as_str()?.to_string(),
        data["trial"].clone(),
    ))
}

async fn wait_until(what: &str, port: u16, mut done: impl FnMut(Option<(String, Value)>) -> bool) {
    for _ in 0..200 {
        if done(says(port).await) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

/// A real trial: the board restarts (the session is dropped, nothing answers for a while), comes
/// back on the new firmware with `trial: true`, and keeps it.
#[tokio::test]
async fn an_install_restarts_the_board_into_a_trial_that_ends_kept() {
    let (board, port) = start(trial_board(Ending::Kept)).await;
    let mut session = signed_in(port).await;
    assert_eq!(says(port).await.unwrap().1, json!(false)); // busy: yields to the one in place
    install(port, "0.3.18").await;
    assert!(
        next(&mut session).await.is_none(),
        "the session was dropped"
    );
    assert_eq!(says(port).await, None, "away: nothing answers");
    wait_until("on trial", port, |s| {
        s == Some(("0.3.18".into(), json!(true)))
    })
    .await;
    wait_until("kept", port, |s| s == Some(("0.3.18".into(), json!(false)))).await;
    assert_eq!(board.view().firmware, "0.3.18");
}

/// A companion that is signed in when the board is on trial gets `busy` with the firmware and
/// trial, so one that follows an update needn't take the board.
#[tokio::test]
async fn busy_during_the_trial_names_the_firmware_and_the_trial() {
    let (_, port) = start(trial_board(Ending::NoWifi)).await;
    install(port, "0.3.18").await;
    wait_until("back", port, |s| s.is_some()).await;
    let _holder = signed_in(port).await;
    let (kind, data) = look(port).await.unwrap();
    assert_eq!(kind, "error");
    assert_eq!(data["code"], "busy");
    assert_eq!(
        (&data["firmware"], &data["trial"]),
        (&json!("0.3.18"), &json!(true))
    );
}

#[tokio::test]
async fn a_crash_during_the_trial_goes_back_to_the_old_firmware() {
    let (_, port) = start(trial_board(Ending::Crashes)).await;
    install(port, "0.3.18").await;
    wait_until("on trial", port, |s| {
        s == Some(("0.3.18".into(), json!(true)))
    })
    .await;
    wait_until("away", port, |s| s.is_none()).await;
    wait_until("back on the old one", port, |s| {
        s == Some(("0.3.17".into(), json!(false)))
    })
    .await;
}

#[tokio::test]
async fn a_board_that_never_returns_never_answers_and_one_without_wifi_stays_on_trial() {
    let (_, port) = start(trial_board(Ending::Vanishes)).await;
    install(port, "0.3.18").await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(says(port).await, None);

    let (_, port) = start(trial_board(Ending::NoWifi)).await;
    install(port, "0.3.18").await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(says(port).await, Some(("0.3.18".into(), json!(true))));
}

#[tokio::test]
async fn a_denied_question_is_refused_and_can_cool_down() {
    let tok = ("X-Bureau-Token", "dev");
    let (_, port) = start(Options {
        ota: OtaOptions {
            answer: "deny".into(),
            cooldown: true,
            ..OtaOptions::default()
        },
        ..Options::default()
    })
    .await;
    let (_, _, body) = http(port, "POST", "/update/request", &[tok], b"").await;
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["state"],
        "denied"
    );
    let (status, _, _) = http(port, "POST", "/update/request", &[tok], b"").await;
    assert_eq!(status, 429);
}

#[tokio::test]
async fn a_message_far_over_any_limit_is_a_violation_too() {
    let (board, port) = start(Options::default()).await;
    let mut ws = signed_in(port).await;
    let _ = ws.send(Message::text("x".repeat(2 * 1024 * 1024))).await;
    assert!(next(&mut ws).await.is_none());
    settle(&board, 1).await;
    assert!(
        board.problems().iter().any(|p| p.contains("over 1 MiB")),
        "{:?}",
        board.problems()
    );
}
