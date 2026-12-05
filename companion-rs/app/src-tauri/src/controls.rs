//! The real `commands::Controls`: the companion's lifecycle and the Run-key autostart.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bureau_core::status::{Live, RunState, UsageView};

use crate::autostart::Autostart;
use crate::commands::{Controls, Openable};
use crate::lifecycle::Companion;

/// How long after a change the companion is restarted: several changes in a row (a form with
/// many fields) cause one restart.
pub const RESTART_DELAY: Duration = Duration::from_secs(1);

/// Runs an action once, `delay` after the first request; requests made while one is waiting
/// are absorbed by it.
pub struct Debounce {
    pending: Arc<AtomicBool>,
    delay: Duration,
}

impl Debounce {
    pub fn new(delay: Duration) -> Self {
        Self {
            pending: Arc::new(AtomicBool::new(false)),
            delay,
        }
    }

    pub fn request(&self, action: impl FnOnce() + Send + 'static) {
        if self.pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let (pending, delay) = (self.pending.clone(), self.delay);
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            pending.store(false, Ordering::SeqCst);
            action();
        });
    }
}

pub struct AppControls {
    pub companion: Arc<Companion>,
    pub autostart: Autostart,
    pub exe: PathBuf,
    restart: Debounce,
    usage: crate::usage::Usage,
}

impl AppControls {
    pub fn new(companion: Arc<Companion>, autostart: Autostart, exe: PathBuf) -> Self {
        Self::with_delay(companion, autostart, exe, RESTART_DELAY)
    }

    pub fn with_delay(
        companion: Arc<Companion>,
        autostart: Autostart,
        exe: PathBuf,
        delay: Duration,
    ) -> Self {
        Self {
            companion,
            autostart,
            exe,
            restart: Debounce::new(delay),
            usage: crate::usage::Usage::new(),
        }
    }
}

impl Controls for AppControls {
    fn live(&self) -> Live {
        self.companion.live()
    }

    fn snapshot(&self) -> bureau_core::telemetry::Snapshot {
        self.companion.snapshot()
    }

    fn usage(&self) -> UsageView {
        self.usage.view()
    }

    fn set_paused(&self, paused: bool) {
        if paused {
            self.companion.pause();
        } else {
            self.companion.start();
        }
    }

    fn open(&self, what: Openable, path: &Path) -> Result<(), String> {
        let opened = match what {
            Openable::LogFolder => bureau_providers::open_folder(path),
            Openable::ConfigFile => bureau_providers::open_toml_file(path),
        };
        opened.map_err(|e| format!("couldn't open it: {e}"))
    }

    fn restart_if_running(&self) {
        let companion = self.companion.clone();
        self.restart.request(move || {
            if companion.live().state != RunState::Paused {
                companion.start();
            }
        });
    }

    fn autostart_enabled(&self) -> bool {
        self.autostart.is_enabled(&self.exe)
    }

    fn set_autostart(&self, on: bool) -> std::io::Result<()> {
        if on {
            self.autostart.enable(&self.exe)
        } else {
            self.autostart.disable()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Ctx;
    use crate::lifecycle::Runner;
    use bureau_core::keyring::{Keyring, MemoryStore};
    use bureau_core::secrets::Secrets;
    use serde_json::json;
    use std::path::Path;
    use std::sync::Mutex;

    fn ctx(dir: &Path, tag: &str) -> (Ctx<MemoryStore>, Arc<AppControls>) {
        let runner: Runner = Arc::new(|dir, _, cancel| {
            bureau_runtime::run_under_lock(&dir, cancel, |_, _, _, _| {
                std::future::pending::<bureau_runtime::Stopped>()
            })
        });
        let controls = Arc::new(AppControls::with_delay(
            Companion::new(dir, runner, |_| {}),
            Autostart::at(&format!(
                r"Software\BureauTest\ctl-{tag}-{}",
                std::process::id()
            )),
            PathBuf::from(r"C:\x\Bureau.exe"),
            Duration::from_millis(20),
        ));
        assert!(
            controls
                .autostart
                .key()
                .starts_with(r"Software\BureauTest\")
        );
        let ctx = Ctx {
            dir: dir.to_path_buf(),
            version: "0.3.0",
            secrets: Secrets::new(
                Some(Keyring::new(
                    MemoryStore::default(),
                    bureau_core::secrets::KEYRING_SERVICE,
                )),
                |_| None,
            ),
            controls: controls.clone(),
            update: Mutex::new(bureau_core::status::UpdateView::unknown()),
            paired: Box::new(|_| false),
            paired_seen: Mutex::new(None),
            write_lock: Mutex::new(()),
            update_gate: crate::commands::Gate::new(Duration::ZERO),
            pause_gate: crate::commands::Gate::new(Duration::ZERO),
            secrets_seen: Mutex::new(None),
        };
        (ctx, controls)
    }

    /// Waits until a debounced action has fired and finished. Without this the first change's
    /// restart can land in the middle of the next step: its `start()` reads config.toml while the
    /// test replaces it, and Windows refuses the replace ("Access is denied").
    fn settle(d: &Debounce) {
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while d.pending.load(Ordering::SeqCst) {
            assert!(std::time::Instant::now() < end, "the debounce never fired");
            std::thread::sleep(Duration::from_millis(5));
        }
        // `pending` drops just before the action runs; the action is a state read and a start.
        std::thread::sleep(Duration::from_millis(50));
    }

    fn cleanup(c: &AppControls) {
        let _ = c.autostart.disable();
        let _ = c.autostart.remove_key();
    }

    #[test]
    fn the_autostart_setting_writes_and_removes_the_run_value() {
        let dir = tempfile::tempdir().unwrap();
        let (c, controls) = ctx(dir.path(), "auto");
        assert_eq!(c.settings().unwrap().0["app.autostart"], false);
        c.set_setting("app.autostart", &json!(true)).unwrap();
        assert_eq!(
            controls.autostart.value().as_deref(),
            Some(r#""C:\x\Bureau.exe""#)
        );
        assert_eq!(c.settings().unwrap().0["app.autostart"], true);
        c.set_setting("app.autostart", &json!(false)).unwrap();
        assert!(!controls.autostart.is_enabled(&controls.exe));
        cleanup(&controls);
    }

    #[test]
    fn a_changed_setting_restarts_a_running_companion_but_not_a_paused_one() {
        let dir = tempfile::tempdir().unwrap();
        let (c, controls) = ctx(dir.path(), "restart");
        c.set_setting("board.host", &json!("desk.local")).unwrap();
        settle(&controls.restart);
        assert_eq!(
            controls.companion.live().state,
            RunState::Paused,
            "paused stays paused"
        );
        controls.companion.start();
        assert_eq!(controls.companion.live().state, RunState::Running);
        c.set_setting("board.host", &json!("desk2.local")).unwrap();
        assert_eq!(controls.companion.live().state, RunState::Running);
        settle(&controls.restart); // the debounced restart has run
        controls.companion.shutdown();
        cleanup(&controls);
    }

    #[test]
    fn changes_close_together_cause_one_restart() {
        use std::sync::atomic::AtomicU32;
        let d = Debounce::new(Duration::from_millis(50));
        let runs = Arc::new(AtomicU32::new(0));
        for _ in 0..5 {
            let r = runs.clone();
            d.request(move || {
                r.fetch_add(1, Ordering::SeqCst);
            });
        }
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        let r = runs.clone();
        d.request(move || {
            r.fetch_add(1, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            runs.load(Ordering::SeqCst),
            2,
            "a later change restarts again"
        );
    }
}
