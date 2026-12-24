//! Frames, replies (captured from a real H6102) and the kind's wiring with a fake radio. No
//! Bluetooth needed.

use std::sync::atomic::{AtomicUsize, Ordering};

use bureau_core::lights::parse_request;
use serde_json::{Map, Value, json};

use super::*;
use crate::lights::Lights;

// What an H6102 (firmware 3.02.02) answered on 2026-11-28, with the checksum byte the light
// itself sent (each is asserted against what `frame` computes).
fn captured(kind: u8, cmd: u8, payload: &[u8], sum: u8) -> Frame {
    let f = frame(kind, cmd, payload);
    assert_eq!(f[19], sum, "the capture's checksum");
    f
}

fn h6102_power_on() -> Frame {
    captured(READ, 0x01, &[0x01], 0xaa)
}
fn h6102_brightness() -> Frame {
    captured(READ, 0x04, &[0x4d], 0xe3)
}
fn h6102_scene() -> Frame {
    captured(READ, 0x05, &[0x04, 0x44, 0x29], 0xc6)
}
fn h6102_rgbic() -> Frame {
    captured(READ, 0x05, &[0x15, 0x01], 0xbb)
}
fn h6102_ack_mode() -> Frame {
    captured(WRITE, 0x05, &[], 0x36)
}

const H6102: Profile = Profile {
    dialect: RGBIC,
    brightness_max: 255,
};

#[test]
fn frames_carry_the_xor_checksum() {
    let on = power_frame(true);
    assert_eq!(on.len(), 20);
    assert_eq!(&on[..3], &[0x33, 0x01, 0x01]);
    assert_eq!(on[19], 0x33);
    // The captured ones check out; the ones from this file are built to match them.
    assert!(valid(&h6102_power_on()));
    assert!(valid(&h6102_scene()));
    assert!(valid(&h6102_ack_mode()));
    assert!(valid(&frame(READ, CMD_BRIGHTNESS, &[0x4d])));
    let mut broken = h6102_power_on();
    broken[19] = 0;
    assert!(!valid(&broken) && !valid(&[0xaa, 0x01]));
    // More than 17 payload bytes: the rest is cut, the frame stays whole.
    assert!(valid(&frame(WRITE, 5, &[1; 30])));
}

#[test]
fn profiles() {
    assert_eq!(profile_for("H6102", ""), H6102); // checked on the strip: 200 is kept
    let ww = |top| Profile {
        dialect: RGBWW,
        brightness_max: top,
    };
    assert_eq!(profile_for("h6181", ""), ww(100));
    assert_eq!(
        profile_for("H6159", ""),
        Profile {
            dialect: LEGACY,
            brightness_max: 255
        }
    );
    assert_eq!(profile_for("H6159", "rgbww"), ww(100)); // the dialect brings its scale
    assert_eq!(
        profile_for("H6076", ""),
        Profile {
            dialect: RGBIC,
            brightness_max: 100
        }
    );
    assert_eq!(profile_for("", "").dialect, LEGACY); // unknown: the classic strips
    assert_eq!(profile_for("H6181", "nonsense"), ww(100));
    assert!(!profile_for("H6181", "").scenes().is_empty());
    assert!(profile_for("H6102", "").scenes().is_empty());
    assert_eq!(model_from_name("Govee_H6102_3456"), "H6102");
    assert_eq!(model_from_name("GBK_H6181_9F1C"), "H6181");
    assert_eq!(model_from_name("ihoment_H6159_1A2B"), "H6159");
    for other in [
        "",
        "Govee",
        "GVH5075_1234",
        "Galaxy Buds",
        "Govee_Hxx_1",
        "Govee_H61025_1",
    ] {
        assert_eq!(model_from_name(other), "", "{other}");
    }
}

#[test]
fn colour_white_brightness_and_scene_frames() {
    let ww = profile_for("H6181", "");
    let legacy = profile_for("H6159", "");
    // The RGBIC frame the H6102 took (the mode reads back as 15 01 afterwards).
    assert_eq!(
        &color_frame((255, 0, 0), H6102)[..14],
        &[
            0x33, 0x05, 0x15, 0x01, 0xff, 0, 0, 0, 0, 0, 0, 0, 0xff, 0x7f
        ]
    );
    assert_eq!(
        &color_frame((1, 2, 3), ww)[..6],
        &[0x33, 0x05, 0x0d, 1, 2, 3]
    );
    assert_eq!(
        &color_frame((1, 2, 3), legacy)[..7],
        &[0x33, 0x05, 0x02, 1, 2, 3, 0]
    );
    // 100 K steps on RGBWW
    assert_eq!(
        &white_frame(2749, ww)[..8],
        &[
            0x33,
            0x05,
            0x0d,
            0xff,
            0xff,
            0xff,
            2700u16.to_be_bytes()[0],
            2700u16.to_be_bytes()[1]
        ]
    );
    assert_eq!(&white_frame(4000, legacy)[3..7], &[0xff, 0xff, 0xff, 0x01]);
    assert_eq!(&white_frame(6500, H6102)[7..9], &6500u16.to_be_bytes());
    assert_eq!(brightness_frame(100, H6102)[2], 255);
    assert_eq!(brightness_frame(1, H6102)[2], 3);
    assert_eq!(brightness_frame(0, ww)[2], 1); // never 0
    assert_eq!(brightness_frame(150, ww)[2], 100); // never above 100
    assert_eq!(&scene_frame(0x2944)[..5], &[0x33, 0x05, 0x04, 0x44, 0x29]);
    let (warm, cool) = (kelvin_to_rgb(2700), kelvin_to_rgb(6500));
    assert!(warm.0 == 255 && warm.2 < 200 && cool.2 > 240);
    assert_eq!(kelvin_to_rgb(2000), (255, 137, 14));
    // every frame is valid
    for f in [
        power_frame(false),
        color_frame((9, 9, 9), ww),
        white_frame(3000, legacy),
        scene_frame(7),
        queries()[2],
    ] {
        assert!(valid(&f));
    }
}

