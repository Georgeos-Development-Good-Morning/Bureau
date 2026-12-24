//! What the tray app runs and when (stage E4): the companion, pause and resume, the first
//! update check.
//!
//! The companion is the Runtime (`bureau_runtime::start`), the same one `bureau run` runs, on a
//! Tokio runtime of its own. The Runtime decides whether another companion has the computer
//! (`companion.lock`) and says why it stopped; this module shows that. **Pause drops that Tokio
//! runtime**: every task of the session and the feeds ends, the pollers' threads follow,
//! `companion.lock` is released, and the process goes back to its idle size. Resume builds a
//! new one.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use bureau_core::config::{self, Config};
use bureau_core::standing::Standing;
use bureau_core::status::{Live, RunState};
use bureau_core::telemetry::Snapshot;
use bureau_runtime::{Cancel, Running, Status, Stopped};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;

/// The spec's antivirus-hygiene rule: the first self-update check waits this long after
/// launch, away from the keychain reads at start.
pub const FIRST_UPDATE_CHECK_AFTER: Duration = Duration::from_secs(60);

/// How long a paused runtime may take to wind down before the process stops waiting for it.
const WIND_DOWN: Duration = Duration::from_secs(3);

/// What starts a companion: given where its files are, what config.toml says and the cancel
/// signal, starts it on the current Tokio runtime. The real one is `bureau_runtime::start`.
pub type Runner = Arc<dyn Fn(PathBuf, Config, Cancel) -> Running + Send + Sync>;

pub fn real_runner() -> Runner {
    Arc::new(|dir, cfg, cancel| bureau_runtime::start(&dir, cfg, cancel))
}

struct Inner {
    runtime: Option<Runtime>,
    cancel: Option<Cancel>,
    /// The thread winding down the last paused runtime: resume waits for it, so the lock is free.
    winding_down: Option<JoinHandle<()>>,
}

/// What the companion shows of itself: its gate (running, paused, blocked, stopped) and how it
/// is doing (`Standing`, which follows the Runtime's `Status` while it runs). Whoever changes
/// either tells `on_change`, so the tray's menu and tooltip are drawn from the same thing the
/// window reads. It must not wait for the main thread: a start tells it while holding `inner`,
/// which Quit takes on the main thread.
type OnChange = Box<dyn Fn(RunState, &Standing) + Send + Sync>;

struct Face {
    /// The gate, how it is doing and which change this is, kept together so that a change that
    /// is judged is also the change that is written.
    shown: Mutex<Shown>,
    on_change: OnChange,
}

struct Shown {
    live: Live,
    standing: Standing,
    /// Counts the changes: what `on_change` was last told is checked against it.
    version: u64,
}

impl Face {
    fn set(&self, state: RunState, detail: &str) {
        self.change(|shown| {
            shown.live = Live {
                state,
                detail: detail.to_string(),
            };
            shown.standing = Standing::of_gate(state, detail);
            true
        });
    }

    /// The same, only if the companion started as `generation` is still the current one: a
    /// stale one reporting its end, or its news, never overwrites a newer state. Judged while
    /// the change is written, so a `pause` cannot come between the two.
    fn set_for(&self, current: &AtomicU64, generation: u64, state: RunState, detail: &str) {
        self.change(|shown| {
            if current.load(Ordering::SeqCst) != generation {
                return false;
            }
            shown.live = Live {
                state,
                detail: detail.to_string(),
            };
            shown.standing = Standing::of_gate(state, detail);
            true
        });
    }

    /// The Runtime said something new while it runs.
    fn follow(&self, status: &bureau_runtime::Status, current: &AtomicU64, generation: u64) {
        let standing = bureau_runtime::standing::of(status);
        self.change(|shown| {
            if current.load(Ordering::SeqCst) != generation
                || shown.live.state != RunState::Running
                || shown.standing == standing
            {
                return false;
            }
            shown.standing = standing;
            true
        });
    }

