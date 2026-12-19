//! What the board sends, as the companion reads it.
//!
//! `protocol/fixtures/board/<type>/<case>.json` holds one message per file as the board sends it
//! (`welcome`, `screen`, `paired`, `error`, `action`, `diag`, `forgot`). The firmware's host tests build each one with
//! the board's own builders and must get the file back exactly (`firmware/tests/test_session.c`,
//! `test_board_fixtures`); the mock board's checks find nothing wrong with any of them
//! (`bureau-mock-board/tests/board_fixtures.rs`). Here each goes through the parser the companion
//! uses for that type and every field the companion reads comes out as sent: nothing cut. (It
//! doesn't read `welcome.screen`'s size; `read_pair_reply` is checked on the pairing codes only.)

use std::fs;
use std::path::PathBuf;

use bureau_core::actions::{ActionKind, parse_action, parse_media_id};
use bureau_core::diag::clean_diag;
use bureau_core::pairing::{PairError, read_pair_reply};
use bureau_core::protocol::{Message, Reply, Welcome, classify_reply, screen_change};
use bureau_core::throttle::WarnBudget;
use serde_json::Value;

fn board_dir() -> PathBuf {
    bureau_core::manifest_dir!().join("../../../protocol/fixtures/board")
}

/// `(type, case, message)` of every example, sorted.
fn examples() -> Vec<(String, String, Message)> {
    let mut out = vec![];
    for dir in fs::read_dir(board_dir()).unwrap() {
        let dir = dir.unwrap().path();
        let kind = dir.file_name().unwrap().to_str().unwrap().to_string();
        for file in fs::read_dir(&dir).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let raw = fs::read_to_string(&path).unwrap();
            let m = Message::decode(&raw).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(m.kind, kind, "{}: the folder is the type", path.display());
            let case = path.file_stem().unwrap().to_str().unwrap().to_string();
            out.push((kind.clone(), case, m));
        }
    }
    out.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    out
}

fn text<'a>(m: &'a Message, key: &str) -> &'a str {
    m.data
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{}: no {key}", m.kind))
}

#[test]
fn every_message_the_board_sends_has_examples() {
    let kinds: std::collections::BTreeSet<String> =
        examples().into_iter().map(|(k, ..)| k).collect();
    let want: std::collections::BTreeSet<String> = [
        "action", "diag", "error", "forgot", "paired", "screen", "welcome",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(kinds, want);
}

#[test]
fn every_board_example_is_read_whole() {
    let warnings = WarnBudget::default();
    for (kind, case, m) in examples() {
        let at = format!("board/{kind}/{case}");
        match kind.as_str() {
            "welcome" => {
                let want = Welcome {
                    firmware: Some(text(&m, "firmware").to_string()),
                    art_max: m.data["art_max"].as_u64().map(|n| n as u32),
                    screen_on: m.data["screen"]["on"].as_bool().unwrap(),
                    trial: Some(m.data["trial"].as_bool().expect("the board sends trial")),
                };
                assert!(want.art_max.is_some(), "{at}: the board sends art_max");
                assert_eq!(classify_reply(&m, &[]), Reply::Welcome(want), "{at}");
            }
            "screen" => {
                assert_eq!(screen_change(&m), m.data["on"].as_bool(), "{at}");
            }
            "error" => {
                let code = text(&m, "code").to_string();
                let want = match m.data.get("by") {
                    Some(by) => Reply::Busy {
                        code,
                        by: by.as_str().unwrap().to_string(),
                        firmware: m.data.get("firmware").map(|f| f.as_str().unwrap().into()),
                        trial: m.data.get("trial").map(|t| t.as_bool().unwrap()),
                    },
                    None => Reply::Refused { code },
                };
                assert_eq!(classify_reply(&m, &[]), want, "{at}: `by` kept whole");
                // An answer to `pair` is explained with the board's own code.
                if let Err(PairError::Refused { code, .. }) = read_pair_reply(&m) {
                    if text(&m, "code").starts_with("pair_")
                        || ["bad_code", "tls_required"].contains(&text(&m, "code"))
                    {
                        assert_eq!(code, text(&m, "code"), "{at}");
                    }
                } else {
                    panic!("{at}: an error is a refusal");
                }
            }
            "paired" => {
                let token = read_pair_reply(&m).unwrap_or_else(|e| panic!("{at}: {e}"));
                assert_eq!(token.expose(), text(&m, "token"), "{at}");
            }
            "action" => {
                let req = parse_action(&m.data, &warnings).unwrap_or_else(|| panic!("{at}"));
                assert_eq!(req.kind.as_str(), text(&m, "kind"), "{at}");
                assert_eq!(req.id, text(&m, "id"), "{at}");
                // A media id is one of the commands the companion checks before anything runs.
                if req.kind == ActionKind::Media {
                    parse_media_id(&req.id).unwrap_or_else(|e| panic!("{at}: {e:?}"));
                }
            }
            "forgot" => {
                // Nothing in it, and nothing the session reads as an answer to `hello`.
                assert!(m.data.is_empty(), "{at}");
                assert!(
                    matches!(classify_reply(&m, &[]), Reply::Unexpected(_)),
                    "{at}"
                );
            }
            "diag" => {
                // Every field the board sends is one the companion keeps, in range.
                assert_eq!(clean_diag(&m.data), m.data, "{at}");
            }
            other => panic!("{at}: a type the board does not send: {other}"),
        }
    }
}
