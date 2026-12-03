//! One companion per computer (single_instance.py): Python and Rust lock the same file.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::Path;

pub const LOCK_NAME: &str = "companion.lock";

pub const ALREADY_RUNNING: &str = "another Bureau companion is already running on this computer \
    (`bureau run` or the tray icon). Stop it first; two companions on one board keep replacing each other.";

pub struct InstanceLock {
    _file: File, // the OS releases the lock when this closes
}

impl InstanceLock {
    /// Some(lock) when this process now holds it; None when another companion does.
    pub fn acquire(path: &Path) -> io::Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(io::Error::other("the companion lock file is a symlink"));
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        file.set_len(0)?;
        write!(file, "{}", std::process::id())?;
        file.flush()?;
        Ok(Some(Self { _file: file }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOCK_NAME);
        let first = InstanceLock::acquire(&path)
            .unwrap()
            .expect("free at first");
        assert!(
            InstanceLock::acquire(&path).unwrap().is_none(),
            "a second holder must be refused"
        );
        drop(first);
        assert!(
            InstanceLock::acquire(&path).unwrap().is_some(),
            "free again once released"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOCK_NAME);
        std::os::unix::fs::symlink(dir.path().join("elsewhere"), &path).unwrap();
        assert!(InstanceLock::acquire(&path).is_err());
    }
}
