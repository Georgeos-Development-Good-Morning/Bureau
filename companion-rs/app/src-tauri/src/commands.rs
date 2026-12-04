//! The commands the settings window may call (stage E2): a fixed list of five, listed in
//! `build.rs` and granted in `capabilities/settings.json`.
//!
//! The web view is the least trusted part of the app. So:
//! * a setting is changed only if it is in `bureau_core::settings::SETTINGS`, and its value is
//!   checked there, in plain functions that are tested on Linux;
//! * secrets go in through `set_secret` and are never read back: no command returns one, and
//!   every reply is one of the sealed `bureau_core::status::Reply` types (tests/replies.rs
//!   reads this file and checks each signature);
//! * a command can only name things (a setting's key, a secret's name); nothing it is given is
//!   run, opened or fetched.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bureau_core::config;
use bureau_core::credentials;
use bureau_core::keyring::{CredentialStore, Keyring};
use bureau_core::keyring_windows::WinCredStore;
use bureau_core::settings::{self, Place, Redacted, SettingsView};
use bureau_core::status::{self, DONE, Done, Live, Reply, StatusInput, StatusView, UpdateView};
use serde_json::Value;
use tauri::State;

use crate::update_check;

/// What the commands need from the running app, behind a trait so the logic here is tested
/// without a companion, a registry or a window (`controls.rs` is the real one).
pub trait Controls: Send + Sync {
    fn live(&self) -> Live;
    /// Runs the companion again so a change takes effect (nothing if it is paused).
    fn restart_if_running(&self);
    fn autostart_enabled(&self) -> bool;
    fn set_autostart(&self, on: bool) -> std::io::Result<()>;
}

/// Everything a command needs, injectable so the logic runs in tests with a temporary folder,
/// an in-memory keychain and a test registry key.
pub struct Ctx<S: CredentialStore> {
    pub dir: PathBuf,
    pub version: &'static str,
    pub keyring: Keyring<S>,
    pub controls: Arc<dyn Controls>,
    pub update: Mutex<UpdateView>,
    /// Whether a board token and its certificate are saved (the real one reads the keychain).
    pub paired: Box<dyn Fn(&std::path::Path) -> bool + Send + Sync>,
}

pub fn real_paired(dir: &std::path::Path) -> bool {
    credentials::load(dir).is_ok()
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

impl<S: CredentialStore> Ctx<S> {
    pub fn status(&self) -> StatusView {
        let live = self.controls.live();
        let host = config::load(&self.dir)
            .map(|c| c.board.host)
            .unwrap_or_default();
        let update = self
            .update
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        status::status(StatusInput {
            version: self.version,
            state: live.state,
            detail: &live.detail,
            paired: (self.paired)(&self.dir),
            board_host: &host,
            dir: &self.dir,
            now: now(),
            update,
        })
    }

    pub fn settings(&self) -> Result<SettingsView, String> {
        let cfg = config::load(&self.dir).map_err(|e| e.to_string())?;
        Ok(SettingsView::new(&cfg, self.controls.autostart_enabled()))
    }

    pub fn set_setting(&self, key: &str, value: &Value) -> Result<Done, String> {
        let (setting, checked) = settings::validate(key, value).map_err(|e| e.to_string())?;
        match setting.place {
            Place::Autostart => {
                let on = matches!(checked, settings::Checked::Bool(true));
                self.controls
                    .set_autostart(on)
                    .map_err(|e| format!("couldn't change the start-with-Windows setting: {e}"))?;
            }
            Place::Config { .. } => {
                settings::write_config(&self.dir, setting, &checked).map_err(|e| e.to_string())?;
                self.controls.restart_if_running();
            }
        }
        Ok(DONE)
    }

    /// Write-only: the value goes to the keychain and the reply says only that it did.
    pub fn set_secret(&self, name: &str, value: &Redacted<String>) -> Result<Done, String> {
        settings::save_secret(&self.keyring, name, value).map_err(|e| e.to_string())?;
        self.controls.restart_if_running();
        Ok(DONE)
    }

    pub async fn check_update_now(&self) -> UpdateView {
        let view = update_check::check_for_update(&self.dir, self.version).await;
        *self.update.lock().unwrap_or_else(|e| e.into_inner()) = view.clone();
        view
    }
}

pub type Shared = Arc<Ctx<WinCredStore>>;

/// Every reply goes through here: only the sealed reply types compile.
fn reply<T: Reply>(value: T) -> Result<T, String> {
    Ok(value)
}

/// Blocking work (config and keychain reads, the restart) off the async threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|_| "the command was interrupted".to_string())
}

#[tauri::command]
pub async fn get_status(ctx: State<'_, Shared>) -> Result<StatusView, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.status()).await?)
}

#[tauri::command]
pub async fn get_settings(ctx: State<'_, Shared>) -> Result<SettingsView, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.settings()).await??)
}

