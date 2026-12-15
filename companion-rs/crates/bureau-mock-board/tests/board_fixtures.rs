//! What the board sends: the example messages in `protocol/fixtures/board/<type>/`, the mock
//! board's own checks for them (`BOARD_CHECKS`, written from PROTOCOL.md), and what the mock board
//! itself sends.
//!
//! The firmware's host tests build every example with the board's own code and must get it back
//! exactly (`firmware/tests/test_session.c`), and the companion parses them
//! (`bureau-core/tests/board_fixtures.rs`). Here the checks find nothing wrong with any example,
//! and each message the mock board sends in a session passes the same check and has the shape of
//! one of its type's examples (the same fields, each of the same JSON kind), so the mock board
//! the companion's end-to-end tests talk to speaks like the real one.

mod common;

use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::time::Duration;

use bureau_mock_board::board::{Shared, decode, sample_diag};
use bureau_mock_board::checks::{BOARD_CHECKS, ERROR_CODES, board_check_for};
use bureau_mock_board::{Board, Options, serve};
use common::board_files;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// `(type, data)` of every board example.
fn examples() -> Vec<(String, String, Value)> {
    board_files()
        .into_iter()
        .map(|(key, path)| {
            let raw = std::fs::read_to_string(&path).unwrap();
            let (kind, data) = decode(&raw).unwrap_or_else(|e| panic!("{key}: {e:?}"));
            assert_eq!(
                kind,
                key.split('/').next().unwrap(),
                "{key}: folder is the type"
            );
            (kind, key, Value::Object(data))
        })
        .collect()
}

/// The same fields as `want`, each of the same JSON kind, all the way down (an array's items
/// against the example's first item).
fn same_shape(got: &Value, want: &Value) -> bool {
    match (got, want) {
        (Value::Object(g), Value::Object(w)) => {
            g.len() == w.len()
                && g.iter()
                    .all(|(k, v)| w.get(k).is_some_and(|wv| same_shape(v, wv)))
        }
        (Value::Array(g), Value::Array(w)) => match w.first() {
            None => g.is_empty(),
            Some(first) => g.iter().all(|v| same_shape(v, first)),
        },
        (Value::String(_), Value::String(_))
        | (Value::Number(_), Value::Number(_))
        | (Value::Bool(_), Value::Bool(_))
        | (Value::Null, Value::Null) => true,
        _ => false,
    }
}

#[test]
fn every_board_message_type_has_examples_and_a_check() {
    let folders: BTreeSet<String> = examples().into_iter().map(|(k, ..)| k).collect();
    let checked: BTreeSet<String> = BOARD_CHECKS.iter().map(|(k, _)| k.to_string()).collect();
    assert_eq!(folders, checked);
}

#[test]
fn every_board_example_passes_its_check() {
    let all = examples();
    assert!(all.len() >= 15, "found {} board examples", all.len());
    for (kind, key, data) in all {
        let problems = board_check_for(&kind).unwrap()(data.as_object().unwrap());
        assert!(problems.is_empty(), "{key}: {problems:?}");
    }
}

#[test]
fn every_error_code_has_an_example() {
    let codes: BTreeSet<String> = examples()
        .into_iter()
        .filter(|(k, ..)| k == "error")
        .map(|(_, _, d)| d["code"].as_str().unwrap().to_string())
        .collect();
    let want: BTreeSet<String> = ERROR_CODES.iter().map(|c| c.to_string()).collect();
    assert_eq!(codes, want);
}

#[test]
fn the_checks_find_what_is_wrong() {
    let bad = |kind: &str, data: Value| board_check_for(kind).unwrap()(data.as_object().unwrap());
    assert!(!bad("welcome", json!({"firmware": "1", "screen": {"w": 800}})).is_empty());
    let screen = |on: Value| json!({"firmware": "1", "screen": {"w": 800, "h": 480, "on": on}});
    assert!(bad("welcome", screen(json!(false))).is_empty());
    assert!(!bad("welcome", screen(json!(1))).is_empty());
    let older = json!({"firmware": "1", "screen": {"w": 800, "h": 480}});
    assert!(bad("welcome", older).is_empty(), "`on` is optional");
    assert!(!bad("screen", json!({})).is_empty(), "but not in `screen`");
    assert!(!bad("screen", json!({"on": "yes"})).is_empty());
    assert!(!bad("screen", json!({"on": true, "dim": 1})).is_empty());
    assert!(!bad("paired", json!({"token": "ABC", "board": {"name": "b"}})).is_empty());
    assert!(!bad("error", json!({"code": "bad_token", "by": "PC"})).is_empty());
    assert!(!bad("error", json!({"code": "nope"})).is_empty());
    assert!(!bad("action", json!({"kind": "media", "id": "rm -rf"})).is_empty());
    assert!(!bad("action", json!({"kind": "agent", "id": "show:XYZ"})).is_empty());
    assert!(!bad("diag", json!({"rssi": 5, "heap": {"x": 1}})).is_empty());
    assert!(
        bad("diag", json!({})).is_empty(),
        "every diag field is optional"
    );
}

