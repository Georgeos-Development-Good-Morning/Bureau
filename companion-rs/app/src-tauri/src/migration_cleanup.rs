//! Removing the copy of the Python app that the installer keeps for a rollback
//! (`bureau_core::migrate`). The copy is kept for 24 hours; this runs the core's `cleanup` (the
//! same function `bureau-cli migrate cleanup` runs, with the 24 hour rule) when the tray app
//! starts and every `EVERY` after, so nobody has to. When the copy goes, so does the "Return to
//! the Python version" Start menu entry: `cleanup` deletes that one file by name from the Bureau
//! folder of the Start menu. Where the folders are comes in as `Dirs`, so tests use temp folders.

use std::time::Duration;

pub use bureau_core::migrate::Dirs;
use bureau_core::migrate::{self, Cleanup};
use tokio::sync::watch;

/// How often the copy's age is checked after the check at start. The copy is 24 hours old at
/// most this much later than it needs to be.
pub const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// One check: removes the copy if it is 24 hours old. Returns what was done, in words, when
/// something is worth a line in the log.
pub fn sweep(dirs: &Dirs, now_unix: u64) -> Option<String> {
    match migrate::cleanup(dirs, now_unix, false) {
        Ok(Cleanup::Removed) => Some("removed the rollback copy of the Python app".to_string()),
        Ok(Cleanup::NoCopy | Cleanup::TooEarly(_)) => None,
        Err(e) => Some(format!("couldn't remove the rollback copy: {e}")),
    }
}

/// Runs `sweep` now and then every `period` until `cancel` fires. `None` (the folders are not
/// usable, or not Windows) does nothing at all.
pub async fn run(dirs: Option<Dirs>, period: Duration, cancel: &mut watch::Receiver<bool>) {
    let Some(dirs) = dirs else { return };
    run_with(period, cancel, move || {
        if let Some(line) = sweep(&dirs, unix_now()) {
            tracing::info!("{line}");
        }
    })
    .await;
}

/// `f` now and after every `period`, on a blocking thread (it deletes folders), until `cancel`.
pub async fn run_with<F>(period: Duration, cancel: &mut watch::Receiver<bool>, f: F)
where
    F: Fn() + Send + Sync + 'static,
{
    let f = std::sync::Arc::new(f);
    loop {
        let once = f.clone();
        let _ = tokio::task::spawn_blocking(move || once()).await;
        let cancelled = async {
            loop {
                if *cancel.borrow() || cancel.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            () = tokio::time::sleep(period) => {}
            () = cancelled => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bureau_core::migrate::{ROLLBACK_SHORTCUT, SOAK_SECONDS};
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Temp folders with a rollback copy created at `created` and the menu entry beside Bureau's.
    fn world(created: u64) -> (tempfile::TempDir, Dirs) {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            config: root.path().join("Roaming/bureau"),
            data: root.path().join("Local/Bureau"),
            start_menu: root.path().join("Roaming/Programs"),
        };
        let info = format!(
            r#"{{"version":null,"original_dir":"x","created_unix":{created},"autostart":null,
            "uninstall_values":{{}},"files":[],"exe_sha256":""}}"#
        );
        write(&dirs.rollback().join("rollback.json"), &info);
        write(&dirs.rollback().join("python/Bureau.exe"), "old");
        write(
            &dirs.start_menu.join("Bureau").join(ROLLBACK_SHORTCUT),
            "lnk",
        );
        write(&dirs.start_menu.join("Bureau/Bureau.lnk"), "keep");
        (root, dirs)
    }

    #[test]
    fn a_young_copy_stays_and_an_old_one_goes_with_its_menu_entry_only() {
        let (_root, dirs) = world(1_000_000);
        assert_eq!(sweep(&dirs, 1_000_000 + SOAK_SECONDS - 1), None);
        assert!(dirs.rollback().exists());
        assert!(
            dirs.start_menu
                .join("Bureau")
                .join(ROLLBACK_SHORTCUT)
                .exists()
        );

        let said = sweep(&dirs, 1_000_000 + SOAK_SECONDS).unwrap();
        assert!(said.contains("removed"), "{said}");
        assert!(!dirs.rollback().exists());
        assert!(
            !dirs
                .start_menu
                .join("Bureau")
                .join(ROLLBACK_SHORTCUT)
                .exists()
        );
        assert!(dirs.start_menu.join("Bureau/Bureau.lnk").exists());
        assert_eq!(sweep(&dirs, u64::MAX), None, "nothing left to do");
    }

    #[test]
    fn a_damaged_copy_is_reported_and_kept() {
        let (_root, dirs) = world(0);
        write(&dirs.rollback().join("rollback.json"), "not json");
        let said = sweep(&dirs, u64::MAX).unwrap();
        assert!(said.contains("couldn't remove"), "{said}");
        assert!(dirs.rollback().exists());
    }

    #[tokio::test(start_paused = true)]
    async fn it_runs_at_start_then_every_period_until_cancelled() {
        let (tx, mut rx) = watch::channel(false);
        let runs = Arc::new(AtomicU32::new(0));
        let counter = runs.clone();
        let task = tokio::spawn(async move {
            run_with(EVERY, &mut rx, move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })
            .await;
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(runs.load(Ordering::SeqCst), 1, "once at start");
        tokio::time::sleep(EVERY).await;
        assert_eq!(runs.load(Ordering::SeqCst), 2, "again after 6 hours");
        tx.send(true).unwrap();
        task.await.unwrap();
        tokio::time::sleep(EVERY * 2).await;
        assert_eq!(runs.load(Ordering::SeqCst), 2, "quitting ends it");
    }

    #[tokio::test]
    async fn without_usable_folders_it_does_nothing_and_returns() {
        let (_tx, mut rx) = watch::channel(false);
        run(None, EVERY, &mut rx).await;
    }
}
