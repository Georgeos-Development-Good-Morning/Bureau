//! The board's WebSocket side: the handshake (`hello` -> `welcome`, `pair` -> `paired`, the
//! errors the firmware answers), one companion at a time, the frame limits, and what is done with
//! every message that arrives (print it, check it, remember a few facts).
//!
//! Written to behave like the Python mock board it replaced (deleted in M4 step 7), since that is
//! what the Rust end-to-end tests were written against; PROTOCOL.md is the contract.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;

use crate::checks::{self, Data};
use crate::http::OtaState;
use crate::text;

/// PROTOCOL.md, "Frame limits": what `hub_session_frame_ok()` lets through. Beyond them the board
/// closes the connection without a word.
pub const TEXT_MAX: usize = 16 * 1024; // bytes in one text frame, once signed in
pub const PREAUTH_MAX: usize = 2048; // any frame before a successful hello
pub const ART_MAX_FRAME: usize = 8 + 352 * 352 * 2; // the largest binary frame: a full-size cover

/// What a board sends as `diag` (numbers from the simulator; a real board measures them).
pub fn sample_diag() -> Value {
    json!({"firmware": "mock", "uptime_s": 3600,
           "heap": {"internal_free": 61234, "internal_min_free": 40112, "internal_largest": 30720,
                    "psram_free": 6815744, "psram_min_free": 6291456},
           "httpd_stack_free": 2100, "lv_objects": 1075, "rssi": -58, "reset_reason": "poweron"})
}

/// PROTOCOL.md, "Connection lifecycle": the board takes the computer for offline after this long
/// without any message, and drops what it was told.
pub const OFFLINE_AFTER: Duration = Duration::from_secs(5);

/// How many lines and problems are kept for a test to read (a long run must not grow forever).
const KEEP: usize = 2000;

#[derive(Clone, Debug)]
pub struct Options {
    pub token: String,
    /// Seconds between fake `action` taps; 0 for none.
    pub tap_every: f64,
    /// `art_max` in `welcome`; `None` leaves it out, like an older board.
    pub art_max: Option<u32>,
    /// Sent once right after `welcome`, when given.
    pub diag: Option<Value>,
    /// The firmware version `welcome` names (an install changes it).
    pub firmware: String,
    pub pair_code: Option<String>,
    pub quiet: bool,
    /// The "Debug pages" switch in Settings > Computer.
    pub debug_pages: bool,
    pub ota: OtaOptions,
}

/// What becomes of an installed image. The board restarts into it on trial, `away_s` later it is
/// back with `trial: true`, and then:
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum Ending {
    /// after `trial_s` the firmware is kept (`trial: false`).
    #[default]
    Kept,
    /// after `trial_s` the board crashes and restarts (`away_s` again) onto the old firmware.
    Crashes,
    /// the board never comes back (the web server never starts, or the screen hangs and the
    /// board is out of reach).
    Vanishes,
    /// there is no Wi-Fi: it stays on trial, out of reach of the owner's Wi-Fi, but a companion that
    /// can reach it sees `trial: true` for as long as it asks.
    NoWifi,
}

/// What a person does on the board's "Allow?" question is scripted, not timed, so tests don't sleep.
#[derive(Clone, Debug)]
pub struct OtaOptions {
    /// "allow", "deny", "timeout", or "never" for no answer.
    pub answer: String,
    /// Status polls made before the answer arrives.
    pub answer_after: u32,
    /// The "Confirm updates" setting: off means no question, the image is taken.
    pub confirm: bool,
    /// Firmware from before the question: `/update/request` answers 404.
    pub legacy: bool,
    /// What becomes of an installed image (PROTOCOL.md, "What became of an update").
    pub ending: Ending,
    /// How long the board is away after an install (and after a crash): connections are dropped.
    pub away_s: f64,
    /// How long the new firmware is on trial before it is kept (or crashes).
    pub trial_s: f64,
    /// Answer 429 to a request made right after a refusal.
    pub cooldown: bool,
    pub slot_bytes: usize,
    pub wait_s: u32,
}

