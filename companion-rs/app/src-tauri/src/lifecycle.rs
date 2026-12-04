//! What the tray app runs and when (stage E4): the companion loop, pause and resume, the
//! first update check, and the rule that two companions never share the board.
//!
//! The companion loop is `bureau_cli::run::run`, the same function `bureau run` runs, on a
//! Tokio runtime of its own. **Pause drops that runtime**: every task of the session and the
//! feeds ends, the pollers' threads follow, `companion.lock` is released, and the process goes
//! back to its idle size. Resume builds a new one.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use bureau_core::config::{self, Config};
use bureau_core::lock::{InstanceLock, LOCK_NAME};
use bureau_core::status::{Live, RunState};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;

/// The spec's antivirus-hygiene rule: the first self-update check waits this long after
/// launch, away from the keychain reads at start.
pub const FIRST_UPDATE_CHECK_AFTER: Duration = Duration::from_secs(60);

/// How long a paused runtime may take to wind down before the process stops waiting for it.
const WIND_DOWN: Duration = Duration::from_secs(3);

/// What a running companion is: given where its files are and what config.toml says, runs until
/// it ends, and says why. The real one is `bureau_cli::run::run`.
pub type Runner =
    Arc<dyn Fn(PathBuf, Config) -> Pin<Box<dyn Future<Output = String> + Send>> + Send + Sync>;

pub fn real_runner() -> Runner {
    Arc::new(|dir, cfg| {
        Box::pin(async move {
            let board = cfg.board.clone();
            let _ = bureau_cli::run::run(&dir, &board, &cfg).await;
            "the companion stopped by itself; see bureau-tray.log".to_string()
        })
    })
}

struct Inner {
    runtime: Option<Runtime>,
    /// The thread winding down the last paused runtime: resume waits for it, so the lock is free.
    winding_down: Option<JoinHandle<()>>,
}

pub struct Companion {
    dir: PathBuf,
    runner: Runner,
    live: Arc<Mutex<Live>>,
    /// Which start is current: a stale runner reporting its end must not overwrite a newer state.
    generation: Arc<AtomicU64>,
    inner: Mutex<Inner>,
    on_change: Arc<dyn Fn(RunState) + Send + Sync>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// True when another companion (the command line, the Python app) holds `companion.lock`.
pub fn lock_is_held(dir: &Path) -> bool {
    matches!(InstanceLock::acquire(&dir.join(LOCK_NAME)), Ok(None))
}

pub const BLOCKED_TEXT: &str = "Another Bureau companion is running on this computer (the command line or the older app). Quit it, then choose Resume.";

impl Companion {
    pub fn new(
        dir: &Path,
        runner: Runner,
        on_change: impl Fn(RunState) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        Arc::new(Self {
            dir,
            runner,
            live: Arc::new(Mutex::new(Live {
                state: RunState::Paused,
                detail: String::new(),
            })),
            generation: Arc::new(AtomicU64::new(0)),
            inner: Mutex::new(Inner {
                runtime: None,
                winding_down: None,
            }),
            on_change: Arc::new(on_change),
        })
    }

    pub fn live(&self) -> Live {
        lock(&self.live).clone()
    }

    fn set(live: &Mutex<Live>, on_change: &dyn Fn(RunState), state: RunState, detail: &str) {
        *lock(live) = Live {
            state,
            detail: detail.to_string(),
        };
        on_change(state);
    }

