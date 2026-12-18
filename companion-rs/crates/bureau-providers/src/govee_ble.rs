//! Govee lights over Bluetooth, for the models that have no LAN Control.
//!
//! Govee doesn't document its Bluetooth protocol; what is here comes from the community's
//! captures of the Govee app (Mezzle/govee-bluetooth, Beshelmek/govee_ble_lights, both MIT),
//! and was checked on an H6102 strip.
//!
//! Every frame is 20 bytes: a type (0x33 write, 0xAA read), a command, up to 17 payload bytes
//! padded with zeros, and an XOR of the first 19 bytes. Frames are written to one
//! characteristic; the light answers on another (notifications): an `33 <cmd> 00..` ack for a
//! write, the value for a read.
//!
//! Models differ in how they take a colour ("dialects"): the classic strips use sub-mode 0x02,
//! RGBIC strips and lamps 0x15 (one colour for every segment), RGBWW lights 0x0D (which carries
//! a colour temperature as well). Brightness is 0-255 on some, 0-100 on others, and 0 is never
//! sent (it doubles as "off" on several firmwares).
//!
//! This file is the part that needs no radio: frames, what a light's answers mean, what the
//! board is told, and the link that keeps one connection per light, one light at a time. The
//! radio itself is a `BleTransport` (Windows: `windows/ble.rs`); tests use a fake one.
//!
//! Like Python's, a connection is kept while it is in use and closed after `IDLE`, so the Govee
//! app can reach the light too. Nothing is sent to keep it alive in between.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use bureau_core::actions::ActionError;
use bureau_core::lights::{LightConfig, Request, Tap};

use crate::govee::{Hue, Status};
use crate::light_reading::{Description, Freshness, Reading, SceneChoice};
use crate::lights::LightKind;

/// The characteristic frames are written to, and the one the light answers on.
pub const WRITE_CHAR: u128 = 0x00010203_0405_0607_0809_0a0b0c0d2b11;
pub const NOTIFY_CHAR: u128 = 0x00010203_0405_0607_0809_0a0b0c0d2b10;

pub const FRAME: usize = 20;
pub type Frame = [u8; FRAME];
pub const WRITE: u8 = 0x33;
pub const READ: u8 = 0xAA;
const CMD_POWER: u8 = 0x01;
const CMD_BRIGHTNESS: u8 = 0x04;
const CMD_MODE: u8 = 0x05;
/// Colour sub-modes ("dialects").
pub const LEGACY: u8 = 0x02;
pub const RGBIC: u8 = 0x15;
pub const RGBWW: u8 = 0x0D;
pub const SCENE_MODE: u8 = 0x04;

/// Which models speak which dialect. Anything else is taken to be a classic strip.
const RGBIC_MODELS: &[&str] = &[
    "H6102", "H6143", "H6144", "H619A", "H619B", "H619C", "H619E", "H619Z", "H61A0", "H61A1",
    "H61A2", "H618A", "H61B5", "H61E1", "H61E5", "H6168", "H6199", "H617A", "H6052", "H6056",
    "H6059", "H6061", "H6062", "H6065", "H6072", "H6076",
];
const RGBWW_MODELS: &[&str] = &["H6181", "H6006", "H6008", "H6010"];
/// 0-255 brightness on these, whatever their dialect says (H6102: checked, a byte of 200 is kept).
const BRIGHTNESS_255: &[&str] = &["H6102"];

/// Built-in scenes started with `33 05 04 <code, little-endian>`, for the classic strips and the
/// H6181 (Candlelight checked on one). Other models' scene codes differ and aren't offered.
pub const LEGACY_SCENES: &[(&str, u16)] = &[
    ("Sunrise", 0x00),
    ("Sunset", 0x01),
    ("Movie", 0x04),
    ("Dating", 0x05),
    ("Romantic", 0x07),
    ("Blinking", 0x08),
    ("Candlelight", 0x09),
    ("Snowflake", 0x0F),
];

/// How often a light is asked for its state, how long that state is believed, how long a light
/// is "searching" after start-up, and the longest wait between asks of one that stays silent.
pub const POLL: Duration = Duration::from_secs(30);
pub const STALE: Duration = Duration::from_secs(100);
pub const SEARCH: Duration = Duration::from_secs(45);
const FRESHNESS: Freshness = Freshness {
    stale: STALE,
    search: SEARCH,
};
pub const BACKOFF_MAX: Duration = Duration::from_secs(120);
/// A connection nobody used for this long is closed.
pub const IDLE: Duration = Duration::from_secs(15);
/// How long a whole exchange may take, queueing and connecting included.
pub const EXCHANGE: Duration = Duration::from_millis(9500);
/// What a toggle that has to ask for the light's state first keeps of that for itself.
const TOGGLE_RESERVE: Duration = Duration::from_secs(2);
/// The answers a connection keeps.
pub const MAX_REPLIES: usize = 16;

