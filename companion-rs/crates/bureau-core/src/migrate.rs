//! Moving from the Python companion's Inno Setup install to the Rust installer, and back.
//!
//! The installer runs `bureau-cli migrate --apply` before it copies any file. What it does, in
//! this order, and where it stops without having changed anything the user would miss:
//!
//! 1. Find the Inno install in the registry (its uninstall key). None: nothing to do.
//! 2. Close the Python tray (the caller's `AppStopper`: window title and process path).
//! 3. Copy the whole Python folder (and its Start menu folder) into `%LOCALAPPDATA%\Bureau\
//!    rollback\` with a manifest. If this fails, stop: nothing is uninstalled.
//! 4. Remember the config folder's file hashes. The config, the pinned certificate and the
//!    keychain are never written (there is no second copy of them either): the Rust companion
//!    reads them as they are, and the hashes show afterwards that nothing changed.
//! 5. Run the Inno uninstaller quietly (it leaves `%APPDATA%\bureau` alone), then put the
//!    autostart entry back (Inno's uninstaller removes it) if it was on.
//!
//! `rollback` undoes it from the copy; `cleanup` removes the copy after 24 hours or on request.
//! The tray app calls `cleanup` by itself when it starts and every few hours after, so the copy
//! (and the "Return to the Python version" Start menu entry) goes away without anyone asking.
//! The OS is behind three small traits so the logic runs in temp directories on Linux: a
//! registry, a window stopper and the uninstaller.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The Inno Setup `AppId` of `companion/release/bureau.iss`, as its uninstall key.
pub const INNO_UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{B7D2A9E4-5C1F-4A63-8E0B-3F6C9D14A7B2}_is1";
/// The Rust installer's own uninstall key (a plain name, never the Inno one).
pub const RUST_UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Bureau";
/// Where the Rust installer remembers its folder.
pub const RUST_INSTALL_KEY: &str = r"Software\Bureau";
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// The value both the Python and the Rust app use for "start when I sign in".
pub const RUN_VALUE: &str = "Bureau";
/// The AppUserModelID the Start menu shortcut carries, so toasts show under the app's name.
pub const APP_USER_MODEL_ID: &str = "dev.bureau.companion";
/// The title of the tray's hidden window (the Python app uses the same one).
pub const TRAY_WINDOW_TITLE: &str = "BureauCompanionTray";
/// The class of the Rust tray's hidden window.
pub const RUST_TRAY_CLASS: &str = "BureauCompanionTrayWindow";
/// How long the copy of the Python app is kept before `cleanup` will remove it without
/// `--force`. The tray app calls `cleanup` at start and every 6 hours (app `migration_cleanup`);
/// `bureau-cli migrate cleanup [--force]` does it by hand.
pub const SOAK_SECONDS: u64 = 24 * 60 * 60;
/// The Start menu entry that returns to the Python version; `cleanup` removes it with the copy.
pub const ROLLBACK_SHORTCUT: &str = "Return to the Python version.lnk";
/// What the Rust installer puts in the install folder (the rollback removes exactly these).
pub const RUST_FILES: [&str; 5] = [
    "Bureau.exe",
    "bureau-cli.exe",
    "WebView2Loader.dll",
    "installed.marker",
    "uninstall.exe",
];
/// The Rust installer's Start menu entries that the Python app did not have.
pub const RUST_ONLY_SHORTCUTS: [&str; 1] = [ROLLBACK_SHORTCUT];

const MANIFEST: &str = "rollback.json";
/// An earlier copy that was not of the app being migrated: this and a number, beside `rollback`.
const OLDER_COPY: &str = "rollback.older-";
const BUNDLE_APP: &str = "python";
const BUNDLE_MENU: &str = "startmenu";
/// The Start menu folder the Inno script's `{group}` is.
const MENU_GROUP: &str = "Bureau";
/// Config-folder entries never copied: a lock and logs are not settings.
const SKIP_IN_CONFIG: [&str; 1] = ["companion.lock"];

#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error("the Python Bureau is still running ({0}); close it and run the installer again")]
    AppRunning(String),
    #[error("couldn't keep a copy of the Python app, so nothing was removed: {0}")]
    BackupFailed(String),
    #[error(
        "the Python uninstaller failed ({0}); a whole copy of the app is in {1}; run this setup again to finish"
    )]
    UninstallFailed(String, PathBuf),
    #[error("no copy of the Python app to go back to")]
    NoRollbackCopy,
    #[error("the copy of the Python app is damaged ({0}); nothing was changed")]
    DamagedRollbackCopy(String),
    #[error("{0}")]
    Io(#[from] io::Error),
}

// ---- The OS behind small traits ------------------------------------------------------------

/// Per-user registry strings (HKCU). `values` lists the string values of a key.
pub trait Registry {
    fn read(&self, key: &str, name: &str) -> Option<String>;
    fn write(&mut self, key: &str, name: &str, value: &str) -> io::Result<()>;
    fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()>;
    fn delete_key(&mut self, key: &str) -> io::Result<()>;
    fn values(&self, key: &str) -> Vec<(String, String)>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum StopResult {
    /// It was running and has ended.
    Stopped,
    NotRunning,
    /// It was asked to close and didn't (or couldn't be asked): why.
    StillRunning(String),
}

/// Closes the tray of the app at `exe` (and only that exe: a window of the same title that
/// belongs to another program is never touched).
pub trait AppStopper {
    fn stop(&self, exe: &Path) -> StopResult;
}

/// Runs the Inno uninstaller and waits until it has finished. `Ok(exit code)`.
pub trait Uninstaller {
    fn run(&self, uninstaller: &Path) -> io::Result<i32>;
}

/// A registry in memory (tests, and `--dry-run`).
#[derive(Debug, Default, Clone)]
pub struct MemoryRegistry {
    pub keys: BTreeMap<String, BTreeMap<String, String>>,
}

impl Registry for MemoryRegistry {
    fn read(&self, key: &str, name: &str) -> Option<String> {
        self.keys.get(key)?.get(name).cloned()
    }
    fn write(&mut self, key: &str, name: &str, value: &str) -> io::Result<()> {
        self.keys
            .entry(key.into())
            .or_default()
            .insert(name.into(), value.into());
        Ok(())
    }
    fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
        if let Some(k) = self.keys.get_mut(key) {
            k.remove(name);
        }
        Ok(())
    }
    fn delete_key(&mut self, key: &str) -> io::Result<()> {
        self.keys.remove(key);
        Ok(())
    }
    fn values(&self, key: &str) -> Vec<(String, String)> {
        self.keys
            .get(key)
            .map(|k| k.iter().map(|(a, b)| (a.clone(), b.clone())).collect())
            .unwrap_or_default()
    }
}

// ---- Folders -------------------------------------------------------------------------------

/// The folders migration reads and writes. Real ones come from the environment; tests use
/// temp folders.
#[derive(Debug, Clone)]
pub struct Dirs {
    /// `%APPDATA%\bureau`: config.toml, pinned certificate. Never written.
    pub config: PathBuf,
    /// `%LOCALAPPDATA%\Bureau`: the rollback copy and the migration notes.
    pub data: PathBuf,
    /// `...\Start Menu\Programs`.
    pub start_menu: PathBuf,
}

