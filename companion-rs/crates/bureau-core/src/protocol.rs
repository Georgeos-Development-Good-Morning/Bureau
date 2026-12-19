//! PROTOCOL.md v1: the envelope every message shares, `hello`, and what the board answers.

use serde_json::{Map, Value, json};

use crate::text::{printable, scrub};

pub const VERSION: u64 = 1;
/// The board closes the connection on a larger text frame (PROTOCOL.md "Frame limits").
pub const MAX_TEXT_FRAME: usize = 16 * 1024;

/// PROTOCOL.md "Known capabilities". Anything else is dropped from `hello`.
pub const KNOWN_CAPABILITIES: &[&str] = &[
    "claude",
    "countdowns",
    "display",
    "github",
    "internet",
    "lights",
    "media",
    "media.art",
    "media.lyrics",
    "shortcuts",
    "stats.cpu",
    "stats.disk",
    "stats.gpu",
    "stats.net",
    "stats.ram",
    "transit",
    "uptime",
];

#[derive(Clone, PartialEq)]
pub struct Message {
    pub kind: String,
    pub data: Map<String, Value>,
}

/// `{:?}` shows the message without the token: `hello` carries it, and a log line must not.
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut data = self.data.clone();
        if let Some(token) = data.get_mut("token") {
            *token = Value::String("<redacted>".into());
        }
        f.debug_struct("Message")
            .field("kind", &self.kind)
            .field("data", &data)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error("not a valid JSON message")]
    NotJson,
    #[error("message must be a JSON object")]
    NotObject,
    #[error("missing 'type'")]
    MissingType,
    #[error("unsupported protocol version")]
    UnsupportedVersion,
    #[error("'data' must be an object")]
    DataNotObject,
}

impl Message {
    pub fn new(kind: impl Into<String>, data: Map<String, Value>) -> Self {
        Self {
            kind: kind.into(),
            data,
        }
    }

    /// One compact JSON text frame: `{"v":1,"type":...,"data":{...}}`.
    pub fn encode(&self) -> String {
        json!({"v": VERSION, "type": self.kind, "data": Value::Object(self.data.clone())})
            .to_string()
    }

    pub fn decode(raw: &str) -> Result<Self, ProtocolError> {
        let value: Value = serde_json::from_str(raw).map_err(|_| ProtocolError::NotJson)?;
        let Value::Object(mut obj) = value else {
            return Err(ProtocolError::NotObject);
        };
        let kind = match obj.get("type") {
            Some(Value::String(t)) if !t.is_empty() => t.clone(),
            _ => return Err(ProtocolError::MissingType),
        };
        match obj.get("v") {
            None => {}
            Some(Value::Number(n)) if n.is_u64() && n.as_u64() == Some(VERSION) => {}
            Some(_) => return Err(ProtocolError::UnsupportedVersion),
        }
        let data = match obj.remove("data") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m,
            Some(_) => return Err(ProtocolError::DataNotObject),
        };
        Ok(Self { kind, data })
    }
}

/// What goes into `hello`. `computer` names this machine to a companion the board turns away;
/// `yield_` asks the board not to take over from a companion that is still talking.
pub struct Hello<'a> {
    pub token: &'a str,
    pub version: &'a str,
    pub os: &'a str,
    pub computer: &'a str,
    pub capabilities: &'a [&'a str],
    pub yield_: bool,
}

#[cfg(test)]
impl Hello<'static> {
    pub fn example() -> Self {
        Hello {
            token: "t0k3n-value",
            version: "0.3.0",
            os: "windows",
            computer: "PC",
            capabilities: &[],
            yield_: false,
        }
    }
}

pub fn hello(h: &Hello) -> Message {
    let mut caps: Vec<&str> = h
        .capabilities
        .iter()
        .copied()
        .filter(|c| KNOWN_CAPABILITIES.contains(c))
        .collect();
    caps.sort_unstable();
    caps.dedup();
    let mut companion = Map::new();
    companion.insert("name".into(), "bureau".into());
    companion.insert("version".into(), h.version.into());
    companion.insert("os".into(), h.os.into());
    if !h.computer.is_empty() {
        companion.insert(
            "computer".into(),
            crate::board_slots::fit(h.computer, crate::board_slots::COMPUTER_NAME).into(),
        );
    }
    let mut data = Map::new();
    data.insert("token".into(), h.token.into());
    data.insert("companion".into(), Value::Object(companion));
    data.insert("capabilities".into(), json!(caps));
    if h.yield_ {
        data.insert("yield".into(), true.into());
    }
    Message::new("hello", data)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    pub firmware: Option<String>,
    pub art_max: Option<u32>,
    /// The board's screen is lit. True for a board that doesn't say (older firmware).
    pub screen_on: bool,
    /// The firmware that runs was just installed and is not kept yet (any restart brings the old
    /// one back); `None`: the board is older and doesn't say, which is not `Some(false)`.
    pub trial: Option<bool>,
}