#[test]
fn status_from_real_replies() {
    let st = parse_status(
        &[h6102_power_on(), h6102_brightness(), h6102_scene()],
        H6102,
    );
    // 0x4d of 255; a scene: no colour
    assert_eq!(
        st,
        Reported {
            on: Some(true),
            brightness: Some(30),
            mode: Some(SCENE_MODE),
            ..Reported::default()
        }
    );
    // a colour it doesn't name
    assert_eq!(
        parse_status(&[h6102_rgbic()], H6102),
        Reported {
            mode: Some(RGBIC),
            ..Reported::default()
        }
    );
    let ww = profile_for("H6181", "");
    let rgbww = frame(READ, CMD_MODE, &[RGBWW, 10, 20, 30, 0, 0]);
    let white = frame(READ, CMD_MODE, &[RGBWW, 0xff, 0xff, 0xff, 0x0b, 0xb8]);
    assert_eq!(parse_status(&[rgbww], ww).color, Some((10, 20, 30)));
    assert_eq!(parse_status(&[white], ww).kelvin, Some(3000));
    assert_eq!(
        parse_status(&[frame(READ, CMD_BRIGHTNESS, &[150])], ww).brightness,
        Some(100)
    );
    let legacy = profile_for("H6159", "");
    assert_eq!(
        parse_status(&[frame(READ, CMD_MODE, &[LEGACY, 1, 2, 3, 0])], legacy).color,
        Some((1, 2, 3))
    );
    assert_eq!(
        parse_status(
            &[frame(READ, CMD_MODE, &[LEGACY, 255, 255, 255, 1])],
            legacy
        )
        .color,
        None
    );
    let mut broken = h6102_power_on();
    broken[19] = 0;
    let odd_power = frame(READ, CMD_POWER, &[7]);
    assert_eq!(
        parse_status(&[broken, odd_power], H6102),
        Reported::default()
    );
    assert!(acked(&[h6102_ack_mode()], &color_frame((1, 2, 3), H6102)));
    assert!(!acked(&[h6102_ack_mode()], &power_frame(true)));
}

// ---- a fake radio ---------------------------------------------------------------------------------

#[derive(Default)]
struct Radio {
    /// Every write: (address, frame).
    sent: Mutex<Vec<(u64, Frame)>>,
    ack: AtomicBool,
    reachable: AtomicBool,
    /// What a read gets for an answer.
    status: Mutex<Vec<Frame>>,
    connects: AtomicUsize,
    /// Connects begun (finished or not).
    attempts: AtomicUsize,
    drops: AtomicUsize,
    /// How long a connect takes.
    connect_ms: AtomicUsize,
    /// The connection says it is gone.
    gone: AtomicBool,
}

impl Radio {
    fn new() -> Arc<Self> {
        let r = Arc::new(Self::default());
        r.ack.store(true, Ordering::SeqCst);
        r.reachable.store(true, Ordering::SeqCst);
        r
    }

    fn writes(&self) -> Vec<Frame> {
        self.sent.lock().unwrap().iter().map(|(_, f)| *f).collect()
    }
}

struct FakeConn {
    radio: Arc<Radio>,
    address: u64,
    replies: Mutex<VecDeque<Frame>>,
}

impl BleConnection for FakeConn {
    fn write(&mut self, f: &Frame, _deadline: Instant) -> Result<(), BleError> {
        if !self.radio.reachable.load(Ordering::SeqCst) {
            return Err(BleError("gone".into()));
        }
        self.radio.sent.lock().unwrap().push((self.address, *f));
        let mut q = self.replies.lock().unwrap();
        if f[0] == READ {
            for r in self
                .radio
                .status
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r[1] == f[1])
            {
                keep_reply(&mut q, r);
            }
        } else if self.radio.ack.load(Ordering::SeqCst) {
            keep_reply(&mut q, &frame(WRITE, f[1], &[]));
        }
        // the lights also push frames of their own
        keep_reply(&mut q, &frame(READ, 0x30, &[1]));
        Ok(())
    }
    fn replies(&self) -> Vec<Frame> {
        self.replies.lock().unwrap().iter().copied().collect()
    }
    fn clear_replies(&self) {
        self.replies.lock().unwrap().clear();
    }
    fn connected(&self) -> bool {
        !self.radio.gone.load(Ordering::SeqCst)
    }
}

