//! What the board can ask for (PROTOCOL.md `action`) and how the answer is worded.

/// A reason the board shows ("Failed · not found"). Always one of PROTOCOL.md's standard
/// reasons, written for the board: never a path, a command line or anything from the config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionError(pub &'static str);

impl ActionError {
    pub const fn new(reason: &'static str) -> Self {
        Self(reason)
    }
}

impl std::fmt::Display for ActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    PlayPause,
    Next,
    Prev,
}

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::feed::Payload;
use crate::protocol::Message;

/// The standard reasons (PROTOCOL.md `action_result`), the only text the board is ever sent.
pub const REASONS: &[&str] = &[
    "unknown id",
    "not supported",
    "out of range",
    "too soon",
    "timed out",
    "not found",
    "permission denied",
    "not configured",
    "missing dependency",
    "no player",
    "player refused",
    "failed",
];

pub const RESULT_ID_MAX: usize = 64;
pub const SHORTCUT_GAP: Duration = Duration::from_secs(1);
pub const SHORTCUT_BURST: usize = 5;
pub const SHORTCUT_BURST_WINDOW: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Media,
    Shortcut,
    Light,
    Agent,
    /// `pr:<id>`: open a pull request the last `github` message listed.
    Github,
    /// `speedtest`: measure the internet connection's speed.
    Internet,
}

impl ActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Media => "media",
            Self::Shortcut => "shortcut",
            Self::Light => "light",
            Self::Agent => "agent",
            Self::Github => "github",
            Self::Internet => "internet",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRequest {
    pub kind: ActionKind,
    pub id: String,
}

/// What the board asked for, or None when it isn't a request we answer (malformed, an `alert`
/// that needs no answer, or a kind we don't know). Nothing here is run: the id is only a name.
pub fn parse_action(
    data: &Map<String, Value>,
    warnings: &crate::throttle::WarnBudget,
) -> Option<ActionRequest> {
    let kind = data.get("kind").and_then(Value::as_str)?;
    let id = match data.get("id") {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => n.to_string(),
        Some(_) => return None,
    };
    let kind = match kind {
        "media" => ActionKind::Media,
        "shortcut" => ActionKind::Shortcut,
        "light" => ActionKind::Light,
        "agent" => ActionKind::Agent,
        "github" => ActionKind::Github,
        "internet" => ActionKind::Internet,
        "alert" => {
            tracing::debug!("alert action {}", crate::text::printable(&id, 32));
            return None;
        }
        other => {
            warnings.warn(format_args!(
                "unknown action kind {}",
                crate::text::printable(other, 32)
            ));
            return None;
        }
    };
    Some(ActionRequest { kind, id })
}

/// PROTOCOL.md `action_result`. None for an id longer than the board ever sends: not echoed.
pub fn action_result(req: &ActionRequest, outcome: Result<(), ActionError>) -> Option<Message> {
    if req.id.chars().count() > RESULT_ID_MAX {
        return None;
    }
    let mut data = Map::new();
    data.insert("id".into(), req.id.clone().into());
    data.insert("kind".into(), req.kind.as_str().into());
    data.insert("ok".into(), outcome.is_ok().into());
    if let Err(e) = outcome {
        data.insert("error".into(), e.0.into());
    }
    Some(Message::new("action_result", data))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    Control(MediaCommand),
    Seek(u32),
    Volume(u32),
    Shuffle(bool),
    Repeat(Repeat),
}

/// What plays again at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Off,
    /// The list or album.
    All,
    /// The track.
    One,
}

impl Repeat {
    /// The word of `media` and of `repeat:<word>`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::All => "all",
            Self::One => "one",
        }
    }
}