/// The board's answer to `hello`, or an `error` it sends later in a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Welcome(Welcome),
    /// `replaced` or `busy`: another companion has the board; `by` names its computer.
    Busy {
        code: String,
        by: String,
        /// `busy` also says which firmware runs and whether it is on trial (older boards leave
        /// them out), so a companion following an update need not take the board for it.
        firmware: Option<String>,
        trial: Option<bool>,
    },
    /// Any other `error`: `bad_token`, `bad_version`, `hello_required`, ...
    Refused {
        code: String,
    },
    Unexpected(String),
}

/// The board's `screen` message: its screen went dark (`false`) or came back on.
/// `None` for any other message, and for one that doesn't say which.
pub fn screen_change(m: &Message) -> Option<bool> {
    (m.kind == "screen")
        .then(|| m.data.get("on").and_then(Value::as_bool))
        .flatten()
}

/// `secrets` are scrubbed from every board string before it is clipped, so a token the board
/// echoes back can't survive by being cut in half at the clip.
pub fn classify_reply(m: &Message, secrets: &[&str]) -> Reply {
    let text = |key: &str, max: usize| {
        m.data
            .get(key)
            .and_then(Value::as_str)
            .map(|s| printable(&scrub(s, secrets), max))
    };
    match m.kind.as_str() {
        "welcome" => Reply::Welcome(Welcome {
            firmware: text("firmware", 32),
            art_max: m
                .data
                .get("art_max")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok()),
            screen_on: m
                .data
                .get("screen")
                .and_then(|s| s.get("on"))
                .and_then(Value::as_bool)
                .unwrap_or(true),
            trial: m.data.get("trial").and_then(Value::as_bool),
        }),
        "error" => {
            let code = text("code", 40).unwrap_or_default();
            if code == "replaced" || code == "busy" {
                Reply::Busy {
                    code,
                    by: text("by", 31).unwrap_or_default(),
                    firmware: text("firmware", 32),
                    trial: m.data.get("trial").and_then(Value::as_bool),
                }
            } else {
                Reply::Refused { code }
            }
        }
        other => Reply::Unexpected(printable(&scrub(other, secrets), 32)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_shows_the_token() {
        let h = hello(&Hello::example());
        let shown = format!("{h:?}");
        assert!(!shown.contains("t0k3n-value"), "{shown}");
        assert!(
            shown.contains("<redacted>") && shown.contains("hello"),
            "{shown}"
        );
        // the message itself still carries it
        assert_eq!(h.data["token"], "t0k3n-value");
    }

    #[test]
    fn encode_is_compact_and_ordered() {
        let m = Message::new(
            "stats",
            json!({"cpu": {"load": 1.5}}).as_object().unwrap().clone(),
        );
        assert_eq!(
            m.encode(),
            r#"{"v":1,"type":"stats","data":{"cpu":{"load":1.5}}}"#
        );
    }

    #[test]
    fn decode_accepts_missing_data_and_version() {
        let m = Message::decode(r#"{"type":"welcome"}"#).unwrap();
        assert_eq!(m.kind, "welcome");
        assert!(m.data.is_empty());
        assert!(
            Message::decode(r#"{"v":1,"type":"x","data":null}"#)
                .unwrap()
                .data
                .is_empty()
        );
    }

    #[test]
    fn decode_refuses_bad_envelopes() {
        assert_eq!(Message::decode("nope"), Err(ProtocolError::NotJson));
        assert_eq!(Message::decode("[1]"), Err(ProtocolError::NotObject));
        assert_eq!(
            Message::decode(r#"{"v":1}"#),
            Err(ProtocolError::MissingType)
        );
        assert_eq!(
            Message::decode(r#"{"v":1,"type":""}"#),
            Err(ProtocolError::MissingType)
        );
        assert_eq!(
            Message::decode(r#"{"v":2,"type":"x"}"#),
            Err(ProtocolError::UnsupportedVersion)
        );
        assert_eq!(
            Message::decode(r#"{"v":1.0,"type":"x"}"#),
            Err(ProtocolError::UnsupportedVersion)
        );
        assert_eq!(
            Message::decode(r#"{"v":true,"type":"x"}"#),
            Err(ProtocolError::UnsupportedVersion)
        );
        assert_eq!(
            Message::decode(r#"{"v":1,"type":"x","data":[]}"#),
            Err(ProtocolError::DataNotObject)
        );
    }

    #[test]
    fn hello_filters_and_sorts_capabilities() {
        let h = hello(&Hello {
            token: "t0k3n-value",
            version: "0.3.0",
            os: "windows",
            computer: "A-VERY-LONG-COMPUTER-NAME-THAT-GOES-ON",
            capabilities: &["stats.ram", "made.up", "stats.cpu", "stats.cpu"],
            yield_: true,
        });
        assert_eq!(h.kind, "hello");
        assert_eq!(h.data["capabilities"], json!(["stats.cpu", "stats.ram"]));
        assert_eq!(h.data["companion"]["name"], "bureau");
        assert_eq!(h.data["companion"]["computer"].as_str().unwrap().len(), 31);
        assert_eq!(h.data["yield"], true);
        let no_yield = hello(&Hello {
            yield_: false,
            computer: "",
            ..Hello::example()
        });
        assert!(no_yield.data.get("yield").is_none());
        assert!(no_yield.data["companion"].get("computer").is_none());
    }

    #[test]
    fn the_screen_is_read_from_welcome_and_from_screen() {
        let on = |data: Value| {
            let m = Message::new("welcome", data.as_object().unwrap().clone());
            let Reply::Welcome(w) = classify_reply(&m, &[]) else {
                panic!("a welcome")
            };
            w.screen_on
        };
        assert!(!on(json!({"screen": {"w": 800, "h": 480, "on": false}})));
        assert!(on(json!({"screen": {"w": 800, "h": 480, "on": true}})));
        // Not said, or not a bool: lit, so nothing is held back from a board that didn't ask.
        assert!(on(json!({"screen": {"w": 800, "h": 480}})));
        assert!(on(json!({"screen": {"on": 0}})) && on(json!({"screen": false})) && on(json!({})));

        let screen = |kind: &str, data: Value| {
            screen_change(&Message::new(kind, data.as_object().unwrap().clone()))
        };
        assert_eq!(screen("screen", json!({"on": false})), Some(false));
        assert_eq!(screen("screen", json!({"on": true, "new": 1})), Some(true));
        assert_eq!(screen("screen", json!({"on": "no"})), None);
        assert_eq!(screen("screen", json!({})), None);
        assert_eq!(screen("diag", json!({"on": false})), None);
    }

    #[test]
    fn replies_are_classified() {
        let w = Message::decode(
            r#"{"v":1,"type":"welcome","data":{"firmware":"0.2.8110","art_max":352}}"#,
        )
        .unwrap();
        assert_eq!(
            classify_reply(&w, &[]),
            Reply::Welcome(Welcome {
                firmware: Some("0.2.8110".into()),
                art_max: Some(352),
                screen_on: true, // a board that doesn't say (before `welcome.screen.on`)
                trial: None,     // nor before `trial`
            })
        );
        let busy =
            Message::decode(r#"{"v":1,"type":"error","data":{"code":"busy","by":"GEORGE-PC"}}"#)
                .unwrap();
        assert_eq!(
            classify_reply(&busy, &[]),
            Reply::Busy {
                code: "busy".into(),
                by: "GEORGE-PC".into(),
                firmware: None,
                trial: None,
            }
        );
        let busy = Message::decode(
            r#"{"v":1,"type":"error","data":{"code":"busy","firmware":"0.4.8117","trial":true}}"#,
        )
        .unwrap();
        assert_eq!(
            classify_reply(&busy, &[]),
            Reply::Busy {
                code: "busy".into(),
                by: String::new(),
                firmware: Some("0.4.8117".into()),
                trial: Some(true),
            }
        );
        let bad = Message::decode(r#"{"v":1,"type":"error","data":{"code":"bad_token"}}"#).unwrap();
        assert_eq!(
            classify_reply(&bad, &[]),
            Reply::Refused {
                code: "bad_token".into()
            }
        );
        let odd = Message::decode(r#"{"v":1,"type":"diag"}"#).unwrap();
        assert_eq!(classify_reply(&odd, &[]), Reply::Unexpected("diag".into()));
    }

    #[test]
    fn a_token_the_board_echoes_never_survives_the_clip() {
        // 20 characters, then the token: the 40-byte clip would cut the token in half, leaving a
        // run of it that scrubbing afterwards could no longer find.
        let token = "s3cr3t-board-token-value";
        let code = format!("{}{token}", "x".repeat(20));
        let m = Message::new(
            "error",
            json!({"code": code, "by": format!("{}{token}", "y".repeat(28))})
                .as_object()
                .unwrap()
                .clone(),
        );
        let shown = format!("{:?}", classify_reply(&m, &[token]));
        assert!(!has_run(&shown, token, 6), "{shown}");
        let odd = Message::new("w".repeat(30) + token, Map::new());
        let shown = format!("{:?}", classify_reply(&odd, &[token]));
        assert!(!has_run(&shown, token, 6), "{shown}");
        let w = Message::new(
            "welcome",
            json!({"firmware": format!("{}{token}", "f".repeat(28))})
                .as_object()
                .unwrap()
                .clone(),
        );
        let shown = format!("{:?}", classify_reply(&w, &[token]));
        assert!(!has_run(&shown, token, 6), "{shown}");
    }

    fn has_run(shown: &str, secret: &str, n: usize) -> bool {
        secret
            .as_bytes()
            .windows(n)
            .any(|w| shown.contains(std::str::from_utf8(w).unwrap()))
    }
}
