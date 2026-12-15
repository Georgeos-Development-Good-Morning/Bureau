//! The one way to change config.toml: every writer (the settings window's settings and light
//! layout, the board's hide/show, `bureau govee-scan --add`) goes through `edit`, so each gets the
//! same guarantees without writing them again:
//!
//! 1. the config edit lock (`atomic::config_edit_lock`: the process-wide mutex and the OS lock
//!    on `config.toml.lock`) is held from the read to the rename, so two editors, in this process
//!    or another `bureau` program, never lose one another's change;
//! 2. the file is read safely: never through a link (`atomic::refuse_link`), capped at
//!    `MAX_CONFIG_BYTES`, UTF-8 only;
//! 3. the change is the caller's (with `toml_edit`, keeping the person's comments and layout, or
//!    by appending text); it sees the file as it is now, under the lock;
//! 4. the WHOLE result is read again with `config::parse` and every section reader: a result
//!    that would not load, or that reads worse (a section note the file didn't have, such as a
//!    light that would be left out), is refused and nothing is written;
//! 5. the file is replaced in one step (`atomic::write`), and only if the text changed.

use std::path::Path;

use super::{Config, MAX_CONFIG_BYTES, parse};
use crate::atomic;

/// What to do when there is no config.toml yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfMissing {
    /// Edit an empty file (a first setting creates it).
    Empty,
    /// Refuse: the edit only makes sense in a file that exists.
    Refuse,
}

/// Why nothing was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError<E> {
    /// The file couldn't be locked, read or replaced.
    Io(String),
    /// The change itself refused (its own error, as it gave it).
    Change(E),
    /// The result would not load, or has a problem the file didn't have; the text says which.
    Invalid(String),
}

impl<E: std::fmt::Display> std::fmt::Display for EditError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::Io(t) | EditError::Invalid(t) => f.write_str(t),
            EditError::Change(e) => e.fmt(f),
        }
    }
}

/// The file's text, as `edit` reads it: "" for a file that isn't there and `IfMissing::Empty`.
fn read<E>(path: &Path, if_missing: IfMissing) -> Result<String, EditError<E>> {
    atomic::refuse_link(path).map_err(|e| EditError::Io(e.to_string()))?;
    match crate::text::read_capped(path, MAX_CONFIG_BYTES) {
        Some(t) => Ok(t),
        None if std::fs::symlink_metadata(path)
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            match if_missing {
                IfMissing::Empty => Ok(String::new()),
                IfMissing::Refuse => Err(EditError::Io("there is no config.toml".into())),
            }
        }
        None => Err(EditError::Io(
            "config.toml is too large, isn't UTF-8 or can't be read".into(),
        )),
    }
}