    /// Starts (or restarts) the companion. Never blocks for long: a paused runtime that is
    /// still winding down is waited for first (at most `WIND_DOWN`).
    pub fn start(self: &Arc<Self>) {
        let mut inner = lock(&self.inner);
        self.stop_locked(&mut inner);
        if let Some(thread) = inner.winding_down.take() {
            let _ = thread.join();
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        // Respect companion.lock before anything else starts: the command line and the Python
        // app hold it for as long as they run.
        if lock_is_held(&self.dir) {
            Self::set(
                &self.live,
                &*self.on_change,
                RunState::Blocked,
                BLOCKED_TEXT,
            );
            return;
        }
        let cfg = match config::load(&self.dir) {
            Ok(c) => c,
            Err(e) => {
                Self::set(
                    &self.live,
                    &*self.on_change,
                    RunState::Stopped,
                    &e.to_string(),
                );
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
                Self::set(&self.live, &*self.on_change, RunState::Stopped, &why);
                return;
            }
        };
        let (runner, dir) = (self.runner.clone(), self.dir.clone());
        let (live, current, on_change) = (
            self.live.clone(),
            self.generation.clone(),
            self.on_change.clone(),
        );
        runtime.spawn(async move {
            let why = runner(dir, cfg).await;
            if current.load(Ordering::SeqCst) == generation {
                Self::set(&live, &*on_change, RunState::Stopped, &why);
            }
        });
        inner.runtime = Some(runtime);
        Self::set(&self.live, &*self.on_change, RunState::Running, "");
    }

    /// Ends the session and the feeds, and releases the lock.
    pub fn pause(&self) {
        let mut inner = lock(&self.inner);
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.stop_locked(&mut inner);
        Self::set(&self.live, &*self.on_change, RunState::Paused, "");
    }

    /// Drops the runtime on a thread of its own (so the tray's thread never waits on it).
    fn stop_locked(&self, inner: &mut Inner) {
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
    use std::sync::atomic::AtomicBool;

    /// A runner that holds `token` (so a dropped task shows) and, when given a flag, `companion.lock`
    /// (raising the flag once it has it), and never ends. The test must not probe the lock with
    /// `lock_is_held` while the runner may be taking it: a probe holds the lock for an instant, and
    /// the runner's `acquire` would find it taken. It waits for the flag instead.
    fn forever(token: Arc<()>, holding: Option<Arc<AtomicBool>>) -> Runner {
        Arc::new(move |dir, _cfg| {
            let token = token.clone();
            let holding = holding.clone();
            Box::pin(async move {
                let _token = token;
                let _lock = holding.map(|flag| {
                    let lock = InstanceLock::acquire(&dir.join(LOCK_NAME))
                        .unwrap()
                        .expect("free to take");
                    flag.store(true, Ordering::SeqCst);
                    lock
                });
                std::future::pending::<String>().await
            })
        })
    }

    fn companion(dir: &Path, runner: Runner) -> (Arc<Companion>, Arc<Mutex<Vec<RunState>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        (
            Companion::new(dir, runner, move |s| log.lock().unwrap().push(s)),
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
        let holding = Arc::new(AtomicBool::new(false));
        let (c, seen) = companion(dir.path(), forever(token.clone(), Some(holding.clone())));
        assert_eq!(c.live().state, RunState::Paused, "not started until asked");
        c.start();
        assert_eq!(c.live().state, RunState::Running);
        wait_until("the runner has the lock", || holding.load(Ordering::SeqCst));
        assert!(lock_is_held(dir.path()));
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

        holding.store(false, Ordering::SeqCst);
        c.start(); // waits for the wind-down, then runs again
        assert_eq!(c.live().state, RunState::Running);
        wait_until("running again", || holding.load(Ordering::SeqCst));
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
    fn another_companions_lock_blocks_the_start_and_resume_retries() {
        let dir = tempfile::tempdir().unwrap();
        let started = Arc::new(AtomicBool::new(false));
        let flag = started.clone();
        let runner: Runner = Arc::new(move |_, _| {
            let flag = flag.clone();
            Box::pin(async move {
                flag.store(true, Ordering::SeqCst);
                std::future::pending::<String>().await
            })
        });
        let (c, _) = companion(dir.path(), runner);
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
        wait_until("the runner ran", || started.load(Ordering::SeqCst));
        c.shutdown();
    }

    #[test]
    fn a_runner_that_ends_is_reported_as_stopped_and_a_bad_config_never_starts() {
        let dir = tempfile::tempdir().unwrap();
        let runner: Runner = Arc::new(|_, _| Box::pin(async { "it ended".to_string() }));
        let (c, _) = companion(dir.path(), runner);
        c.start();
        wait_until("stopped", || c.live().state == RunState::Stopped);
        assert_eq!(c.live().detail, "it ended");
        c.shutdown();

        std::fs::write(dir.path().join("config.toml"), "[board\n").unwrap();
        let (c, _) = companion(dir.path(), forever(Arc::new(()), None));
        c.start();
        assert_eq!(c.live().state, RunState::Stopped);
        assert!(
            c.live().detail.contains("not valid TOML"),
            "{}",
            c.live().detail
        );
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
