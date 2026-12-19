//! One Feed per outbound message type, each on its own period.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::protocol::{Message, Welcome};
use crate::reconnect::Level;
use crate::telemetry::{FeedsGuard, Telemetry};

/// A failing network feed waits longer each time, up to this.
pub const MAX_BACKOFF: Duration = Duration::from_secs(15 * 60);
/// A feed that stalled is made again after this pause.
pub const RESTART_PAUSE: Duration = Duration::from_secs(5);

pub type Payload = Map<String, Value>;

/// What goes to the board: a JSON message or a binary frame (album art).
pub enum Outgoing {
    Json(Message),
    Binary(Vec<u8>),
}

impl std::fmt::Debug for Outgoing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Outgoing::Json(m) => write!(f, "Json({m:?})"),
            Outgoing::Binary(b) => write!(f, "Binary({} bytes)", b.len()),
        }
    }
}

/// When a feed runs and what the runner does with what it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// Seconds between rounds.
    pub period: Duration,
    /// One `read` (and `after`) may take this long; a feed that takes longer is restarted.
    pub timeout: Duration,
    /// Send every reading (the board ages it); false: only one that changed.
    pub always: bool,
    /// A failed read waits longer each time (network integrations).
    pub backoff: bool,
    /// The period runs from a round's start, not its end (the heartbeat).
    pub steady: bool,
    /// While the board's screen is dark: at least this long between rounds, and one at once when
    /// it lights up again. `None`: the screen makes no difference. Not for a feed that asks the
    /// internet: every touch that wakes the board would then be a request.
    pub dark: Option<Duration>,
    /// A read of this feed asks the internet. The board's `forgot` is then answered from what the
    /// feed said last (`Feed::remembered`), never by a read: PROTOCOL.md promises the board's
    /// forgetting costs no request.
    pub internet: bool,
}

impl Policy {
    pub const fn new(period: Duration) -> Self {
        Self {
            period,
            timeout: Duration::from_secs(5),
            always: false,
            backoff: false,
            steady: false,
            dark: None,
            internet: false,
        }
    }
}

pub trait Feed: Send + 'static {
    /// The message type this feed sends.
    fn name(&self) -> &'static str;
    fn policy(&self) -> Policy;
    /// What this feed adds to `hello` (empty if it can't provide anything here).
    fn capabilities(&self) -> Vec<&'static str>;
    /// A session began: the board (maybe just restarted) has nothing yet. Must not block.
    fn begin(&mut self, _welcome: &Welcome) {}
    /// Before every read: whether the board's screen is lit (a feed may hold back what is only
    /// worth sending when someone can see it).
    fn screen(&mut self, _on: bool) {}
    /// This round's payload; `None` when there is nothing to send. Runs on a worker thread, so
    /// it may block, up to `policy().timeout`.
    fn read(&mut self) -> Result<Option<Payload>, String>;
    /// After each round, whatever `read` said: more to send (a cover frame after `media`).
    fn after(&mut self) -> Vec<Outgoing> {
        Vec::new()
    }
    /// This round's JSON message is on its way to the session (the runner has queued it). Called
    /// only when `read` returned a payload that was sent, after `after`; a feed whose view of
    /// "what the board has" must not run ahead of the message itself (the lyrics follow media)
    /// publishes it here.
    fn sent(&mut self) {}
    /// The wait before the next round, when it depends on what the feed last read (media: slower
    /// while nothing plays). `None`: `policy().period`.
    fn pace(&self) -> Option<Duration> {
        None
    }
    /// Why the reading just sent is not a good one, when it is not: a service that failed or
    /// refused the key, while the feed keeps showing what it had. A short reason that carries no
    /// key, token or address. The Status page shows it as trouble beside the feed's last good
    /// reading; the board gets the reading as usual. Asked after every successful read.
    fn trouble(&self) -> Option<String> {
        None
    }
    /// The next reading will be sent even if it equals the last (an action asked for a refresh):
    /// a feed that holds back readings of its own must forget what it held back.
    fn resend(&mut self) {}
    /// The board forgot what it was sent (PROTOCOL.md `forgot`): everything this feed sent goes
    /// again, as after `welcome`. The runner has dropped what it remembered of the last message
    /// and calls this in place of `resend`. A feed that holds back more than its next reading
    /// (the album cover) forgets that too; the default is `resend`. It must not ask the
    /// internet: a source keeps its own cache and backoff.
    fn forgot(&mut self) {
        self.resend();
    }
    /// What to send again when the board forgot (`forgot`) and this feed's `policy().internet`:
    /// `last`, the message it sent last, as it is now, from what it remembers and without
    /// asking the internet. The default is `last` itself; a feed whose message ages (departures
    /// counted down, a day's countdown) answers from its memory instead.
    fn remembered(&mut self, last: &Payload) -> Payload {
        last.clone()
    }
    /// The session ended (the receiving side is gone): let go of whatever is only needed while
    /// connected, such as worker threads. The feed may be used again by `begin` for the next one.
    /// Not called for a feed that overran and was abandoned.
    fn end(&mut self) {}
}

/// How to make a feed (again, after a stall). Anything that must outlive one instance (a
/// shared handle) is captured by the closure.
pub type FeedSpec = Arc<dyn Fn() -> Box<dyn Feed> + Send + Sync>;

pub fn spec<F>(make: F) -> FeedSpec
where
    F: Fn() -> Box<dyn Feed> + Send + Sync + 'static,
{
    Arc::new(make)
}

/// Makes one feed send its next reading now, even if it equals the last (after an action).
/// Made by whoever acts on what the feed reports (its integration), kept as long as that is, and
/// handed to each session's `FeedSet` with the feed's spec (`FeedSet::with_refreshers`): the
/// action and the feed share it without looking each other up by name. A refresh while no
/// session runs makes the next session's feed resend once, nothing more.
#[derive(Clone, Default)]
pub struct Refresher(Arc<Notify>);

impl Refresher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn refresh(&self) {
        self.0.notify_one();
    }
}

