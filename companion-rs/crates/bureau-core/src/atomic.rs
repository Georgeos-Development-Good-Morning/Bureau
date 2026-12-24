//! Replace a file in one step: write a private temporary file beside it, then rename it over the
//! target. A reader sees the old file or the new one, never half.
//! The temporary file and the replacing rename come from `tempfile` (on Windows its `persist` is
//! `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`, as `std::fs::rename` was).

use std::fs;
use std::io::{self, Write};
use std::path::Path;

static CONFIG_EDIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// How long an edit waits for another editor of the same file before giving up.
const CONFIG_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Held from the read to the rename of one config.toml edit: the process-wide mutex and an OS
/// lock on a file beside it. Dropped, both are released (the OS also releases on a crash).
pub struct ConfigEditGuard {
    _file: fs::File,
    _process: std::sync::MutexGuard<'static, ()>,
}

/// The one lock every read-edit-replace of the config file at `path` holds from the read to the
/// rename (`settings::write_config`, `light_layout::write_hidden` and `write_layout`, and the
/// CLI's `govee-scan --add`): edits made by the settings window, the board's hide/show and a
/// `bureau` command running in another process never lose one another's change. The lock is a
/// file of its own, `<name>.lock` beside the target (the target is replaced by rename, so it
/// can't carry the lock). Waits up to five seconds, then says the file is busy. Not held across
/// anything else; never take another lock while holding it.
pub fn config_edit_lock(path: &Path) -> io::Result<ConfigEditGuard> {
    let process = CONFIG_EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    let file = lock_file(
        &path.with_file_name(name),
        CONFIG_LOCK_WAIT,
        "the settings file is being changed by another Bureau program; try again in a moment",
    )?;
    Ok(ConfigEditGuard {
        _file: file,
        _process: process,
    })
}

/// Takes the OS lock on the file at `lock` (made if needed, never followed through a link),
/// waiting up to `wait` for another holder, in this process or another; then it fails with `busy`.
/// Closing the file, or a crash, lets it go.
pub fn lock_file(lock: &Path, wait: std::time::Duration, busy: &str) -> io::Result<fs::File> {
    if let Some(dir) = lock.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    refuse_link(lock)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("the lock file is not a plain file"));
    }
    let deadline = std::time::Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(io::Error::new(io::ErrorKind::WouldBlock, busy));
            }
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

pub fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    if path.file_name().is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no file name"));
    }
    // The replacement keeps the temporary file's ACL, so it is private from the start.
    let mut file = tempfile::Builder::new()
        .prefix(".")
        .make_in(dir, crate::private::create_private_file)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    // On error the temporary file is dropped, which deletes it.
    persist_retrying(file, path)
}

/// How many times, and how far apart, the replacing rename is tried again when Windows says
/// "Access is denied".
const RENAME_TRIES: u32 = 10;
const RENAME_PAUSE: std::time::Duration = std::time::Duration::from_millis(25);

/// Renames `file` over `path`. On Windows the rename is refused with "Access is denied" for as
/// long as someone else has the target open without sharing delete: the antivirus scanning the
/// copy just written (seen in about 2 runs in 100 of the settings tests), the search indexer, a
/// backup. That lasts milliseconds, so try a few times (about a quarter of a second at most)
/// before giving up; the error returned is the last one.
fn persist_retrying(mut file: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    for attempt in 1.. {
        match file.persist(path) {
            Ok(_) => return Ok(()),
            Err(e)
                if cfg!(windows)
                    && e.error.kind() == io::ErrorKind::PermissionDenied
                    && attempt < RENAME_TRIES =>
            {
                file = e.file;
                std::thread::sleep(RENAME_PAUSE);
            }
            Err(e) => return Err(e.error),
        }
    }
    unreachable!("the loop returns on success and on the last failed try")
}

/// Refuses a path that is a link: a symbolic link, or on Windows any
/// other reparse point such as a junction. A path that does not exist is fine. For files the
/// companion keeps next to config.toml, which someone else with write access to that folder could
/// point somewhere else.
pub fn refuse_link(path: &Path) -> io::Result<()> {
    let info = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if info.file_type().is_symlink() || reparse {
        return Err(io::Error::other(format!(
            "refusing linked path: {}",
            path.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_file_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board-diag.json");
        write(&path, b"one").unwrap();
        write(&path, b"two, longer").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two, longer");
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "a temporary file was left behind");
    }

    #[test]
    fn the_config_lock_excludes_a_second_handle_on_the_same_file() {
        // What a second process would do: open its own handle on the lock file and try.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let held = config_edit_lock(&path).unwrap();
        let other = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.path().join("config.toml.lock"))
            .unwrap();
        assert!(matches!(
            other.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        drop(held);
        assert!(other.try_lock().is_ok());
    }

    #[test]
    fn the_config_lock_waits_then_reports_busy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // Another process's hold, taken through a handle of our own, without the mutex.
        let lock = dir.path().join("config.toml.lock");
        let foreign = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .unwrap();
        foreign.lock().unwrap();
        let start = std::time::Instant::now();
        let err = config_edit_lock(&path).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        assert!(start.elapsed() >= std::time::Duration::from_secs(4));
        drop(foreign);
        assert!(config_edit_lock(&path).is_ok());
    }

    #[test]
    fn creates_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a").join("b").join("f");
        write(&path, b"x").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"x");
    }

    #[test]
    fn a_crash_mid_write_leaves_the_old_file_intact() {
        // A crash is a temporary file that was never renamed: the target is untouched, and the
        // next write is not confused by the leftover.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        write(&path, b"good").unwrap();
        fs::write(dir.path().join(".f.99999.0.tmp"), b"half a wri").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"good");
        write(&path, b"better").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"better");
    }

    #[test]
    fn a_failed_write_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a-folder");
        fs::create_dir(&target).unwrap();
        assert!(write(&target, b"x").is_err()); // cannot rename a file over a folder
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a-folder"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        write(&path, b"x").unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_refused_and_a_missing_path_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real"), dir.path().join("link"));
        std::fs::write(&real, "x").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(refuse_link(&link).unwrap_err().to_string().contains("link"));
        assert!(refuse_link(&real).is_ok());
        assert!(refuse_link(&dir.path().join("none")).is_ok());
    }
}
