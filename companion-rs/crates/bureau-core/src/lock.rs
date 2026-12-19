//! One companion per computer (single_instance.py): Python and Rust lock the same file.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

pub const LOCK_NAME: &str = "companion.lock";

/// What a second companion is told.
pub fn already_running() -> String {
    format!(
        "another Bureau companion is already running on this computer \
         (`{}` or the tray icon). Stop it first; two companions on one board keep replacing each other.",
        crate::command::run("run")
    )
}

pub struct InstanceLock {
    _file: File, // the OS releases the lock when this closes
}

/// How long `acquire_to_run` goes on trying: far longer than a look takes.
const LOOK: Duration = Duration::from_millis(500);

impl InstanceLock {
    /// `acquire` for a companion that is starting: `bureau doctor` finds out whether one runs by
    /// taking this lock for a moment, which must not make a real start give up.
    pub fn acquire_to_run(path: &Path) -> io::Result<Option<Self>> {
        let deadline = Instant::now() + LOOK;
        loop {
            match Self::acquire(path)? {
                None if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                answer => return Ok(answer),
            }
        }
    }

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

    #[test]
    fn a_start_outlasts_a_look_but_not_a_running_companion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOCK_NAME);
        let look = InstanceLock::acquire(&path).unwrap();
        let doctor = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(look);
        });
        let running = InstanceLock::acquire_to_run(&path).unwrap();
        assert!(running.is_some());
        doctor.join().unwrap();
        assert!(InstanceLock::acquire_to_run(&path).unwrap().is_none());
    }

    /// single_instance.py locks one byte with `msvcrt.locking`, which is `LockFile(h, 0, 0, 1, 0)`.
    #[cfg(windows)]
    #[test]
    fn excludes_a_python_style_lock_and_is_excluded_by_it() {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{LockFile, UnlockFile};

        let open = |path: &Path| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)
                .unwrap()
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOCK_NAME);

        let python = open(&path);
        let handle = HANDLE(python.as_raw_handle());
        unsafe { LockFile(handle, 0, 0, 1, 0) }.expect("the Python-style lock is free at first");
        assert!(
            InstanceLock::acquire(&path).unwrap().is_none(),
            "Python holds it: we must be refused"
        );
        unsafe { UnlockFile(handle, 0, 0, 1, 0) }.unwrap();
        drop(python);

        let ours = InstanceLock::acquire(&path).unwrap().expect("free again");
        let python = open(&path);
        assert!(
            unsafe { LockFile(HANDLE(python.as_raw_handle()), 0, 0, 1, 0) }.is_err(),
            "we hold it: a Python-style lock must fail"
        );
        drop(ours);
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