impl Default for OtaOptions {
    fn default() -> Self {
        Self {
            answer: "allow".into(),
            answer_after: 0,
            confirm: true,
            legacy: false,
            ending: Ending::Kept,
            away_s: 0.0,
            trial_s: 0.0,
            cooldown: false,
            slot_bytes: 7 * 1024 * 1024, // partitions.csv: two 7 MB slots
            wait_s: 60,
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            token: "dev".into(),
            tap_every: 0.0,
            art_max: Some(352),
            diag: None,
            firmware: "mock".into(),
            pair_code: None,
            quiet: false,
            debug_pages: false,
            ota: OtaOptions::default(),
        }
    }
}

enum Control {
    /// Another computer took the board: tell this one and close.
    Replaced { by: String },
    /// The screen went dark or lit up.
    Screen(bool),
    /// The board stops reading for this long (a Wi-Fi stall): what the companion sends waits.
    Stall(Duration),
    /// The board restarts (an install): the connection is dropped.
    Restart,
}

struct Current {
    id: u64,
    computer: String,
    tx: mpsc::UnboundedSender<Control>,
}

/// An image that was installed: when, and its version.
#[derive(Clone, Debug)]
pub struct Install {
    pub at: Instant,
    pub new: String,
}

/// What the board is, now: reachable, which firmware, on trial or kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub up: bool,
    pub firmware: String,
    pub trial: bool,
}

pub struct State {
    pub token: String,
    /// The firmware before the last install (what the board runs when it has none).
    pub firmware: String,
    /// The last install; `State::view` is what it makes of the board by now.
    pub install: Option<Install>,
    pub pair_code: Option<String>,
    pair_fails: u32,
    current: Option<Current>,
    next_id: u64,
    last_rx: Instant,
    /// The screen is lit (`Board::set_screen`).
    pub screen_on: bool,
    /// The Music tab's current tint; `None` is the default.
    pub accent: Option<String>,
    pub problems: VecDeque<String>,
    pub lines: VecDeque<String>,
    pub results: VecDeque<Value>,
    pub received: VecDeque<(String, Value)>,
    /// What the board shows: the latest message of each type. Dropped when the board takes the
    /// computer for offline (`OFFLINE_AFTER`), which `forgot` then tells about.
    pub shown: BTreeMap<String, Value>,
    /// A cover frame is shown (dropped with `shown`).
    pub cover_shown: bool,
    /// How many times it said `forgot`.
    pub forgots: u32,
    pub ota: OtaState,
}

impl State {
    /// The board's firmware, its trial and whether it can be reached, from the last install and
    /// how long ago it was (PROTOCOL.md, "What became of an update").
    pub fn view(&self, ota: &OtaOptions) -> View {
        let view = |up, firmware: &str, trial| View {
            up,
            firmware: firmware.to_string(),
            trial,
        };
        let Some(install) = &self.install else {
            return view(true, &self.firmware, false);
        };
        let (away, trial) = (
            Duration::from_secs_f64(ota.away_s),
            Duration::from_secs_f64(ota.trial_s),
        );
        let t = install.at.elapsed();
        if t < away || ota.ending == Ending::Vanishes {
            return view(false, &install.new, true);
        }
        match ota.ending {
            Ending::Kept => view(true, &install.new, t < away + trial),
            Ending::NoWifi | Ending::Vanishes => view(true, &install.new, true),
            Ending::Crashes if t < away + trial => view(true, &install.new, true),
            Ending::Crashes if t < away + trial + away => view(false, &self.firmware, false),
            Ending::Crashes => view(true, &self.firmware, false),
        }
    }

    /// An image was installed: the board restarts, and the companion in place is let go.
    pub fn restarted_with(&mut self, new: String) {
        self.install = Some(Install {
            at: Instant::now(),
            new,
        });
        if let Some(cur) = &self.current {
            let _ = cur.tx.send(Control::Restart);
        }
    }
}

pub struct Board {
    pub opts: Options,
    state: Mutex<State>,
}

pub type Shared = Arc<Board>;

/// Why the board would close the connection on this frame (`None`: it reads it).
pub fn frame_problem(size: usize, binary: bool, signed_in: bool) -> Option<String> {
    if !signed_in {
        if binary {
            return Some("binary frame before hello".into());
        }
        return (size > PREAUTH_MAX)
            .then(|| format!("{size}-byte frame before hello (the board takes {PREAUTH_MAX})"));
    }
    let limit = if binary { ART_MAX_FRAME } else { TEXT_MAX };
    (size > limit).then(|| {
        format!(
            "{size}-byte {} frame (the board takes {limit})",
            if binary { "binary" } else { "text" }
        )
    })
}