impl Drop for FakeConn {
    fn drop(&mut self) {
        self.radio.drops.fetch_add(1, Ordering::SeqCst);
    }
}

impl BleTransport for Arc<Radio> {
    fn connect(
        &self,
        address: u64,
        _deadline: Instant,
    ) -> Result<Box<dyn BleConnection>, BleError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(
            self.connect_ms.load(Ordering::SeqCst) as u64,
        ));
        self.connects.fetch_add(1, Ordering::SeqCst);
        if !self.reachable.load(Ordering::SeqCst) {
            return Err(BleError("not found".into()));
        }
        self.gone.store(false, Ordering::SeqCst);
        Ok(Box::new(FakeConn {
            radio: self.clone(),
            address,
            replies: Mutex::new(VecDeque::new()),
        }))
    }
}

const FAST: Timings = Timings {
    connect: Duration::from_millis(500),
    gap: Duration::from_millis(1),
    answer: Duration::from_millis(60),
    idle: Duration::from_millis(30),
};

const ADDR: u64 = 0xA4C1_3812_3456;

fn strip(sku: &str) -> LightConfig {
    LightConfig {
        id: "strip".into(),
        name: "TV strip".into(),
        kind: "govee-ble".into(),
        address: "a4:c1:38:12:34:56".into(),
        sku: sku.into(),
        ..LightConfig::default()
    }
}

fn kind(radio: &Arc<Radio>, c: &LightConfig) -> GoveeBle {
    let k = GoveeBle::with_timings(Arc::new(radio.clone()), FAST);
    let mut c = c.clone();
    assert_eq!(k.claim(&mut c), None);
    k.adopt(&[c]);
    k
}

fn tap(k: &GoveeBle, c: &LightConfig, text: &str) -> Result<(), ActionError> {
    k.tap(c, &parse_request(text).unwrap())
}

fn described(k: &GoveeBle, c: &LightConfig, at: Instant) -> Map<String, Value> {
    let mut item = Map::new();
    k.describe(c, at).write_into(&mut item);
    item
}

fn item(k: &GoveeBle, c: &LightConfig) -> Map<String, Value> {
    described(k, c, Instant::now())
}

#[test]
fn claim_checks_and_tidies_the_address() {
    let radio = Radio::new();
    let k = GoveeBle::new(Arc::new(radio));
    let mut c = strip("H6102");
    assert_eq!(k.claim(&mut c), None);
    assert_eq!(c.address, "A4:C1:38:12:34:56");
    c.address.clear();
    assert!(k.claim(&mut c).unwrap().contains("missing settings"));
    c.address = "not an address".into();
    assert!(k.claim(&mut c).unwrap().contains("not a Bluetooth address"));
}

#[test]
fn taps_are_confirmed_by_the_lights_acks() {
    let radio = Radio::new();
    let c = strip("H6102");
    let k = kind(&radio, &c);
    k.shared.state().started_at = Some(Instant::now());
    let i = item(&k, &c);
    assert_eq!(i["link"], "searching");
    assert_eq!(i["can_color"], true);
    assert_eq!(i["via"], "bluetooth");
    assert!(!i.contains_key("scenes"));

    assert_eq!(tap(&k, &c, "rgb:ff7a00"), Ok(()));
    // It is off as far as anyone knows: on first.
    assert_eq!(
        radio.writes(),
        [power_frame(true), color_frame((255, 122, 0), H6102)]
    );
    let i = item(&k, &c);
    assert_eq!(i["on"], true);
    assert_eq!(i["color"], "#FF7A00");
    assert!(!i.contains_key("link"));

    radio.sent.lock().unwrap().clear();
    assert_eq!(tap(&k, &c, "ct:2700"), Ok(()));
    assert_eq!(radio.writes(), [white_frame(2700, H6102)]); // already on: no power frame
    let i = item(&k, &c);
    assert_eq!(i["kelvin"], 2700);
    assert!(!i.contains_key("color"));
    assert_eq!(tap(&k, &c, "bri:40"), Ok(()));
    assert_eq!(item(&k, &c)["brightness"], 40);
    assert_eq!(tap(&k, &c, "off"), Ok(()));
    assert_eq!(item(&k, &c)["on"], false);
    // brightness on a light that is off lights it up
    radio.sent.lock().unwrap().clear();
    assert_eq!(tap(&k, &c, "bri:10"), Ok(()));
    assert_eq!(
        radio.writes(),
        [power_frame(true), brightness_frame(10, H6102)]
    );
    assert_eq!(item(&k, &c)["on"], true);
    // toggle flips what is known
    assert_eq!(tap(&k, &c, "toggle"), Ok(()));
    assert_eq!(item(&k, &c)["on"], false);

    // not acknowledged: not shown as done
    radio.ack.store(false, Ordering::SeqCst);
    assert_eq!(tap(&k, &c, "on"), Err(ActionError::new("failed")));
    assert_eq!(item(&k, &c)["on"], false);
    // out of reach
    radio.reachable.store(false, Ordering::SeqCst);
    assert_eq!(tap(&k, &c, "on"), Err(ActionError::new("not found")));
    // what it can't do sends nothing
    radio.reachable.store(true, Ordering::SeqCst);
    radio.sent.lock().unwrap().clear();
    assert_eq!(tap(&k, &c, "run"), Err(ActionError::new("failed")));
    // the H6102's scene codes aren't known here
    assert_eq!(
        tap(&k, &c, "scene:b0009"),
        Err(ActionError::new("unknown id"))
    );
    assert!(radio.writes().is_empty());
}