impl Dirs {
    /// The real folders, each of them absolute (an empty or relative %APPDATA% would otherwise
    /// aim file operations at the current folder): `%APPDATA%\bureau`, `%LOCALAPPDATA%\Bureau`
    /// and the Start menu's Programs folder under `%APPDATA%`.
    pub fn from_environment() -> Result<Dirs, String> {
        let data = crate::private::updates_dir()
            .parent()
            .map(PathBuf::from)
            .unwrap_or_default();
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_default();
        Dirs {
            config: crate::paths::config_dir(),
            data,
            start_menu: appdata
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        }
        .checked()
    }

    /// `self` if every folder is an absolute local drive path, else what is wrong with which.
    pub fn checked(self) -> Result<Dirs, String> {
        for (name, dir) in [
            ("settings", &self.config),
            ("data", &self.data),
            ("Start menu", &self.start_menu),
        ] {
            let text = dir.to_string_lossy();
            if !is_drive_path(&text) {
                return Err(format!(
                    "the {name} folder ({text}) is not an absolute local path; check %APPDATA% and %LOCALAPPDATA%"
                ));
            }
        }
        Ok(self)
    }

    pub fn rollback(&self) -> PathBuf {
        self.data.join("rollback")
    }
    fn menu_group(&self) -> PathBuf {
        self.start_menu.join(MENU_GROUP)
    }
}

// ---- What is found -------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonInstall {
    pub dir: PathBuf,
    pub uninstaller: PathBuf,
    pub version: Option<String>,
}

/// `a` and `b` name the same place: `\` and `/` alike, no trailing separator, any case.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

fn unquote(text: &str) -> &str {
    let t = text.trim();
    t.strip_prefix('"')
        .and_then(|r| r.split_once('"'))
        .map_or(t, |(inside, _)| inside)
}

fn trim_sep(text: &str) -> &str {
    text.trim_end_matches(['\\', '/'])
}

/// `C:\...` or `C:/...`: a drive letter and a rooted path (not UNC, not relative).
pub fn is_drive_path(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// `unins000.exe`: Inno's naming, three digits.
fn is_inno_uninstaller_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .strip_prefix("unins")
        .and_then(|r| r.strip_suffix(".exe"))
        .is_some_and(|d| d.len() == 3 && d.bytes().all(|c| c.is_ascii_digit()))
}

/// The Inno install the registry names, if it can be trusted. `Ok(None)`: none, or its folder
/// is gone (nothing to migrate). `Err(why)`: something is registered that doesn't look like our
/// install (the folder isn't a local absolute path, the uninstaller isn't `unins<3 digits>.exe`
/// sitting directly in that folder once both paths are resolved, or `Bureau.exe` isn't there):
/// it is left alone, and the installer stops rather than install over it. The registry's
/// `UninstallString` is run only after these checks; they narrow what a changed registry value
/// can make the installer run, they do not make an attacker who can write HKCU harmless.
pub fn detect(reg: &dyn Registry) -> Result<Option<PythonInstall>, String> {
    detect_with_copy(reg, None)
}

/// `detect`, given the whole copy an earlier migration kept: an uninstaller that failed half way
/// may have removed `Bureau.exe` already, and the copy then says it was the Python app.
fn detect_with_copy(
    reg: &dyn Registry,
    copy: Option<&RollbackInfo>,
) -> Result<Option<PythonInstall>, String> {
    let Some(location) = reg.read(INNO_UNINSTALL_KEY, "InstallLocation") else {
        return Ok(None);
    };
    let location = trim_sep(location.trim());
    if location.is_empty() {
        return Ok(None);
    }
    let is_local = if cfg!(windows) {
        is_drive_path(location)
    } else {
        Path::new(location).is_absolute()
    };
    if !is_local {
        return Err(format!(
            "the Python install is registered at {location}, which is not a local absolute folder; left alone"
        ));
    }
    let dir = PathBuf::from(location);
    if !dir.is_dir() {
        return Ok(None); // a stale entry: nothing there to migrate
    }
    let Some(command) = reg.read(INNO_UNINSTALL_KEY, "UninstallString") else {
        return Err("the Python install has no uninstaller registered; left alone".into());
    };
    let uninstaller = PathBuf::from(unquote(&command));
    let name = uninstaller
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let resolved = |p: &Path| fs::canonicalize(p).ok();
    let parent_ok = uninstaller
        .parent()
        .and_then(resolved)
        .zip(resolved(&dir))
        .is_some_and(|(p, d)| same_path(&p, &d));
    if !(is_inno_uninstaller_name(&name) && parent_ok) {
        return Err(format!(
            "the registered uninstaller {} is not a Setup uninstaller inside {}; left alone",
            uninstaller.display(),
            dir.display()
        ));
    }
    if !uninstaller.is_file() {
        return Err(format!(
            "the uninstaller {} is missing; left alone",
            uninstaller.display()
        ));
    }
    let known = copy.is_some_and(|c| same_path(Path::new(&c.original_dir), &dir));
    if !known && !dir.join("Bureau.exe").is_file() {
        return Err(format!(
            "{} has no Bureau.exe, so it is not the Python app; left alone",
            dir.display()
        ));
    }
    let version = reg.read(INNO_UNINSTALL_KEY, "DisplayVersion");
    Ok(Some(PythonInstall {
        dir,
        uninstaller,
        version,
    }))
}

/// What goes into `rollback.json`.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RollbackInfo {
    pub version: Option<String>,
    /// Where the Python app was (and where the Rust app is installed over it).
    pub original_dir: String,
    pub created_unix: u64,
    /// The Run value the Python app had (None: autostart was off).
    pub autostart: Option<String>,
    /// The Inno uninstall key's string values, written back by `rollback`.
    pub uninstall_values: BTreeMap<String, String>,
    /// Every file in the copy: path inside `python/` and its size.
    pub files: Vec<(String, u64)>,
    /// SHA-256 of `Bureau.exe` in the copy.
    pub exe_sha256: String,
}

// ---- Helpers over files --------------------------------------------------------------------

fn sha256_file(path: &Path) -> io::Result<String> {
    Ok(crate::tls::sha256_hex(&fs::read(path)?))
}

/// Copies `src` into `dst` (created). Symbolic links are skipped, never followed. Returns the
/// files copied as (path relative to `src` with `/`, size).
fn copy_tree(src: &Path, dst: &Path) -> io::Result<Vec<(String, u64)>> {
    fn walk(src: &Path, dst: &Path, rel: &str, out: &mut Vec<(String, u64)>) -> io::Result<()> {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel_path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                walk(&entry.path(), &dst.join(&name), &rel_path, out)?;
            } else if meta.is_file() {
                let size = fs::copy(entry.path(), dst.join(&name))?;
                out.push((rel_path, size));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(src, dst, "", &mut out)?;
    out.sort();
    Ok(out)
}

/// The top-level regular files of the config folder (not the lock, no sub-folders such as the
/// Claude spool) and their hashes.
fn config_hashes(config: &Path) -> io::Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let Ok(read) = fs::read_dir(config) else {
        return Ok(out);
    };
    for entry in read {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = fs::symlink_metadata(entry.path())?;
        if !meta.is_file() || SKIP_IN_CONFIG.contains(&name.as_str()) || name.ends_with(".log") {
            continue;
        }
        out.insert(name, sha256_file(&entry.path())?);
    }
    Ok(out)
}