    /// Makes a change under the lock (`edit` says whether it made one), then tells `on_change`
    /// outside it (it draws the tray, which must not be done holding this). Two changes may
    /// tell in the other order, so what is told is checked afterwards against the newest.
    fn change(&self, edit: impl FnOnce(&mut Shown) -> bool) {
        {
            let mut shown = lock(&self.shown);
            if !edit(&mut shown) {
                return;
            }
            shown.version += 1;
        }
        let mut told = 0;
        loop {
            let (version, state, standing) = {
                let shown = lock(&self.shown);
                (shown.version, shown.live.state, shown.standing.clone())
            };
            if version == told {
                return;
            }
            (self.on_change)(state, &standing);
            told = version;
        }
    }
}

pub struct Companion {
    dir: PathBuf,
    runner: Runner,
    face: Arc<Face>,
    /// The companion started last, while it runs: the Status page reads its session and feeds.
    running: Mutex<Option<Running>>,
    /// Which start is current: a stale runner reporting its end must not overwrite a newer state.
    generation: Arc<AtomicU64>,
    inner: Mutex<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub const BLOCKED_TEXT: &str = "Another Bureau companion is running on this computer (the command line or the older app). Quit it, then choose Resume.";

/// How the tray shows the reason the Runtime gave for ending: another companion is Blocked,
/// anything else is Stopped with the Runtime's own words.
fn shown(why: &Stopped) -> (RunState, String) {
    match why {
        Stopped::AlreadyRunning => (RunState::Blocked, BLOCKED_TEXT.to_string()),
        why => (RunState::Stopped, why.to_string()),
    }
}

impl Companion {
    pub fn new(
        dir: &Path,
        runner: Runner,
        on_change: impl Fn(RunState, &Standing) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        Arc::new(Self {
            dir,
            runner,
            face: Arc::new(Face {
                shown: Mutex::new(Shown {
                    live: Live {
                        state: RunState::Paused,
                        detail: String::new(),
                    },
                    standing: Standing::paused(),
                    version: 0,
                }),
                on_change: Box::new(on_change),
            }),
            running: Mutex::new(None),
            generation: Arc::new(AtomicU64::new(0)),
            inner: Mutex::new(Inner {
                runtime: None,
                cancel: None,
                winding_down: None,
            }),
        })
    }

    pub fn live(&self) -> Live {
        lock(&self.face.shown).live.clone()
    }

    /// How it is doing, in words (the Status page and the tray's tooltip).
    pub fn standing(&self) -> Standing {
        lock(&self.face.shown).standing.clone()
    }

    /// The board host the running companion reaches, when one runs.
    pub fn board_host(&self) -> Option<String> {
        lock(&self.running)
            .as_ref()
            .map(|r| r.board_host().to_string())
            .filter(|h| !h.is_empty())
    }

    /// The running companion's session and feeds; empty while it isn't running.
    pub fn snapshot(&self) -> Snapshot {
        lock(&self.running)
            .as_ref()
            .map(Running::live)
            .unwrap_or_default()
    }

    /// Starts (or restarts) the companion. Never blocks for long: a paused runtime that is
    /// still winding down is waited for first (at most `WIND_DOWN`).
    pub fn start(self: &Arc<Self>) {
        self.start_locked(&mut lock(&self.inner));
    }

    /// Starts it again unless it is paused. Asked under the same lock `pause` takes: asked before
    /// it, a pause in between would be undone.
    pub fn restart_unless_paused(self: &Arc<Self>) {
        let mut inner = lock(&self.inner);
        if self.live().state != RunState::Paused {
            self.start_locked(&mut inner);
        }
    }