// ---- profiles ----------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    /// `LEGACY`, `RGBIC` or `RGBWW`.
    pub dialect: u8,
    /// 255 or 100.
    pub brightness_max: u8,
}

impl Profile {
    /// The scenes the board may start, as (name, code).
    pub fn scenes(&self) -> &'static [(&'static str, u16)] {
        if self.dialect == RGBIC {
            &[]
        } else {
            LEGACY_SCENES
        }
    }
}

/// The wire quirks of a model ("H6102"); `dialect` ("legacy" / "rgbic" / "rgbww") overrides the
/// table.
pub fn profile_for(model: &str, dialect: &str) -> Profile {
    let model = model.trim().to_ascii_uppercase();
    let in_table = |t: &[&str]| t.contains(&model.as_str());
    let mode = match dialect {
        "legacy" => LEGACY,
        "rgbic" => RGBIC,
        "rgbww" => RGBWW,
        _ if in_table(RGBIC_MODELS) => RGBIC,
        _ if in_table(RGBWW_MODELS) => RGBWW,
        _ => LEGACY,
    };
    let top = if in_table(BRIGHTNESS_255) || (mode == LEGACY && !in_table(RGBWW_MODELS)) {
        255
    } else {
        100
    };
    Profile {
        dialect: mode,
        brightness_max: top,
    }
}

/// A light's built-in scene, as the board names it ("b0009").
pub fn scene_id(code: u16) -> String {
    format!("b{code:04x}")
}

/// "Govee_H6102_3456", "ihoment_H6159_1A2B", "GBK_H6181_9F1C" -> the model, else "".
pub fn model_from_name(name: &str) -> String {
    let mut parts = name.split('_');
    let (Some(brand), Some(model)) = (parts.next(), parts.next()) else {
        return String::new();
    };
    let m = model.to_ascii_uppercase();
    let brand = brand.to_ascii_lowercase();
    if ["govee", "ihoment", "gbk", "minger"].contains(&brand.as_str())
        && m.len() == 5
        && m.starts_with('H')
        && m.as_bytes()[1].is_ascii_digit()
        && m.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        m
    } else {
        String::new()
    }
}

/// "a4:c1:38:12:34:56" (or with dashes, or none) -> the address as the radio takes it, and its
/// one written form "A4:C1:38:12:34:56".
pub use bureau_core::lights::bluetooth_address as parse_address;

// ---- frames ------------------------------------------------------------------------------------

fn xor(body: &[u8]) -> u8 {
    body.iter().fold(0, |x, b| x ^ b)
}

/// A frame: `kind`, `cmd`, the payload (at most 17 bytes, zero padded) and the checksum.
pub fn frame(kind: u8, cmd: u8, payload: &[u8]) -> Frame {
    let mut f = [0u8; FRAME];
    f[0] = kind;
    f[1] = cmd;
    for (slot, b) in f[2..FRAME - 1].iter_mut().zip(payload) {
        *slot = *b;
    }
    f[FRAME - 1] = xor(&f[..FRAME - 1]);
    f
}

/// Whether bytes are a whole frame with the right checksum.
pub fn valid(f: &[u8]) -> bool {
    f.len() == FRAME && xor(&f[..FRAME - 1]) == f[FRAME - 1]
}

pub fn power_frame(on: bool) -> Frame {
    frame(WRITE, CMD_POWER, &[u8::from(on)])
}

/// `pct` 1-100 -> the light's own scale, never 0.
pub fn brightness_frame(pct: u8, p: Profile) -> Frame {
    let pct = pct.clamp(1, 100);
    let level = if p.brightness_max == 100 {
        pct
    } else {
        ((f64::from(pct) * 255.0 / 100.0).round_ties_even() as u8).max(1)
    };
    frame(WRITE, CMD_BRIGHTNESS, &[level])
}

pub fn color_frame((r, g, b): (u8, u8, u8), p: Profile) -> Frame {
    match p.dialect {
        RGBIC => frame(
            WRITE,
            CMD_MODE,
            &[RGBIC, 0x01, r, g, b, 0, 0, 0, 0, 0, 0xFF, 0x7F],
        ),
        RGBWW => frame(WRITE, CMD_MODE, &[RGBWW, r, g, b, 0, 0, 0, 0, 0]),
        _ => frame(WRITE, CMD_MODE, &[LEGACY, r, g, b, 0x00]),
    }
}

