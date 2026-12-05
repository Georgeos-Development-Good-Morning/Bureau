//! Replace a file in one step: write a private temporary file beside it, then rename it over the
//! target (paths.py `atomic_write_bytes`). A reader sees the old file or the new one, never half.
//! The temporary file and the replacing rename come from `tempfile` (on Windows its `persist` is
//! `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`, as `std::fs::rename` was).

use std::fs;
use std::io::{self, Write};
use std::path::Path;

static CONFIG_EDIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The one lock every read-edit-replace of config.toml holds from the read to the rename
/// (`settings::write_config`, `light_layout::write_hidden` and `write_layout`): two edits in
/// this process, made by the settings window and by the board's hide/show, never lose one
/// another's change. Not held across anything else; never take another lock while holding it.
pub fn config_edit_lock() -> std::sync::MutexGuard<'static, ()> {
    CONFIG_EDIT.lock().unwrap_or_else(|e| e.into_inner())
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
    let mut file = tempfile::Builder::new().prefix(".").tempfile_in(dir)?;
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

/// Refuses a path that is a link (net.py `refuse_link`): a symbolic link, or on Windows any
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