#[derive(Debug, PartialEq)]
pub enum DecodeError {
    UnsupportedVersion,
    Other(String),
}

/// The envelope: `v`, `type`, `data`.
pub fn decode(raw: &str) -> Result<(String, Data), DecodeError> {
    let other = |m: &str| DecodeError::Other(m.into());
    let Ok(obj) = serde_json::from_str::<Value>(raw) else {
        return Err(other("not a valid JSON message"));
    };
    let Value::Object(obj) = obj else {
        return Err(other("message must be a JSON object"));
    };
    let Some(kind) = obj
        .get("type")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    else {
        return Err(other("missing 'type'"));
    };
    let v_ok = match obj.get("v") {
        None => true,
        Some(v) => v.as_i64() == Some(1) || v.as_u64() == Some(1),
    };
    if !v_ok {
        return Err(DecodeError::UnsupportedVersion);
    }
    let data = match obj.get("data") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(d)) => d.clone(),
        Some(_) => return Err(other("'data' must be an object")),
    };
    Ok((kind.to_string(), data))
}

pub fn encode(kind: &str, data: Value) -> String {
    json!({"v": 1, "type": kind, "data": data}).to_string()
}

fn error_frame(code: &str, extra: Option<(&str, &str)>) -> Frame {
    let mut data = json!({ "code": code });
    if let Some((k, v)) = extra {
        data[k] = Value::from(v);
    }
    Frame::text(encode("error", data))
}

/// Equal text, without stopping at the first difference.
pub fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

impl Board {
    pub fn new(opts: Options) -> Shared {
        let state = State {
            token: opts.token.clone(),
            firmware: opts.firmware.clone(),
            install: None,
            pair_code: opts.pair_code.clone(),
            pair_fails: 0,
            current: None,
            next_id: 0,
            last_rx: Instant::now(),
            screen_on: true,
            accent: None,
            problems: VecDeque::new(),
            lines: VecDeque::new(),
            results: VecDeque::new(),
            received: VecDeque::new(),
            shown: BTreeMap::new(),
            cover_shown: false,
            forgots: 0,
            ota: OtaState::default(),
        };
        Arc::new(Self {
            opts,
            state: Mutex::new(state),
        })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The screen goes dark or lights up: the signed-in companion is told, when it is a change.
    pub fn set_screen(&self, on: bool) {
        let mut st = self.state();
        if st.screen_on == on {
            return;
        }
        st.screen_on = on;
        if let Some(cur) = &st.current {
            let _ = cur.tx.send(Control::Screen(on));
        }
        drop(st);
        self.log(&format!("-> screen {}", if on { "on" } else { "off" }));
    }

    /// The board stops reading for `how_long` (a Wi-Fi stall) in the signed-in session, if any.
    /// Past `OFFLINE_AFTER` it takes the computer for offline and drops what it was told; when
    /// the stall ends and a message comes, it says `forgot` first. The test's way of making the
    /// gap that the real board has when its Wi-Fi hangs.
    pub fn stall(&self, how_long: Duration) {
        if let Some(cur) = &self.state().current {
            let _ = cur.tx.send(Control::Stall(how_long));
        }
    }

    /// What the board shows now: the latest message of each type it was sent since it last
    /// dropped everything.
    pub fn shown(&self) -> BTreeMap<String, Value> {
        self.state().shown.clone()
    }

    /// Whether a cover is shown.
    pub fn cover_shown(&self) -> bool {
        self.state().cover_shown
    }

    /// How many times the board has said `forgot`.
    pub fn forgots(&self) -> u32 {
        self.state().forgots
    }

    /// What the board is now.
    pub fn view(&self) -> View {
        self.state().view(&self.opts.ota)
    }

    /// Prints a line (unless quiet) and keeps it for a test to read.
    pub fn log(&self, line: &str) {
        let line = format!("{} {line}", text::stamp());
        if !self.opts.quiet {
            println!("{line}");
        }
        push(&mut self.state().lines, line);
    }

    /// What is wrong, found while checking `what`.
    pub fn violations(&self, what: &str, problems: Vec<String>) {
        for p in problems {
            self.log(&format!("PROTOCOL VIOLATION ({what}): {p}"));
            push(&mut self.state().problems, p);
        }
    }

    pub fn problems(&self) -> Vec<String> {
        self.state().problems.iter().cloned().collect()
    }

    pub fn lines(&self) -> Vec<String> {
        self.state().lines.iter().cloned().collect()
    }

    /// Pairing, as the firmware does it (pair.c): a code is "on screen" while `pair_code` is
    /// set, works once, and five wrong codes burn it. A successful pairing replaces the token.
    fn pair(&self, data: &Data) -> Frame {
        let mut st = self.state();
        if st.pair_fails >= 5 {
            return error_frame("pair_locked", None);
        }
        let Some(want) = st.pair_code.clone().filter(|c| !c.is_empty()) else {
            return error_frame("pair_closed", None);
        };
        let ok = data
            .get("code")
            .and_then(Value::as_str)
            .is_some_and(|c| same_secret(c, &want));
        if !ok {
            st.pair_fails += 1;
            let locked = st.pair_fails >= 5;
            if locked {
                st.pair_code = None;
            }
            drop(st);
            self.log("pairing refused: wrong code");
            return error_frame(if locked { "pair_locked" } else { "bad_code" }, None);
        }
        st.pair_code = None; // single use
        let mut raw = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut raw)
            .expect("random bytes");
        st.token = crate::identity::hex(&raw);
        let token = st.token.clone();
        drop(st);
        let name = data
            .get("companion")
            .and_then(|c| c.get("name"))
            .map_or_else(|| "computer".to_string(), |n| text::display(Some(n)));
        self.log(&format!("paired with {name}"));
        Frame::text(encode(
            "paired",
            json!({"token": token, "board": {"name": "mock"}}),
        ))
    }