/// `<path>.old`, where a file that is being replaced waits.
fn aside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".old");
    PathBuf::from(name)
}

/// Replaces the Rust files in `dir` by the Python ones of `app`, all or nothing. Everything is
/// copied beside its place first (a full disk stops it there, with nothing changed), then each
/// old file is renamed aside (Windows allows that for a running exe) and each new one renamed in;
/// a step that fails puts the old files back.
fn swap_in(app: &Path, info: &RollbackInfo, dir: &Path) -> io::Result<()> {
    let staged = dir.join("rollback.new");
    let stage = || -> io::Result<()> {
        if staged.exists() {
            fs::remove_dir_all(&staged)?; // an earlier try's
        }
        for (rel, _) in &info.files {
            let to = staged.join(rel);
            fs::create_dir_all(to.parent().unwrap_or(&staged))?;
            fs::copy(app.join(rel), to)?;
        }
        Ok(())
    };
    let mut moved = Vec::new();
    let mut placed = Vec::new();
    let mut swap = || -> io::Result<()> {
        let names = RUST_FILES
            .into_iter()
            .chain(info.files.iter().map(|(rel, _)| rel.as_str()));
        for old in names.map(|name| dir.join(name)) {
            if old.is_file() {
                let _ = fs::remove_file(aside(&old));
                fs::rename(&old, aside(&old))?;
                moved.push(old);
            }
        }
        for (rel, _) in &info.files {
            let to = dir.join(rel);
            fs::create_dir_all(to.parent().unwrap_or(dir))?;
            fs::rename(staged.join(rel), &to)?;
            placed.push(to);
        }
        Ok(())
    };
    let done = stage().and_then(|()| swap());
    if done.is_err() {
        for new in &placed {
            let _ = fs::remove_file(new);
        }
        for old in &moved {
            let _ = fs::rename(aside(old), old);
        }
    } else {
        for old in &moved {
            let _ = fs::remove_file(aside(old)); // a running program's stays until it ends
        }
    }
    let _ = fs::remove_dir_all(&staged);
    done
}

/// Removes `path` if it is there; a running exe is renamed aside instead.
fn remove_or_aside(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => {
            let _ = fs::remove_file(aside(path));
            fs::rename(path, aside(path))
        }
    }
}

/// The command line the Run value holds: the exe, quoted.
fn run_command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

pub fn read_info(dirs: &Dirs) -> Result<RollbackInfo, MigrateError> {
    let text = fs::read_to_string(dirs.rollback().join(MANIFEST))
        .map_err(|_| MigrateError::NoRollbackCopy)?;
    serde_json::from_str(&text).map_err(|e| MigrateError::DamagedRollbackCopy(e.to_string()))
}

fn write_info(dirs: &Dirs, info: &RollbackInfo) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(info).map_err(io::Error::other)?;
    crate::atomic::write(&dirs.rollback().join(MANIFEST), &json)
}

/// A path as `copy_tree` writes them: `/`-separated plain names, nothing that could leave the
/// folder (`..`, a drive, a root, a backslash).
pub fn is_plain_relative(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains(['\\', ':', '\0'])
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
}

/// The copy's files are all there at their recorded size and the exe's hash matches.
fn verify_bundle(dirs: &Dirs, info: &RollbackInfo) -> Result<(), MigrateError> {
    let app = dirs.rollback().join(BUNDLE_APP);
    for (rel, size) in &info.files {
        if !is_plain_relative(rel) {
            return Err(MigrateError::DamagedRollbackCopy(format!(
                "{rel:?} is not a plain path inside the app folder"
            )));
        }
        let ok = fs::metadata(app.join(rel)).is_ok_and(|m| m.is_file() && m.len() == *size);
        if !ok {
            return Err(MigrateError::DamagedRollbackCopy(format!(
                "{rel} is missing or changed"
            )));
        }
    }
    let hash = sha256_file(&app.join("Bureau.exe"))
        .map_err(|_| MigrateError::DamagedRollbackCopy("Bureau.exe is missing".into()))?;
    if hash != info.exe_sha256 {
        return Err(MigrateError::DamagedRollbackCopy(
            "Bureau.exe changed".into(),
        ));
    }
    Ok(())
}

// ---- migrate -------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum Migration {
    /// No Python install (or one that is left alone, with the reason).
    NothingToMigrate(Option<String>),
    Migrated {
        version: Option<String>,
        autostart_restored: bool,
        /// Files the Python uninstaller left behind (the new install overwrites or ignores them).
        leftovers: bool,
        config_files: usize,
    },
}

pub struct Env<'a> {
    pub dirs: &'a Dirs,
    pub registry: &'a mut dyn Registry,
    pub stopper: &'a dyn AppStopper,
    pub uninstaller: &'a dyn Uninstaller,
    pub now_unix: u64,
    /// The Rust `Bureau.exe` (where it is about to be installed).
    pub new_exe: &'a Path,
    pub log: &'a mut dyn FnMut(&str),
}