    fn start_locked(self: &Arc<Self>, inner: &mut Inner) {
        // A new generation before the old companion is stopped (as `pause` does), so its
        // watcher, seeing it end, knows it is no longer current and doesn't say "stopped".
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.stop_locked(inner);
        if let Some(thread) = inner.winding_down.take() {
            let _ = thread.join();
        }
        let cfg = match config::load(&self.dir) {
            Ok(c) => c,
            Err(e) => {
                self.face.set(RunState::Stopped, &e.to_string());
                return;
            }
        };
        let runtime = match Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("bureau-companion")
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                let why = format!("couldn't start the companion: {e}");
                self.face.set(RunState::Stopped, &why);
                return;
            }
        };
        let cancel = Cancel::new();
        let running = {
            let _on = runtime.enter();
            (self.runner)(self.dir.clone(), cfg, cancel.clone())
        };
        // Another companion holds the lock (or it can't be taken): the Runtime has already said
        // so, and nothing was started.
        if let Status::Stopped(why) = running.status() {
            let (state, detail) = shown(&why);
            self.face.set(state, &detail);
            return;
        }
        self.face.set(RunState::Running, "");
        let (face, current) = (self.face.clone(), self.generation.clone());
        let watched = running.clone();
        runtime.spawn(async move {
            // Follows the Runtime as it says what it is doing, so the tray never guesses.
            let mut updates = watched.updates();
            loop {
                let status = updates.borrow_and_update().clone();
                if current.load(Ordering::SeqCst) != generation {
                    return;
                }
                if matches!(status, Status::Stopped(_)) {
                    break;
                }
                face.follow(&status, &current, generation);
                if updates.changed().await.is_err() {
                    break;
                }
            }
            let why = watched.stopped().await;
            let (state, detail) = shown(&why);
            face.set_for(&current, generation, state, &detail);
        });
        *lock(&self.running) = Some(running);
        inner.runtime = Some(runtime);
        inner.cancel = Some(cancel);
    }

    /// Ends the session and the feeds, and releases the lock.
    pub fn pause(&self) {
        let mut inner = lock(&self.inner);
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.stop_locked(&mut inner);
        self.face.set(RunState::Paused, "");
    }

    /// Cancels the companion and drops its runtime on a thread of its own (so the tray's thread
    /// never waits on it).
    fn stop_locked(&self, inner: &mut Inner) {
        if let Some(cancel) = inner.cancel.take() {
            cancel.cancel();
        }
        *lock(&self.running) = None;
        if let Some(runtime) = inner.runtime.take() {
            inner.winding_down = std::thread::Builder::new()
                .name("bureau-wind-down".into())
                .spawn(move || runtime.shutdown_timeout(WIND_DOWN))
                .ok();
        }
    }

    /// The process is ending: stop, without waiting (the OS releases the lock with the process).
    pub fn stop_for_exit(&self) {
        self.pause();
    }

    /// Stop and wait for the tasks to be gone (tests).
    pub fn shutdown(&self) {
        self.pause();
        if let Some(thread) = lock(&self.inner).winding_down.take() {
            let _ = thread.join();
        }
    }
}

