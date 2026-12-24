//! The commands the settings window may call (stages E2 and E3): a fixed list, in `build.rs` and
//! granted in `capabilities/settings.json`.
//!
//! The web view is the least trusted part of the app. So:
//! * a setting is changed only if it is in `bureau_core::settings::SETTINGS`, and its value is
//!   checked there, in plain functions that are tested on Linux;
//! * secrets go in through `set_secret` and are never read back: no command returns one, and
//!   every reply is one of the sealed `bureau_core::status::Reply` types (tests/replies.rs
//!   reads this file and checks each signature);
//! * a command can only name things (a setting's key, a secret's name); nothing it is given is
//!   run, opened or fetched. The two that open something (`open_log_folder`,
//!   `open_config_file`) take no argument at all: the app picks the path from its own folder.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::config;
use bureau_core::config_view::ConfigView;
use bureau_core::keyring::CredentialStore;
use bureau_core::keyring_windows::WinCredStore;
use bureau_core::light_layout::{self, LayoutEdit, LayoutReview, NewGroup};
use bureau_core::link::BoardLink;
use bureau_core::secrets::Secrets;
use bureau_core::settings::{self, Place, Redacted, SettingError, SettingsView};
use bureau_core::standing::Standing;
use bureau_core::status::{
    self, DONE, Done, Live, Reply, StatusInput, StatusView, UpdateView, UsageView,
};
use bureau_core::telemetry::Snapshot;
use serde_json::Value;
use tauri::State;

use crate::expiring::Expiring;
use crate::update_check;

/// What the commands need from the running app, behind a trait so the logic here is tested
/// without a companion, a registry or a window (`controls.rs` is the real one).
pub trait Controls: Send + Sync {
    fn live(&self) -> Live;
    /// How the companion is doing, in words (the Runtime's, once it is running).
    fn standing(&self) -> Standing {
        let live = self.live();
        Standing::of_gate(live.state, &live.detail)
    }
    /// The board host the running companion reaches (None: not running; config.toml's is shown).
    fn board_host(&self) -> Option<String> {
        None
    }
    /// The running companion's session and feeds, for the Status page (none: empty).
    fn snapshot(&self) -> Snapshot {
        Snapshot::default()
    }
    /// What this process costs now (nothing known: `UsageView::default()`).
    fn usage(&self) -> UsageView {
        UsageView::default()
    }
    /// Pauses the companion (no session, no feeds, nothing polled) or starts it again.
    fn set_paused(&self, paused: bool);
    /// Opens `path` (which the caller built from the config folder) in the OS.
    fn open(&self, _what: Openable, _path: &Path) -> Result<(), String> {
        Err("this can't be opened here".into())
    }
    /// Runs the companion again so a change takes effect (nothing if it is paused).
    fn restart_if_running(&self);
    fn autostart_enabled(&self) -> bool;
    fn set_autostart(&self, on: bool) -> std::io::Result<()>;
}

/// The only things the window can have opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Openable {
    /// The config folder, where `bureau-tray.log` is.
    LogFolder,
    /// `config.toml`.
    ConfigFile,
}