    /// Covers must fit what this board advertised (240 for boards without `art_max`).
    fn art(&self, raw: &[u8]) {
        if raw.len() < 8 || &raw[..2] != b"BA" {
            return self.violations("binary", vec!["binary frame without the BA header".into()]);
        }
        if raw[2..4] != [1, 1] {
            // the board ignores anything but kind 1 (album art), format 1 (RGB565)
            return self.violations(
                "binary",
                vec![format!(
                    "binary frame of kind {}, format {}: the board ignores it",
                    raw[2], raw[3]
                )],
            );
        }
        let w = usize::from(u16::from_le_bytes([raw[4], raw[5]]));
        let h = usize::from(u16::from_le_bytes([raw[6], raw[7]]));
        let limit = self.opts.art_max.map_or(240, |m| m as usize);
        let mut problems = vec![];
        if w > limit || h > limit {
            problems.push(format!(
                "cover {w}x{h} is bigger than this board takes ({limit})"
            ));
        }
        if raw.len() != 8 + w * h * 2 {
            problems.push(format!(
                "cover {w}x{h} with {} bytes of pixels",
                raw.len() as i64 - 8
            ));
        }
        self.violations("binary", problems);
    }

    fn media(&self, data: &Data) {
        // Like the firmware: a valid accent tints the tab; absent or bad, back to the default.
        let accent = data
            .get("accent")
            .and_then(Value::as_str)
            .filter(|a| {
                a.len() == 7 && a.starts_with('#') && a[1..].bytes().all(|b| b.is_ascii_hexdigit())
            })
            .map(str::to_string);
        self.state().accent.clone_from(&accent);
        if let Some(a) = accent {
            self.log(&format!("        accent {}", text::swatch(&a)));
        }
    }

    fn claude(&self, data: &Data) {
        let usage = data.get("usage").and_then(Value::as_object);
        let parts: Vec<String> = [("five_hour", "5h"), ("seven_day", "7d")]
            .iter()
            .filter_map(|(w, label)| {
                let pct = usage?.get(*w)?.as_object()?.get("pct")?;
                Some(format!("{label} {}%", text::display(Some(pct))))
            })
            .collect();
        let usage_line = if parts.is_empty() {
            "\u{2014}".to_string()
        } else {
            parts.join(" \u{b7} ")
        };
        self.log(&format!("        usage {usage_line}"));
        if let Some(Value::Array(sessions)) = data.get("sessions") {
            for s in sessions.iter().filter_map(Value::as_object) {
                let detail = match s.get("detail") {
                    Some(d) if checks_truthy(d) => format!(" ({})", text::display(Some(d))),
                    _ => String::new(),
                };
                let project = s
                    .get("project")
                    .map_or_else(|| "\u{2014}".to_string(), |p| text::display(Some(p)));
                let age = s
                    .get("age_s")
                    .map_or_else(|| "?".to_string(), |a| text::display(Some(a)));
                self.log(&format!(
                    "        {project:<20} {}{detail}, {age} s",
                    text::display(s.get("state"))
                ));
            }
        }
    }
}

