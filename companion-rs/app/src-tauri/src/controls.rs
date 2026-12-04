//! The real `commands::Controls`: the companion's lifecycle and the Run-key autostart.

use std::path::PathBuf;
use std::sync::Arc;

use bureau_core::status::{Live, RunState};

use crate::autostart::Autostart;
use crate::commands::Controls;
use crate::lifecycle::Companion;

pub struct AppControls {
    pub companion: Arc<Companion>,
    pub autostart: Autostart,
    pub exe: PathBuf,
}

impl Controls for AppControls {
    fn live(&self) -> Live {
        self.companion.live()
    }

    fn restart_if_running(&self) {
        if self.companion.live().state != RunState::Paused {
            self.companion.start();
        }
    }

    fn autostart_enabled(&self) -> bool {
        self.autostart.is_enabled()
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
    use serde_json::json;
    use std::path::Path;
    use std::sync::Mutex;

    fn ctx(dir: &Path, tag: &str) -> (Ctx<MemoryStore>, Arc<AppControls>) {
        let runner: Runner = Arc::new(|_, _| Box::pin(std::future::pending::<String>()));
        let controls = Arc::new(AppControls {
            companion: Companion::new(dir, runner, |_| {}),
            autostart: Autostart::at(&format!(
                r"Software\BureauTest\ctl-{tag}-{}",
                std::process::id()
            )),
            exe: PathBuf::from(r"C:\x\Bureau.exe"),
        });
        assert!(
            controls
                .autostart
                .key()
                .starts_with(r"Software\BureauTest\")
        );
        let ctx = Ctx {
            dir: dir.to_path_buf(),
            version: "0.3.0",
            keyring: Keyring::new(
                MemoryStore::default(),
                bureau_core::secrets::KEYRING_SERVICE,
            ),
            controls: controls.clone(),
            update: Mutex::new(bureau_core::status::UpdateView::unknown()),
            paired: Box::new(|_| false),
        };
        (ctx, controls)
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
        assert!(!controls.autostart.is_enabled());
        cleanup(&controls);
    }

    #[test]
    fn a_changed_setting_restarts_a_running_companion_but_not_a_paused_one() {
        let dir = tempfile::tempdir().unwrap();
        let (c, controls) = ctx(dir.path(), "restart");
        c.set_setting("board.host", &json!("desk.local")).unwrap();
        assert_eq!(
            controls.companion.live().state,
            RunState::Paused,
            "paused stays paused"
        );
        controls.companion.start();
        assert_eq!(controls.companion.live().state, RunState::Running);
        c.set_setting("board.host", &json!("desk2.local")).unwrap();
        assert_eq!(controls.companion.live().state, RunState::Running);
        controls.companion.shutdown();
        cleanup(&controls);
    }
}