pub fn migrate(env: &mut Env<'_>) -> Result<Migration, MigrateError> {
    // The copy an earlier run kept, if it is whole (that run's uninstaller failed).
    let kept = read_info(env.dirs)
        .ok()
        .filter(|info| verify_bundle(env.dirs, info).is_ok());
    let found = match detect_with_copy(env.registry, kept.as_ref()) {
        Ok(Some(f)) => f,
        Ok(None) => return Ok(Migration::NothingToMigrate(None)),
        Err(why) => {
            (env.log)(&why);
            return Ok(Migration::NothingToMigrate(Some(why)));
        }
    };
    (env.log)(&format!(
        "found the Python Bureau {} in {}",
        found.version.as_deref().unwrap_or("(version unknown)"),
        found.dir.display()
    ));
    let rollback = env.dirs.rollback();
    // The kept copy is used again only if it is of this very app: the folder may hold less than
    // the copy by now (a half-finished uninstall), so it must not be replaced by a new one.
    let installed = found.dir.join("Bureau.exe");
    let kept = kept.filter(|info| {
        same_path(Path::new(&info.original_dir), &found.dir)
            && (!installed.exists()
                || sha256_file(&installed).is_ok_and(|hash| hash == info.exe_sha256))
    });

    // 1. Close the Python app. Until it has ended, nothing is copied or removed.
    match env.stopper.stop(&found.dir.join("Bureau.exe")) {
        StopResult::Stopped => (env.log)("closed the running Python Bureau"),
        StopResult::NotRunning => {}
        StopResult::StillRunning(why) => return Err(MigrateError::AppRunning(why)),
    }

    // 2. The config folder's files are noted (hashes only, nothing is copied: it holds the
    // pairing, and a second copy of that would outlive an uninstall).
    let before = config_hashes(&env.dirs.config)?;

    // 3. The copy that makes the migration reversible. Built beside its final name and moved
    // into place last, so a half-made copy is never taken for a whole one.
    let temp = env.dirs.data.join("rollback.tmp");
    let build = || -> Result<RollbackInfo, String> {
        let _ = fs::remove_dir_all(&temp);
        let files = copy_tree(&found.dir, &temp.join(BUNDLE_APP)).map_err(|e| e.to_string())?;
        if env.dirs.menu_group().is_dir() {
            copy_tree(&env.dirs.menu_group(), &temp.join(BUNDLE_MENU))
                .map_err(|e| e.to_string())?;
        }
        let exe_sha256 = sha256_file(&temp.join(BUNDLE_APP).join("Bureau.exe"))
            .map_err(|e| format!("Bureau.exe: {e}"))?;
        let info = RollbackInfo {
            version: found.version.clone(),
            original_dir: found.dir.to_string_lossy().into_owned(),
            created_unix: env.now_unix,
            autostart: env.registry.read(RUN_KEY, RUN_VALUE),
            uninstall_values: env
                .registry
                .values(INNO_UNINSTALL_KEY)
                .into_iter()
                .collect(),
            files,
            exe_sha256,
        };
        let json = serde_json::to_vec_pretty(&info).map_err(|e| e.to_string())?;
        fs::write(temp.join(MANIFEST), json).map_err(|e| e.to_string())?;
        // Another app's copy (or a damaged one) is set aside, never deleted here: it may be the
        // only one. `cleanup` removes it with the new copy.
        if rollback.exists() {
            let aside = (1..)
                .map(|n| env.dirs.data.join(format!("{OLDER_COPY}{n}")))
                .find(|p| !p.exists())
                .ok_or("no free name for the older copy")?;
            fs::rename(&rollback, aside).map_err(|e| e.to_string())?;
        }
        fs::rename(&temp, &rollback).map_err(|e| e.to_string())?;
        Ok(info)
    };
    let again = |mut info: RollbackInfo| -> Result<RollbackInfo, String> {
        // Its 24 hours start now, and autostart is what it was before the failed uninstaller
        // (which removes the entry) or has been turned on since.
        info.created_unix = env.now_unix;
        info.autostart = info
            .autostart
            .or_else(|| env.registry.read(RUN_KEY, RUN_VALUE));
        write_info(env.dirs, &info).map_err(|e| e.to_string())?;
        Ok(info)
    };
    let info = match kept.map_or_else(build, again) {
        Ok(i) => i,
        Err(why) => {
            let _ = fs::remove_dir_all(&temp);
            return Err(MigrateError::BackupFailed(why));
        }
    };
    (env.log)(&format!(
        "kept a copy of the Python app ({} files) in {}",
        info.files.len(),
        rollback.display()
    ));

    // 4. Now the Python app is removed, the way it was installed.
    let code = env
        .uninstaller
        .run(&found.uninstaller)
        .map_err(|e| MigrateError::UninstallFailed(e.to_string(), rollback.clone()))?;
    if code != 0 {
        return Err(MigrateError::UninstallFailed(
            format!("exit code {code}"),
            rollback,
        ));
    }
    let leftovers = found.dir.join("Bureau.exe").exists() || found.dir.join("_internal").exists();
    if leftovers {
        (env.log)("the Python uninstaller left some files behind; the new install replaces them");
    }

    // 5. Autostart: the Python uninstaller removed its entry; put it back for the Rust app.
    let autostart_restored = if info.autostart.is_some() {
        env.registry
            .write(RUN_KEY, RUN_VALUE, &run_command(env.new_exe))?;
        true
    } else {
        false
    };

    // 6. The config must be exactly as it was.
    let after = config_hashes(&env.dirs.config)?;
    if after != before {
        (env.log)(
            "warning: the config folder changed during the migration (the Python uninstaller?)",
        );
    }
    Ok(Migration::Migrated {
        version: found.version,
        autostart_restored,
        leftovers,
        config_files: before.len(),
    })
}

// ---- rollback ------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub struct RolledBack {
    pub version: Option<String>,
    pub dir: PathBuf,
    pub autostart: bool,
}

/// Puts the Python app back from the copy. `new_exe` is the Rust `Bureau.exe` that is running
/// or installed over it. The config, the certificate and the keychain are not touched.
pub fn rollback(
    dirs: &Dirs,
    registry: &mut dyn Registry,
    stopper: &dyn AppStopper,
    new_exe: &Path,
    log: &mut dyn FnMut(&str),
) -> Result<RolledBack, MigrateError> {
    let info = read_info(dirs)?;
    verify_bundle(dirs, &info)?; // nothing changes unless the copy is whole
    let dir = PathBuf::from(&info.original_dir);
    let absolute = if cfg!(windows) {
        is_drive_path(&info.original_dir)
    } else {
        dir.is_absolute()
    };
    // The files go into the folder the copy came from, and only if that is where the Rust app
    // being replaced is: a changed manifest must not aim a rollback at some other folder.
    if !absolute || !new_exe.parent().is_some_and(|p| same_path(p, &dir)) {
        return Err(MigrateError::DamagedRollbackCopy(format!(
            "the copy was made for {}, not for the folder of {}",
            info.original_dir,
            new_exe.display()
        )));
    }
    match stopper.stop(new_exe) {
        StopResult::Stopped => log("closed the running Bureau"),
        StopResult::NotRunning => {}
        StopResult::StillRunning(why) => return Err(MigrateError::AppRunning(why)),
    }
    let had_run_value = registry.read(RUN_KEY, RUN_VALUE).is_some();

    swap_in(&dirs.rollback().join(BUNDLE_APP), &info, &dir)?;
    let menu = dirs.rollback().join(BUNDLE_MENU);
    if menu.is_dir() {
        copy_tree(&menu, &dirs.menu_group())?;
    }
    for name in RUST_ONLY_SHORTCUTS {
        remove_or_aside(&dirs.menu_group().join(name))?;
    }

    // Registry: the Python app's uninstall entry is back, the Rust one is gone, and autostart
    // follows what the person had (either app's setting counts as "on").
    for (name, value) in &info.uninstall_values {
        registry.write(INNO_UNINSTALL_KEY, name, value)?;
    }
    registry.delete_key(RUST_UNINSTALL_KEY)?;
    registry.delete_key(RUST_INSTALL_KEY)?;
    let autostart = info.autostart.is_some() || had_run_value;
    if autostart {
        registry.write(RUN_KEY, RUN_VALUE, &run_command(&dir.join("Bureau.exe")))?;
    } else {
        registry.delete_value(RUN_KEY, RUN_VALUE)?;
    }

    // Done and checked: the copy is no longer needed.
    for (rel, size) in &info.files {
        let ok = fs::metadata(dir.join(rel)).is_ok_and(|m| m.len() == *size);
        if !ok {
            log(&format!(
                "warning: {rel} was not restored; the copy is kept"
            ));
            return Ok(RolledBack {
                version: info.version,
                dir,
                autostart,
            });
        }
    }
    fs::remove_dir_all(dirs.rollback())?;
    log("the Python app is back; the copy was removed");
    Ok(RolledBack {
        version: info.version,
        dir,
        autostart,
    })
}

// ---- cleanup -------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum Cleanup {
    NoCopy,
    /// Younger than 24 h: seconds left.
    TooEarly(u64),
    Removed,
}

