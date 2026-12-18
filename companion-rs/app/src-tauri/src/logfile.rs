//! The tray app's log: one file in the config folder, rotated by size (spec: "logs on disk
//! rotated and capped"). A full disk or a locked file never stops the app: write errors are
//! swallowed.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bureau_core::logging::MakeWriter;

pub const LOG_NAME: &str = "bureau-tray.log";
/// A log never grows past this; the previous one is kept once as `.1`, so two of these at most.
pub const LIMIT: u64 = 1024 * 1024;

struct Inner {
    path: PathBuf,
    file: Option<File>,
    written: u64,
    limit: u64,
}

impl Inner {
    /// Opens the log for appending, unless the path is a link or can't be checked: then there
    /// is no file and nothing is written (a link could send the log anywhere).
    fn open_file(&self) -> Option<File> {
        bureau_core::atomic::refuse_link(&self.path).ok()?;
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .ok()
    }

    fn open(&mut self) {
        self.file = self.open_file();
        self.written = self
            .file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
        if self.written >= self.limit {
            self.rotate();
        }
    }

    fn rotate(&mut self) {
        self.file = None;
        let old = self.path.with_extension("log.1");
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&self.path, &old);
        self.file = self.open_file();
        self.written = 0;
    }
}

#[derive(Clone)]
pub struct LogFile(Arc<Mutex<Inner>>);

impl LogFile {
    pub fn open(path: &Path) -> Self {
        Self::with_limit(path, LIMIT)
    }

    pub fn with_limit(path: &Path, limit: u64) -> Self {
        let mut inner = Inner {
            path: path.to_path_buf(),
            file: None,
            written: 0,
            limit,
        };
        inner.open();
        Self(Arc::new(Mutex::new(inner)))
    }
}

impl Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // A panic while the lock was held (unwinding is on) must not silence the log for good.
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if g.written >= g.limit {
            g.rotate();
        }
        if let Some(f) = g.file.as_mut()
            && f.write_all(buf).is_ok()
        {
            g.written += buf.len() as u64;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl MakeWriter<'_> for LogFile {
    type Writer = LogFile;
    fn make_writer(&self) -> LogFile {
        self.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_by_size_and_keeps_one_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_NAME);
        let mut log = LogFile::with_limit(&path, 100);
        for _ in 0..50 {
            log.write_all(b"0123456789\n").unwrap();
        }
        let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
        assert!(size(&path) <= 100 + 11, "{}", size(&path));
        let old = dir.path().join("bureau-tray.log.1");
        assert!(size(&old) > 0 && size(&old) <= 100 + 11);
        let names = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(names, 2, "a log and one old log, nothing else");
    }

    #[test]
    fn a_link_in_place_of_the_log_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("elsewhere.txt");
        std::fs::write(&target, b"keep").unwrap();
        let path = dir.path().join(LOG_NAME);
        // a symlink needs a privilege on Windows: without it there is nothing to test
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&target, &path).is_ok();
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&target, &path).is_ok();
        if !made {
            return;
        }
        let mut log = LogFile::with_limit(&path, 100);
        for _ in 0..30 {
            log.write_all(
                b"0123456789
",
            )
            .unwrap();
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    }

    #[test]
    fn an_old_big_log_is_rotated_when_opened() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_NAME);
        std::fs::write(&path, vec![b'x'; 300]).unwrap();
        let _ = LogFile::with_limit(&path, 100);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        assert_eq!(
            std::fs::metadata(dir.path().join("bureau-tray.log.1"))
                .unwrap()
                .len(),
            300
        );
    }
}