/// `play_pause`, `next`, `prev`, `shuffle:on|off`, `repeat:off|all|one`, `seek:<0-999999>`,
/// `volume:<0-999999>`, ASCII digits only. The shuffle and repeat ids name the state wanted, not a
/// step, so one that arrives twice does no harm.
pub fn parse_media_id(id: &str) -> Result<MediaAction, ActionError> {
    match id {
        "play_pause" => return Ok(MediaAction::Control(MediaCommand::PlayPause)),
        "next" => return Ok(MediaAction::Control(MediaCommand::Next)),
        "prev" => return Ok(MediaAction::Control(MediaCommand::Prev)),
        "shuffle:on" => return Ok(MediaAction::Shuffle(true)),
        "shuffle:off" => return Ok(MediaAction::Shuffle(false)),
        "repeat:off" => return Ok(MediaAction::Repeat(Repeat::Off)),
        "repeat:all" => return Ok(MediaAction::Repeat(Repeat::All)),
        "repeat:one" => return Ok(MediaAction::Repeat(Repeat::One)),
        _ => {}
    }
    let unknown = ActionError::new("unknown id");
    let (verb, digits) = id.split_once(':').ok_or(unknown)?;
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(unknown);
    }
    let value: u32 = digits.parse().map_err(|_| unknown)?;
    match verb {
        "seek" => Ok(MediaAction::Seek(value)),
        "volume" => Ok(MediaAction::Volume(value)),
        _ => Err(unknown),
    }
}

/// The checks that come before touching the player, against the last `media` message sent.
pub fn check_media(action: MediaAction, now: &Payload) -> Result<(), ActionError> {
    let truthy = |k: &str| now.get(k).and_then(Value::as_bool) == Some(true);
    match action {
        MediaAction::Control(_) => Ok(()),
        // Only a player that can is in the message with its state.
        MediaAction::Shuffle(_) if now.contains_key("shuffle") => Ok(()),
        MediaAction::Repeat(_) if now.contains_key("repeat") => Ok(()),
        MediaAction::Shuffle(_) | MediaAction::Repeat(_) => Err(ActionError::new("not supported")),
        MediaAction::Seek(to) => {
            let duration = now
                .get("duration_s")
                .and_then(Value::as_i64)
                .filter(|d| *d > 0);
            let Some(duration) = duration.filter(|_| truthy("can_seek")) else {
                return Err(ActionError::new("not supported"));
            };
            if i64::from(to) > duration {
                Err(ActionError::new("out of range"))
            } else {
                Ok(())
            }
        }
        MediaAction::Volume(percent) => {
            if !truthy("can_volume") {
                Err(ActionError::new("not supported"))
            } else if percent > 100 {
                Err(ActionError::new("out of range"))
            } else {
                Ok(())
            }
        }
    }
}

/// One launch per control per second, and five launches in ten seconds, all controls together:
/// a real tap needs no more, something cycling through every id is no person.
#[derive(Default)]
pub struct RateLimiter {
    last: HashMap<(String, String), Instant>,
    launches: VecDeque<Instant>,
}

impl RateLimiter {
    /// Would `key` be let through now? Records nothing. Err("too soon") when not.
    pub fn peek(&self, key: (&str, &str), now: Instant) -> Result<(), ActionError> {
        let too_soon_for_this = self
            .last
            .get(&(key.0.to_owned(), key.1.to_owned()))
            .is_some_and(|t| now.duration_since(*t) < SHORTCUT_GAP);
        let recent = self
            .launches
            .iter()
            .filter(|t| now.duration_since(**t) < SHORTCUT_BURST_WINDOW)
            .count();
        if too_soon_for_this || recent >= SHORTCUT_BURST {
            return Err(ActionError::new("too soon"));
        }
        Ok(())
    }

    /// Counts a launch that really starts (after a `peek` that said yes).
    pub fn record(&mut self, key: (&str, &str), now: Instant) {
        while self
            .launches
            .front()
            .is_some_and(|t| now.duration_since(*t) >= SHORTCUT_BURST_WINDOW)
        {
            self.launches.pop_front();
        }
        self.last.insert((key.0.to_owned(), key.1.to_owned()), now);
        self.launches.push_back(now);
    }