/// Removes the copy of the Python app once it is 24 hours old (or at once with `force`).
pub fn cleanup(dirs: &Dirs, now_unix: u64, force: bool) -> Result<Cleanup, MigrateError> {
    let rollback = dirs.rollback();
    if !rollback.exists() {
        // The entry only works with the copy: one left behind (a removal that stopped half way)
        // goes too. Only that one file, by name, in our own Start menu folder.
        remove_rust_only_shortcuts(dirs);
        return Ok(Cleanup::NoCopy);
    }
    let created = read_info(dirs).map(|i| i.created_unix).ok();
    if !force {
        // An unreadable manifest is not a reason to keep 60 MB forever, but also not to delete
        // without being asked.
        let created = created.ok_or(MigrateError::DamagedRollbackCopy(
            "rollback.json can't be read (use --force to remove the copy)".into(),
        ))?;
        let age = now_unix.saturating_sub(created);
        if age < SOAK_SECONDS {
            return Ok(Cleanup::TooEarly(SOAK_SECONDS - age));
        }
    }
    fs::remove_dir_all(&rollback)?;
    for entry in fs::read_dir(&dirs.data)?.flatten() {
        let name = entry.file_name();
        let number = name.to_str().and_then(|n| n.strip_prefix(OLDER_COPY));
        if number.is_some_and(|n| n.parse::<u32>().is_ok()) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    remove_rust_only_shortcuts(dirs);
    Ok(Cleanup::Removed)
}

fn remove_rust_only_shortcuts(dirs: &Dirs) {
    for name in RUST_ONLY_SHORTCUTS {
        let _ = fs::remove_file(dirs.menu_group().join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct World {
        _root: tempfile::TempDir,
        dirs: Dirs,
        python: PathBuf,
        reg: MemoryRegistry,
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A Python install with the files it has, its Inno registry entries, Start menu group and a
    /// config folder.
    fn world(autostart: bool) -> World {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        let python = r.join("Local/Programs/Bureau");
        write(&python.join("Bureau.exe"), "python tray exe");
        write(&python.join("bureau-cli.exe"), "python cli exe");
        write(&python.join("unins000.exe"), "uninstaller");
        write(&python.join("unins000.dat"), "data");
        write(&python.join("_internal/lib/x.pyd"), "pyd");
        write(&python.join("licenses/THIRD_PARTY.txt"), "licenses");
        let dirs = Dirs {
            config: r.join("Roaming/bureau"),
            data: r.join("Local/Bureau"),
            start_menu: r.join("Roaming/Start Menu/Programs"),
        };
        write(&dirs.config.join("config.toml"), "[board]\nhost = \"x\"\n");
        write(&dirs.config.join("board.pem"), "PEM");
        write(&dirs.config.join("companion.lock"), "123");
        write(&dirs.config.join("spool/event.json"), "{}");
        write(&dirs.start_menu.join("Bureau/Bureau.lnk"), "lnk");
        write(&dirs.start_menu.join("Bureau/Uninstall Bureau.lnk"), "lnk2");
        let mut reg = MemoryRegistry::default();
        let loc = format!("{}\\", python.display());
        reg.write(INNO_UNINSTALL_KEY, "InstallLocation", &loc)
            .unwrap();
        reg.write(
            INNO_UNINSTALL_KEY,
            "UninstallString",
            &format!("\"{}\"", python.join("unins000.exe").display()),
        )
        .unwrap();
        reg.write(INNO_UNINSTALL_KEY, "DisplayVersion", "0.2.0")
            .unwrap();
        reg.write(INNO_UNINSTALL_KEY, "DisplayName", "Bureau")
            .unwrap();
        if autostart {
            reg.write(RUN_KEY, RUN_VALUE, &run_command(&python.join("Bureau.exe")))
                .unwrap();
        }
        World {
            _root: root,
            dirs,
            python,
            reg,
        }
    }

    struct Stopper(StopResult);
    impl AppStopper for Stopper {
        fn stop(&self, _exe: &Path) -> StopResult {
            match &self.0 {
                StopResult::Stopped => StopResult::Stopped,
                StopResult::NotRunning => StopResult::NotRunning,
                StopResult::StillRunning(s) => StopResult::StillRunning(s.clone()),
            }
        }
    }

    /// Acts like Inno's uninstaller: removes what it installed, not the folder's other files.
    struct FakeInno {
        dir: PathBuf,
        code: i32,
        ran: Cell<bool>,
        leave: bool,
    }
    impl Uninstaller for FakeInno {
        fn run(&self, uninstaller: &Path) -> io::Result<i32> {
            assert_eq!(uninstaller, self.dir.join("unins000.exe"));
            self.ran.set(true);
            if self.code == 0 && !self.leave {
                fs::remove_dir_all(&self.dir)?;
            }
            Ok(self.code)
        }
    }

    fn go(
        w: &mut World,
        stop: StopResult,
        code: i32,
    ) -> (Result<Migration, MigrateError>, bool, Vec<String>) {
        let inno = FakeInno {
            dir: w.python.clone(),
            code,
            ran: Cell::new(false),
            leave: false,
        };
        let log = RefCell::new(Vec::new());
        let new_exe = w.python.join("Bureau.exe");
        let result = migrate(&mut Env {
            dirs: &w.dirs,
            registry: &mut w.reg,
            stopper: &Stopper(stop),
            uninstaller: &inno,
            now_unix: 1_000_000,
            new_exe: &new_exe,
            log: &mut |s| log.borrow_mut().push(s.to_string()),
        });
        (result, inno.ran.get(), log.into_inner())
    }

    fn tree(dir: &Path) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else {
                    let rel = p
                        .strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.insert(rel, fs::read_to_string(&p).unwrap());
                }
            }
        }
        walk(dir, dir, &mut out);
        out
    }

    #[test]
    fn no_inno_entry_means_nothing_to_do() {
        let mut w = world(false);
        w.reg = MemoryRegistry::default();
        let (r, ran, _) = go(&mut w, StopResult::NotRunning, 0);
        assert_eq!(r.unwrap(), Migration::NothingToMigrate(None));
        assert!(!ran);
        assert!(!w.dirs.rollback().exists());
    }

    #[test]
    fn migrating_keeps_the_config_byte_for_byte_and_restores_autostart() {
        let mut w = world(true);
        let config_before = tree(&w.dirs.config);
        let (r, ran, _) = go(&mut w, StopResult::Stopped, 0);
        assert!(ran);
        assert_eq!(
            r.unwrap(),
            Migration::Migrated {
                version: Some("0.2.0".into()),
                autostart_restored: true,
                leftovers: false,
                config_files: 2,
            }
        );
        assert_eq!(
            tree(&w.dirs.config),
            config_before,
            "config folder identical"
        );
        // No second copy of the settings anywhere.
        assert!(!w.dirs.data.join("migration").exists());
        // Autostart now names the Rust exe at the same place.
        assert_eq!(
            w.reg.read(RUN_KEY, RUN_VALUE).unwrap(),
            run_command(&w.python.join("Bureau.exe"))
        );
        // The copy exists and is whole.
        let info = read_info(&w.dirs).unwrap();
        verify_bundle(&w.dirs, &info).unwrap();
        assert_eq!(info.version.as_deref(), Some("0.2.0"));
        assert!(info.files.iter().any(|(p, _)| p == "_internal/lib/x.pyd"));
        assert_eq!(info.uninstall_values["DisplayVersion"], "0.2.0");
    }

    #[test]
    fn autostart_stays_off_when_it_was_off() {
        let mut w = world(false);
        let (r, _, _) = go(&mut w, StopResult::NotRunning, 0);
        assert!(matches!(
            r.unwrap(),
            Migration::Migrated {
                autostart_restored: false,
                ..
            }
        ));
        assert_eq!(w.reg.read(RUN_KEY, RUN_VALUE), None);
    }

    #[test]
    fn a_running_python_app_that_will_not_close_stops_everything() {
        let mut w = world(true);
        let (r, ran, _) = go(&mut w, StopResult::StillRunning("no answer".into()), 0);
        assert!(matches!(r, Err(MigrateError::AppRunning(_))));
        assert!(!ran);
        assert!(!w.dirs.rollback().exists());
        assert!(w.python.join("Bureau.exe").exists());
        assert!(w.reg.read(RUN_KEY, RUN_VALUE).is_some());
    }

    #[test]
    fn a_failed_copy_removes_nothing() {
        let mut w = world(true);
        // The folder holds a file named like the copy's temp folder: building it fails.
        write(&w.dirs.data.join("rollback.tmp"), "in the way");
        let (r, ran, _) = go(&mut w, StopResult::NotRunning, 0);
        assert!(matches!(r, Err(MigrateError::BackupFailed(_))), "{r:?}");
        assert!(!ran, "the uninstaller must not run without a copy");
        assert!(w.python.join("Bureau.exe").exists());
        assert!(!w.dirs.rollback().exists());
    }

    #[test]
    fn a_copy_that_is_not_of_this_app_is_kept_beside_the_new_one() {
        let mut w = world(false);
        for (n, aside) in ["rollback.older-1", "rollback.older-2"].iter().enumerate() {
            let _ = fs::remove_dir_all(w.dirs.rollback());
            write(&w.dirs.rollback().join(MANIFEST), &format!("{{{n}"));
            // The uninstaller fails, so the Python app is still there for the second time.
            assert!(go(&mut w, StopResult::NotRunning, 2).1);
            assert_eq!(
                fs::read_to_string(w.dirs.data.join(aside).join(MANIFEST)).unwrap(),
                format!("{{{n}")
            );
            verify_bundle(&w.dirs, &read_info(&w.dirs).unwrap()).unwrap();
        }
        // They go when the copy goes, not before.
        assert_eq!(cleanup(&w.dirs, 1_000_100, true).unwrap(), Cleanup::Removed);
        assert!(!w.dirs.data.join("rollback.older-1").exists());
        assert!(!w.dirs.data.join("rollback.older-2").exists());
    }

    #[test]
    fn the_setup_can_be_run_again_after_the_uninstaller_failed() {
        let mut w = world(true);
        let python = tree(&w.python);
        assert!(go(&mut w, StopResult::NotRunning, 2).0.is_err());
        // An old copy's age must not count: it is what `cleanup` goes by.
        let mut info = read_info(&w.dirs).unwrap();
        info.created_unix = 5;
        write_info(&w.dirs, &info).unwrap();
        let (r, ran, _) = go(&mut w, StopResult::NotRunning, 0);
        assert!(matches!(r, Ok(Migration::Migrated { .. })), "{r:?}");
        assert!(ran);
        assert_eq!(tree(&w.dirs.rollback().join(BUNDLE_APP)), python);
        assert_eq!(read_info(&w.dirs).unwrap().created_unix, 1_000_000);
    }

    #[test]
    fn a_half_finished_uninstall_is_finished_without_losing_the_whole_copy() {
        let mut w = world(true);
        let python = tree(&w.python);
        assert!(go(&mut w, StopResult::NotRunning, 2).0.is_err());
        // It had removed the program, its library and the autostart entry before it failed.
        fs::remove_file(w.python.join("Bureau.exe")).unwrap();
        fs::remove_dir_all(w.python.join("_internal")).unwrap();
        w.reg.delete_value(RUN_KEY, RUN_VALUE).unwrap();
        let (r, ran, _) = go(&mut w, StopResult::NotRunning, 0);
        assert!(
            matches!(
                r,
                Ok(Migration::Migrated {
                    autostart_restored: true,
                    ..
                })
            ),
            "{r:?}"
        );
        assert!(ran);
        assert_eq!(tree(&w.dirs.rollback().join(BUNDLE_APP)), python);
    }

    #[test]
    fn a_failing_uninstaller_leaves_the_copy_and_says_so() {
        let mut w = world(true);
        let (r, ran, _) = go(&mut w, StopResult::NotRunning, 2);
        assert!(ran);
        let err = r.unwrap_err();
        assert!(matches!(err, MigrateError::UninstallFailed(..)), "{err}");
        // No `bureau-cli` is installed at this point: the advice must work without one.
        assert!(err.to_string().contains("run this setup again"), "{err}");
        assert!(!err.to_string().contains("bureau-cli"), "{err}");
        verify_bundle(&w.dirs, &read_info(&w.dirs).unwrap()).unwrap();
    }

    #[test]
    fn an_uninstaller_outside_the_install_folder_is_not_run() {
        let mut w = world(false);
        let elsewhere = w.dirs.data.join("evil/unins000.exe");
        write(&elsewhere, "x");
        w.reg
            .write(
                INNO_UNINSTALL_KEY,
                "UninstallString",
                &format!("\"{}\"", elsewhere.display()),
            )
            .unwrap();
        let (r, ran, log) = go(&mut w, StopResult::NotRunning, 0);
        assert!(matches!(r.unwrap(), Migration::NothingToMigrate(Some(_))));
        assert!(!ran);
        assert!(log.iter().any(|l| l.contains("not a Setup uninstaller")));
        // Nor a program that isn't an uninstaller by name, even in the right folder.
        w.reg
            .write(
                INNO_UNINSTALL_KEY,
                "UninstallString",
                &format!("\"{}\"", w.python.join("Bureau.exe").display()),
            )
            .unwrap();
        let (r, ran, _) = go(&mut w, StopResult::NotRunning, 0);
        assert!(matches!(r.unwrap(), Migration::NothingToMigrate(Some(_))));
        assert!(!ran);
    }

    #[test]
    fn a_registry_entry_for_a_missing_folder_is_left_alone() {
        let mut w = world(false);
        fs::remove_dir_all(&w.python).unwrap();
        let (r, ran, _) = go(&mut w, StopResult::NotRunning, 0);
        // A stale entry is not a reason to stop an install.
        assert_eq!(r.unwrap(), Migration::NothingToMigrate(None));
        assert!(!ran);
        assert!(w.reg.read(INNO_UNINSTALL_KEY, "DisplayVersion").is_some());
    }

    #[test]
    fn leftovers_are_reported_not_deleted() {
        let mut w = world(false);
        let inno = FakeInno {
            dir: w.python.clone(),
            code: 0,
            ran: Cell::new(false),
            leave: true,
        };
        let new_exe = w.python.join("Bureau.exe");
        let r = migrate(&mut Env {
            dirs: &w.dirs,
            registry: &mut w.reg,
            stopper: &Stopper(StopResult::NotRunning),
            uninstaller: &inno,
            now_unix: 5,
            new_exe: &new_exe,
            log: &mut |_| {},
        })
        .unwrap();
        assert!(matches!(
            r,
            Migration::Migrated {
                leftovers: true,
                ..
            }
        ));
        assert!(w.python.join("_internal/lib/x.pyd").exists());
    }

    struct Quiet;
    impl AppStopper for Quiet {
        fn stop(&self, _: &Path) -> StopResult {
            StopResult::NotRunning
        }
    }

    /// Rust files laid over the (emptied) Python folder, as the installer does.
    fn install_rust(w: &World) {
        for name in RUST_FILES {
            write(&w.python.join(name), "rust");
        }
        write(&w.dirs.start_menu.join("Bureau/Bureau.lnk"), "rust lnk");
        write(
            &w.dirs.start_menu.join("Bureau").join(ROLLBACK_SHORTCUT),
            "back",
        );
    }

    #[test]
    fn rollback_puts_the_python_app_back_and_leaves_the_config() {
        let mut w = world(true);
        let python_before = tree(&w.python);
        let config_before = tree(&w.dirs.config);
        let menu_before = tree(&w.dirs.start_menu);
        go(&mut w, StopResult::NotRunning, 0).0.unwrap();
        install_rust(&w);
        w.reg
            .write(RUST_UNINSTALL_KEY, "DisplayName", "Bureau")
            .unwrap();
        w.reg.write(RUST_INSTALL_KEY, "InstallDir", "x").unwrap();
        let mut log = Vec::new();
        let done = rollback(
            &w.dirs,
            &mut w.reg,
            &Quiet,
            &w.python.join("Bureau.exe"),
            &mut |s| {
                log.push(s.to_string());
            },
        )
        .unwrap();
        assert_eq!(done.version.as_deref(), Some("0.2.0"));
        assert!(done.autostart);
        assert_eq!(
            tree(&w.python),
            python_before,
            "every Python file is back, no Rust file left"
        );
        assert_eq!(tree(&w.dirs.config), config_before);
        assert_eq!(tree(&w.dirs.start_menu), menu_before);
        assert_eq!(
            w.reg.read(INNO_UNINSTALL_KEY, "DisplayVersion").as_deref(),
            Some("0.2.0")
        );
        assert_eq!(w.reg.read(RUST_UNINSTALL_KEY, "DisplayName"), None);
        assert_eq!(w.reg.read(RUST_INSTALL_KEY, "InstallDir"), None);
        assert_eq!(
            w.reg.read(RUN_KEY, RUN_VALUE).unwrap(),
            run_command(&w.python.join("Bureau.exe"))
        );
        assert!(!w.dirs.rollback().exists(), "the copy is consumed");
        // And the way forward works again.
        assert!(detect(&w.reg).unwrap().is_some());
    }

    #[test]
    fn rollback_keeps_autostart_off_when_it_was_off_everywhere() {
        let mut w = world(false);
        go(&mut w, StopResult::NotRunning, 0).0.unwrap();
        install_rust(&w);
        let done = rollback(
            &w.dirs,
            &mut w.reg,
            &Quiet,
            &w.python.join("Bureau.exe"),
            &mut |_| {},
        )
        .unwrap();
        assert!(!done.autostart);
        assert_eq!(w.reg.read(RUN_KEY, RUN_VALUE), None);
    }

    #[test]
    fn rollback_follows_autostart_the_person_turned_on_in_the_rust_app() {
        let mut w = world(false);
        go(&mut w, StopResult::NotRunning, 0).0.unwrap();
        install_rust(&w);
        w.reg.write(RUN_KEY, RUN_VALUE, "\"rust\"").unwrap();
        let done = rollback(
            &w.dirs,
            &mut w.reg,
            &Quiet,
            &w.python.join("Bureau.exe"),
            &mut |_| {},
        )
        .unwrap();
        assert!(done.autostart);
    }

    #[test]
    fn a_damaged_copy_changes_nothing() {
        let mut w = world(false);
        go(&mut w, StopResult::NotRunning, 0).0.unwrap();
        install_rust(&w);
        fs::write(w.dirs.rollback().join("python/Bureau.exe"), "tampered").unwrap();
        let r = rollback(
            &w.dirs,
            &mut w.reg,
            &Quiet,
            &w.python.join("Bureau.exe"),
            &mut |_| {},
        );
        assert!(
            matches!(r, Err(MigrateError::DamagedRollbackCopy(_))),
            "{r:?}"
        );
        assert_eq!(
            fs::read_to_string(w.python.join("Bureau.exe")).unwrap(),
            "rust"
        );
        assert!(w.dirs.rollback().exists());
    }

    #[test]
    fn a_rollback_that_cannot_finish_leaves_the_new_app_whole() {
        let mut w = world(true);
        go(&mut w, StopResult::NotRunning, 0).0.unwrap();
        install_rust(&w);
        // A file where the Python app needs a folder: placing `_internal/...` fails half way.
        write(&w.python.join("_internal"), "in the way");
        let before = tree(&w.python);
        let r = rollback(
            &w.dirs,
            &mut w.reg,
            &Quiet,
            &w.python.join("Bureau.exe"),
            &mut |_| {},
        );
        assert!(matches!(r, Err(MigrateError::Io(_))), "{r:?}");
        assert_eq!(tree(&w.python), before);
        assert!(w.dirs.rollback().exists());
        // With the obstacle gone the same rollback works.
        fs::remove_file(w.python.join("_internal")).unwrap();
        rollback(
            &w.dirs,
            &mut w.reg,
            &Quiet,
            &w.python.join("Bureau.exe"),
            &mut |_| {},
        )
        .unwrap();
        assert!(!w.dirs.rollback().exists());
        assert!(w.python.join("_internal/lib/x.pyd").exists());
    }

    #[test]
    fn dirs_must_be_absolute_drive_paths() {
        let good = Dirs {
            config: PathBuf::from(r"C:\Users\a\AppData\Roaming\bureau"),
            data: PathBuf::from(r"C:\Users\a\AppData\Local\Bureau"),
            start_menu: PathBuf::from(r"C:\Users\a\AppData\Roaming\Programs"),
        };
        assert!(good.clone().checked().is_ok());
        let bad = Dirs {
            data: PathBuf::from("Bureau"),
            ..good
        };
        let why = bad.checked().unwrap_err();
        assert!(why.contains("data folder (Bureau)"), "{why}");
    }

    #[test]
    fn rollback_without_a_copy_says_so() {
        let mut w = world(false);
        let r = rollback(
            &w.dirs,
            &mut w.reg,
            &Quiet,
            &w.python.join("Bureau.exe"),
            &mut |_| {},
        );
        assert!(matches!(r, Err(MigrateError::NoRollbackCopy)));
    }

    #[test]
    fn a_running_rust_app_that_will_not_close_stops_the_rollback() {
        let mut w = world(false);
        go(&mut w, StopResult::NotRunning, 0).0.unwrap();
        install_rust(&w);
        let r = rollback(
            &w.dirs,
            &mut w.reg,
            &Stopper(StopResult::StillRunning("busy".into())),
            &w.python.join("Bureau.exe"),
            &mut |_| {},
        );
        assert!(matches!(r, Err(MigrateError::AppRunning(_))));
        assert_eq!(
            fs::read_to_string(w.python.join("Bureau.exe")).unwrap(),
            "rust"
        );
    }

    #[test]
    fn cleanup_waits_24_hours_unless_forced() {
        let mut w = world(false);
        go(&mut w, StopResult::NotRunning, 0).0.unwrap(); // created at 1_000_000
        write(&w.dirs.menu_group().join(ROLLBACK_SHORTCUT), "back");
        assert_eq!(
            cleanup(&w.dirs, 1_000_100, false).unwrap(),
            Cleanup::TooEarly(SOAK_SECONDS - 100)
        );
        assert!(w.dirs.rollback().exists());
        assert_eq!(
            cleanup(&w.dirs, 1_000_000 + SOAK_SECONDS, false).unwrap(),
            Cleanup::Removed
        );
        assert!(!w.dirs.rollback().exists());
        assert!(!w.dirs.menu_group().join(ROLLBACK_SHORTCUT).exists());
        assert_eq!(cleanup(&w.dirs, 9, true).unwrap(), Cleanup::NoCopy);
    }

    #[test]
    fn an_entry_left_without_its_copy_is_removed_and_nothing_else_in_the_menu() {
        let w = world(false);
        let group = w.dirs.menu_group();
        write(&group.join(ROLLBACK_SHORTCUT), "back");
        write(&group.join("Bureau.lnk"), "keep");
        write(
            &w.dirs.start_menu.join(ROLLBACK_SHORTCUT),
            "outside the group",
        );
        assert_eq!(cleanup(&w.dirs, 9, false).unwrap(), Cleanup::NoCopy);
        assert!(!group.join(ROLLBACK_SHORTCUT).exists());
        assert!(group.join("Bureau.lnk").exists());
        assert!(w.dirs.start_menu.join(ROLLBACK_SHORTCUT).exists());
    }

    #[test]
    fn forced_cleanup_removes_a_copy_even_when_the_manifest_is_unreadable() {
        let w = world(false);
        write(&w.dirs.rollback().join(MANIFEST), "not json");
        assert!(matches!(
            cleanup(&w.dirs, 1, false),
            Err(MigrateError::DamagedRollbackCopy(_))
        ));
        assert_eq!(cleanup(&w.dirs, 1, true).unwrap(), Cleanup::Removed);
    }

    #[test]
    fn only_inno_named_uninstallers_in_the_folder_with_a_bureau_exe_are_trusted() {
        let mut w = world(false);
        for bad in [
            "unins.exe",
            "unins0000.exe",
            "unins00a.exe",
            "uninstall.exe",
            "xunins000.exe",
        ] {
            write(&w.python.join(bad), "x");
            w.reg
                .write(
                    INNO_UNINSTALL_KEY,
                    "UninstallString",
                    &format!("\"{}\"", w.python.join(bad).display()),
                )
                .unwrap();
            assert!(detect(&w.reg).is_err(), "{bad}");
        }
        // A link in the middle: resolved before comparing.
        fs::create_dir_all(w.python.join("sub")).unwrap();
        w.reg
            .write(
                INNO_UNINSTALL_KEY,
                "UninstallString",
                &format!("\"{}\"", w.python.join("sub/../unins000.exe").display()),
            )
            .unwrap();
        assert!(detect(&w.reg).is_ok());
        // No Bureau.exe: not the Python app.
        fs::remove_file(w.python.join("Bureau.exe")).unwrap();
        assert!(detect(&w.reg).unwrap_err().contains("no Bureau.exe"));
    }

    #[test]
    fn locations_must_be_local_absolute_folders() {
        assert!(is_drive_path(r"C:\Users\a"));
        assert!(is_drive_path("d:/x"));
        for bad in [
            r"\\server\share\Bureau",
            r"Users\a",
            "C:",
            r"C:x",
            "",
            "/usr/x",
        ] {
            assert!(!is_drive_path(bad), "{bad}");
        }
        let mut w = world(false);
        w.reg
            .write(INNO_UNINSTALL_KEY, "InstallLocation", "relative/dir")
            .unwrap();
        assert!(detect(&w.reg).unwrap_err().contains("not a local absolute"));
    }

    #[test]
    fn a_manifest_cannot_name_paths_outside_the_app_folder() {
        for bad in [
            r"..\x",
            "../x",
            r"C:\x",
            "/etc/x",
            "a/../../x",
            "",
            "a//b",
            "./x",
            "a:b",
        ] {
            assert!(!is_plain_relative(bad), "{bad:?}");
        }
        for good in [
            "Bureau.exe",
            "_internal/lib/x.pyd",
            "licenses/THIRD PARTY.txt",
        ] {
            assert!(is_plain_relative(good), "{good}");
        }
        let mut w = world(false);
        go(&mut w, StopResult::NotRunning, 0).0.unwrap();
        install_rust(&w);
        for bad in [r"..\x", r"C:\x", "../x"] {
            let mut info = read_info(&w.dirs).unwrap();
            info.files.push((bad.to_string(), 1));
            fs::write(
                w.dirs.rollback().join(MANIFEST),
                serde_json::to_vec(&info).unwrap(),
            )
            .unwrap();
            let r = rollback(
                &w.dirs,
                &mut w.reg,
                &Quiet,
                &w.python.join("Bureau.exe"),
                &mut |_| {},
            );
            assert!(
                matches!(r, Err(MigrateError::DamagedRollbackCopy(_))),
                "{bad}: {r:?}"
            );
            assert_eq!(
                fs::read_to_string(w.python.join("Bureau.exe")).unwrap(),
                "rust"
            );
        }
    }

    #[test]
    fn a_manifest_cannot_aim_the_rollback_at_another_folder() {
        let mut w = world(false);
        go(&mut w, StopResult::NotRunning, 0).0.unwrap();
        install_rust(&w);
        let elsewhere = w.dirs.data.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        for dir in [
            elsewhere.to_string_lossy().into_owned(),
            "relative".to_string(),
        ] {
            let mut info = read_info(&w.dirs).unwrap();
            info.original_dir = dir;
            fs::write(
                w.dirs.rollback().join(MANIFEST),
                serde_json::to_vec(&info).unwrap(),
            )
            .unwrap();
            let r = rollback(
                &w.dirs,
                &mut w.reg,
                &Quiet,
                &w.python.join("Bureau.exe"),
                &mut |_| {},
            );
            assert!(
                matches!(r, Err(MigrateError::DamagedRollbackCopy(_))),
                "{r:?}"
            );
        }
        assert!(fs::read_dir(&elsewhere).unwrap().next().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_inside_the_source_folder_is_not_followed() {
        let root = tempfile::tempdir().unwrap();
        let (src, outside, dst) = (
            root.path().join("src"),
            root.path().join("outside"),
            root.path().join("dst"),
        );
        write(&src.join("a.txt"), "a");
        write(&outside.join("secret.txt"), "secret");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(src.join("link"))
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink /J failed");
        let files = copy_tree(&src, &dst).unwrap();
        assert_eq!(files, vec![("a.txt".to_string(), 1)]);
        assert!(!dst.join("link").exists());
        assert!(
            outside.join("secret.txt").exists(),
            "the target is untouched"
        );
    }

    #[test]
    fn paths_compare_across_separators_and_case() {
        assert!(same_path(
            Path::new(r"C:\Users\A\Bureau\"),
            Path::new("c:/users/a/bureau")
        ));
        assert!(!same_path(Path::new("C:/a/b"), Path::new("C:/a/bc")));
    }
}