/// Nothing is known of a light until it is first heard: a toggle then asks it, or a light that is
/// on would be told to turn on.
#[test]
fn the_first_toggle_asks_the_light_whether_it_is_on() {
    for (is_on, after) in [(1, false), (0, true)] {
        let radio = Radio::new();
        let c = strip("H6102");
        let k = kind(&radio, &c);
        *radio.status.lock().unwrap() = vec![frame(READ, CMD_POWER, &[is_on])];
        assert_eq!(tap(&k, &c, "toggle"), Ok(()));
        assert_eq!(radio.writes().last(), Some(&power_frame(after)));
        assert_eq!(item(&k, &c)["on"], after);
        // known now: the next one doesn't ask
        radio.sent.lock().unwrap().clear();
        assert_eq!(tap(&k, &c, "toggle"), Ok(()));
        assert_eq!(radio.writes(), [power_frame(!after)]);
    }
    // It doesn't say: taken to be off, as a light nobody has heard from is.
    let radio = Radio::new();
    let c = strip("H6102");
    let k = kind(&radio, &c);
    assert_eq!(tap(&k, &c, "toggle"), Ok(()));
    assert_eq!(radio.writes().last(), Some(&power_frame(true)));
}

#[test]
fn two_quick_toggles_undo_each_other() {
    let radio = Radio::new();
    let c = strip("H6102");
    let k = kind(&radio, &c);
    *radio.status.lock().unwrap() = vec![frame(READ, CMD_POWER, &[0])];
    radio.connect_ms.store(50, Ordering::SeqCst);
    // Never heard from, then known to be off: each time the second starts from the first's end.
    for _ in 0..2 {
        radio.sent.lock().unwrap().clear();
        radio.gone.store(true, Ordering::SeqCst); // a new connection, so the first takes a while
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| assert_eq!(tap(&k, &c, "toggle"), Ok(())));
            }
        });
        let mut sent = radio.writes();
        sent.retain(|f| f[0] == WRITE);
        assert_eq!(sent, [power_frame(true), power_frame(false)]);
    }
}

#[test]
fn a_toggles_own_unanswered_question_does_not_slow_the_poll() {
    let radio = Radio::new();
    radio.reachable.store(false, Ordering::SeqCst);
    let c = strip("H6102");
    let k = kind(&radio, &c);
    for _ in 0..3 {
        assert!(tap(&k, &c, "toggle").is_err());
    }
    assert_eq!(k.read(&c), POLL, "the poll's first failure");
}

#[test]
fn an_rgbww_light_offers_and_starts_scenes() {
    let radio = Radio::new();
    let c = strip("H6181");
    let k = kind(&radio, &c);
    let i = item(&k, &c);
    let scenes = i["scenes"].as_array().unwrap();
    assert_eq!(scenes.len(), 8);
    assert_eq!(scenes[0]["name"], "Sunrise");
    assert_eq!(scenes[6], json!({"id": "b0009", "name": "Candlelight"}));
    assert_eq!(tap(&k, &c, "scene:b0009"), Ok(()));
    assert_eq!(radio.writes().last(), Some(&scene_frame(0x09)));
    let i = item(&k, &c);
    assert!(!i.contains_key("color") && !i.contains_key("kelvin"));
    assert_eq!(
        tap(&k, &c, "scene:bffff"),
        Err(ActionError::new("unknown id"))
    );
}

#[test]
fn a_status_read_fills_in_the_state_and_an_rgbic_light_keeps_its_last_colour() {
    let radio = Radio::new();
    let c = strip("H6102");
    let k = kind(&radio, &c);
    assert_eq!(tap(&k, &c, "rgb:112233"), Ok(()));
    *radio.status.lock().unwrap() = vec![h6102_power_on(), h6102_brightness(), h6102_rgbic()];
    assert_eq!(k.read(&c), Duration::ZERO);
    let i = item(&k, &c);
    assert_eq!(i["on"], true);
    assert_eq!(i["brightness"], 30);
    // The light only says "one colour": the one it acknowledged is still it.
    assert_eq!(i["color"], "#112233");
    // The queries are reads: nothing in them changes a light.
    let writes = radio.writes();
    assert!(writes[writes.len() - 3..].iter().all(|f| f[0] == READ));
}

#[test]
fn a_light_that_does_not_answer_is_asked_less_and_less_often() {
    let radio = Radio::new();
    radio.reachable.store(false, Ordering::SeqCst);
    let c = strip("H6102");
    let k = kind(&radio, &c);
    let waits: Vec<u64> = (0..5).map(|_| k.read(&c).as_secs()).collect();
    assert_eq!(waits, [30, 60, 120, 120, 120]);
    // Answering again brings it back to the usual round.
    radio.reachable.store(true, Ordering::SeqCst);
    *radio.status.lock().unwrap() = vec![h6102_power_on()];
    assert_eq!(k.read(&c), Duration::ZERO);
    assert_eq!(item(&k, &c)["on"], true);
    let st = k.shared.state();
    assert!(st.book["strip"].due(Instant::now()));
}