pub fn white_frame(kelvin: u16, p: Profile) -> Frame {
    let kelvin = if p.dialect == RGBWW {
        // these firmwares take 100 K steps
        ((f64::from(kelvin) / 100.0).round_ties_even() as u16) * 100
    } else {
        kelvin
    };
    let (tr, tg, tb) = kelvin_to_rgb(kelvin);
    let (hi, lo) = ((kelvin >> 8) as u8, (kelvin & 0xFF) as u8);
    match p.dialect {
        RGBIC => frame(
            WRITE,
            CMD_MODE,
            &[
                RGBIC, 0x01, 0xFF, 0xFF, 0xFF, hi, lo, tr, tg, tb, 0xFF, 0x7F,
            ],
        ),
        RGBWW => frame(
            WRITE,
            CMD_MODE,
            &[RGBWW, 0xFF, 0xFF, 0xFF, hi, lo, tr, tg, tb],
        ),
        _ => frame(
            WRITE,
            CMD_MODE,
            &[LEGACY, 0xFF, 0xFF, 0xFF, 0x01, tr, tg, tb],
        ),
    }
}

pub fn scene_frame(code: u16) -> Frame {
    frame(
        WRITE,
        CMD_MODE,
        &[SCENE_MODE, (code & 0xFF) as u8, (code >> 8) as u8],
    )
}

/// Read requests: power, brightness, mode. They change nothing on the light.
pub fn queries() -> [Frame; 3] {
    [
        frame(READ, CMD_POWER, &[]),
        frame(READ, CMD_BRIGHTNESS, &[]),
        frame(READ, CMD_MODE, &[0x01]),
    ]
}

/// The colour of a black body at `kelvin` (Tanner Helland's fit), for the lights that mix white.
pub fn kelvin_to_rgb(kelvin: u16) -> (u8, u8, u8) {
    let t = f64::from(kelvin.clamp(1000, 40000)) / 100.0;
    let clip = |v: f64| v.round_ties_even().clamp(0.0, 255.0) as u8;
    let (r, g, b);
    if t <= 66.0 {
        r = 255.0;
        g = 99.470_802_586_1 * t.ln() - 161.119_568_166_1;
        b = if t <= 19.0 {
            0.0
        } else {
            138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
        };
    } else {
        r = 329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2);
        g = 288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2);
        b = 255.0;
    }
    (clip(r), clip(g), clip(b))
}

/// Did the light answer this write with its `33 <cmd>` ack?
pub fn acked(replies: &[Frame], sent: &Frame) -> bool {
    replies
        .iter()
        .any(|r| valid(r) && r[0] == WRITE && r[1] == sent[1])
}

/// What read replies say; only what was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reported {
    pub on: Option<bool>,
    /// 1-100.
    pub brightness: Option<u8>,
    pub color: Option<(u8, u8, u8)>,
    pub kelvin: Option<u16>,
    /// The sub-mode the light is in.
    pub mode: Option<u8>,
}