fn checks_truthy(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::Bool(true) => true,
    }
}

fn push<T>(q: &mut VecDeque<T>, item: T) {
    if q.len() >= KEEP {
        q.pop_front();
    }
    q.push_back(item);
}

/// The next text or binary frame, skipping control frames; `None` once the peer is gone.
async fn next_frame<S>(board: &Board, ws: &mut WebSocketStream<S>) -> Option<Frame>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        match ws.next().await? {
            Ok(f @ (Frame::Text(_) | Frame::Binary(_))) => return Some(f),
            Ok(Frame::Close(_)) => return None,
            Err(tokio_tungstenite::tungstenite::Error::Capacity(e)) => {
                // Far past any limit of the board's (1 MiB is only this mock's ceiling): it drops it.
                board.violations("frame", vec![format!("frame over 1 MiB ({e})")]);
                return None;
            }
            Err(_) => return None,
            Ok(_) => {}
        }
    }
}

fn is_empty(f: &Frame) -> bool {
    match f {
        Frame::Text(t) => t.is_empty(),
        Frame::Binary(b) => b.is_empty(),
        _ => false,
    }
}

/// One WebSocket connection, from its first frame to its end.
pub async fn session<S>(board: Shared, mut ws: WebSocketStream<S>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    if !board.view().up {
        return; // restarting or gone: nothing answers
    }
    // The first frame: empty ones are ignored.
    let first = loop {
        match next_frame(&board, &mut ws).await {
            None => return,
            Some(f) if is_empty(&f) => {}
            Some(f) => break f,
        }
    };
    let (size, binary) = match &first {
        Frame::Binary(b) => (b.len(), true),
        Frame::Text(t) => (t.len(), false),
        _ => return,
    };
    if let Some(problem) = frame_problem(size, binary, false) {
        // The board drops the TCP connection: no `error`, no close frame.
        board.violations("frame", vec![problem]);
        return;
    }
    let Frame::Text(raw) = first else { return };
    let (kind, data) = match decode(raw.as_str()) {
        Ok(m) => m,
        Err(DecodeError::UnsupportedVersion) => {
            let _ = ws.send(error_frame("bad_version", None)).await;
            return;
        }
        Err(DecodeError::Other(e)) => {
            board.log(&format!("bad first message: {e}"));
            return;
        }
    };
    if kind == "pair" {
        let reply = board.pair(&data);
        let _ = ws.send(reply).await;
        return;
    }
    if kind != "hello" {
        let _ = ws.send(error_frame("hello_required", None)).await;
        return;
    }
    let token_ok = data
        .get("token")
        .and_then(Value::as_str)
        .is_some_and(|t| same_secret(t, &board.state().token));
    if !token_ok {
        let _ = ws.send(error_frame("bad_token", None)).await;
        board.log("rejected: bad token");
        return;
    }

    // One companion at a time, as hub_session.c: newest wins, unless it offers to `yield` while
    // the one in place still talks (anything within 5 s). The replaced one is told.
    let companion = data.get("companion").and_then(Value::as_object);
    let computer = companion
        .and_then(|c| c.get("computer"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (my_id, busy_with, replaced) = {
        let mut st = board.state();
        let yielding = data.get("yield") == Some(&Value::Bool(true));
        let talking = st.last_rx.elapsed() < Duration::from_secs(5);
        match &st.current {
            Some(cur) if yielding && talking => (0, Some(cur.computer.clone()), None),
            _ => {
                // Take the place before any await, as the firmware sets s_client before
                // sending: a second hello arriving meanwhile then sees this one.
                st.next_id += 1;
                let id = st.next_id;
                let old = st.current.replace(Current {
                    id,
                    computer: computer.clone(),
                    tx,
                });
                st.last_rx = Instant::now();
                (id, None, old)
            }
        }
    };
    if let Some(waiting_for) = busy_with {
        let seen = board.view();
        let mut busy = json!({"code": "busy", "firmware": seen.firmware, "trial": seen.trial});
        if !waiting_for.is_empty() {
            busy["by"] = Value::from(waiting_for.as_str());
        }
        let _ = ws.send(Frame::text(encode("error", busy))).await;
        board.log(&format!(
            "busy: {} waits for {}",
            or_q(&computer),
            or_q(&waiting_for)
        ));
        return;
    }
    if let Some(old) = replaced {
        let _ = old.tx.send(Control::Replaced {
            by: computer.clone(),
        });
        board.log(&format!(
            "replaced {} with {}",
            or_q(&old.computer),
            or_q(&computer)
        ));
    }

    let name = text::display(companion.and_then(|c| c.get("name")));
    let version = text::display(companion.and_then(|c| c.get("version")));
    let os = text::display(companion.and_then(|c| c.get("os")));
    board.log(&format!("hello from {name} {version} on {os}"));
    let caps: Vec<&str> = match data.get("capabilities") {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    board.log(&format!("capabilities: {}", caps.join(", ")));
    let mut welcome = {
        let seen = board.view();
        let st = board.state();
        json!({"firmware": seen.firmware,
               "screen": {"w": 800, "h": 480, "on": st.screen_on}, "trial": seen.trial})
    };
    if let Some(m) = board.opts.art_max {
        welcome["art_max"] = Value::from(m);
    }
    if ws
        .send(Frame::text(encode("welcome", welcome)))
        .await
        .is_err()
    {
        finish(&board, my_id);
        return;
    }
    if let Some(diag) = &board.opts.diag {
        let _ = ws.send(Frame::text(encode("diag", diag.clone()))).await;
    }

    let tap = (board.opts.tap_every > 0.0).then(|| Duration::from_secs_f64(board.opts.tap_every));
    let mut ticker = tokio::time::interval(tap.unwrap_or(Duration::from_secs(3600)));
    ticker.tick().await; // the first tick is immediate
    let mut quiet_since = tokio::time::Instant::now();
    // A board that is away (restarting, or gone) has no sessions.
    let mut watch = tokio::time::interval(Duration::from_millis(25));
    // Took the computer for offline and dropped what it was told: the next message is answered
    // with `forgot`.
    let mut offline = false;
    let mut stalled_until: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            ctl = rx.recv() => {
                match ctl {
                    Some(Control::Screen(on)) => {
                        let frame = Frame::text(encode("screen", json!({ "on": on })));
                        if ws.send(frame).await.is_err() { break; }
                        continue;
                    }
                    Some(Control::Restart) => {
                        board.log("the board restarted");
                        break;
                    }
                    Some(Control::Stall(how_long)) => {
                        stalled_until = Some(tokio::time::Instant::now() + how_long);
                        board.log(&format!("-> stalled for {} s", how_long.as_secs_f64()));
                        continue;
                    }
                    Some(Control::Replaced { by }) => {
                        let extra = (!by.is_empty()).then_some(("by", by.as_str()));
                        let _ = ws.send(error_frame("replaced", extra)).await;
                        let _ = ws.close(None).await;
                    }
                    None => {}
                }
                break;
            }
            _ = watch.tick() => {
                if !board.view().up {
                    board.log("the board is away: the connection is gone");
                    break;
                }
            }
            () = tokio::time::sleep_until(quiet_since + OFFLINE_AFTER), if !offline => {
                offline = true;
                {
                    let mut st = board.state();
                    st.shown.clear();
                    st.cover_shown = false;
                }
                board.log("computer offline: nothing for 5 s, dropped what it was told");
            }
            () = tokio::time::sleep_until(stalled_until.unwrap_or(quiet_since)), if stalled_until.is_some() => {
                stalled_until = None;
            }
            _ = ticker.tick(), if tap.is_some() => {
                board.log("-> fake tap: media play_pause");
                let tap = encode("action", json!({"kind": "media", "id": "play_pause"}));
                if ws.send(Frame::text(tap)).await.is_err() { break; }
            }
            frame = next_frame(&board, &mut ws), if stalled_until.is_none() => {
                let Some(frame) = frame else { break };
                if board.state().current.as_ref().map(|c| c.id) != Some(my_id) {
                    break; // replaced: the board no longer listens to it
                }
                board.state().last_rx = Instant::now();
                quiet_since = tokio::time::Instant::now();
                if std::mem::take(&mut offline) {
                    // Once for each time it dropped anything, before it reads the message.
                    board.state().forgots += 1;
                    board.log("-> forgot");
                    let said = Frame::text(encode("forgot", json!({})));
                    if ws.send(said).await.is_err() { break; }
                }
                if !handle_frame(&board, frame) { break; }
            }
        }
    }
    finish(&board, my_id);
}

fn or_q(s: &str) -> &str {
    if s.is_empty() { "?" } else { s }
}

fn finish(board: &Board, my_id: u64) {
    let mut st = board.state();
    if st.current.as_ref().map(|c| c.id) == Some(my_id) {
        st.current = None;
    }
    drop(st);
    board.log("companion disconnected");
}

/// One frame from the signed-in companion. `false`: the board drops the connection.
fn handle_frame(board: &Board, frame: Frame) -> bool {
    let (size, binary) = match &frame {
        Frame::Binary(b) => (b.len(), true),
        Frame::Text(t) => (t.len(), false),
        _ => return true,
    };
    if let Some(problem) = frame_problem(size, binary, true) {
        board.violations("frame", vec![problem]);
        return false;
    }
    if size == 0 {
        return true; // empty frames are ignored
    }
    let raw = match frame {
        Frame::Binary(b) => {
            // a binary frame: album art
            let head: String = b.iter().take(8).map(|x| format!("{x:02x}")).collect();
            board.log(&format!("binary  {size} bytes, starts {head}"));
            board.art(&b);
            board.state().cover_shown = true;
            return true;
        }
        Frame::Text(t) => t,
        _ => return true,
    };
    let (kind, data) = match decode(raw.as_str()) {
        Ok(m) => m,
        Err(DecodeError::UnsupportedVersion) => {
            board.violations("message", vec!["unsupported protocol version".into()]);
            return true;
        }
        Err(DecodeError::Other(e)) => {
            board.violations("message", vec![e]);
            return true;
        }
    };
    let as_value = Value::Object(data.clone());
    push(
        &mut board.state().received,
        (kind.clone(), as_value.clone()),
    );
    board.log(&format!("{kind:7} {}", text::dumps(&as_value)));
    board.state().shown.insert(kind.clone(), as_value.clone());
    // an unknown type is ignored, as the board does
    if let Some(check) = checks::check_for(&kind) {
        board.violations(&kind, check(&data));
    }
    match kind.as_str() {
        "media" => board.media(&data),
        "claude" => board.claude(&data),
        "action_result" => push(&mut board.state().results, as_value),
        _ => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_reads_the_envelope() {
        let (kind, data) = decode(r#"{"v":1,"type":"stats","data":{"cpu":null}}"#).unwrap();
        assert_eq!(kind, "stats");
        assert!(data.contains_key("cpu"));
        assert!(decode(r#"{"type":"x"}"#).is_ok(), "v defaults to 1");
        assert!(decode(r#"{"type":"x","data":null}"#).is_ok());
        assert_eq!(
            decode(r#"{"v":2,"type":"x"}"#),
            Err(DecodeError::UnsupportedVersion)
        );
        assert_eq!(
            decode(r#"{"v":1.0,"type":"x"}"#),
            Err(DecodeError::UnsupportedVersion)
        );
        for bad in [
            "[]",
            "nope",
            r#"{"v":1}"#,
            r#"{"type":"","v":1}"#,
            r#"{"type":"x","data":[]}"#,
        ] {
            assert!(matches!(decode(bad), Err(DecodeError::Other(_))), "{bad}");
        }
    }

    #[test]
    fn frame_limits_are_the_boards() {
        assert!(frame_problem(2048, false, false).is_none());
        assert!(frame_problem(2049, false, false).is_some());
        assert!(
            frame_problem(1, true, false).is_some(),
            "binary before hello"
        );
        assert!(frame_problem(TEXT_MAX, false, true).is_none());
        assert!(frame_problem(TEXT_MAX + 1, false, true).is_some());
        assert!(frame_problem(ART_MAX_FRAME, true, true).is_none());
        assert!(frame_problem(ART_MAX_FRAME + 1, true, true).is_some());
    }
}