/// Changes the config file at `path` (`dir/config.toml`) with `change`, which gets the text as it
/// is now and returns the new text (or refuses). Returns the config as it now reads. See the
/// module's notes for what is guaranteed.
pub fn edit<E>(
    path: &Path,
    if_missing: IfMissing,
    change: impl FnOnce(&str) -> Result<String, E>,
) -> Result<Config, EditError<E>> {
    let _editing = atomic::config_edit_lock(path).map_err(|e| EditError::Io(e.to_string()))?;
    let text = read(path, if_missing)?;
    let out = change(&text).map_err(EditError::Change)?;
    // Every later read is capped too: a result past the cap would lock the person out of edits.
    if out.len() as u64 > MAX_CONFIG_BYTES {
        return Err(EditError::Invalid(format!(
            "the change would make config.toml larger than {} KB",
            MAX_CONFIG_BYTES / 1024
        )));
    }
    let cfg = parse(&out).map_err(|e| EditError::Invalid(e.to_string()))?;
    // A file that didn't load can only get better; one that did must not read worse.
    if let Ok(before) = parse(&text) {
        let had = before.notes();
        if let Some(new) = cfg.notes().into_iter().find(|n| !had.contains(n)) {
            return Err(EditError::Invalid(format!(
                "the change would leave a new problem: {new}"
            )));
        }
    }
    if out != text {
        atomic::write(path, out.as_bytes()).map_err(|e| EditError::Io(e.to_string()))?;
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(text: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        (dir, path)
    }

    fn append(extra: &'static str) -> impl FnOnce(&str) -> Result<String, String> {
        move |t: &str| Ok(format!("{t}{extra}"))
    }

    #[test]
    fn an_edit_keeps_what_it_did_not_touch_and_returns_the_config_it_wrote() {
        let (_d, path) = file("# mine\n[board]\nhost = \"desk\" # here\n");
        let cfg = edit(
            &path,
            IfMissing::Refuse,
            append("[updates]\nrepo = \"me/mine\"\n"),
        )
        .unwrap();
        assert_eq!(cfg.updates().repo, "me/mine");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("# mine\n[board]\nhost = \"desk\" # here\n"),
            "{text}"
        );
    }

    #[test]
    fn a_result_that_would_not_load_is_refused_and_nothing_is_written() {
        let before = "# mine\n[board]\nhost = \"desk\"\n";
        let (_d, path) = file(before);
        for bad in [
            "[board\n",
            "[transit_app]\nhours = \"whenever\"\n[board]\ntls_port = 0\n",
        ] {
            let e = edit(&path, IfMissing::Refuse, |_: &str| {
                Ok::<_, String>(bad.to_string())
            });
            assert!(matches!(e, Err(EditError::Invalid(_))), "{bad}: {e:?}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        }
    }

    #[test]
    fn a_result_that_reads_worse_than_the_file_is_refused() {
        let (_d, path) = file("[[lights]]\nid = \"a\"\nkind = \"govee\"\nip = \"10.0.0.1\"\n");
        // a light the board would drop (its id is over 23 bytes): a new note
        let e = edit(
            &path,
            IfMissing::Refuse,
            append("[[lights]]\nid = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\nkind = \"govee\"\nip = \"10.0.0.2\"\n"),
        )
        .unwrap_err();
        assert!(
            matches!(&e, EditError::Invalid(n) if n.contains("23 bytes")),
            "{e:?}"
        );
        // a note the file already had does not stop an unrelated edit
        let (_d, path) = file("[[sites]]\nname = \"no url\"\n");
        assert!(
            edit(
                &path,
                IfMissing::Refuse,
                append("[updates]\nrepo = \"me/mine\"\n")
            )
            .is_ok()
        );
    }

    #[test]
    fn a_broken_file_can_be_fixed_by_an_edit() {
        let (_d, path) = file("[board]\nhost = \"\"\n");
        let cfg = edit(&path, IfMissing::Refuse, |t: &str| {
            Ok::<_, String>(t.replace("\"\"", "\"desk\""))
        })
        .unwrap();
        assert_eq!(cfg.board.host, "desk");
    }

    #[test]
    fn the_change_sees_the_file_as_it_is_and_its_refusal_is_passed_on() {
        let (_d, path) = file("x = 1\n");
        let e = edit(&path, IfMissing::Refuse, |t: &str| {
            assert_eq!(t, "x = 1\n");
            Err::<String, _>("no thanks")
        });
        assert_eq!(e.unwrap_err(), EditError::Change("no thanks"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "x = 1\n");
    }

    #[test]
    fn a_missing_file_is_empty_or_refused_as_asked_and_an_unchanged_text_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert!(matches!(
            edit(&path, IfMissing::Refuse, append("x = 1\n")),
            Err(EditError::Io(_))
        ));
        assert!(!path.exists());
        edit(&path, IfMissing::Empty, |t: &str| {
            Ok::<_, String>(t.to_string())
        })
        .unwrap();
        assert!(!path.exists(), "nothing changed, nothing written");
        edit(&path, IfMissing::Empty, append("[board]\nhost = \"h\"\n")).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[board]\nhost = \"h\"\n"
        );
    }

    #[test]
    fn a_file_too_large_or_not_utf8_is_not_edited() {
        let (_d, path) = file("");
        std::fs::write(&path, vec![b'#'; MAX_CONFIG_BYTES as usize + 1]).unwrap();
        assert!(matches!(
            edit(&path, IfMissing::Refuse, append("")),
            Err(EditError::Io(_))
        ));
        std::fs::write(&path, b"x = \"\xff\"\n").unwrap();
        assert!(matches!(
            edit(&path, IfMissing::Refuse, append("")),
            Err(EditError::Io(_))
        ));
    }

    #[test]
    fn fixing_some_of_several_stale_layout_ids_is_not_a_new_problem() {
        let (_d, path) = file("[light_board]\norder = [\"a\", \"b\"]\n");
        let cfg = edit(&path, IfMissing::Refuse, |t: &str| {
            Ok::<_, String>(t.replace("\"a\", ", ""))
        })
        .unwrap();
        assert_eq!(
            cfg.notes(),
            ["light_board.order names no light or group: b"]
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[light_board]\norder = [\"b\"]\n"
        );
    }

    #[test]
    fn a_new_problem_is_named_as_such() {
        let (_d, path) = file("");
        let e = edit(
            &path,
            IfMissing::Refuse,
            append("[light_board]\norder = [\"x\"]\n"),
        );
        match e {
            Err(EditError::Invalid(t)) => assert!(
                t.starts_with("the change would leave a new problem: "),
                "{t}"
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_result_past_the_size_cap_is_refused() {
        let (_d, path) = file("");
        let e = edit(&path, IfMissing::Refuse, |_: &str| {
            Ok::<_, String>("#".repeat(MAX_CONFIG_BYTES as usize + 1))
        });
        assert!(matches!(e, Err(EditError::Invalid(_))), "{e:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_is_not_edited() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        std::fs::write(&real, "").unwrap();
        let path = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&real, &path).unwrap();
        assert!(matches!(
            edit(&path, IfMissing::Refuse, append("x = 1\n")),
            Err(EditError::Io(_))
        ));
    }
}