/// Read replies -> what they say. Nothing for a frame that doesn't check out.
pub fn parse_status(replies: &[Frame], p: Profile) -> Reported {
    let mut out = Reported::default();
    for r in replies {
        if !valid(r) || r[0] != READ {
            continue;
        }
        let pl = &r[2..FRAME - 1];
        match r[1] {
            CMD_POWER if pl[0] <= 1 => out.on = Some(pl[0] == 1),
            CMD_BRIGHTNESS => {
                let raw = if p.brightness_max == 255 {
                    pl[0]
                } else {
                    pl[0].min(100)
                };
                let pct = (f64::from(raw) * 100.0 / f64::from(p.brightness_max)).round_ties_even();
                out.brightness = Some((pct as u8).max(1));
            }
            CMD_MODE => {
                // pl[0] is the sub-mode, the rest is that mode's own.
                out.mode = Some(pl[0]);
                match pl[0] {
                    // pl[4] == 1: a white the light doesn't name in kelvin
                    LEGACY if pl[4] != 0x01 => out.color = Some((pl[1], pl[2], pl[3])),
                    RGBWW => {
                        let kelvin = u16::from(pl[4]) << 8 | u16::from(pl[5]);
                        if kelvin != 0 {
                            out.kelvin = Some(kelvin);
                        } else {
                            out.color = Some((pl[1], pl[2], pl[3]));
                        }
                    }
                    RGBIC => {
                        let kelvin = u16::from(pl[2]) << 8 | u16::from(pl[3]);
                        if kelvin != 0 {
                            out.kelvin = Some(kelvin);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out
}

// ---- the radio ---------------------------------------------------------------------------------

/// Why a radio operation failed (out of range, Bluetooth off, held by another app, ...).
#[derive(Debug, Clone)]
pub struct BleError(pub String);

impl std::fmt::Display for BleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One open connection to one light, already listening for its answers. Dropping it lets go of
/// the light (the Govee app can then connect).
pub trait BleConnection: Send {
    /// Writes one frame, without waiting for a response from the light, giving up at `deadline`.
    fn write(&mut self, frame: &Frame, deadline: Instant) -> Result<(), BleError>;
    /// Every answer received since the last `clear_replies`.
    fn replies(&self) -> Vec<Frame>;
    fn clear_replies(&self);
    /// Whether the link is still up.
    fn connected(&self) -> bool;
}

/// Opens connections. `deadline` bounds the whole attempt.
pub trait BleTransport: Send + Sync {
    fn connect(&self, address: u64, deadline: Instant) -> Result<Box<dyn BleConnection>, BleError>;
}

/// Keeps an answer (a notification's bytes) if it is a whole frame; at most `MAX_REPLIES`, the
/// oldest dropped. For transports.
pub fn keep_reply(q: &mut VecDeque<Frame>, data: &[u8]) {
    if let Ok(f) = Frame::try_from(data) {
        if q.len() >= MAX_REPLIES {
            q.pop_front();
        }
        q.push_back(f);
    }
}

/// Delays of the exchange; the tests shorten them.
#[derive(Debug, Clone, Copy)]
pub struct Timings {
    pub connect: Duration,
    /// Between writes: the lights drop frames sent back to back.
    pub gap: Duration,
    /// How long to wait for the last answer.
    pub answer: Duration,
    pub idle: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(8),
            gap: Duration::from_millis(100),
            answer: Duration::from_millis(800),
            idle: IDLE,
        }
    }
}

struct Conn {
    c: Box<dyn BleConnection>,
    used: Instant,
}

/// Talks to Govee lights over the transport: one light at a time (the Windows stack copes badly
/// with parallel connects), a connection per light kept while it is in use. A tap (any write)
/// goes ahead of the status reads waiting for the radio.
pub struct Link {
    transport: Arc<dyn BleTransport>,
    timings: Timings,
    radio: Mutex<HashMap<u64, Conn>>,
    /// Taps waiting for the radio.
    taps: AtomicUsize,
}

impl Link {
    pub fn new(transport: Arc<dyn BleTransport>, timings: Timings) -> Self {
        Self {
            transport,
            timings,
            radio: Mutex::new(HashMap::new()),
            taps: AtomicUsize::new(0),
        }
    }

    fn acquire(&self, tap: bool, deadline: Instant) -> Option<MutexGuard<'_, HashMap<u64, Conn>>> {
        if tap {
            self.taps.fetch_add(1, Ordering::SeqCst);
        }
        let got = loop {
            // A waiting tap gets the next turn.
            if tap || self.taps.load(Ordering::SeqCst) == 0 {
                match self.radio.try_lock() {
                    Ok(g) => break Some(g),
                    Err(TryLockError::Poisoned(p)) => break Some(p.into_inner()),
                    Err(TryLockError::WouldBlock) => {}
                }
            }
            if Instant::now() >= deadline {
                break None;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        if tap {
            self.taps.fetch_sub(1, Ordering::SeqCst);
        }
        got
    }

    /// Blocking. Writes the frames and returns every answer the light sent to them, or None when
    /// it couldn't be reached. `timeout` covers queueing, connecting, writes and answers.
    pub fn exchange(
        &self,
        address: u64,
        frames: &[Frame],
        timeout: Duration,
    ) -> Option<Vec<Frame>> {
        let tap = frames.iter().any(|f| f[0] == WRITE);
        self.exchange_for(tap, address, frames, timeout)
    }

    /// `exchange`, ahead of the status reads when `tap`, whatever it sends.
    fn exchange_for(
        &self,
        tap: bool,
        address: u64,
        frames: &[Frame],
        timeout: Duration,
    ) -> Option<Vec<Frame>> {
        let deadline = Instant::now() + timeout;
        let mut conns = self.acquire(tap, deadline)?;
        match self.talk(&mut conns, address, frames, deadline) {
            Ok(replies) => Some(replies),
            Err(e) => {
                // Whatever went wrong, the link may be half open: start over next time.
                conns.remove(&address);
                tracing::debug!("Bluetooth light: {e}");
                None
            }
        }
    }

    fn talk(
        &self,
        conns: &mut HashMap<u64, Conn>,
        address: u64,
        frames: &[Frame],
        deadline: Instant,
    ) -> Result<Vec<Frame>, BleError> {
        if conns.get(&address).is_some_and(|c| !c.c.connected()) {
            conns.remove(&address);
        }
        let conn = match conns.entry(address) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let by = deadline.min(Instant::now() + self.timings.connect);
                let c = self.transport.connect(address, by)?;
                e.insert(Conn {
                    c,
                    used: Instant::now(),
                })
            }
        };
        conn.c.clear_replies();
        for f in frames {
            if Instant::now() >= deadline {
                return Err(BleError("exchange deadline exceeded".into()));
            }
            conn.c.write(f, deadline)?;
            std::thread::sleep(self.timings.gap);
        }
        // Only answers to what was sent count: the lights also push frames of their own.
        let wanted: Vec<(u8, u8)> = frames
            .iter()
            .map(|f| (if f[0] == WRITE { WRITE } else { READ }, f[1]))
            .collect();
        let matching = |c: &dyn BleConnection| -> Vec<Frame> {
            c.replies()
                .into_iter()
                .filter(|r| valid(r) && wanted.contains(&(r[0], r[1])))
                .collect()
        };
        let end = deadline.min(Instant::now() + self.timings.answer);
        while matching(conn.c.as_ref()).len() < frames.len() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        conn.used = Instant::now();
        Ok(matching(conn.c.as_ref()))
    }

    /// Lets go of connections nobody used for `idle`. Skipped while the radio is busy.
    pub fn close_idle(&self, now: Instant) {
        let mut conns = match self.radio.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let idle = self.timings.idle;
        conns.retain(|_, c| now.saturating_duration_since(c.used) <= idle);
    }

    /// Lets go of every light, waiting a moment for an exchange in progress.
    pub fn close_all(&self) {
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            match self.radio.try_lock() {
                Ok(mut g) => return g.clear(),
                Err(TryLockError::Poisoned(p)) => return p.into_inner().clear(),
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => return, // the process is ending anyway
            }
        }
    }

    /// Connections held right now.
    pub fn open(&self) -> usize {
        self.radio.lock().map_or(0, |g| g.len())
    }
}

// ---- what is known of each light -----------------------------------------------------------------

/// A light as last heard from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Known {
    on: bool,
    brightness: u8,
    mode: Option<u8>,
    hue: Option<Hue>,
    at: Instant,
}

impl Known {
    fn status(&self) -> Status {
        Status {
            on: self.on,
            brightness: self.brightness,
            hue: self.hue,
        }
    }
}

#[derive(Default)]
struct Book {
    known: Option<Known>,
    /// After failed reads: the wait, and when to ask next.
    wait: Option<Duration>,
    next: Option<Instant>,
    /// Taps acknowledged: a status read that started before the latest one is older than it. A
    /// count, not a time: the clock can stand still for ~16 ms on Windows.
    acked: u64,
}

impl Book {
    fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|n| now >= n)
    }

    /// A read that got no answer: this light is asked less and less often (up to `BACKOFF_MAX`),
    /// so it can't keep the radio busy for the lights that are in range. Its state goes stale on
    /// its own.
    fn read_failed(&mut self, now: Instant) -> Duration {
        let wait = BACKOFF_MAX.min(POLL.max(self.wait.unwrap_or(POLL / 2) * 2));
        self.wait = Some(wait);
        self.next = Some(now + wait);
        wait
    }

    /// A read that was answered, begun when `acked_before` taps had been acknowledged.
    fn read_ok(&mut self, status: &Reported, acked_before: u64, now: Instant) {
        self.wait = None;
        self.next = None;
        if self.acked != acked_before {
            return; // a tap was acknowledged while this was on its way: that is newer
        }
        let prev = self.known;
        let mut hue = match (status.color, status.kelvin) {
            (_, Some(k)) => Some(Hue::Kelvin(k)),
            (Some((r, g, b)), None) => Some(Hue::Color(r, g, b)),
            (None, None) => None,
        };
        if hue.is_none()
            && status.mode == Some(RGBIC)
            && prev.is_some_and(|p| p.mode == Some(RGBIC))
        {
            // An RGBIC light only says it shows one colour or white (an H6102 reads back
            // `15 01 00 00` for both), not which: the one it last acknowledged is still it.
            hue = prev.and_then(|p| p.hue);
        }
        self.known = Some(Known {
            on: status.on.unwrap_or(false),
            brightness: status
                .brightness
                .or(prev.map(|p| p.brightness))
                .unwrap_or(100),
            mode: status.mode,
            hue,
            at: now,
        });
    }

    /// Every frame of a tap acknowledged by the light itself: that is its answer. It is
    /// reachable again, so it goes back to the normal status reads.
    fn tap_acked(&mut self, k: Known) {
        self.wait = None;
        self.next = None;
        self.known = Some(k);
        self.acked += 1;
    }
}