#[tauri::command]
pub async fn set_setting(
    ctx: State<'_, Shared>,
    key: String,
    value: Value,
) -> Result<Done, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.set_setting(&key, &value)).await??)
}

#[tauri::command]
pub async fn check_update_now(ctx: State<'_, Shared>) -> Result<UpdateView, String> {
    reply(ctx.check_update_now().await)
}

#[tauri::command]
pub async fn set_secret(
    ctx: State<'_, Shared>,
    name: String,
    value: Redacted<String>,
) -> Result<Done, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.set_secret(&name, &value)).await??)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bureau_core::keyring::MemoryStore;
    use bureau_core::status::RunState;
    use serde_json::json;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    const SENTINEL: &str = "SENTINEL-KEY-4c1d";

    #[derive(Default)]
    struct Fake {
        restarts: AtomicU32,
        autostart: AtomicBool,
    }

    impl Controls for Fake {
        fn live(&self) -> Live {
            Live {
                state: RunState::Running,
                detail: String::new(),
            }
        }
        fn restart_if_running(&self) {
            self.restarts.fetch_add(1, Ordering::SeqCst);
        }
        fn autostart_enabled(&self) -> bool {
            self.autostart.load(Ordering::SeqCst)
        }
        fn set_autostart(&self, on: bool) -> std::io::Result<()> {
            self.autostart.store(on, Ordering::SeqCst);
            Ok(())
        }
    }

    fn ctx(dir: &Path) -> (Ctx<MemoryStore>, Arc<Fake>) {
        let fake = Arc::new(Fake::default());
        let ctx = Ctx {
            dir: dir.to_path_buf(),
            version: "0.3.0",
            keyring: Keyring::new(
                MemoryStore::default(),
                bureau_core::secrets::KEYRING_SERVICE,
            ),
            controls: fake.clone(),
            update: Mutex::new(UpdateView::unknown()),
            paired: Box::new(|_| false),
        };
        (ctx, fake)
    }

    #[test]
    fn set_setting_edits_only_the_listed_keys_and_keeps_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = "# mine\n[board]\nhost = \"1.2.3.4\" # desk\n\n[[shortcuts]]\nid = \"a\"\n";
        std::fs::write(dir.path().join("config.toml"), file).unwrap();
        let (c, fake) = ctx(dir.path());
        assert_eq!(c.set_setting("board.host", &json!("5.6.7.8")), Ok(DONE));
        assert_eq!(
            fake.restarts.load(Ordering::SeqCst),
            1,
            "a change takes effect"
        );
        let text = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert_eq!(text, file.replace("1.2.3.4", "5.6.7.8"));
        for (key, v) in [
            ("shortcuts", json!([])),
            ("updates.repo", json!("a/b")),
            ("board.tls_port", json!(0)),
        ] {
            assert!(c.set_setting(key, &v).is_err(), "{key}");
        }
        assert_eq!(
            fake.restarts.load(Ordering::SeqCst),
            1,
            "a refusal changes nothing"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            text
        );
        assert_eq!(c.settings().unwrap().0["board.host"], "5.6.7.8");
    }

    #[test]
    fn autostart_goes_to_the_app_and_never_into_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (c, fake) = ctx(dir.path());
        assert_eq!(c.settings().unwrap().0["app.autostart"], false);
        c.set_setting("app.autostart", &json!(true)).unwrap();
        assert!(fake.autostart.load(Ordering::SeqCst));
        assert_eq!(c.settings().unwrap().0["app.autostart"], true);
        c.set_setting("app.autostart", &json!(false)).unwrap();
        assert!(!fake.autostart.load(Ordering::SeqCst));
        assert!(c.set_setting("app.autostart", &json!("yes")).is_err());
        assert!(
            !dir.path().join("config.toml").exists(),
            "autostart is not in the file"
        );
        assert_eq!(fake.restarts.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn secrets_go_in_and_nothing_comes_out() {
        let dir = tempfile::tempdir().unwrap();
        let (c, _) = ctx(dir.path());
        assert_eq!(
            c.set_secret("github", &Redacted::new(SENTINEL.into())),
            Ok(DONE)
        );
        assert_eq!(
            c.keyring.get("github-token").unwrap().as_deref(),
            Some(SENTINEL)
        );
        for bad in ["token", "nope"] {
            let e = c
                .set_secret(bad, &Redacted::new(SENTINEL.into()))
                .unwrap_err();
            assert!(!e.contains(SENTINEL), "{e}");
        }
        let e = c
            .set_secret("stm", &Redacted::new(format!("{SENTINEL} with a space")))
            .unwrap_err();
        assert!(!e.contains(SENTINEL), "{e}");
        // nothing a command returns holds it
        let replies = [
            serde_json::to_string(&c.status()).unwrap(),
            serde_json::to_string(&c.settings().unwrap()).unwrap(),
            serde_json::to_string(&DONE).unwrap(),
        ];
        for r in replies {
            assert!(!r.contains(SENTINEL), "{r}");
        }
    }
}