/// Everything a command needs, injectable so the logic runs in tests with a temporary folder,
/// an in-memory keychain and a test registry key.
pub struct Ctx<S: CredentialStore> {
    dir: PathBuf,
    version: &'static str,
    /// Where the integrations' keys are read from and saved to (`secrets::system()` in the app).
    secrets: Secrets<S>,
    pub controls: Arc<dyn Controls>,
    update: Mutex<UpdateView>,
    paired: Paired,
    /// What `paired` said last: the keychain is not read at every status poll.
    paired_seen: Expiring<bool>,
    /// Held while the window changes config.toml, so two of its changes can't interleave their
    /// read-modify-write. Keychain writes go through `Secrets::save`, which has its own lock
    /// (in this process only: `bureau pair` in another process is not excluded).
    write_lock: Mutex<()>,
    /// One update check at a time, and not again right after one.
    update_gate: Gate,
    /// One pause or resume at a time, and not again within a second.
    pause_gate: Gate,
    /// Which secrets are saved, by name: `get_config` is not a keychain read each time (only a
    /// cache of `Secrets::saved`).
    secrets_seen: Expiring<Vec<(&'static str, bool)>>,
}

/// Whether a board token and its certificate are saved for this folder (the real one,
/// `real_paired`, reads the keychain).
pub type Paired = Box<dyn Fn(&Path) -> bool + Send + Sync>;

/// How long what the keychain said is trusted: whether the board is paired and which secrets are
/// saved. A secret saved here asks again at once; a pairing done with the command line shows up
/// within this.
const KEYCHAIN_FRESH: Duration = Duration::from_secs(30);
/// The least time between two pauses or resumes.
const PAUSE_MIN_INTERVAL: Duration = Duration::from_secs(1);
/// The least time between two update checks.
const UPDATE_MIN_INTERVAL: Duration = Duration::from_secs(30);

/// Single-flight and a minimum interval for an action that costs a network call.
struct Gate {
    min: Duration,
    state: Mutex<(bool, Option<Instant>)>,
}

impl Gate {
    fn new(min: Duration) -> Self {
        Self {
            min,
            state: Mutex::new((false, None)),
        }
    }

    /// Some if the action may start now: it is then running until the guard is dropped, however
    /// the caller ends (an early return, a panic, a cancelled future).
    fn enter(&self, now: Instant) -> Option<GateGuard<'_>> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let too_soon =
            s.1.is_some_and(|t| now.saturating_duration_since(t) < self.min);
        if s.0 || too_soon {
            return None;
        }
        s.0 = true;
        Some(GateGuard(self))
    }

    fn leave(&self, now: Instant) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *s = (false, Some(now));
    }
}

/// The action `Gate::enter` let in is running while this lives; dropping it ends the action
/// (and starts the gate's minimum interval).
struct GateGuard<'a>(&'a Gate);

impl Drop for GateGuard<'_> {
    fn drop(&mut self) {
        self.0.leave(Instant::now());
    }
}

