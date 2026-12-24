use super::*;
use crate::web::fakes::FakeClock;
use crate::web::{WebError, WebReply};

/// 2026-12-16 12:00 UTC.
const NOON: f64 = 1_797_422_400.0;

struct Net {
    answers: Mutex<VecDeque<Option<u64>>>,
    asked: Mutex<u32>,
}

impl Reach for Net {
    fn connect(&self) -> Option<Duration> {
        *self.asked.lock().unwrap() += 1;
        let next = self.answers.lock().unwrap().pop_front();
        next.unwrap_or(Some(10)).map(Duration::from_millis)
    }
}

struct Cards(Mutex<Option<Counters>>);

impl ByteCounters for Cards {
    fn read(&self) -> Option<Counters> {
        self.0.lock().unwrap().clone()
    }
}

struct Rig {
    net: Arc<Net>,
    cards: Arc<Cards>,
    clock: Arc<FakeClock>,
    dir: tempfile::TempDir,
    monitor: Arc<InternetMonitor>,
}

fn rig(answers: &[Option<u64>]) -> Rig {
    let net = Arc::new(Net {
        answers: Mutex::new(answers.iter().copied().collect()),
        asked: Mutex::new(0),
    });
    let cards = Arc::new(Cards(Mutex::new(None)));
    let clock = FakeClock::at(NOON);
    let dir = tempfile::tempdir().unwrap();
    let monitor = monitor(&net, &cards, &clock, &dir);
    Rig {
        net,
        cards,
        clock,
        dir,
        monitor,
    }
}

fn monitor(
    net: &Arc<Net>,
    cards: &Arc<Cards>,
    clock: &Arc<FakeClock>,
    dir: &tempfile::TempDir,
) -> Arc<InternetMonitor> {
    Arc::new(InternetMonitor::new(
        net.clone(),
        Some(cards.clone()),
        clock.clone(),
        dir.path().join("internet-usage.json"),
    ))
}

impl Rig {
    /// `n` rounds, five seconds apart; what the last one sent.
    fn rounds(&self, n: usize) -> Payload {
        let mut feed = InternetFeed::new(self.monitor.clone());
        let mut last = None;
        for _ in 0..n {
            self.clock.advance(5.0);
            last = feed
                .round(&bureau_core::feed::Round::default())
                .map(|r| r.message)
                .unwrap();
        }
        last.unwrap()
    }

    fn used(&self, rx: u64, tx: u64) {
        *self.cards.0.lock().unwrap() = Some(Counters::from([(1, (rx, tx))]));
    }
}

#[test]
fn a_steady_line_has_a_latency_and_no_loss() {
    let p = rig(&[Some(10), Some(14), Some(12)]).rounds(3);
    assert_eq!(p["online"], true);
    assert_eq!(p["latency_ms"], 12.0);
    assert_eq!(p["jitter_ms"], 3.0);
    assert_eq!(p["loss_pct"], 0.0);
    assert_eq!(p["hist"], json!([10, 14, 12]));
    assert_eq!(p["since_s"], 10);
    assert_eq!(p["last_drop"], Value::Null);
    assert_eq!(p["speed"], Value::Null);
    assert!(p.get("test").is_none());
}

#[test]
fn unknown_is_null_never_zero() {
    let p = rig(&[None]).rounds(1);
    for field in [
        "online",
        "latency_ms",
        "jitter_ms",
        "since_s",
        "today_mb",
        "month_mb",
    ] {
        assert_eq!(p[field], Value::Null, "{field}");
    }
}

#[test]
fn one_lost_connection_is_loss_and_three_are_offline() {
    let r = rig(&[Some(10), None, None]);
    let p = r.rounds(3);
    assert_eq!(p["online"], true, "two failures are not offline yet");
    assert_eq!(p["loss_pct"], 66.7);
    r.net.answers.lock().unwrap().extend([None, None, Some(20)]);
    let p = r.rounds(2);
    assert_eq!(p["online"], false);
    assert_eq!(
        p["latency_ms"],
        Value::Null,
        "an old latency is not the present one"
    );
    assert_eq!(p["since_s"], 15, "since the first failure");
    let p = r.rounds(1);
    assert_eq!(p["online"], true);
    assert_eq!(p["since_s"], 0);
    assert_eq!(p["last_drop"], json!({"ago_s": 0, "for_s": 20}));
}

#[test]
fn the_graph_is_bounded_and_a_long_silence_empties_it() {
    let r = rig(&[]);
    assert_eq!(r.rounds(70)["hist"].as_array().unwrap().len(), SAMPLES);
    r.clock.advance(3600.0);
    let p = r.rounds(1);
    assert_eq!(p["hist"].as_array().unwrap().len(), 1);
    assert_eq!(p["since_s"], 0, "nobody looked for an hour");
}

#[test]
fn a_refresh_does_not_connect_again_and_a_dark_screen_still_samples() {
    let r = rig(&[]);
    let mut feed = InternetFeed::new(r.monitor.clone());
    r.clock.advance(5.0);
    assert!(
        feed.round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .is_some()
    );
    r.clock.advance(1.0);
    assert!(
        feed.round(&bureau_core::feed::Round::default())
            .map(|r| r.message)
            .unwrap()
            .is_some()
    );
    assert_eq!(*r.net.asked.lock().unwrap(), 1);
    r.clock.advance(5.0);
    assert_eq!(
        feed.round(&bureau_core::feed::Round {
            lit: false,
            ..Default::default()
        })
        .map(|r| r.message)
        .unwrap(),
        None
    );
    assert_eq!(*r.net.asked.lock().unwrap(), 2);
}