/// One turn per feed, by name: whoever reads for it holds the turn, and a read that hangs keeps
/// it when its session ends. Made once by the program and given to every session's `FeedSet`
/// (`taking_turns`), so reconnecting never starts a second read beside a hung one (each would
/// hold another blocking thread).
#[derive(Clone, Default)]
pub struct Turns(Arc<Mutex<HashMap<&'static str, Arc<Semaphore>>>>);

impl Turns {
    fn of(&self, name: &'static str) -> Arc<Semaphore> {
        let mut turns = self.0.lock().unwrap_or_else(|e| e.into_inner());
        turns
            .entry(name)
            .or_insert_with(|| Arc::new(Semaphore::new(1)))
            .clone()
    }
}

struct Entry {
    name: &'static str,
    caps: Vec<&'static str>,
    make: FeedSpec,
    first: Option<Box<dyn Feed>>,
    refresh: Arc<Notify>,
}

/// The feeds of one session.
pub struct FeedSet {
    entries: Vec<Entry>,
    /// Where each read and failure is noted for the settings window.
    telemetry: Arc<Telemetry>,
    /// Whether the board's screen is lit, as the session last heard.
    screen: watch::Sender<bool>,
    /// Counts the times the board said it forgot (PROTOCOL.md `forgot`); each feed sends again
    /// for every one.
    forgot: watch::Sender<u32>,
    turns: Turns,
}

impl FeedSet {
    /// Feeds that nothing asks to send early.
    pub fn new(specs: Vec<FeedSpec>) -> Self {
        Self::with_refreshers(specs.into_iter().map(|s| (s, Refresher::new())).collect())
    }

    /// Each feed with the refresher that makes it send now (see `Refresher`).
    pub fn with_refreshers(specs: Vec<(FeedSpec, Refresher)>) -> Self {
        let entries = specs
            .into_iter()
            .map(|(make, refresh)| {
                let feed = make();
                Entry {
                    name: feed.name(),
                    caps: feed.capabilities(),
                    make,
                    first: Some(feed),
                    refresh: refresh.0,
                }
            })
            .collect();
        Self {
            entries,
            telemetry: Arc::default(),
            screen: watch::Sender::new(true),
            forgot: watch::Sender::new(0),
            turns: Turns::default(),
        }
    }

    /// Takes each feed's turn from `turns` (the program's) instead of this session's own.
    pub fn taking_turns(mut self, turns: Turns) -> Self {
        self.turns = turns;
        self
    }

    /// Notes what the feeds do in `telemetry` (the running companion's) instead of a record of
    /// their own.
    pub fn noting_to(mut self, telemetry: Arc<Telemetry>) -> Self {
        self.telemetry = telemetry;
        self
    }

    /// Follows the board's screen in `screen` (the session's) instead of one that is always lit.
    pub fn watching(mut self, screen: watch::Sender<bool>) -> Self {
        self.screen = screen;
        self
    }

    /// Sends everything again each time `forgot` counts up (the session's: the board said it
    /// forgot), by the same refresh as an action's, whatever each feed's rhythm.
    pub fn forgetting(mut self, forgot: watch::Sender<u32>) -> Self {
        self.forgot = forgot;
        self
    }

    /// Everything the feeds add to `hello`.
    pub fn capabilities(&self) -> Vec<&'static str> {
        self.entries
            .iter()
            .flat_map(|e| e.caps.iter().copied())
            .collect()
    }

    /// Runs every feed until the receiving side (the session) is gone. `on_error` hears
    /// `Some(error)` for each failure and `None` after each good read.
    pub async fn run<F>(self, welcome: Welcome, tx: mpsc::Sender<Outgoing>, on_error: F)
    where
        F: Fn(&'static str, Option<&str>) + Send + Sync + Clone + 'static,
    {
        let names: Vec<&str> = self.entries.iter().map(|e| e.name).collect();
        let _listed = FeedsGuard::start(self.telemetry.clone(), &names);
        if self.entries.is_empty() {
            // Nothing to send on this computer: stay up until the session ends, so it doesn't
            // read this as "the feeds stopped".
            tx.closed().await;
            return;
        }
        let mut tasks = JoinSet::new();
        for entry in self.entries {
            let entry_name = entry.name;
            tasks.spawn(run_one(
                entry,
                welcome.clone(),
                tx.clone(),
                on_error.clone(),
                self.telemetry.clone(),
                Signals {
                    screen: self.screen.subscribe(),
                    forgot: self.forgot.subscribe(),
                },
                self.turns.of(entry_name),
            ));
        }
        drop(tx);
        while let Some(joined) = tasks.join_next().await {
            if let Err(e) = joined {
                on_error("feeds", Some(&format!("a feed's task failed: {e}")));
            }
        }
    }
}

/// What the session tells a feed while it runs.
struct Signals {
    /// Whether the board's screen is lit.
    screen: watch::Receiver<bool>,
    /// Counts the times the board forgot what it was sent.
    forgot: watch::Receiver<u32>,
}

/// The wait after `failures` failures in a row: doubling, never above `max(period, MAX_BACKOFF)`.
pub fn backoff_delay(period: Duration, failures: u32) -> Duration {
    let factor = 2u32.saturating_pow(failures.min(30));
    period
        .checked_mul(factor)
        .unwrap_or(MAX_BACKOFF)
        .min(MAX_BACKOFF.max(period))
}

async fn run_one<F>(
    entry: Entry,
    welcome: Welcome,
    tx: mpsc::Sender<Outgoing>,
    on_error: F,
    telemetry: Arc<Telemetry>,
    signals: Signals,
    turn: Arc<Semaphore>,
) where
    F: Fn(&'static str, Option<&str>) + Send + Sync + Clone + 'static,
{
    let Entry {
        name,
        make,
        mut first,
        refresh,
        ..
    } = entry;
    let Signals {
        mut screen,
        mut forgot,
    } = signals;
    let failed = |why: &str| {
        telemetry.feed_failed(name, why);
        on_error(name, Some(why));
    };
    // The session is over: the feed may let go of things, and may even panic doing it.
    let end = |mut feed: Box<dyn Feed>| {
        if caught(|| feed.end()).is_none() {
            failed(PANICKED);
        }
    };
    let mut again = false; // a feed made again waits a little first
    loop {
        // One pass of this loop is one life of the feed object. It starts when the feed has its
        // turn: a read that overran (in this session or the one before) still holds it, so a
        // feed that hangs every time costs one blocking thread, not one more per restart.
        let mut my_turn = loop {
            tokio::select! {
                biased;
                permit = turn.clone().acquire_owned() => match permit {
                    Ok(permit) => break permit,
                    Err(_) => return, // never closed
                },
                () = tokio::time::sleep(RESTART_PAUSE) => {
                    on_error(name, Some("its last read isn't over; waiting for it before a restart"));
                }
                () = tx.closed() => return,
            }
        };
        if again && !pause(&tx).await {
            return;
        }
        again = true;
        let made = caught(|| {
            let mut feed = first.take().unwrap_or_else(|| make());
            feed.begin(&welcome);
            let policy = feed.policy();
            (feed, policy)
        });
        let Some((mut feed, policy)) = made else {
            failed(PANICKED);
            continue;
        };
        let mut last: Option<Payload> = None;
        let mut failures: u32 = 0;
        loop {
            let started = Instant::now();
            let lit = *screen.borrow_and_update();
            if caught(|| feed.screen(lit)).is_none() {
                failed(PANICKED);
                break;
            }
            // The feed goes to a worker thread and comes back with its result, so a panic is
            // caught and a hang costs only this feed (which is then made again).
            let mut work = tokio::task::spawn_blocking(move || {
                let read = catch_unwind(AssertUnwindSafe(|| feed.read()));
                let extra = if read.is_ok() {
                    catch_unwind(AssertUnwindSafe(|| feed.after())).unwrap_or_default()
                } else {
                    Vec::new()
                };
                (feed, read, extra, my_turn)
            });
            let (back, read, extra, turn_back) =
                match tokio::time::timeout(policy.timeout, &mut work).await {
                    Ok(Ok(done)) => done,
                    Ok(Err(e)) => {
                        failed(&format!("its worker failed: {e}; restarting"));
                        break;
                    }
                    Err(_) => {
                        failed(&format!(
                            "didn't answer within {} s; restarting",
                            policy.timeout.as_secs()
                        ));
                        break;
                    }
                };
            (feed, my_turn) = (back, turn_back);
            let Some(pace) = caught(|| feed.pace()) else {
                failed(PANICKED);
                break;
            };
            let mut delay = pace.unwrap_or(policy.period);
            match read {
                Ok(Ok(payload)) => {
                    failures = 0;
                    telemetry.read_now(name, payload.as_ref());
                    match caught(|| feed.trouble()) {
                        Some(Some(why)) => failed(&why),
                        Some(None) => on_error(name, None),
                        None => {
                            failed(PANICKED);
                            break;
                        }
                    }
                    if let Some(map) = payload
                        && (policy.always || last.as_ref() != Some(&map))
                    {
                        last = Some(map.clone());
                        if tx
                            .send(Outgoing::Json(Message::new(name, map)))
                            .await
                            .is_err()
                        {
                            end(feed);
                            return;
                        }
                        if caught(|| feed.sent()).is_none() {
                            failed(PANICKED);
                            break;
                        }
                    }
                }
                Ok(Err(e)) => {
                    if policy.backoff {
                        failures += 1;
                        delay = backoff_delay(policy.period, failures);
                        failed(&format!("{e} (next try in {} s)", delay.as_secs()));
                    } else {
                        failed(&e);
                    }
                }
                Err(_) => failed(PANICKED),
            }
            if let (false, Some(dark)) = (lit, policy.dark) {
                delay = delay.max(dark);
            }
            for out in extra {
                if tx.send(out).await.is_err() {
                    end(feed);
                    return;
                }
            }
            if policy.steady {
                delay = delay.saturating_sub(started.elapsed());
            }
            let next = tokio::time::sleep(delay);
            tokio::pin!(next);
            let whole = loop {
                tokio::select! {
                    () = &mut next => break true,
                    () = refresh.notified() => {
                        last = None;
                        break caught(|| feed.resend()).is_some();
                    }
                    Ok(()) = forgot.changed() => {
                        if policy.internet && let Some(was) = last.clone() {
                            // No request for it: the board gets what the feed said, as it is now.
                            let Some(now) = caught(|| feed.remembered(&was)) else {
                                break false;
                            };
                            last = Some(now.clone());
                            if tx.send(Outgoing::Json(Message::new(name, now))).await.is_err() {
                                end(feed);
                                return;
                            }
                        } else {
                            last = None;
                            break caught(|| feed.forgot()).is_some();
                        }
                    }
                    Ok(()) = screen.changed() => {
                        // Lit again after a round that held back: the rest goes out now. (A screen
                        // going dark is for the next round, which comes when it was due.)
                        if !lit && policy.dark.is_some() && *screen.borrow() {
                            break true;
                        }
                    }
                    () = tx.closed() => {
                        end(feed);
                        return;
                    }
                }
            };
            if !whole {
                failed(PANICKED);
                break;
            }
        }
    }
}

const PANICKED: &str = "panicked";

/// Runs one of a feed's hooks; `None` if it panicked. The runner calls them on its own task,
/// where a panic would end the feed for the rest of the session; the feed is made again instead.
fn caught<R>(hook: impl FnOnce() -> R) -> Option<R> {
    catch_unwind(AssertUnwindSafe(hook)).ok()
}

/// The pause before a feed is made again; false if the session ended meanwhile.
async fn pause(tx: &mpsc::Sender<Outgoing>) -> bool {
    tokio::select! {
        () = tokio::time::sleep(RESTART_PAUSE) => true,
        () = tx.closed() => false,
    }
}

/// Logs a part going wrong (or recovering) once, not every second.
#[derive(Debug, Default)]
pub struct Troubles {
    failing: HashMap<&'static str, String>,
}

impl Troubles {
    /// `Some(error)` after a failure, `None` after a good read. Returns what to log, only when
    /// the state changed: the first failure, a different error text, or recovery.
    pub fn report(&mut self, name: &'static str, error: Option<&str>) -> Option<(Level, String)> {
        match error {
            None => self
                .failing
                .remove(name)
                .map(|_| (Level::Info, format!("{name} is working again"))),
            Some(text) => {
                if self.failing.get(name).is_some_and(|last| last == text) {
                    return None;
                }
                self.failing.insert(name, text.to_string());
                Some((Level::Warn, format!("{name} failed: {text}")))
            }
        }
    }
}

/// The usual `on_error` for `FeedSet::run`: `Troubles` writing to the log.
pub fn log_troubles() -> impl Fn(&'static str, Option<&str>) + Clone + Send + Sync + 'static {
    let troubles = Arc::new(Mutex::new(Troubles::default()));
    move |name, error| {
        let line = troubles
            .lock()
            .map(|mut t| t.report(name, error))
            .unwrap_or(None);
        match line {
            Some((Level::Info, text)) => tracing::info!("{text}"),
            Some((_, text)) => tracing::warn!("{text}"),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    type Log = Arc<Mutex<Vec<String>>>;
    type Step = Arc<dyn Fn(u32) -> Result<Option<Payload>, String> + Send + Sync>;

    fn recorder() -> (
        Log,
        impl Fn(&'static str, Option<&str>) + Clone + Send + Sync + 'static,
    ) {
        let log: Log = Arc::default();
        let seen = log.clone();
        (log, move |name, e| {
            seen.lock()
                .unwrap()
                .push(format!("{name}: {}", e.unwrap_or("ok")));
        })
    }

    fn map(v: Value) -> Payload {
        v.as_object().unwrap().clone()
    }

    fn always(period_s: u64) -> Policy {
        Policy {
            always: true,
            ..Policy::new(Duration::from_secs(period_s))
        }
    }

    /// What `read` does on its n-th call (1-based), counted per instance.
    struct Script {
        name: &'static str,
        policy: Policy,
        calls: u32,
        step: Step,
        frames: Vec<Vec<u8>>,
        begins: Option<Arc<AtomicU32>>,
    }
    impl Feed for Script {
        fn name(&self) -> &'static str {
            self.name
        }
        fn policy(&self) -> Policy {
            self.policy
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec![]
        }
        fn begin(&mut self, _w: &Welcome) {
            if let Some(b) = &self.begins {
                b.fetch_add(1, SeqCst);
            }
        }
        fn read(&mut self) -> Result<Option<Payload>, String> {
            self.calls += 1;
            (self.step)(self.calls)
        }
        fn after(&mut self) -> Vec<Outgoing> {
            self.frames.iter().cloned().map(Outgoing::Binary).collect()
        }
    }

    fn script(
        name: &'static str,
        policy: Policy,
        step: impl Fn(u32) -> Result<Option<Payload>, String> + Send + Sync + 'static,
    ) -> FeedSpec {
        let step: Step = Arc::new(step);
        spec(move || {
            Box::new(Script {
                name,
                policy,
                calls: 0,
                step: step.clone(),
                frames: vec![],
                begins: None,
            })
        })
    }

    fn welcome() -> Welcome {
        Welcome {
            firmware: None,
            art_max: None,
            screen_on: true,
            trial: None,
        }
    }

    fn kind(o: &Outgoing) -> String {
        match o {
            Outgoing::Json(m) => m.kind.clone(),
            Outgoing::Binary(b) => format!("bin{}", b.len()),
        }
    }

    async fn until(mut done: impl FnMut() -> bool) {
        for _ in 0..1000 {
            if done() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the condition never came true");
    }

    /// Like `until`, for a test on the real clock (a feed's blocking worker needs real time).
    async fn soon(mut done: impl FnMut() -> bool) {
        for _ in 0..400 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the condition never came true");
    }

    #[test]
    fn backoff_doubles_and_is_capped() {
        let s = Duration::from_secs;
        assert_eq!(backoff_delay(s(1), 1), s(2));
        assert_eq!(backoff_delay(s(1), 2), s(4));
        assert_eq!(backoff_delay(s(1), 10), s(900)); // 1024 capped
        assert_eq!(backoff_delay(s(1), 99), s(900));
        assert_eq!(backoff_delay(s(60), 1), s(120));
        assert_eq!(backoff_delay(s(1000), 1), s(1000)); // never below the period
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_feed_doesnt_stop_another_and_ends_with_the_session() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let set = FeedSet::new(vec![
            script("bad", always(1), |_| Err("boom".into())),
            script("good", always(1), |_| Ok(Some(map(json!({}))))),
        ]);
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        for _ in 0..3 {
            assert_eq!(kind(&rx.recv().await.unwrap()), "good");
        }
        drop(rx);
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap();
        let log = log.lock().unwrap();
        assert!(log.iter().any(|l| l == "bad: boom"), "{log:?}");
        assert!(log.iter().any(|l| l == "good: ok"), "{log:?}");
    }

    /// A feed that counts what the runner tells it, and asks to be read every 10 s.
    struct Hooks {
        reads: Arc<AtomicU32>,
        resends: Arc<AtomicU32>,
        ends: Arc<AtomicU32>,
    }
    impl Feed for Hooks {
        fn name(&self) -> &'static str {
            "hooks"
        }
        fn policy(&self) -> Policy {
            always(1)
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec![]
        }
        fn read(&mut self) -> Result<Option<Payload>, String> {
            self.reads.fetch_add(1, SeqCst);
            Ok(Some(map(json!({}))))
        }
        fn pace(&self) -> Option<Duration> {
            Some(Duration::from_secs(10))
        }
        fn resend(&mut self) {
            self.resends.fetch_add(1, SeqCst);
        }
        fn end(&mut self) {
            self.ends.fetch_add(1, SeqCst);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_runner_asks_the_feed_for_its_pace_tells_it_of_a_refresh_and_of_the_end() {
        let (reads, resends, ends) = (
            Arc::new(AtomicU32::new(0)),
            Arc::new(AtomicU32::new(0)),
            Arc::new(AtomicU32::new(0)),
        );
        let (r, s, e) = (reads.clone(), resends.clone(), ends.clone());
        let refresher = Refresher::new();
        let set = FeedSet::with_refreshers(vec![(
            spec(move || {
                Box::new(Hooks {
                    reads: r.clone(),
                    resends: s.clone(),
                    ends: e.clone(),
                })
            }),
            refresher.clone(),
        )]);
        let (tx, mut rx) = mpsc::channel(8);
        let (_log, on_error) = recorder();
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        assert_eq!(kind(&rx.recv().await.unwrap()), "hooks");
        // the policy says 1 s, the feed's pace says 10 s: nothing more for 5 s
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(reads.load(SeqCst), 1, "the feed's pace, not the policy's");
        // a refresh reads now and tells the feed to forget what it held back
        refresher.refresh();
        assert_eq!(kind(&rx.recv().await.unwrap()), "hooks");
        assert_eq!((reads.load(SeqCst), resends.load(SeqCst)), (2, 1));
        assert_eq!(ends.load(SeqCst), 0, "the session is still up");
        drop(rx);
        task.await.unwrap();
        assert_eq!(ends.load(SeqCst), 1, "the session ended");
    }

    /// Sends what it was last told of the board's screen.
    struct Eyes {
        policy: Policy,
        lit: Option<bool>,
    }
    impl Feed for Eyes {
        fn name(&self) -> &'static str {
            "eyes"
        }
        fn policy(&self) -> Policy {
            self.policy
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec![]
        }
        fn screen(&mut self, on: bool) {
            self.lit = Some(on);
        }
        fn read(&mut self) -> Result<Option<Payload>, String> {
            Ok(Some(map(json!({"lit": self.lit}))))
        }
    }
    fn eyes(policy: Policy) -> FeedSpec {
        spec(move || Box::new(Eyes { policy, lit: None }))
    }
    fn rests_in_the_dark() -> Policy {
        Policy {
            dark: Some(Duration::from_secs(2)),
            ..always(1)
        }
    }

    /// When each message came (ms since the start) and what it said of the screen.
    async fn watched(
        policy: Policy,
        lit: bool,
        changes: &[(u64, bool)],
        until_ms: u64,
    ) -> Vec<(u64, bool)> {
        let screen = watch::Sender::new(lit);
        let (tx, mut rx) = mpsc::channel(64);
        let (_, on_error) = recorder();
        let set = FeedSet::new(vec![eyes(policy)]).watching(screen.clone());
        let t0 = Instant::now();
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        let changes = changes.to_vec();
        tokio::spawn(async move {
            for (at, on) in changes {
                tokio::time::sleep_until(t0 + Duration::from_millis(at)).await;
                screen.send_replace(on);
            }
        });
        let mut got = vec![];
        while let Ok(Some(Outgoing::Json(m))) =
            tokio::time::timeout_at(t0 + Duration::from_millis(until_ms), rx.recv()).await
        {
            got.push((
                t0.elapsed().as_millis() as u64,
                m.data["lit"].as_bool().expect("told before the read"),
            ));
        }
        drop(rx);
        task.await.unwrap();
        got
    }

    #[tokio::test(start_paused = true)]
    async fn a_feed_that_rests_runs_slower_in_the_dark_and_at_once_on_waking() {
        assert_eq!(
            watched(rests_in_the_dark(), false, &[(2500, true)], 4000).await,
            [(0, false), (2000, false), (2500, true), (3500, true)]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_screen_going_dark_hurries_nothing() {
        assert_eq!(
            watched(rests_in_the_dark(), true, &[(500, false)], 4000).await,
            [(0, true), (1000, false), (3000, false)]
        );
        // Dark and lit again between two rounds: nothing was held back, so nothing is owed.
        assert_eq!(
            watched(
                rests_in_the_dark(),
                true,
                &[(300, false), (600, true)],
                2500
            )
            .await,
            [(0, true), (1000, true), (2000, true)]
        );
    }

    /// A feed that asks the internet must not be run by every touch that wakes the board.
    #[tokio::test(start_paused = true)]
    async fn a_feed_that_does_not_rest_keeps_its_own_time() {
        assert_eq!(
            watched(always(3), false, &[(1000, true), (2000, false)], 7000).await,
            [(0, false), (3000, false), (6000, false)]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_panicking_feed_is_reported_and_carries_on() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let set = FeedSet::new(vec![script("flaky", always(1), |n| {
            assert!(n != 2, "deliberate panic in a test feed");
            Ok(Some(map(json!({}))))
        })]);
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        for _ in 0..3 {
            assert_eq!(kind(&rx.recv().await.unwrap()), "flaky");
        }
        drop(rx);
        task.await.unwrap();
        let log = log.lock().unwrap();
        assert!(log.iter().any(|l| l == "flaky: panicked"), "{log:?}");
        assert!(
            log.last().unwrap() != "flaky: panicked",
            "recovered: {log:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_changed_payload_is_sent_unless_the_feed_says_always() {
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let calls = Arc::new(AtomicU32::new(0));
        let seen = calls.clone();
        let set = FeedSet::new(vec![script(
            "lights",
            Policy::new(Duration::from_secs(1)),
            move |n| {
                seen.store(n, SeqCst);
                Ok(Some(map(json!({"v": if n < 4 { 1 } else { 2 }}))))
            },
        )]);
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        let first = rx.recv().await.unwrap();
        let second = rx.recv().await.unwrap();
        let (Outgoing::Json(a), Outgoing::Json(b)) = (first, second) else {
            panic!()
        };
        assert_eq!(
            (a.data["v"].clone(), b.data["v"].clone()),
            (json!(1), json!(2))
        );
        assert!(
            calls.load(SeqCst) >= 4,
            "calls 2 and 3 were read but not sent"
        );
        drop(rx);
        task.await.unwrap();
    }

    /// Notes each hook in a shared log.
    struct Hooked {
        calls: u32,
        log: Log,
    }
    impl Feed for Hooked {
        fn name(&self) -> &'static str {
            "media"
        }
        fn policy(&self) -> Policy {
            Policy::new(Duration::from_millis(5))
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec![]
        }
        fn read(&mut self) -> Result<Option<Payload>, String> {
            self.calls += 1;
            self.log.lock().unwrap().push(format!("read{}", self.calls));
            Ok(match self.calls {
                1 | 2 => Some(map(json!({"v": 1}))), // the second is unchanged: not sent
                3 => Some(map(json!({"v": 2}))),
                _ => None,
            })
        }
        fn after(&mut self) -> Vec<Outgoing> {
            self.log.lock().unwrap().push("after".into());
            Vec::new()
        }
        fn sent(&mut self) {
            self.log.lock().unwrap().push("sent".into());
        }
    }

    #[tokio::test]
    async fn the_feed_is_told_when_its_message_has_been_queued_and_only_then() {
        let (tx, mut rx) = mpsc::channel(1);
        let (_, on_error) = recorder();
        let log: Log = Arc::default();
        let seen = log.clone();
        let set = FeedSet::new(vec![spec(move || {
            Box::new(Hooked {
                calls: 0,
                log: seen.clone(),
            })
        })]);
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        // The first message is queued and nobody has taken it: the feed hears `sent` now.
        soon(|| log.lock().unwrap().iter().any(|e| e == "sent")).await;
        assert!(
            rx.try_recv().is_ok(),
            "the message was queued before `sent`"
        );
        soon(|| log.lock().unwrap().iter().any(|e| e == "read4")).await;
        let _ = rx.try_recv();
        soon(|| log.lock().unwrap().len() >= 11).await;
        drop(rx);
        task.await.unwrap();
        let log = log.lock().unwrap().clone();
        assert_eq!(
            log[..11],
            [
                "read1", "after", "sent", // sent
                "read2", "after", // unchanged: not sent, so no `sent`
                "read3", "after", "sent", // sent
                "read4", "after", // nothing to send
                "read5",
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_network_feed_backs_off() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let policy = Policy {
            backoff: true,
            ..always(1)
        };
        let set = FeedSet::new(vec![script("github", policy, |n| {
            if n < 3 {
                Err("503".into())
            } else {
                Ok(Some(map(json!({}))))
            }
        })]);
        let t0 = Instant::now();
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        assert_eq!(kind(&rx.recv().await.unwrap()), "github");
        let took = t0.elapsed();
        assert!(
            took >= Duration::from_secs(6) && took < Duration::from_secs(7),
            "{took:?}"
        );
        let log = log.lock().unwrap().clone();
        assert!(
            log.contains(&"github: 503 (next try in 2 s)".to_string()),
            "{log:?}"
        );
        assert!(
            log.contains(&"github: 503 (next try in 4 s)".to_string()),
            "{log:?}"
        );
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_steady_feed_keeps_its_rhythm_whatever_a_read_costs() {
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let policy = Policy {
            steady: true,
            ..always(10)
        };
        let set = FeedSet::new(vec![script("stats", policy, |_| {
            std::thread::sleep(Duration::from_millis(30)); // real time, not virtual
            Ok(Some(map(json!({}))))
        })]);
        let t0 = Instant::now();
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        rx.recv().await.unwrap();
        rx.recv().await.unwrap();
        // virtual time only moves while the runner sleeps: two rounds, one 10 s period between
        assert_eq!(t0.elapsed(), Duration::from_secs(10));
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn refresh_sends_the_next_reading_at_once_even_if_unchanged() {
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let refresher = Refresher::new();
        let set = FeedSet::with_refreshers(vec![(
            script("media", Policy::new(Duration::from_secs(1000)), |_| {
                Ok(Some(map(json!({"playing": false}))))
            }),
            refresher.clone(),
        )]);
        let t0 = Instant::now();
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        rx.recv().await.unwrap();
        refresher.refresh();
        rx.recv().await.unwrap();
        assert!(t0.elapsed() < Duration::from_secs(1000));
        drop(rx);
        task.await.unwrap();
    }

    /// A source that fails but still has something to show: the board gets it, the Status page
    /// shows the trouble beside the last good reading.
    #[tokio::test(start_paused = true)]
    async fn a_feed_in_trouble_still_sends_and_the_trouble_is_noted() {
        struct Shaky(Arc<std::sync::atomic::AtomicBool>);
        impl Feed for Shaky {
            fn name(&self) -> &'static str {
                "stats"
            }
            fn policy(&self) -> Policy {
                always(1)
            }
            fn capabilities(&self) -> Vec<&'static str> {
                vec![]
            }
            fn read(&mut self) -> Result<Option<Payload>, String> {
                Ok(Some(map(json!({"kept": true}))))
            }
            fn trouble(&self) -> Option<String> {
                self.0
                    .load(SeqCst)
                    .then(|| "the service refused the key".to_string())
            }
        }
        let bad = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let telemetry = Arc::new(Telemetry::default());
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let flag = bad.clone();
        let set = FeedSet::new(vec![spec(move || Box::new(Shaky(flag.clone())))])
            .noting_to(telemetry.clone());
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        assert_eq!(kind(&rx.recv().await.unwrap()), "stats", "still sent");
        let feeds = telemetry.snapshot_now().feeds;
        assert_eq!(
            feeds[0].error.as_deref(),
            Some("the service refused the key")
        );
        assert!(
            feeds[0].last_ok_age_s.is_some(),
            "the last good reading is still there"
        );
        assert!(
            log.lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("refused the key"))
        );
        bad.store(false, SeqCst);
        assert_eq!(kind(&rx.recv().await.unwrap()), "stats");
        assert_eq!(
            telemetry.snapshot_now().feeds[0].error,
            None,
            "better again"
        );
        drop(rx);
        task.await.unwrap();
    }

    /// A feed that asks the internet is answered from its memory when the board forgot: no read.
    #[tokio::test(start_paused = true)]
    async fn forgot_costs_a_feed_that_asks_the_internet_no_read() {
        struct Web {
            reads: Arc<AtomicU32>,
            asked: Arc<AtomicU32>,
        }
        impl Feed for Web {
            fn name(&self) -> &'static str {
                "transit"
            }
            fn policy(&self) -> Policy {
                Policy {
                    internet: true,
                    ..Policy::new(Duration::from_secs(1000))
                }
            }
            fn capabilities(&self) -> Vec<&'static str> {
                vec![]
            }
            fn read(&mut self) -> Result<Option<Payload>, String> {
                self.reads.fetch_add(1, SeqCst);
                Ok(Some(map(json!({"age_s": 0}))))
            }
            fn remembered(&mut self, last: &Payload) -> Payload {
                let n = self.asked.fetch_add(1, SeqCst) + 1;
                let mut now = last.clone();
                now.insert("age_s".into(), (u64::from(n) * 60).into());
                now
            }
            fn forgot(&mut self) {
                panic!("an internet feed is not read again");
            }
        }
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let (reads, asked) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (r, a) = (reads.clone(), asked.clone());
        let (forgot, _) = watch::channel(0u32);
        let set = FeedSet::new(vec![spec(move || {
            Box::new(Web {
                reads: r.clone(),
                asked: a.clone(),
            })
        })])
        .forgetting(forgot.clone());
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        assert_eq!(kind(&rx.recv().await.unwrap()), "transit");
        for n in 1..=3u64 {
            forgot.send_modify(|c| *c += 1);
            let Outgoing::Json(m) = rx.recv().await.unwrap() else {
                panic!("a message")
            };
            assert_eq!(
                m.data["age_s"],
                json!(n * 60),
                "aged from memory, each time"
            );
        }
        assert_eq!(
            reads.load(SeqCst),
            1,
            "one read, however often the board forgot"
        );
        drop(rx);
        task.await.unwrap();
    }

    /// What the board's `forgot` does to every feed at once: each sends its current message again,
    /// unchanged, at once, through `forgot` (not by a read of its own rhythm).
    #[tokio::test(start_paused = true)]
    async fn forgot_makes_every_feed_send_again_unchanged() {
        struct Quiet {
            name: &'static str,
            forgots: Arc<AtomicU32>,
        }
        impl Feed for Quiet {
            fn name(&self) -> &'static str {
                self.name
            }
            fn policy(&self) -> Policy {
                Policy::new(Duration::from_secs(1000)) // not `always`: unchanged is held back
            }
            fn capabilities(&self) -> Vec<&'static str> {
                vec![]
            }
            fn read(&mut self) -> Result<Option<Payload>, String> {
                Ok(Some(map(json!({"same": true}))))
            }
            fn forgot(&mut self) {
                self.forgots.fetch_add(1, SeqCst);
            }
        }
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let forgots = Arc::new(AtomicU32::new(0));
        let specs = ["a", "b"]
            .map(|name| {
                let forgots = forgots.clone();
                spec(move || {
                    Box::new(Quiet {
                        name,
                        forgots: forgots.clone(),
                    })
                })
            })
            .to_vec();
        let (forgot, _) = watch::channel(0u32);
        let set = FeedSet::new(specs).forgetting(forgot.clone());
        let t0 = Instant::now();
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        let mut first = vec![
            kind(&rx.recv().await.unwrap()),
            kind(&rx.recv().await.unwrap()),
        ];
        first.sort();
        assert_eq!(first, ["a", "b"]);
        forgot.send_modify(|n| *n += 1);
        let mut again = vec![
            kind(&rx.recv().await.unwrap()),
            kind(&rx.recv().await.unwrap()),
        ];
        again.sort();
        assert_eq!(again, ["a", "b"], "both sent again, though nothing changed");
        assert_eq!(forgots.load(SeqCst), 2);
        assert!(
            t0.elapsed() < Duration::from_secs(1000),
            "not at their own rhythm"
        );
        // Only what was asked: no third message comes by itself.
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert!(rx.try_recv().is_err());
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn binary_frames_follow_their_message() {
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let step: Step = Arc::new(|_| Ok(Some(map(json!({"playing": true})))));
        let make = spec(move || {
            Box::new(Script {
                name: "media",
                policy: always(1),
                calls: 0,
                step: step.clone(),
                frames: vec![vec![1, 2, 3]],
                begins: None,
            })
        });
        let task = tokio::spawn(FeedSet::new(vec![make]).run(welcome(), tx, on_error));
        assert_eq!(kind(&rx.recv().await.unwrap()), "media");
        assert_eq!(kind(&rx.recv().await.unwrap()), "bin3");
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_feed_is_waited_for_then_made_again_and_told_a_session_began() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let instances = Arc::new(AtomicU32::new(0));
        let begins = Arc::new(AtomicU32::new(0));
        let (release, stuck) = std::sync::mpsc::channel::<()>();
        let stuck = Arc::new(Mutex::new(stuck));
        let (started_tx, started) = std::sync::mpsc::channel::<()>();
        let started_tx = Arc::new(Mutex::new(started_tx));
        let (count, began) = (instances.clone(), begins.clone());
        let make = spec(move || {
            let id = count.fetch_add(1, SeqCst);
            let stuck = stuck.clone();
            let started_tx = started_tx.clone();
            let step: Step = Arc::new(move |_| {
                if id == 0 {
                    let _ = started_tx.lock().unwrap().send(());
                    let _ = stuck.lock().unwrap().recv(); // the first instance never answers
                    Ok(None)
                } else {
                    Ok(Some(map(json!({"instance": id}))))
                }
            });
            Box::new(Script {
                name: "stats",
                policy: always(1),
                calls: 0,
                step,
                frames: vec![],
                begins: Some(began.clone()),
            })
        });
        let task = tokio::spawn(FeedSet::new(vec![make]).run(welcome(), tx, on_error));
        // Let the feed hand its first read to its thread, then block this (single) thread until
        // that read has started: the paused clock can't run ahead of it meanwhile.
        tokio::task::yield_now().await;
        started.recv_timeout(Duration::from_secs(10)).unwrap();
        tokio::time::advance(Duration::from_secs(6)).await;
        until(|| {
            log.lock()
                .unwrap()
                .iter()
                .any(|l| l.starts_with("stats: didn't answer"))
        })
        .await;
        // The old read is still running: it is waited for, not abandoned for a second thread.
        tokio::time::advance(RESTART_PAUSE * 3).await;
        until(|| {
            log.lock()
                .unwrap()
                .iter()
                .any(|l| l.starts_with("stats: its last read"))
        })
        .await;
        assert_eq!((instances.load(SeqCst), begins.load(SeqCst)), (1, 1));
        let _ = release.send(()); // the stuck read returns at last
        let Outgoing::Json(m) = rx.recv().await.unwrap() else {
            panic!()
        };
        assert_eq!(m.data["instance"], json!(1));
        assert_eq!((instances.load(SeqCst), begins.load(SeqCst)), (2, 2));
        drop(release);
        drop(rx);
        tokio::time::timeout(Duration::from_secs(30), task)
            .await
            .unwrap()
            .unwrap();
    }

    /// Reconnecting while a read hangs must not start another one, whatever the number of sessions.
    #[tokio::test]
    async fn a_read_hung_in_one_session_is_not_joined_by_another_in_the_next() {
        let reads = Arc::new(AtomicU32::new(0));
        let (release, hung) = std::sync::mpsc::channel::<()>();
        let hung = Arc::new(Mutex::new(hung));
        let seen = reads.clone();
        let make = script("stats", always(1), move |_| {
            if seen.fetch_add(1, SeqCst) == 0 {
                let _ = hung.lock().unwrap().recv();
            }
            Ok(Some(map(json!({}))))
        });
        let turns = Turns::default();
        let session = || {
            let (tx, rx) = mpsc::channel(8);
            let (_, on_error) = recorder();
            let set = FeedSet::new(vec![make.clone()]).taking_turns(turns.clone());
            (tokio::spawn(set.run(welcome(), tx, on_error)), rx)
        };
        let (first, _rx) = session();
        soon(|| reads.load(SeqCst) == 1).await;
        first.abort(); // the connection was lost
        for _ in 0..3 {
            let (task, _rx) = session();
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(reads.load(SeqCst), 1, "the hung read is still the only one");
            task.abort();
        }
        release.send(()).unwrap();
        let (_task, mut rx) = session();
        assert_eq!(kind(&rx.recv().await.unwrap()), "stats");
    }

    /// Panics in one hook the first time it is made, and works after that.
    struct Clumsy {
        hook: &'static str,
        first: bool,
    }
    impl Clumsy {
        fn at(&self, hook: &str) {
            assert!(!(self.first && self.hook == hook), "deliberate panic");
        }
    }
    impl Feed for Clumsy {
        fn name(&self) -> &'static str {
            "clumsy"
        }
        fn policy(&self) -> Policy {
            self.at("policy");
            always(1)
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec![]
        }
        fn begin(&mut self, _w: &Welcome) {
            self.at("begin");
        }
        fn screen(&mut self, _on: bool) {
            self.at("screen");
        }
        fn read(&mut self) -> Result<Option<Payload>, String> {
            Ok(Some(map(json!({"first": self.first}))))
        }
        fn sent(&mut self) {
            self.at("sent");
        }
        fn pace(&self) -> Option<Duration> {
            self.at("pace");
            None
        }
        fn resend(&mut self) {
            self.at("resend");
        }
        fn end(&mut self) {
            self.at("end");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_hook_that_panics_is_reported_and_the_feed_made_again() {
        for hook in ["policy", "begin", "screen", "sent", "pace", "resend", "end"] {
            let made = Arc::new(AtomicU32::new(0));
            let refresher = Refresher::new();
            let set = FeedSet::with_refreshers(vec![(
                spec(move || {
                    let first = made.fetch_add(1, SeqCst) == 0;
                    Box::new(Clumsy { hook, first })
                }),
                refresher.clone(),
            )]);
            let (tx, mut rx) = mpsc::channel(8);
            let (log, on_error) = recorder();
            let task = tokio::spawn(set.run(welcome(), tx, on_error));
            let mut second = hook == "end"; // that one panics only when the session is over
            for _ in 0..10 {
                if second {
                    break;
                }
                refresher.refresh();
                let out = tokio::time::timeout(Duration::from_secs(60), rx.recv()).await;
                let Ok(Some(Outgoing::Json(m))) = out else {
                    panic!("{hook}: the feed is gone: {out:?}")
                };
                second = m.data["first"] == json!(false);
            }
            assert!(second, "{hook}: it was never made again");
            drop(rx);
            task.await.unwrap();
            let log = log.lock().unwrap();
            assert!(
                log.iter().any(|l| l == "clumsy: panicked"),
                "{hook}: {log:?}"
            );
        }
    }

    #[test]
    fn capabilities_come_from_every_feed() {
        struct Caps(&'static str, &'static [&'static str]);
        impl Feed for Caps {
            fn name(&self) -> &'static str {
                self.0
            }
            fn policy(&self) -> Policy {
                Policy::new(Duration::from_secs(1))
            }
            fn capabilities(&self) -> Vec<&'static str> {
                self.1.to_vec()
            }
            fn read(&mut self) -> Result<Option<Payload>, String> {
                Ok(None)
            }
        }
        let set = FeedSet::new(vec![
            spec(|| Box::new(Caps("stats", &["stats.cpu", "stats.ram"]))),
            spec(|| Box::new(Caps("media", &["media"]))),
        ]);
        assert_eq!(set.capabilities(), vec!["stats.cpu", "stats.ram", "media"]);
    }

    #[test]
    fn troubles_log_once_per_state_change() {
        let mut t = Troubles::default();
        assert_eq!(t.report("stats", None), None, "good reads say nothing");
        let first = t.report("stats", Some("no sensor")).unwrap();
        assert_eq!(first, (Level::Warn, "stats failed: no sensor".to_string()));
        assert_eq!(
            t.report("stats", Some("no sensor")),
            None,
            "same text: silent"
        );
        assert_eq!(
            t.report("stats", Some("other")).unwrap().1,
            "stats failed: other"
        );
        assert_eq!(
            t.report("media", Some("x")).unwrap().0,
            Level::Warn,
            "per feed"
        );
        assert_eq!(
            t.report("stats", None),
            Some((Level::Info, "stats is working again".to_string()))
        );
        assert_eq!(t.report("stats", None), None, "recovery is reported once");
    }
}