/// Waits `delay`, then runs `f`, unless `cancel` fires first (the app is quitting): then `f`
/// never runs. The first update check is this.
pub async fn after_delay<F, Fut, T>(
    delay: Duration,
    cancel: &mut watch::Receiver<bool>,
    f: F,
) -> Option<T>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = T>,
{
    let cancelled = async {
        loop {
            if *cancel.borrow() || cancel.changed().await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = tokio::time::sleep(delay) => Some(f().await),
        () = cancelled => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bureau_core::lock::{InstanceLock, LOCK_NAME};
    use std::sync::atomic::AtomicBool;

    /// True when someone holds `companion.lock`. Probing takes the lock for an instant, so the
    /// tests probe only while nothing else may be taking it.
    fn lock_is_held(dir: &Path) -> bool {
        matches!(InstanceLock::acquire(&dir.join(LOCK_NAME)), Ok(None))
    }

    /// A stand-in companion under the Runtime's own lock rule: it holds `token` (so a dropped
    /// task shows), raises `started` once it runs (it has the lock then), and never ends.
    fn forever(token: Arc<()>, started: Arc<AtomicBool>) -> Runner {
        Arc::new(move |dir, _cfg, cancel| {
            let (token, started) = (token.clone(), started.clone());
            bureau_runtime::run_under_lock(&dir, cancel, move |_, _, _, _| async move {
                let _token = token;
                started.store(true, Ordering::SeqCst);
                std::future::pending::<Stopped>().await
            })
        })
    }

    /// A stand-in that ends at once, saying `why`.
    fn ending(why: Stopped) -> Runner {
        Arc::new(move |dir, _cfg, cancel| {
            let why = why.clone();
            bureau_runtime::run_under_lock(&dir, cancel, move |_, _, _, _| async move { why })
        })
    }

    fn companion(dir: &Path, runner: Runner) -> (Arc<Companion>, Arc<Mutex<Vec<RunState>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        (
            Companion::new(dir, runner, move |s, _| log.lock().unwrap().push(s)),
            seen,
        )
    }

    fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while !ok() {
            assert!(std::time::Instant::now() < end, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn pause_ends_the_tasks_and_releases_the_lock_and_resume_starts_again() {
        let dir = tempfile::tempdir().unwrap();
        let token = Arc::new(());
        let started = Arc::new(AtomicBool::new(false));
        let (c, seen) = companion(dir.path(), forever(token.clone(), started.clone()));
        assert_eq!(c.live().state, RunState::Paused, "not started until asked");
        c.start();
        assert_eq!(c.live().state, RunState::Running);
        wait_until("the companion runs", || started.load(Ordering::SeqCst));
        assert!(lock_is_held(dir.path()), "the Runtime holds the lock");
        assert_eq!(
            Arc::strong_count(&token),
            3,
            "the test, the runner and one running task"
        );

        c.pause();
        assert_eq!(c.live().state, RunState::Paused);
        wait_until("the task is dropped", || Arc::strong_count(&token) == 2);
        // The task is gone, so nothing else takes the lock: probing it is safe here.
        wait_until("the lock is free", || !lock_is_held(dir.path()));

        started.store(false, Ordering::SeqCst);
        c.start(); // waits for the wind-down, then runs again
        assert_eq!(c.live().state, RunState::Running);
        wait_until("running again", || started.load(Ordering::SeqCst));
        assert!(lock_is_held(dir.path()));
        c.shutdown();
        assert_eq!(Arc::strong_count(&token), 2);
        assert_eq!(
            *seen.lock().unwrap(),
            [
                RunState::Running,
                RunState::Paused,
                RunState::Running,
                RunState::Paused
            ]
        );
    }

    #[test]
    fn a_pause_that_comes_before_a_restart_wins() {
        let dir = tempfile::tempdir().unwrap();
        let (c, _) = companion(dir.path(), forever(Arc::new(()), Arc::default()));
        c.start();
        // A pause under way: it holds the lock, and has not said "paused" yet.
        let mut inner = lock(&c.inner);
        let restart = {
            let c = c.clone();
            std::thread::spawn(move || c.restart_unless_paused())
        };
        std::thread::sleep(Duration::from_millis(100)); // the restart is waiting by now
        c.stop_locked(&mut inner);
        c.face.set(RunState::Paused, "");
        drop(inner);
        restart.join().unwrap();
        assert_eq!(c.live().state, RunState::Paused);

        c.start();
        c.restart_unless_paused();
        assert_eq!(c.live().state, RunState::Running);
        c.shutdown();
    }

    #[test]
    fn another_companions_lock_blocks_the_start_and_resume_retries() {
        let dir = tempfile::tempdir().unwrap();
        let started = Arc::new(AtomicBool::new(false));
        let (c, _) = companion(dir.path(), forever(Arc::new(()), started.clone()));
        let other = InstanceLock::acquire(&dir.path().join(LOCK_NAME))
            .unwrap()
            .unwrap();
        c.start();
        assert_eq!(c.live().state, RunState::Blocked);
        assert_eq!(c.live().detail, BLOCKED_TEXT);
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !started.load(Ordering::SeqCst),
            "nothing runs beside the other companion"
        );
        drop(other);
        c.start();
        assert_eq!(c.live().state, RunState::Running);
        wait_until("the companion ran", || started.load(Ordering::SeqCst));
        c.shutdown();
    }

    #[test]
    fn a_companion_that_ends_shows_its_reason_and_a_bad_config_never_starts() {
        let dir = tempfile::tempdir().unwrap();
        let (c, _) = companion(dir.path(), ending(Stopped::Crashed("it ended".into())));
        c.start();
        wait_until("stopped", || c.live().state == RunState::Stopped);
        assert_eq!(
            c.live().detail,
            "the companion stopped unexpectedly: it ended",
            "the Runtime's reason, not a pointer to the log"
        );
        c.shutdown();

        std::fs::write(
            dir.path().join("config.toml"),
            "[board
",
        )
        .unwrap();
        let started = Arc::new(AtomicBool::new(false));
        let (c, _) = companion(dir.path(), forever(Arc::new(()), started.clone()));
        c.start();
        assert_eq!(c.live().state, RunState::Stopped);
        assert!(
            c.live().detail.contains("not valid TOML"),
            "{}",
            c.live().detail
        );
        assert!(!started.load(Ordering::SeqCst));
    }

    /// The tray and the window say what the Runtime says: no guess from other facts.
    #[test]
    fn the_standing_follows_what_the_runtime_says() {
        use bureau_core::link::LinkError;
        use bureau_core::standing::Severity;
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Status>();
        let rx = Arc::new(Mutex::new(Some(rx)));
        let runner: Runner = {
            let rx = rx.clone();
            Arc::new(move |dir, _cfg, cancel| {
                let mut rx = rx.lock().unwrap().take().unwrap();
                bureau_runtime::run_under_lock(&dir, cancel, move |_, report, _, _| async move {
                    while let Some(status) = rx.recv().await {
                        report.set(status);
                    }
                    std::future::pending::<Stopped>().await
                })
            })
        };
        let told = Arc::new(Mutex::new(Vec::new()));
        let log = told.clone();
        let c = Companion::new(dir.path(), runner, move |_, s| {
            log.lock().unwrap().push(s.label.clone())
        });
        c.start();
        tx.send(Status::CantSignIn(LinkError::NotPaired)).unwrap();
        wait_until("not paired", || c.standing().label == "Not paired");
        assert_eq!(c.standing().severity, Severity::Attention);
        assert!(c.standing().todo.is_some(), "what to do comes with it");
        tx.send(Status::SignedIn { firmware: None }).unwrap();
        wait_until("connected", || c.standing().label == "Connected");
        c.pause();
        assert_eq!(
            c.standing().label,
            "Paused",
            "a pause is the gate's, not the Runtime's"
        );
        drop(tx);
        let told = told.lock().unwrap().clone();
        assert!(
            told.contains(&"Not paired".to_string()) && told.contains(&"Connected".to_string()),
            "{told:?}"
        );
        c.shutdown();
    }

    fn face(on_change: impl Fn(RunState, &Standing) + Send + Sync + 'static) -> Arc<Face> {
        Arc::new(Face {
            shown: Mutex::new(Shown {
                live: Live {
                    state: RunState::Paused,
                    detail: String::new(),
                },
                standing: Standing::paused(),
                version: 0,
            }),
            on_change: Box::new(on_change),
        })
    }

    /// News of a companion that is no longer the current one changes nothing.
    #[test]
    fn a_stale_companions_news_is_not_written() {
        let face = face(|_, _| {});
        let current = AtomicU64::new(2);
        face.set(RunState::Running, "");
        let news = Status::SignedIn { firmware: None };
        face.follow(&news, &current, 1);
        assert_ne!(
            lock(&face.shown).standing.label,
            "Connected",
            "an older start"
        );
        face.set_for(&current, 1, RunState::Stopped, "gone");
        assert_eq!(
            lock(&face.shown).live.state,
            RunState::Running,
            "its end too"
        );
        face.follow(&news, &current, 2);
        assert_eq!(lock(&face.shown).standing.label, "Connected");
    }

    /// A pause that comes while news is being told is what the tray ends up showing: the news
    /// told late is followed by the newer state, never the other way round.
    #[test]
    fn a_pause_during_the_telling_of_news_is_what_is_shown_in_the_end() {
        let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
        let (go, go_rx) = std::sync::mpsc::channel::<()>();
        let go_rx = Mutex::new(go_rx);
        let told = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = told.clone();
        let face = face(move |_, standing| {
            log.lock().unwrap().push(standing.label.clone());
            if standing.label == "Connected" {
                entered_tx.send(()).unwrap();
                go_rx.lock().unwrap().recv().unwrap(); // held here: the telling is slow
            }
        });
        let current = Arc::new(AtomicU64::new(1));
        face.set(RunState::Running, "");
        let (f, c) = (face.clone(), current.clone());
        let news = std::thread::spawn(move || {
            f.follow(&Status::SignedIn { firmware: None }, &c, 1);
        });
        entered.recv().unwrap(); // the news is being told
        current.fetch_add(1, Ordering::SeqCst); // pause()
        face.set(RunState::Paused, "");
        go.send(()).unwrap();
        news.join().unwrap();
        let told = told.lock().unwrap().clone();
        assert_eq!(told.last().map(String::as_str), Some("Paused"), "{told:?}");
        assert_eq!(lock(&face.shown).standing.label, "Paused");
    }

    #[test]
    fn the_status_page_reads_the_running_companion_and_nothing_once_paused() {
        let dir = tempfile::tempdir().unwrap();
        let started = Arc::new(AtomicBool::new(false));
        let runner: Runner = {
            let started = started.clone();
            Arc::new(move |dir, _cfg, cancel| {
                let started = started.clone();
                bureau_runtime::run_under_lock(&dir, cancel, move |_, _, telemetry, _| async move {
                    telemetry.session_started(1.0, Some("0.2.1"));
                    started.store(true, Ordering::SeqCst);
                    std::future::pending::<Stopped>().await
                })
            })
        };
        let (c, _) = companion(dir.path(), runner);
        assert_eq!(c.snapshot(), Snapshot::default());
        c.start();
        wait_until("signed in", || started.load(Ordering::SeqCst));
        assert_eq!(c.snapshot().firmware.as_deref(), Some("0.2.1"));
        c.shutdown();
        assert_eq!(c.snapshot(), Snapshot::default());
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_check_waits_its_delay_and_never_runs_once_cancelled() {
        let (tx, mut rx) = watch::channel(false);
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        let task = tokio::spawn(async move {
            after_delay(FIRST_UPDATE_CHECK_AFTER, &mut rx, || async move {
                flag.store(true, Ordering::SeqCst);
                7
            })
            .await
        });
        tokio::time::sleep(Duration::from_secs(59)).await;
        assert!(!ran.load(Ordering::SeqCst), "not before 60 s");
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(task.await.unwrap(), Some(7));
        assert!(ran.load(Ordering::SeqCst));
        drop(tx);

        let (tx, mut rx) = watch::channel(false);
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        let task = tokio::spawn(async move {
            after_delay(FIRST_UPDATE_CHECK_AFTER, &mut rx, || async move {
                flag.store(true, Ordering::SeqCst);
            })
            .await
        });
        tokio::time::sleep(Duration::from_secs(30)).await;
        tx.send(true).unwrap();
        assert_eq!(task.await.unwrap(), None);
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert!(!ran.load(Ordering::SeqCst), "quitting cancels the check");
    }
}