/// Whether the Board link has credentials to sign in with (the board of config.toml; the
/// defaults when it can't be read).
pub fn real_paired(dir: &Path) -> bool {
    let board = config::load(dir).map(|c| c.board).unwrap_or_default();
    BoardLink::new(dir, &board).is_paired()
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

impl<S: CredentialStore> Ctx<S> {
    /// For the companion whose config is in `dir`, with nothing asked of the keychain yet.
    pub fn new(
        dir: &Path,
        version: &'static str,
        secrets: Secrets<S>,
        controls: Arc<dyn Controls>,
        paired: Paired,
    ) -> Self {
        Self {
            dir: dir.to_path_buf(),
            version,
            secrets,
            controls,
            update: Mutex::new(UpdateView::unknown()),
            paired,
            paired_seen: Expiring::new(KEYCHAIN_FRESH),
            write_lock: Mutex::new(()),
            update_gate: Gate::new(UPDATE_MIN_INTERVAL),
            pause_gate: Gate::new(PAUSE_MIN_INTERVAL),
            secrets_seen: Expiring::new(KEYCHAIN_FRESH),
        }
    }

    pub fn status(&self) -> StatusView {
        let live = self.controls.live();
        // The running companion's own host: config.toml may have changed since it started.
        let host = self.controls.board_host().unwrap_or_else(|| {
            config::load(&self.dir)
                .map(|c| c.board.host)
                .unwrap_or_default()
        });
        let update = self
            .update
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        status::status(StatusInput {
            version: self.version,
            state: live.state,
            detail: &live.detail,
            standing: self.controls.standing(),
            paired: self.paired_cached(),
            board_host: &host,
            dir: &self.dir,
            now: now(),
            update,
            live: self.controls.snapshot(),
            usage: self.controls.usage(),
        })
    }

    /// What config.toml and the keychain say, read-only (never a value of a secret).
    pub fn config_view(&self) -> Result<ConfigView, String> {
        let cfg = config::load(&self.dir).map_err(|e| e.to_string())?;
        let saved = self.secrets_saved();
        Ok(ConfigView::new(&cfg, &|name| {
            saved.iter().any(|(n, s)| *n == name && *s)
        }))
    }

    /// Whether each secret is saved, from the keychain at most every `KEYCHAIN_FRESH`.
    fn secrets_saved(&self) -> Vec<(&'static str, bool)> {
        self.secrets_seen.get(Instant::now(), || {
            settings::secret_names()
                .filter_map(bureau_core::secrets::by_name)
                .map(|s| (s.name, self.secrets.saved(s)))
                .collect()
        })
    }

    /// Pauses or resumes. Nothing happens if the companion is already as asked, or if a pause
    /// or resume ran within the last second (a double click, a script in the page).
    pub fn set_paused(&self, paused: bool) -> Done {
        let state = self.controls.live().state;
        let already = if paused {
            state == status::RunState::Paused
        } else {
            state == status::RunState::Running
        };
        if already {
            return DONE;
        }
        let Some(_running) = self.pause_gate.enter(Instant::now()) else {
            return DONE;
        };
        self.controls.set_paused(paused);
        DONE
    }

    /// The tray menu's Pause/Resume: pauses a running companion, starts any other. Goes through
    /// `set_paused`, so the same gate applies as to the window's button. Blocks (a resume joins
    /// the old runtime): call it off the UI thread.
    pub fn toggle_paused(&self) -> Done {
        let running = self.controls.live().state == status::RunState::Running;
        self.set_paused(running)
    }

    /// Looks again for lights by running the companion again (a new session scans).
    pub fn rescan_lights(&self) -> Done {
        self.controls.restart_if_running();
        DONE
    }

    pub fn open(&self, what: Openable) -> Result<Done, String> {
        let path = match what {
            Openable::LogFolder => self.dir.clone(),
            Openable::ConfigFile => self.dir.join(config::CONFIG_FILE),
        };
        if what == Openable::ConfigFile && !path.exists() {
            return Err("there is no config.toml yet: change a setting here to create it".into());
        }
        self.controls.open(what, &path)?;
        Ok(DONE)
    }

    fn paired_cached(&self) -> bool {
        self.paired_seen
            .get(Instant::now(), || (self.paired)(&self.dir))
    }

    pub fn settings(&self) -> Result<SettingsView, String> {
        let cfg = config::load(&self.dir).map_err(|e| e.to_string())?;
        Ok(SettingsView::new(&cfg, self.controls.autostart_enabled()))
    }

    pub fn set_setting(&self, key: &str, value: &Value) -> Result<Done, String> {
        let changes = settings::validate_change(key, value).map_err(|e| e.to_string())?;
        if let [(setting, checked)] = changes.as_slice()
            && setting.place == Place::Autostart
        {
            let on = *checked == settings::Checked::Bool(true);
            self.controls
                .set_autostart(on)
                .map_err(|e| format!("couldn't change the start-with-Windows setting: {e}"))?;
            return Ok(DONE);
        }
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        settings::write_config(&self.dir, &changes).map_err(|e| e.to_string())?;
        self.controls.restart_if_running();
        Ok(DONE)
    }

    /// What the Lights page's draft comes to over config.toml as it is now (`light_layout::review`):
    /// read only, nothing is written.
    pub fn review_light_layout(
        &self,
        edit: &LayoutEdit,
        new_group: Option<&NewGroup>,
        base: Option<&str>,
    ) -> Result<LayoutReview, String> {
        let path = light_layout::config_path(&self.dir);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("couldn't read config.toml: {e}")),
        };
        light_layout::review(&text, edit, new_group, base)
    }

    /// Replaces the lights' groups, order and hidden list (what the Lights page sends). The
    /// refusal text names the entry at fault and nothing has been written.
    ///
    /// `base` is the fingerprint of the layout the window started from (`LayoutView`). If the
    /// file's layout is not that any more (edited by hand, or an entry hidden on the board)
    /// nothing is written.
    pub fn set_light_layout(&self, edit: &LayoutEdit, base: Option<&str>) -> Result<Done, String> {
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        settings::set_light_layout(&self.dir, edit, base).map_err(|e| match e {
            SettingError::StaleLayout => light_layout::STALE_NOTE.into(),
            e => e.to_string(),
        })?;
        self.controls.restart_if_running();
        Ok(DONE)
    }

    /// Write-only: the value goes to the keychain and the reply says only that it did.
    pub fn set_secret(&self, name: &str, value: &Redacted<String>) -> Result<Done, String> {
        settings::save_secret(&self.secrets, name, value).map_err(|e| e.to_string())?;
        self.paired_seen.forget();
        self.secrets_seen.forget();
        self.controls.restart_if_running();
        Ok(DONE)
    }

    /// Checks for a newer installer. While a check runs, or within `UPDATE_MIN_INTERVAL` of the
    /// last one, the last result is returned and nothing is fetched.
    pub async fn check_update_now(&self) -> UpdateView {
        let Some(_checking) = self.update_gate.enter(Instant::now()) else {
            return self
                .update
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
        };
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
pub async fn get_config(ctx: State<'_, Shared>) -> Result<ConfigView, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.config_view()).await??)
}

#[tauri::command]
pub async fn set_paused(ctx: State<'_, Shared>, paused: bool) -> Result<Done, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.set_paused(paused)).await?)
}

#[tauri::command]
pub async fn rescan_lights(ctx: State<'_, Shared>) -> Result<Done, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.rescan_lights()).await?)
}

#[tauri::command]
pub async fn open_log_folder(ctx: State<'_, Shared>) -> Result<Done, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.open(Openable::LogFolder)).await??)
}

#[tauri::command]
pub async fn open_config_file(ctx: State<'_, Shared>) -> Result<Done, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.open(Openable::ConfigFile)).await??)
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
pub async fn set_light_layout(
    ctx: State<'_, Shared>,
    layout: LayoutEdit,
    base: Option<String>,
) -> Result<Done, String> {
    let ctx = ctx.inner().clone();
    reply(blocking(move || ctx.set_light_layout(&layout, base.as_deref())).await??)
}

#[tauri::command]
pub async fn review_light_layout(
    ctx: State<'_, Shared>,
    layout: LayoutEdit,
    new_group: Option<NewGroup>,
    base: Option<String>,
) -> Result<LayoutReview, String> {
    let ctx = ctx.inner().clone();
    reply(
        blocking(move || ctx.review_light_layout(&layout, new_group.as_ref(), base.as_deref()))
            .await??,
    )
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
        paused: AtomicBool,
        pause_calls: AtomicU32,
        opened: Mutex<Vec<(Openable, PathBuf)>>,
    }

    impl Controls for Fake {
        fn live(&self) -> Live {
            Live {
                state: if self.paused.load(Ordering::SeqCst) {
                    RunState::Paused
                } else {
                    RunState::Running
                },
                detail: String::new(),
            }
        }
        fn restart_if_running(&self) {
            self.restarts.fetch_add(1, Ordering::SeqCst);
        }
        fn set_paused(&self, paused: bool) {
            self.paused.store(paused, Ordering::SeqCst);
            self.pause_calls.fetch_add(1, Ordering::SeqCst);
        }
        fn open(&self, what: Openable, path: &Path) -> Result<(), String> {
            self.opened.lock().unwrap().push((what, path.to_path_buf()));
            Ok(())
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
        let mut ctx = Ctx::new(
            dir,
            "0.3.0",
            // never the real environment: a test machine's $BUREAU_GITHUB_TOKEN must not count
            Secrets::new(
                Some(bureau_core::keyring::Keyring::new(
                    MemoryStore::default(),
                    bureau_core::secrets::KEYRING_SERVICE,
                )),
                |_| None,
            ),
            fake.clone(),
            Box::new(|_| false),
        );
        // A test pauses and resumes at once; the ones about the interval set their own.
        ctx.pause_gate = Gate::new(Duration::ZERO);
        (ctx, fake)
    }

    #[test]
    fn the_gate_allows_one_run_at_a_time_and_not_again_too_soon() {
        let g = Gate::new(Duration::from_secs(30));
        let t0 = Instant::now();
        let running = g.enter(t0);
        assert!(running.is_some());
        assert!(g.enter(t0).is_none(), "already running");
        drop(running); // leaves at the real now, which is >= t0
        let left = Instant::now();
        assert!(
            g.enter(left + Duration::from_secs(29)).is_none(),
            "too soon"
        );
        assert!(g.enter(left + Duration::from_secs(31)).is_some());
    }

    #[test]
    fn a_gate_left_by_a_panic_lets_the_next_run_in() {
        let g = Gate::new(Duration::ZERO);
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _running = g.enter(Instant::now()).unwrap();
            panic!("the action failed");
        }));
        assert!(caught.is_err());
        assert!(g.enter(Instant::now()).is_some(), "the gate was left");
    }

    #[test]
    fn the_tray_toggle_pauses_and_resumes_through_the_same_gate() {
        let dir = tempfile::tempdir().unwrap();
        let (mut c, fake) = ctx(dir.path());
        c.toggle_paused();
        assert!(
            fake.paused.load(Ordering::SeqCst),
            "running: the menu pauses"
        );
        c.toggle_paused();
        assert!(
            !fake.paused.load(Ordering::SeqCst),
            "paused: the menu resumes"
        );
        c.pause_gate = Gate::new(Duration::from_secs(60));
        c.toggle_paused();
        c.toggle_paused(); // within the gate's interval: ignored, as from the window
        assert!(fake.paused.load(Ordering::SeqCst));
        assert_eq!(fake.pause_calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn paired_is_read_once_and_again_after_a_secret_or_when_stale() {
        use std::sync::atomic::AtomicUsize;
        let dir = tempfile::tempdir().unwrap();
        let (mut c, _) = ctx(dir.path());
        let reads = Arc::new(AtomicUsize::new(0));
        let r = reads.clone();
        c.paired = Box::new(move |_| {
            r.fetch_add(1, Ordering::SeqCst);
            true
        });
        for _ in 0..5 {
            assert!(c.status().paired);
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        c.set_secret("github", &Redacted::new(SENTINEL.into()))
            .unwrap();
        c.status();
        assert_eq!(reads.load(Ordering::SeqCst), 2, "a write refreshes it");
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
    fn the_board_page_saves_host_and_port_in_one_change() {
        let dir = tempfile::tempdir().unwrap();
        let file = "[board]\nhost = \"1.2.3.4\"\ntls_port = 443\n";
        std::fs::write(dir.path().join("config.toml"), file).unwrap();
        let (c, fake) = ctx(dir.path());
        let bad = json!({"host": "5.6.7.8", "tls_port": 0});
        assert!(c.set_setting("board", &bad).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            file
        );
        assert_eq!(fake.restarts.load(Ordering::SeqCst), 0);
        let good = json!({"host": "5.6.7.8", "tls_port": 444});
        assert_eq!(c.set_setting("board", &good), Ok(DONE));
        assert_eq!(fake.restarts.load(Ordering::SeqCst), 1, "one restart");
        let s = c.settings().unwrap().0;
        assert_eq!(
            (&s["board.host"], &s["board.tls_port"]),
            (&json!("5.6.7.8"), &json!(444))
        );
    }

    #[test]
    fn set_light_layout_writes_the_file_and_restarts_and_a_refusal_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = "# mine
[[lights]]
id = \"a\"
name = \"A\"
kind = \"govee\"
[[lights]]
id = \"b\"
name = \"B\"
kind = \"govee\"
";
        std::fs::write(dir.path().join("config.toml"), file).unwrap();
        let (c, fake) = ctx(dir.path());
        let group = |members: &[&str]| bureau_core::light_layout::LightGroup {
            id: "pair".into(),
            name: "Pair".into(),
            members: members.iter().map(|m| m.to_string()).collect(),
        };
        let edit = LayoutEdit {
            groups: vec![group(&["a", "b"])],
            order: vec!["pair".into()],
            hidden: vec![],
        };
        assert_eq!(c.set_light_layout(&edit, None), Ok(DONE));
        assert_eq!(fake.restarts.load(Ordering::SeqCst), 1);
        let text = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(
            text.starts_with("# mine") && text.contains("light_groups"),
            "{text}"
        );
        let view = c.config_view().unwrap().layout;
        assert_eq!(view.entries.len(), 1);
        assert_eq!(view.entries[0].id, "pair");
        // a member that is not a light: refused with the entry named, file and runner untouched
        let bad = LayoutEdit {
            groups: vec![group(&["a", "zz"])],
            ..LayoutEdit::default()
        };
        let err = c.set_light_layout(&bad, None).unwrap_err();
        assert!(err.contains("zz"), "{err}");
        assert_eq!(fake.restarts.load(Ordering::SeqCst), 1);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            text
        );
    }

    #[test]
    fn a_review_reads_the_file_as_it_is_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (c, fake) = ctx(dir.path());
        let none = c
            .review_light_layout(&LayoutEdit::default(), None, None)
            .unwrap();
        assert!(none.entries.is_empty(), "no config.toml: no lights");
        let file = "[[lights]]\nid = \"a\"\nname = \"A\"\nkind = \"govee\"\n";
        std::fs::write(dir.path().join("config.toml"), file).unwrap();
        let base = c.config_view().unwrap().layout.fingerprint;
        let hide = LayoutEdit {
            hidden: vec!["a".into()],
            ..LayoutEdit::default()
        };
        let r = c.review_light_layout(&hide, None, Some(&base)).unwrap();
        assert!(r.entries[0].hidden && !r.entries[0].on_board && r.stale.is_none());
        let r = c.review_light_layout(&hide, None, Some("other")).unwrap();
        assert_eq!(r.stale.as_deref(), Some(light_layout::STALE_NOTE));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            file
        );
        assert_eq!(fake.restarts.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_save_from_a_stale_layout_is_refused_and_one_from_the_current_layout_goes_through() {
        let dir = tempfile::tempdir().unwrap();
        let file = "[[lights]]\nid = \"a\"\nname = \"A\"\nkind = \"govee\"\n[[lights]]\nid = \"b\"\nname = \"B\"\nkind = \"govee\"\n";
        std::fs::write(dir.path().join("config.toml"), file).unwrap();
        let (c, fake) = ctx(dir.path());
        let base = c.config_view().unwrap().layout.fingerprint;
        let hide = |ids: &[&str]| LayoutEdit {
            hidden: ids.iter().map(|m| m.to_string()).collect(),
            ..LayoutEdit::default()
        };
        // someone hides b by hand after the window loaded
        std::fs::write(
            dir.path().join("config.toml"),
            format!("{file}[light_board]\nhidden = [\"b\"]\n"),
        )
        .unwrap();
        let before = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        let err = c.set_light_layout(&hide(&["a"]), Some(&base)).unwrap_err();
        assert!(err.contains("changed"), "{err}");
        assert_eq!(fake.restarts.load(Ordering::SeqCst), 0);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            before
        );
        // with the fingerprint of what is there now it goes through
        let now = c.config_view().unwrap().layout.fingerprint;
        assert_ne!(now, base);
        assert_eq!(c.set_light_layout(&hide(&["a"]), Some(&now)), Ok(DONE));
        assert_eq!(fake.restarts.load(Ordering::SeqCst), 1);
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
    fn the_window_can_have_only_the_log_folder_and_the_config_file_opened() {
        let dir = tempfile::tempdir().unwrap();
        let (c, fake) = ctx(dir.path());
        assert_eq!(c.open(Openable::LogFolder), Ok(DONE));
        assert!(
            c.open(Openable::ConfigFile).is_err(),
            "no file to open yet, and it is not created by asking"
        );
        assert!(!dir.path().join("config.toml").exists());
        std::fs::write(dir.path().join("config.toml"), "").unwrap();
        assert_eq!(c.open(Openable::ConfigFile), Ok(DONE));
        assert_eq!(
            *fake.opened.lock().unwrap(),
            [
                (Openable::LogFolder, dir.path().to_path_buf()),
                (Openable::ConfigFile, dir.path().join("config.toml")),
            ]
        );
    }

    #[test]
    fn pausing_when_paused_or_resuming_when_running_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (c, fake) = ctx(dir.path());
        c.set_paused(false);
        assert_eq!(
            fake.pause_calls.load(Ordering::SeqCst),
            0,
            "already running"
        );
        c.set_paused(true);
        c.set_paused(true);
        assert_eq!(fake.pause_calls.load(Ordering::SeqCst), 1, "already paused");
        c.set_paused(false);
        assert_eq!(fake.pause_calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn pause_and_resume_wait_a_second_between_them() {
        let dir = tempfile::tempdir().unwrap();
        let (mut c, fake) = ctx(dir.path());
        c.pause_gate = Gate::new(Duration::from_secs(60));
        c.set_paused(true);
        c.set_paused(false); // too soon: ignored
        assert!(fake.paused.load(Ordering::SeqCst));
        assert_eq!(fake.pause_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_keychain_is_asked_about_saved_secrets_only_now_and_then() {
        let dir = tempfile::tempdir().unwrap();
        let (c, _) = ctx(dir.path());
        let saved = |c: &Ctx<MemoryStore>| c.config_view().unwrap().secrets.iter().any(|s| s.saved);
        assert!(!saved(&c));
        // written behind the window's back: not seen until the cache is stale or a save happens
        c.secrets
            .keyring()
            .unwrap()
            .set("github-token", "x-value-1234")
            .unwrap();
        assert!(!saved(&c), "cached");
        c.set_secret("stm", &Redacted::new(SENTINEL.into()))
            .unwrap();
        let view = c.config_view().unwrap();
        for name in ["github", "stm"] {
            assert!(
                view.secrets.iter().any(|s| s.name == name && s.saved),
                "a save asks again about every secret: {name}"
            );
        }
    }

    #[test]
    fn pause_and_rescan_go_to_the_controls() {
        let dir = tempfile::tempdir().unwrap();
        let (c, fake) = ctx(dir.path());
        assert_eq!(c.set_paused(true), DONE);
        assert!(fake.paused.load(Ordering::SeqCst));
        c.set_paused(false);
        assert!(!fake.paused.load(Ordering::SeqCst));
        assert_eq!(c.rescan_lights(), DONE);
        assert_eq!(fake.restarts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_config_view_says_saved_or_not_set_and_never_the_value() {
        let dir = tempfile::tempdir().unwrap();
        let (c, _) = ctx(dir.path());
        let saved = |c: &Ctx<MemoryStore>, n: &str| {
            c.config_view()
                .unwrap()
                .secrets
                .iter()
                .find(|s| s.name == n)
                .unwrap()
                .saved
        };
        assert!(!saved(&c, "github"));
        c.set_secret("github", &Redacted::new(SENTINEL.into()))
            .unwrap();
        assert!(saved(&c, "github"));
        assert!(!saved(&c, "stm"));
        let json = serde_json::to_string(&c.config_view().unwrap()).unwrap();
        assert!(!json.contains(SENTINEL), "{json}");
    }

    #[test]
    fn github_repositories_are_set_through_the_allow_list() {
        let dir = tempfile::tempdir().unwrap();
        let (c, _) = ctx(dir.path());
        assert_eq!(
            c.set_setting("github.repos", &json!(["octo/cat", "a/b"])),
            Ok(DONE)
        );
        assert_eq!(c.config_view().unwrap().github.repos, ["octo/cat", "a/b"]);
        assert_eq!(
            c.settings().unwrap().0["github.repos"],
            json!(["octo/cat", "a/b"])
        );
        for bad in [json!("octo/cat"), json!(["../etc"]), json!(["a/b;x"])] {
            assert!(c.set_setting("github.repos", &bad).is_err(), "{bad}");
        }
        assert_eq!(c.config_view().unwrap().github.repos, ["octo/cat", "a/b"]);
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
            c.secrets
                .keyring()
                .unwrap()
                .get("github-token")
                .unwrap()
                .as_deref(),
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
            serde_json::to_string(&c.config_view().unwrap()).unwrap(),
            serde_json::to_string(&DONE).unwrap(),
        ];
        for r in replies {
            assert!(!r.contains(SENTINEL), "{r}");
        }
    }
}