    /// Ok records the launch; Err("too soon") records nothing.
    pub fn check(&mut self, key: (&str, &str), now: Instant) -> Result<(), ActionError> {
        self.peek(key, now)?;
        self.record(key, now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{Duration, Instant};

    static W: std::sync::LazyLock<crate::throttle::WarnBudget> =
        std::sync::LazyLock::new(Default::default);

    fn data(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_well_formed_action_is_understood() {
        let r = parse_action(&data(json!({"kind": "shortcut", "id": "vscode"})), &W).unwrap();
        assert_eq!((r.kind, r.id.as_str()), (ActionKind::Shortcut, "vscode"));
        let r = parse_action(&data(json!({"kind": "media", "id": 5})), &W).unwrap();
        assert_eq!(r.id, "5", "a number id is its text, as str(5) is");
    }

    #[test]
    fn malformed_unknown_and_alert_actions_get_no_request() {
        for bad in [
            json!({}),
            json!({"kind": 3, "id": "x"}),
            json!({"kind": "shortcut", "id": true}),
            json!({"kind": "shortcut", "id": [1]}),
            json!({"kind": "alert", "id": "dismiss"}),
            json!({"kind": "nuke", "id": "x"}),
        ] {
            assert!(parse_action(&data(bad.clone()), &W).is_none(), "{bad}");
        }
        // a missing id is the empty id, as in Python, and is then simply unknown
        assert_eq!(
            parse_action(&data(json!({"kind": "shortcut"})), &W)
                .unwrap()
                .id,
            ""
        );
    }

    #[test]
    fn the_result_names_the_action_and_the_reason() {
        let req = ActionRequest {
            kind: ActionKind::Light,
            id: "desk:on".into(),
        };
        let ok = action_result(&req, Ok(())).unwrap();
        assert_eq!(
            serde_json::Value::Object(ok.data),
            json!({"id": "desk:on", "kind": "light", "ok": true})
        );
        let bad = action_result(&req, Err(ActionError::new("timed out"))).unwrap();
        assert_eq!(
            serde_json::Value::Object(bad.data),
            json!({"id": "desk:on", "kind": "light", "ok": false, "error": "timed out"})
        );
    }

    #[test]
    fn an_id_the_board_never_sends_is_not_echoed() {
        let req = ActionRequest {
            kind: ActionKind::Shortcut,
            id: "x".repeat(65),
        };
        assert!(action_result(&req, Ok(())).is_none());
        let req = ActionRequest {
            kind: ActionKind::Shortcut,
            id: "x".repeat(64),
        };
        assert!(action_result(&req, Ok(())).is_some());
    }

    #[test]
    fn media_ids() {
        assert_eq!(
            parse_media_id("play_pause"),
            Ok(MediaAction::Control(MediaCommand::PlayPause))
        );
        assert_eq!(
            parse_media_id("next"),
            Ok(MediaAction::Control(MediaCommand::Next))
        );
        assert_eq!(
            parse_media_id("prev"),
            Ok(MediaAction::Control(MediaCommand::Prev))
        );
        assert_eq!(parse_media_id("seek:73"), Ok(MediaAction::Seek(73)));
        assert_eq!(parse_media_id("shuffle:on"), Ok(MediaAction::Shuffle(true)));
        for r in [Repeat::Off, Repeat::All, Repeat::One] {
            let id = format!("repeat:{}", r.as_str());
            assert_eq!(parse_media_id(&id), Ok(MediaAction::Repeat(r)));
        }
        assert_eq!(parse_media_id("volume:0"), Ok(MediaAction::Volume(0)));
        assert_eq!(
            parse_media_id("seek:999999"),
            Ok(MediaAction::Seek(999_999))
        );
        for bad in [
            "",
            "stop",
            "shuffle",
            "shuffle:1",
            "repeat:ALL",
            "repeat:",
            "seek:",
            "seek:-1",
            "seek:1.5",
            "seek:1234567",
            "volume: 5",
            "SEEK:5",
            "seek:٣",
        ] {
            assert_eq!(
                parse_media_id(bad),
                Err(ActionError::new("unknown id")),
                "{bad:?}"
            );
        }
    }

    fn state(v: serde_json::Value) -> crate::feed::Payload {
        data(v)
    }

    #[test]
    fn a_seek_needs_a_player_that_can_and_stays_inside_the_track() {
        let modes = [MediaAction::Shuffle(true), MediaAction::Repeat(Repeat::One)];
        for mode in modes {
            assert_eq!(
                check_media(mode, &state(json!({"playing": true}))),
                Err(ActionError::new("not supported"))
            );
            assert_eq!(
                check_media(mode, &state(json!({"shuffle": false, "repeat": "off"}))),
                Ok(())
            );
        }
        let ok = state(json!({"duration_s": 200, "can_seek": true}));
        assert_eq!(check_media(MediaAction::Seek(200), &ok), Ok(()));
        assert_eq!(
            check_media(MediaAction::Seek(201), &ok),
            Err(ActionError::new("out of range"))
        );
        for no in [
            state(json!({"duration_s": 200})),
            state(json!({"duration_s": 200, "can_seek": false})),
            state(json!({"can_seek": true})),
            state(json!({"duration_s": 0, "can_seek": true})),
            state(json!({"duration_s": 200.5, "can_seek": true})),
            state(json!({})),
        ] {
            assert_eq!(
                check_media(MediaAction::Seek(5), &no),
                Err(ActionError::new("not supported")),
                "{no:?}"
            );
        }
    }

    #[test]
    fn a_volume_needs_a_system_that_can_and_stays_in_0_to_100() {
        let ok = state(json!({"can_volume": true, "volume": 40}));
        assert_eq!(check_media(MediaAction::Volume(100), &ok), Ok(()));
        assert_eq!(
            check_media(MediaAction::Volume(101), &ok),
            Err(ActionError::new("out of range"))
        );
        assert_eq!(
            check_media(MediaAction::Volume(5), &state(json!({}))),
            Err(ActionError::new("not supported"))
        );
    }

    #[test]
    fn controls_need_no_state() {
        assert_eq!(
            check_media(MediaAction::Control(MediaCommand::Next), &state(json!({}))),
            Ok(())
        );
    }

    #[test]
    fn one_launch_per_control_per_second_and_five_in_ten() {
        let mut lim = RateLimiter::default();
        let t = Instant::now();
        assert_eq!(lim.check(("shortcut", "a"), t), Ok(()));
        assert_eq!(
            lim.check(("shortcut", "a"), t + Duration::from_millis(900)),
            Err(ActionError::new("too soon"))
        );
        assert_eq!(
            lim.check(("shortcut", "b"), t + Duration::from_millis(900)),
            Ok(()),
            "another control"
        );
        assert_eq!(
            lim.check(("shortcut", "a"), t + Duration::from_millis(1100)),
            Ok(())
        );
        // 3 launches so far (a, b, a); two more fill the burst
        assert_eq!(
            lim.check(("shortcut", "c"), t + Duration::from_secs(2)),
            Ok(())
        );
        assert_eq!(
            lim.check(("shortcut", "d"), t + Duration::from_secs(3)),
            Ok(())
        );
        assert_eq!(
            lim.check(("shortcut", "e"), t + Duration::from_secs(4)),
            Err(ActionError::new("too soon"))
        );
        // ten seconds after the first launch, room again
        assert_eq!(
            lim.check(("shortcut", "e"), t + Duration::from_millis(10_100)),
            Ok(())
        );
    }

    #[test]
    fn a_refused_launch_does_not_use_up_the_burst() {
        let mut lim = RateLimiter::default();
        let t = Instant::now();
        lim.check(("shortcut", "a"), t).unwrap();
        for i in 1..20 {
            let _ = lim.check(("shortcut", "a"), t + Duration::from_millis(i * 10));
        }
        assert_eq!(
            lim.check(("shortcut", "b"), t + Duration::from_millis(500)),
            Ok(())
        );
    }

    #[test]
    fn every_reason_fits_the_boards_slot() {
        for r in REASONS {
            assert!(
                r.len() <= crate::board_slots::ACTION_ERROR && r.is_ascii(),
                "{r}"
            );
        }
    }
}