#[derive(Default)]
struct State {
    /// The lights of this kind, with their radio address.
    lights: Vec<(LightConfig, u64)>,
    book: HashMap<String, Book>,
    started_at: Option<Instant>,
    polling: bool,
}

struct Shared {
    link: Link,
    state: Mutex<State>,
    stop: AtomicBool,
    /// Poll threads started (one, ever).
    pollers: AtomicUsize,
    wake: Condvar,
    wake_lock: Mutex<()>,
    /// The lights a tap is under way for.
    tapped: Mutex<HashSet<String>>,
}

/// One tap at a time per light, from what it reads of the state to its acknowledgement: two
/// toggles that both start from "off" would both send "on".
struct Turn<'a> {
    shared: &'a Shared,
    id: &'a str,
}

impl<'a> Turn<'a> {
    fn take(shared: &'a Shared, id: &'a str, until: Instant) -> Option<Self> {
        loop {
            if shared.tapped().insert(id.to_owned()) {
                return Some(Self { shared, id });
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.shared.tapped().remove(self.id);
    }
}

/// When the kind is dropped (the companion stops), the poll ends and every light is let go.
struct StopOnDrop(Arc<Shared>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::SeqCst);
        self.0.wake.notify_all();
        // Let go of the lights now: the Govee app can't connect while we hold one.
        self.0.link.close_all();
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tapped(&self) -> MutexGuard<'_, HashSet<String>> {
        self.tapped.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn address(&self, c: &LightConfig) -> Option<u64> {
        self.state()
            .lights
            .iter()
            .find(|(l, _)| l.id == c.id)
            .map(|(_, a)| *a)
            .or_else(|| parse_address(&c.address).map(|(n, _)| n))
    }

    /// Blocking: asks one light for its state; returns how long it is now left alone for (zero:
    /// it answered).
    fn read(&self, c: &LightConfig) -> Duration {
        self.read_for(false, c, EXCHANGE)
    }

    /// `read` within `timeout`; `tap` when a tap waits for the answer.
    fn read_for(&self, tap: bool, c: &LightConfig, timeout: Duration) -> Duration {
        let Some(addr) = self.address(c) else {
            return Duration::ZERO;
        };
        let p = profile_for(&c.sku, &c.dialect);
        let acked_before = self.state().book.entry(c.id.clone()).or_default().acked;
        let replies = self.link.exchange_for(tap, addr, &queries(), timeout);
        let status = parse_status(&replies.unwrap_or_default(), p);
        let mut st = self.state();
        let book = st.book.entry(c.id.clone()).or_default();
        if status.on.is_none() {
            if tap {
                // Not one of the poll's: someone tapping a light that is away doesn't make the
                // poll slower to notice it is back.
                return Duration::ZERO;
            }
            return book.read_failed(Instant::now());
        }
        book.read_ok(&status, acked_before, Instant::now());
        Duration::ZERO
    }

    fn poll(self: &Arc<Self>) {
        self.pollers.fetch_add(1, Ordering::SeqCst);
        let mut next_round = Instant::now();
        while !self.stop.load(Ordering::SeqCst) {
            let now = Instant::now();
            self.link.close_idle(now);
            if now >= next_round {
                let lights: Vec<LightConfig> =
                    self.state().lights.iter().map(|(c, _)| c.clone()).collect();
                for c in &lights {
                    if self.stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let due = self
                        .state()
                        .book
                        .get(&c.id)
                        .is_none_or(|b| b.due(Instant::now()));
                    if due {
                        self.read(c);
                    }
                }
                next_round = Instant::now() + POLL;
            }
            let g = self.wake_lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ = self.wake.wait_timeout(g, Duration::from_secs(1));
        }
    }
}

/// The Bluetooth lights, as `Lights` sees them.
pub struct GoveeBle {
    shared: Arc<Shared>,
    _stop: StopOnDrop,
}

impl GoveeBle {
    pub fn new(transport: Arc<dyn BleTransport>) -> Self {
        Self::with_timings(transport, Timings::default())
    }