#[test]
fn the_data_used_adds_up_restarts_with_the_day_and_survives_a_restart() {
    let r = rig(&[]);
    r.used(5_000_000_000, 0);
    let p = r.rounds(1);
    assert_eq!(p["today_mb"], 0.0, "what moved before is not counted");
    r.used(5_100_000_000, 20_000_000);
    r.clock.advance(60.0);
    assert_eq!(r.rounds(1)["today_mb"], 120.0);

    // The companion starts again: the file has the totals, and what moved meanwhile counts.
    let again = Rig {
        monitor: monitor(&r.net, &r.cards, &r.clock, &r.dir),
        ..r
    };
    again.used(5_200_000_000, 20_000_000);
    let p = again.rounds(1);
    assert_eq!(p["today_mb"], 220.0);
    assert_eq!(p["month_mb"], 220.0);

    // The computer restarted: its counters are lower, and only start counting again.
    again.used(1_000_000, 0);
    assert_eq!(again.rounds(1)["today_mb"], 220.0);
    again.used(2_000_000, 0);
    assert_eq!(again.rounds(1)["today_mb"], 221.0);

    again.clock.advance_wall(86400.0);
    again.used(3_000_000, 0);
    let p = again.rounds(1);
    assert_eq!(p["today_mb"], 0.0);
    assert_eq!(p["month_mb"], 222.0);
    again.clock.advance_wall(20.0 * 86400.0);
    assert_eq!(again.rounds(1)["month_mb"], 0.0, "January");
}

#[test]
fn a_damaged_totals_file_starts_from_zero() {
    let r = rig(&[]);
    std::fs::write(r.dir.path().join("internet-usage.json"), b"{\"day\": 4").unwrap();
    r.used(1, 1);
    assert_eq!(r.rounds(1)["today_mb"], 0.0);
}

#[test]
fn a_test_runs_one_at_a_time_and_not_again_within_a_minute() {
    let r = rig(&[]);
    assert!(r.monitor.start_test());
    assert!(!r.monitor.start_test());
    assert_eq!(r.rounds(2)["test"], "running");
    assert_eq!(*r.net.asked.lock().unwrap(), 0, "no sample under its load");
    r.monitor.finish_test(Some(Speed {
        down_mbps: 412.34,
        up_mbps: 48.0,
        ping_ms: 9.0,
    }));
    assert!(!r.monitor.start_test(), "too soon");
    let p = r.rounds(1);
    assert_eq!(
        p["speed"],
        json!({"down_mbps": 412.3, "up_mbps": 48.0, "ping_ms": 9.0, "age_s": 5})
    );
    assert!(p.get("test").is_none());
    r.clock.advance(60.0);
    assert!(r.monitor.start_test());
    r.monitor.finish_test(None);
    let p = r.rounds(1);
    assert_eq!(p["test"], "failed");
    assert_eq!(p["speed"]["down_mbps"], 412.3, "the last result stays");
}

/// Cloudflare as the test sees it: a transfer takes as long as the line's speed says.
struct Cloud {
    clock: Arc<FakeClock>,
    mbps: f64,
    short: bool,
    asked: Mutex<Vec<String>>,
}

impl WebGet for Cloud {
    fn get(&self, _: &str, _: &[(&str, &str)], _: usize, _: Duration) -> Result<Vec<u8>, WebError> {
        unreachable!("the test uses `call`")
    }

    fn call(&self, r: &WebRequest<'_>) -> Result<WebReply, WebError> {
        assert!(r.headers.is_empty(), "nothing about the person");
        let sent = r.body.map_or(0, <[u8]>::len);
        let asked: usize = r
            .url
            .split_once("bytes=")
            .map_or(0, |(_, n)| n.parse().unwrap());
        self.asked.lock().unwrap().push(r.url.into());
        self.clock
            .advance(0.01 + (sent + asked) as f64 * 8.0 / 1e6 / self.mbps);
        Ok(WebReply {
            status: 200,
            headers: vec![],
            body: vec![0; if self.short { asked / 2 } else { asked }],
        })
    }
}

fn cloud(mbps: f64, short: bool) -> Cloud {
    Cloud {
        clock: FakeClock::at(NOON),
        mbps,
        short,
        asked: Mutex::default(),
    }
}

#[test]
fn a_fast_line_is_measured_on_the_big_transfers() {
    let c = cloud(400.0, false);
    let speed = speed_test(&c, &*c.clock).unwrap();
    assert!((speed.down_mbps - 400.0).abs() < 1.0, "{speed:?}");
    assert!((speed.up_mbps - 400.0).abs() < 1.0, "{speed:?}");
    assert!((speed.ping_ms - 10.0).abs() < 0.1, "{speed:?}");
    let asked = c.asked.lock().unwrap();
    assert_eq!(asked.len(), PINGS + 4);
    assert!(asked.iter().all(|url| url.starts_with(SPEED_API)));
}

#[test]
fn a_slow_line_is_spared_the_big_transfers() {
    let c = cloud(5.0, false);
    let speed = speed_test(&c, &*c.clock).unwrap();
    assert!((speed.down_mbps - 5.0).abs() < 0.1, "{speed:?}");
    assert_eq!(c.asked.lock().unwrap().len(), PINGS + 2);
}

#[test]
fn a_transfer_cut_short_is_a_failure_not_a_speed() {
    let c = cloud(100.0, true);
    assert!(speed_test(&c, &*c.clock).is_err());
}