#[test]
fn the_book_decides_when_a_light_is_due() {
    let now = Instant::now();
    let mut b = Book::default();
    assert!(b.due(now));
    assert_eq!(b.read_failed(now), Duration::from_secs(30));
    assert!(!b.due(now + Duration::from_secs(29)));
    assert!(b.due(now + Duration::from_secs(30)));
}

#[test]
fn a_read_that_began_before_a_tap_was_acknowledged_is_older_than_it() {
    let now = Instant::now();
    let mut b = Book::default();
    b.read_ok(
        &Reported {
            on: Some(false),
            ..Reported::default()
        },
        0,
        now,
    );
    let on = |b: &Book| b.light.reported().map(|(k, _)| k.status.on);
    assert_eq!(on(&b), Some(false));
    let asks_when_read_began = b.light.asks();
    let tapped = Known {
        status: Status {
            on: true,
            brightness: 50,
            hue: None,
        },
        mode: None,
    };
    b.tap_acked(tapped, now);
    b.read_ok(
        &Reported {
            on: Some(false),
            ..Reported::default()
        },
        asks_when_read_began,
        now,
    );
    assert_eq!(on(&b), Some(true), "the tap is newer");
}

#[test]
fn what_the_board_is_told_when_nothing_is_known() {
    let radio = Radio::new();
    let c = strip("H6102");
    let k = kind(&radio, &c);
    let t0 = Instant::now();
    // before start-up has begun, and shortly after: looking
    assert_eq!(described(&k, &c, t0)["link"], "searching");
    k.shared.state().started_at = Some(t0);
    assert_eq!(
        described(&k, &c, t0 + Duration::from_secs(44))["link"],
        "searching"
    );
    // later: nobody answered
    let i = described(&k, &c, t0 + Duration::from_secs(46));
    assert_eq!(i["link"], "unreachable");
    assert!(i["on"].is_null());
    // a state goes stale
    assert_eq!(tap(&k, &c, "on"), Ok(()));
    let at = Instant::now();
    assert_eq!(described(&k, &c, at)["on"], true);
    let i = described(&k, &c, at + Duration::from_secs(101));
    assert_eq!(i["link"], "unreachable");
    assert!(i["on"].is_null());
}