    pub fn with_timings(transport: Arc<dyn BleTransport>, timings: Timings) -> Self {
        let shared = Arc::new(Shared {
            link: Link::new(transport, timings),
            state: Mutex::new(State::default()),
            stop: AtomicBool::new(false),
            pollers: AtomicUsize::new(0),
            wake: Condvar::new(),
            wake_lock: Mutex::new(()),
            tapped: Mutex::default(),
        });
        Self {
            _stop: StopOnDrop(shared.clone()),
            shared,
        }
    }

    /// On this computer's own Bluetooth radio.
    #[cfg(windows)]
    pub fn system() -> Self {
        Self::new(Arc::new(crate::windows::ble::WinBle::new()))
    }

    /// Asks one light for its state now (blocking); how long it is left alone for if it didn't
    /// answer. The poll does this on its own; so do the tests.
    pub fn read(&self, c: &LightConfig) -> Duration {
        self.shared.read(c)
    }

    /// Connections held right now.
    pub fn open_connections(&self) -> usize {
        self.shared.link.open()
    }
}

impl LightKind for GoveeBle {
    fn kind(&self) -> &'static str {
        "govee-ble"
    }

    fn claim(&self, c: &mut LightConfig) -> Option<String> {
        bureau_core::lights::check(c)
    }