// ---- what the mock board sends ----------------------------------------------------------------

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
    envelope(
        "hello",
        json!({"token": token, "capabilities": ["media"], "yield": yielding,
               "companion": {"name": "bureau", "version": "9.9", "os": "test", "computer": computer}}),
    )
}

fn pair(code: &str) -> Message {
    envelope(
        "pair",
        json!({"code": code, "companion": {"name": "TEST-PC"}}),
    )
}

/// The next text message, which must be one the board may send and shaped like an example.
async fn next_checked(ws: &mut Ws) -> (String, Value) {
    // Read once: on a slow disk, reading them for each message took longer than the 5 s after
    // which the mock board counts a companion as gone.
    static EXAMPLES: OnceLock<Vec<(String, String, Value)>> = OnceLock::new();
    let examples = EXAMPLES.get_or_init(examples);
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("a reply")
            .expect("not closed")
            .unwrap();
        let Message::Text(t) = frame else { continue };
        let (kind, data) = decode(t.as_str()).unwrap();
        let check = board_check_for(&kind).unwrap_or_else(|| panic!("the board sends no {kind}"));
        let problems = check(&data);
        assert!(problems.is_empty(), "mock {kind}: {problems:?}");
        let data = Value::Object(data);
        assert!(
            examples
                .iter()
                .any(|(k, _, want)| *k == kind && same_shape(&data, want)),
            "mock {kind} {data} has the shape of no example in protocol/fixtures/board/{kind}/"
        );
        return (kind, data);
    }
}

#[tokio::test]
async fn what_the_mock_board_sends_is_shaped_like_the_examples() {
    let (board, port) = start(Options {
        diag: Some(sample_diag()),
        tap_every: 0.05,
        pair_code: Some("482913".into()),
        ..Options::default()
    })
    .await;
    let mut sent = BTreeSet::new();
    let mut note = |(kind, data): (String, Value)| {
        let what = match data.get("code") {
            Some(code) => format!("{kind}:{}", code.as_str().unwrap()),
            None => kind,
        };
        sent.insert(what);
    };

    // Refusals before sign-in.
    let mut ws = connect(port).await;
    ws.send(hello("wrong", "PC", false)).await.unwrap();
    note(next_checked(&mut ws).await);
    let mut ws = connect(port).await;
    ws.send(envelope("stats", json!({}))).await.unwrap();
    note(next_checked(&mut ws).await);
    let mut ws = connect(port).await;
    ws.send(Message::text(r#"{"v":2,"type":"hello","data":{}}"#))
        .await
        .unwrap();
    note(next_checked(&mut ws).await);

    // Pairing: a wrong code, the right one, then the code is used up.
    let mut ws = connect(port).await;
    ws.send(pair("000000")).await.unwrap();
    note(next_checked(&mut ws).await);
    let mut ws = connect(port).await;
    ws.send(pair("482913")).await.unwrap();
    let (kind, data) = next_checked(&mut ws).await;
    assert_eq!(kind, "paired");
    let token = data["token"].as_str().unwrap().to_string();
    note((kind, data));
    let mut ws = connect(port).await;
    ws.send(pair("482913")).await.unwrap();
    note(next_checked(&mut ws).await);

    // Signed in: welcome, diag, a fake tap.
    let mut desk = connect(port).await;
    desk.send(hello(&token, "DESK", false)).await.unwrap();
    for _ in 0..3 {
        note(next_checked(&mut desk).await);
    }
    // The screen goes dark: said once.
    board.set_screen(false);
    board.set_screen(false);
    loop {
        let (kind, data) = next_checked(&mut desk).await;
        if kind == "screen" {
            assert_eq!(data["on"], false);
            note((kind, data));
            break;
        }
    }
    // Another computer takes over: desk is told who; desk, offering to wait, is told it is busy.
    let mut laptop = connect(port).await;
    laptop.send(hello(&token, "LAPTOP", false)).await.unwrap();
    let (kind, data) = next_checked(&mut laptop).await;
    assert_eq!(
        (kind.as_str(), &data["screen"]["on"]),
        ("welcome", &json!(false)),
        "a dark board says so in welcome"
    );
    loop {
        let (kind, data) = next_checked(&mut desk).await;
        assert_ne!(kind, "screen", "no change, nothing said");
        if kind == "error" {
            assert_eq!(data["by"], "LAPTOP");
            note((kind, data));
            break;
        }
    }
    let mut desk = connect(port).await;
    desk.send(hello(&token, "DESK", true)).await.unwrap();
    let (kind, data) = next_checked(&mut desk).await;
    assert_eq!((kind.as_str(), &data["by"]), ("error", &json!("LAPTOP")));
    note((kind, data));

    let want: BTreeSet<String> = [
        "welcome",
        "diag",
        "action",
        "screen",
        "paired",
        "error:bad_token",
        "error:hello_required",
        "error:bad_version",
        "error:bad_code",
        "error:pair_closed",
        "error:replaced",
        "error:busy",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(sent, want);
}