/// Exactly what the board is sent, key by key: which keys there are and in what order.
#[test]
fn what_the_board_is_sent_about_bluetooth_lights_is_pinned() {
    let sent = |sku: &str, act: &dyn Fn(&GoveeBle, &LightConfig)| {
        let radio = Radio::new();
        let c = LightConfig {
            id: "s".into(),
            name: "S".into(),
            ..strip(sku)
        };
        let k = Arc::new(kind(&radio, &c));
        act(&k, &c);
        let lights = Lights::new(vec![c], vec![k]);
        serde_json::to_string(&lights.payload()).unwrap()
    };
    let head = r#"{"lights":[{"id":"s","name":"S","kind":"light","on":"#;
    let can = r#""can_on_off":true,"can_color":true,"via":"bluetooth","#;
    assert_eq!(
        sent("H6102", &|_, _| {}),
        format!(r#"{head}null,{can}"link":"searching"}}]}}"#)
    );
    assert_eq!(
        sent("H6102", &|k, c| tap(k, c, "on").unwrap()),
        format!(r#"{head}true,{can}"brightness":100}}]}}"#)
    );
    assert_eq!(
        sent("H6102", &|k, c| {
            tap(k, c, "ct:2700").unwrap();
            tap(k, c, "bri:40").unwrap();
        }),
        format!(r#"{head}true,{can}"brightness":40,"kelvin":2700}}]}}"#)
    );
    let with_scenes = sent("H6159", &|k, c| tap(k, c, "rgb:ff7a00").unwrap());
    let list = profile_for("H6159", "").scenes();
    assert!(!list.is_empty());
    let list: Vec<String> = list
        .iter()
        .map(|(name, code)| format!(r#"{{"id":"{}","name":"{name}"}}"#, scene_id(*code)))
        .collect();
    assert_eq!(
        with_scenes,
        format!(
            r##"{head}true,{can}"brightness":100,"color":"#FF7A00","scenes":[{}]}}]}}"##,
            list.join(",")
        )
    );
}

#[test]
fn a_connection_is_kept_for_a_while_then_let_go_so_the_govee_app_can_have_it() {
    let radio = Radio::new();
    let c = strip("H6102");
    let k = kind(&radio, &c);
    assert_eq!(tap(&k, &c, "on"), Ok(()));
    assert_eq!(tap(&k, &c, "off"), Ok(()));
    assert_eq!(radio.connects.load(Ordering::SeqCst), 1, "one connection");
    assert_eq!(k.open_connections(), 1);
    std::thread::sleep(FAST.idle * 2);
    k.shared.link.close_idle(Instant::now());
    assert_eq!(k.open_connections(), 0);
    assert_eq!(radio.drops.load(Ordering::SeqCst), 1);
    assert_eq!(tap(&k, &c, "on"), Ok(()));
    assert_eq!(radio.connects.load(Ordering::SeqCst), 2);
    // stopping lets go as well
    drop(k);
    assert_eq!(radio.drops.load(Ordering::SeqCst), 2);
}

#[test]
fn a_link_that_dropped_is_reopened_and_a_failed_exchange_leaves_nothing_open() {
    let radio = Radio::new();
    let c = strip("H6102");
    let k = kind(&radio, &c);
    assert_eq!(tap(&k, &c, "on"), Ok(()));
    radio.gone.store(true, Ordering::SeqCst);
    assert_eq!(tap(&k, &c, "off"), Ok(()));
    assert_eq!(radio.connects.load(Ordering::SeqCst), 2);
    radio.reachable.store(false, Ordering::SeqCst);
    assert_eq!(tap(&k, &c, "on"), Err(ActionError::new("not found")));
    assert_eq!(k.open_connections(), 0);
}

#[test]
fn a_busy_radio_makes_a_short_exchange_give_up_in_time() {
    let radio = Radio::new();
    radio.connect_ms.store(300, Ordering::SeqCst);
    let link = Arc::new(Link::new(Arc::new(radio.clone()), FAST));
    let busy = {
        let link = link.clone();
        std::thread::spawn(move || {
            link.exchange(ADDR, &[power_frame(true)], Duration::from_secs(5))
        })
    };
    while radio.attempts.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    let t = Instant::now();
    assert_eq!(
        link.exchange(ADDR + 1, &[power_frame(true)], Duration::from_millis(60)),
        None
    );
    assert!(t.elapsed() < Duration::from_millis(250));
    assert!(busy.join().unwrap().is_some());
}

#[test]
fn a_tap_waiting_for_the_radio_goes_before_a_status_read() {
    let radio = Radio::new();
    // The read and the tap must both queue while the first connection still holds the radio;
    // 2 s leaves room for threads that start late on a loaded machine (600 ms was not enough);
    // three connects in a row then take 6 s, inside each exchange's 10 s.
    radio.connect_ms.store(2000, Ordering::SeqCst);
    *radio.status.lock().unwrap() = vec![h6102_power_on()];
    let link = Arc::new(Link::new(Arc::new(radio.clone()), FAST));
    let first = {
        let link = link.clone();
        std::thread::spawn(move || {
            link.exchange(ADDR, &[power_frame(true)], Duration::from_secs(10))
        })
    };
    // The first exchange holds the radio before the others are started (a fixed sleep let a
    // late-starting thread lose the radio to the read on a loaded machine).
    while radio.attempts.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let read = {
        let link = link.clone();
        std::thread::spawn(move || link.exchange(ADDR + 1, &queries(), Duration::from_secs(10)))
    };
    std::thread::sleep(Duration::from_millis(100));
    let tapped = {
        let link = link.clone();
        std::thread::spawn(move || {
            link.exchange(ADDR + 2, &[power_frame(false)], Duration::from_secs(10))
        })
    };
    for h in [first, read, tapped] {
        assert!(h.join().unwrap().is_some());
    }
    let order: Vec<u64> = radio.sent.lock().unwrap().iter().map(|(a, _)| *a).collect();
    let tap_at = order.iter().position(|a| *a == ADDR + 2).unwrap();
    let read_at = order.iter().position(|a| *a == ADDR + 1).unwrap();
    assert!(tap_at < read_at, "{order:?}");
}

#[test]
fn only_answers_to_what_was_sent_count() {
    let radio = Radio::new();
    let link = Link::new(Arc::new(radio.clone()), FAST);
    // The fake also pushes a frame of its own (read, 0x30); it is not in the result.
    let r = link
        .exchange(ADDR, &[power_frame(true)], Duration::from_secs(1))
        .unwrap();
    assert_eq!(r, [frame(WRITE, CMD_POWER, &[])]);
}

#[test]
fn a_bluetooth_light_in_a_group_is_driven_like_the_others() {
    let radio = Radio::new();
    let text = "[[lights]]\nid = \"strip\"\nname = \"TV strip\"\nkind = \"govee-ble\"\naddress = \"a4:c1:38:12:34:56\"\nsku = \"H6102\"\n\n\
                [[lights]]\nid = \"lamp\"\nname = \"Lamp\"\nkind = \"govee-ble\"\naddress = \"a4:c1:38:12:34:99\"\nsku = \"H6102\"\n\n\
                [[light_groups]]\nid = \"both\"\nname = \"Both\"\nmembers = [\"strip\", \"lamp\"]\n";
    let cfg = bureau_core::config::parse(text).unwrap();
    let (configs, skipped) = bureau_core::lights::lights(&cfg.rest);
    assert!(skipped.is_empty(), "{skipped:?}");
    let layout = bureau_core::light_layout::of_rest(&cfg.rest).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ble = Arc::new(GoveeBle::with_timings(Arc::new(radio.clone()), FAST));
    let lights = Lights::with_layout(
        configs,
        vec![ble],
        Some(layout),
        Some(dir.path().join("config.toml")),
    );
    // Nothing is known yet: the group says it is looking, over Bluetooth.
    let p = serde_json::Value::Object(lights.payload());
    let both = &p["lights"][0];
    assert_eq!(both["id"], "both");
    assert_eq!(both["on"], serde_json::Value::Null);
    assert_eq!(both["link"], "searching");
    assert!(both.get("via").is_none());
    // A tap on the group reaches both lights, one after the other on the one radio.
    assert_eq!(lights.handle("both:on", &|| true), Ok(()));
    let writes = radio.sent.lock().unwrap().clone();
    assert_eq!(writes.len(), 2);
    assert_ne!(writes[0].0, writes[1].0);
    let p = serde_json::Value::Object(lights.payload());
    assert_eq!(p["lights"][0]["on"], true);
    assert_eq!(p["lights"][0]["group"]["on"], 2);
    // Out of range: no member could be told.
    radio.reachable.store(false, Ordering::SeqCst);
    assert_eq!(
        lights.handle("both:off", &|| true),
        Err(ActionError::new("2 of 2 failed"))
    );
}

/// A tap, then a flash: the flash and the put-back are taps the light acknowledges, once each.
#[test]
fn a_tapped_bluetooth_light_flashes_and_is_put_back() {
    use crate::lights::{ALERT_HOLD, ALERT_RGB};
    let radio = Radio::new();
    let c = strip("H6102");
    let ble = Arc::new(kind(&radio, &c));
    let lights = Lights::new(vec![c.clone()], vec![ble.clone()]);
    let flash = || lights.alert(&["strip".into()], ALERT_RGB, ALERT_HOLD, &|_| {});
    assert!(flash().is_empty(), "never heard: left alone");
    assert_eq!(tap(&ble, &c, "rgb:0000ff"), Ok(()));
    assert_eq!(tap(&ble, &c, "off"), Ok(()));
    radio.sent.lock().unwrap().clear();
    assert_eq!(flash(), ["strip"]);
    assert_eq!(
        radio.writes(),
        [
            power_frame(true),
            color_frame(ALERT_RGB, H6102),
            color_frame((0, 0, 255), H6102),
            power_frame(false),
        ]
    );
    let i = item(&ble, &c);
    assert_eq!(
        (i["on"].clone(), i["color"].clone()),
        (false.into(), "#0000FF".into())
    );
    // out of range: the flash reaches nothing and puts nothing back
    radio.reachable.store(false, Ordering::SeqCst);
    radio.sent.lock().unwrap().clear();
    assert!(flash().is_empty());
}

fn hex(f: &Frame) -> String {
    f.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whole frames, as the Python companion's govee_ble.py built them, one per
/// builder and dialect (colour 255,122,0; whites 2700 K and 6500 K).
#[test]
fn every_frame_is_byte_for_byte_what_python_builds() {
    let legacy = profile_for("H6159", "");
    let rgbic = profile_for("H6102", "");
    let rgbww = profile_for("H6181", "");
    let golden: [(&str, Frame, &str); 24] = [
        (
            "legacy color",
            color_frame((255, 122, 0), legacy),
            "330502ff7a0000000000000000000000000000b1",
        ),
        (
            "legacy white 2700",
            white_frame(2700, legacy),
            "330502ffffff01ffa757000000000000000000c5",
        ),
        (
            "legacy white 6500",
            white_frame(6500, legacy),
            "330502ffffff01fffefa00000000000000000031",
        ),
        (
            "rgbic color",
            color_frame((255, 122, 0), rgbic),
            "33051501ff7a000000000000ff7f000000000027",
        ),
        (
            "rgbic white 2700",
            white_frame(2700, rgbic),
            "33051501ffffff0a8cffa757ff7f0000000000d4",
        ),
        (
            "rgbic white 6500",
            white_frame(6500, rgbic),
            "33051501ffffff1964fffefaff7f0000000000db",
        ),
        (
            "rgbww color",
            color_frame((255, 122, 0), rgbww),
            "33050dff7a0000000000000000000000000000be",
        ),
        (
            "rgbww white 2700",
            white_frame(2700, rgbww),
            "33050dffffff0a8cffa75700000000000000004d",
        ),
        (
            "rgbww white 6500",
            white_frame(6500, rgbww),
            "33050dffffff1964fffefa000000000000000042",
        ),
        (
            "legacy bri 1",
            brightness_frame(1, legacy),
            "3304030000000000000000000000000000000034",
        ),
        (
            "legacy bri 50",
            brightness_frame(50, legacy),
            "33048000000000000000000000000000000000b7",
        ),
        (
            "legacy bri 100",
            brightness_frame(100, legacy),
            "3304ff00000000000000000000000000000000c8",
        ),
        (
            "rgbic bri 1",
            brightness_frame(1, rgbic),
            "3304030000000000000000000000000000000034",
        ),
        (
            "rgbic bri 50",
            brightness_frame(50, rgbic),
            "33048000000000000000000000000000000000b7",
        ),
        (
            "rgbic bri 100",
            brightness_frame(100, rgbic),
            "3304ff00000000000000000000000000000000c8",
        ),
        (
            "rgbww bri 1",
            brightness_frame(1, rgbww),
            "3304010000000000000000000000000000000036",
        ),
        (
            "rgbww bri 50",
            brightness_frame(50, rgbww),
            "3304320000000000000000000000000000000005",
        ),
        (
            "rgbww bri 100",
            brightness_frame(100, rgbww),
            "3304640000000000000000000000000000000053",
        ),
        (
            "power on",
            power_frame(true),
            "3301010000000000000000000000000000000033",
        ),
        (
            "power off",
            power_frame(false),
            "3301000000000000000000000000000000000032",
        ),
        (
            "scene 9",
            scene_frame(0x09),
            "330504090000000000000000000000000000003b",
        ),
        (
            "scene 2944",
            scene_frame(0x2944),
            "330504442900000000000000000000000000005f",
        ),
        (
            "query power",
            queries()[0],
            "aa010000000000000000000000000000000000ab",
        ),
        (
            "query mode",
            queries()[2],
            "aa050100000000000000000000000000000000ae",
        ),
    ];
    for (what, got, want) in golden {
        assert_eq!(hex(&got), want, "{what}");
    }
    assert_eq!(
        hex(&queries()[1]),
        "aa040000000000000000000000000000000000ae"
    );
}

#[test]
fn start_runs_one_poller_the_poller_closes_idle_links_and_dropping_stops_it() {
    let radio = Radio::new();
    *radio.status.lock().unwrap() = vec![h6102_power_on()];
    let c = strip("H6102");
    let k = kind(&radio, &c);
    k.start();
    k.start();
    k.start();
    let until = Instant::now() + Duration::from_secs(5);
    while radio.connects.load(Ordering::SeqCst) == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    // The state is read just after the connect.
    let until = Instant::now() + Duration::from_secs(5);
    while item(&k, &c).get("on").is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(k.shared.pollers.load(Ordering::SeqCst), 1, "one poller");
    assert!(item(&k, &c).get("on").is_some(), "it read the state");
    // The poller lets idle links go: 30 ms idle in these timings, and its tick is a second.
    let until = Instant::now() + Duration::from_secs(5);
    while radio.drops.load(Ordering::SeqCst) == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(radio.drops.load(Ordering::SeqCst), 1, "closed when idle");
    // Dropping the kind ends the poller (its thread held the only other reference).
    let shared = k.shared.clone();
    drop(k);
    let until = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&shared) > 1 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(Arc::strong_count(&shared), 1, "the poll thread ended");
}

fn heard(address: u64, name: &str, rssi: i32) -> Heard {
    Heard {
        address,
        name: name.into(),
        rssi,
    }
}

#[test]
fn only_govee_named_devices_are_lights_strongest_first() {
    let found = lights_heard(&[
        heard(0xA4C138123456, "ihoment_H6159_1A2B", -70),
        heard(0xA4C1389F1C00, "GBK_H6181_9F1C", -40),
        heard(0x112233445566, "JBL Flip 5", -30),
        heard(0x112233445577, "", -20),
        heard(0xA4C138000001, "Govee_H6102_3456", -55),
    ]);
    let seen: Vec<_> = found
        .iter()
        .map(|l| (l.address.as_str(), l.model.as_str(), l.rssi))
        .collect();
    assert_eq!(
        seen,
        [
            ("A4:C1:38:9F:1C:00", "H6181", -40),
            ("A4:C1:38:00:00:01", "H6102", -55),
            ("A4:C1:38:12:34:56", "H6159", -70),
        ]
    );
}

#[test]
fn an_address_heard_twice_keeps_its_name_and_best_signal() {
    let found = lights_heard(&[
        heard(0xA4C138123456, "", -80),
        heard(0xA4C138123456, "ihoment_H6159_1A2B", -60),
        heard(0xA4C138123456, "", -45),
    ]);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].model.as_str(), found[0].rssi), ("H6159", -45));
    assert_eq!(found[0].name, "ihoment_H6159_1A2B");
}

#[test]
fn a_busy_radio_cannot_crowd_out_a_named_light() {
    let mut by_address = HashMap::new();
    // Far more nameless advertisers than the scan keeps, then the light's named scan response.
    for i in 0..(MAX_ADDRESSES as u64 * 3) {
        merge_heard(&mut by_address, heard(0x1000 + i, "", -90));
    }
    assert_eq!(by_address.len(), MAX_ADDRESSES);
    merge_heard(
        &mut by_address,
        heard(0xA4C138123456, "ihoment_H6159_1A2B", -60),
    );
    assert_eq!(by_address.len(), MAX_ADDRESSES);
    // Many repeats of one address cost one entry, and the best signal stays.
    for _ in 0..10_000 {
        merge_heard(&mut by_address, heard(0xA4C138123456, "", -70));
    }
    merge_heard(&mut by_address, heard(0xA4C138123456, "", -40));
    assert_eq!(by_address.len(), MAX_ADDRESSES);
    let found = lights_heard(&by_address.into_values().collect::<Vec<_>>());
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].model.as_str(), found[0].rssi), ("H6159", -40));
}

#[test]
fn a_hostile_name_is_cleaned_and_a_flood_is_capped() {
    let found = lights_heard(&[heard(1, "Govee_H6102_\u{1b}[31m\n12", -50)]);
    assert_eq!(found[0].name, "Govee_H6102_[31m12");
    let many: Vec<Heard> = (0..200u64)
        .map(|i| heard(i + 1, "Govee_H6102_0000", -50))
        .collect();
    assert_eq!(lights_heard(&many).len(), MAX_HEARD);
}