    fn adopt(&self, lights: &[LightConfig]) {
        let mut st = self.shared.state();
        st.lights = lights
            .iter()
            .filter_map(|c| parse_address(&c.address).map(|(n, _)| (c.clone(), n)))
            .collect();
    }

    /// Starts asking for state. Called on every session: the poll thread starts once.
    fn start(&self) {
        let mut st = self.shared.state();
        st.started_at.get_or_insert_with(Instant::now);
        if st.lights.is_empty() || st.polling || self.shared.stop.load(Ordering::SeqCst) {
            return;
        }
        st.polling = true;
        drop(st);
        let s = self.shared.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("govee-ble".into())
            .spawn(move || s.poll())
        {
            tracing::warn!("can't start the Bluetooth poll: {e}");
            self.shared.state().polling = false;
        }
    }

    fn describe(&self, c: &LightConfig, now: Instant) -> Description {
        let st = self.shared.state();
        let known = st.book.get(&c.id).and_then(|b| b.known);
        let known = known.map(|k| (k.status(), k.at));
        Description {
            reading: Reading {
                can_color: true,
                ..FRESHNESS.reading(known, st.started_at, now)
            },
            // The board then suggests checking Bluetooth, not LAN Control.
            via: Some("bluetooth"),
            scenes: profile_for(&c.sku, &c.dialect)
                .scenes()
                .iter()
                .map(|(name, code)| SceneChoice {
                    id: scene_id(*code),
                    name: (*name).to_string(),
                })
                .collect(),
        }
    }

    /// The light's acknowledgements are the answer to a tap.
    fn tap(&self, c: &LightConfig, req: &Request) -> Result<(), ActionError> {
        let failed = || ActionError::new("failed");
        let sh = &self.shared;
        let Some(addr) = sh.address(c) else {
            return Err(failed());
        };
        let p = profile_for(&c.sku, &c.dialect);
        let until = Instant::now() + EXCHANGE;
        let Some(_turn) = Turn::take(sh, &c.id, until) else {
            return Err(ActionError::new("not found"));
        };
        let known = || sh.state().book.get(&c.id).and_then(|b| b.known);
        if req.tap == Some(Tap::Toggle) && known().is_none() {
            // Never heard from: ask first, or a light that is on is told to turn on. If it
            // doesn't say, it is taken to be off. The connection stays open for the tap.
            let left = until.saturating_duration_since(Instant::now());
            sh.read_for(true, c, left.saturating_sub(TOGGLE_RESERVE));
        }
        let mut k = known().unwrap_or(Known {
            on: false,
            brightness: 100,
            mode: None,
            hue: None,
            at: Instant::now(),
        });
        let mut frames: Vec<Frame> = Vec::new();
        let mut switches = false;
        if let Some(wanted) = req.scene.as_deref() {
            let Some((_, code)) = p.scenes().iter().find(|(_, x)| scene_id(*x) == wanted) else {
                return Err(ActionError::new("unknown id"));
            };
            k.hue = None;
            k.mode = Some(SCENE_MODE);
            frames.push(scene_frame(*code));
        } else {
            match req.tap.ok_or_else(failed)? {
                tap @ (Tap::Toggle | Tap::On | Tap::Off) => {
                    k.on = if tap == Tap::Toggle {
                        !k.on
                    } else {
                        tap == Tap::On
                    };
                    switches = true;
                    frames.push(power_frame(k.on));
                }
                Tap::Bri(v) => {
                    k.brightness = v;
                    frames.push(brightness_frame(v, p));
                }
                Tap::Rgb(r, g, b) => {
                    k.hue = Some(Hue::Color(r, g, b));
                    k.mode = Some(p.dialect);
                    frames.push(color_frame((r, g, b), p));
                }
                Tap::Kelvin(v) => {
                    k.hue = Some(Hue::Kelvin(v));
                    k.mode = Some(p.dialect);
                    frames.push(white_frame(v, p));
                }
                Tap::Run => return Err(failed()),
            }
        }
        if !switches && !k.on {
            // brightness, colours and scenes light it up
            frames.insert(0, power_frame(true));
            k.on = true;
        }
        let Some(replies) = sh.link.exchange(
            addr,
            &frames,
            until.saturating_duration_since(Instant::now()),
        ) else {
            // out of range, switched off at the wall, Bluetooth off
            return Err(ActionError::new("not found"));
        };
        if !frames.iter().all(|f| acked(&replies, f)) {
            return Err(failed());
        }
        k.at = Instant::now();
        sh.state()
            .book
            .entry(c.id.clone())
            .or_default()
            .tap_acked(k);
        Ok(())
    }
}

// ---- finding lights (govee-scan --ble) ----------------------------------------------------------

/// One advertisement the radio heard (a light sends its name in the scan response, so the same
/// address can be heard several times, some of them without a name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub address: u64,
    pub name: String,
    pub rssi: i32,
}

/// A Govee light heard nearby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BleLight {
    /// "A4:C1:38:12:34:56".
    pub address: String,
    pub name: String,
    pub model: String,
    pub rssi: i32,
}

/// One scan keeps at most this many lights: anything nearby can advertise any name.
pub const MAX_HEARD: usize = 64;

/// A device-supplied name made safe to print: printable characters only, at most 32.
fn printable_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(32).collect()
}

/// One scan keeps at most this many distinct addresses, so a busy radio can't use up the memory,
/// nor crowd a light out by volume (see `merge_heard`).
pub const MAX_ADDRESSES: usize = 1024;

/// Folds one advertisement into what a scan has heard, one entry per address: the name (a light
/// sends it in a scan response, so a nameless advertisement never erases it, and a Govee name
/// wins over another) and the strongest signal. At `MAX_ADDRESSES` a new address is kept only
/// when it is named like a Govee light, and then in place of an address that is not.
pub fn merge_heard(by_address: &mut HashMap<u64, Heard>, h: Heard) {
    let name = printable_name(&h.name);
    if let Some(e) = by_address.get_mut(&h.address) {
        if e.name.is_empty()
            || (model_from_name(&e.name).is_empty() && !model_from_name(&name).is_empty())
        {
            e.name = name;
        }
        e.rssi = e.rssi.max(h.rssi);
        return;
    }
    if by_address.len() >= MAX_ADDRESSES {
        if model_from_name(&name).is_empty() {
            return;
        }
        let Some(victim) = by_address
            .iter()
            .find(|(_, e)| model_from_name(&e.name).is_empty())
            .map(|(a, _)| *a)
        else {
            return;
        };
        by_address.remove(&victim);
    }
    by_address.insert(
        h.address,
        Heard {
            address: h.address,
            name,
            rssi: h.rssi,
        },
    );
}

/// What a scan heard -> the Govee lights among it, strongest signal first. A light is one whose
/// name says so (`model_from_name`: "ihoment_H6159_1A2B", "Govee_...", "GBK_..."); the name and the
/// strongest signal heard for an address are kept.
pub fn lights_heard(heard: &[Heard]) -> Vec<BleLight> {
    let mut by_address: HashMap<u64, Heard> = HashMap::new();
    for h in heard {
        merge_heard(&mut by_address, h.clone());
    }
    let mut out: Vec<BleLight> = by_address
        .into_values()
        .filter_map(
            |Heard {
                 address,
                 name,
                 rssi,
             }| {
                let model = model_from_name(&name);
                if model.is_empty() {
                    return None;
                }
                let (_, address) = parse_address(&format!("{address:012X}"))?;
                Some(BleLight {
                    address,
                    name,
                    model,
                    rssi,
                })
            },
        )
        .collect();
    out.sort_by(|a, b| b.rssi.cmp(&a.rssi).then_with(|| a.address.cmp(&b.address)));
    out.truncate(MAX_HEARD);
    out
}

#[cfg(test)]
mod tests;
