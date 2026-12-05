//! `bureau init` (`config.write_example`): create an example config.toml (the text is
//! `example_config.toml`: every section but `[board]` and the sample shortcuts is commented out).
//!
//! An existing config.toml is never overwritten or changed: the file is created with "must not
//! exist" semantics, so even two runs at once cannot clobber each other. The new file is
//! owner-only (calendar feed addresses in it are secrets).

use std::io::Write;
use std::path::Path;

use bureau_core::private::create_private_file;

use crate::console::Console;

pub const EXAMPLE: &str = include_str!("example_config.toml");

/// Returns the exit code: 0 whether the file was made or was already there.
pub fn run(dir: &Path, con: &mut dyn Console) -> i32 {
    let path = dir.join(bureau_core::config::CONFIG_FILE);
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("can't make {}: {e}", dir.display());
        return 1;
    }
    match create_private_file(&path) {
        Ok(mut file) => {
            let text = EXAMPLE.replace("\r\n", "\n");
            if let Err(e) = file
                .write_all(text.as_bytes())
                .and_then(|()| file.sync_all())
            {
                drop(file);
                let _ = std::fs::remove_file(&path);
                eprintln!("can't write {}: {e}", path.display());
                return 1;
            }
            con.say(&format!("config: {}", path.display()));
            0
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && !path.is_file() => {
            eprintln!("{} exists but is not a file; move it away", path.display());
            1
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            con.say(&format!(
                "config: {} (already there; left as it is)",
                path.display()
            ));
            0
        }
        Err(e) => {
            eprintln!("can't write {}: {e}", path.display());
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;

    #[test]
    fn the_example_is_valid_and_ready_to_pair() {
        let cfg = bureau_core::config::parse(EXAMPLE).expect("the example must parse");
        assert_eq!(cfg.board.host, "bureau.local");
        // Four sample shortcuts; everything else is commented out.
        let shortcuts = bureau_core::shortcuts::shortcuts(&cfg);
        assert_eq!(shortcuts.len(), 4);
        let mut sections: Vec<&String> = cfg.rest.keys().collect();
        sections.sort();
        assert_eq!(
            sections,
            ["board", "shortcuts"],
            "the rest is commented out"
        );
        assert!(!EXAMPLE.contains("uv sync") && !EXAMPLE.contains("--extra"));
        // No secret-looking value: placeholders only.
        assert!(!EXAMPLE.contains("BEGIN"));
    }

    #[test]
    fn it_creates_the_file_and_never_overwrites_one() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("bureau");
        let mut con = Script::default();
        assert_eq!(run(&sub, &mut con), 0);
        let path = sub.join("config.toml");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            EXAMPLE.replace("\r\n", "\n")
        );
        assert!(con.output().starts_with("config: "), "{}", con.output());
        assert!(!con.output().contains("already"));
        assert!(bureau_core::private::is_owner_only(&path).unwrap());

        std::fs::write(&path, "[board]\nhost = \"mine\"\n").unwrap();
        let mut con = Script::default();
        assert_eq!(run(&sub, &mut con), 0);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[board]\nhost = \"mine\"\n"
        );
        assert!(
            con.output().contains("already there; left as it is"),
            "{}",
            con.output()
        );
    }

    #[test]
    fn a_folder_named_config_toml_is_an_error_not_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("config.toml")).unwrap();
        let mut con = Script::default();
        // A directory is not a config: nothing is written over it, and it is an error.
        assert_eq!(run(dir.path(), &mut con), 1);
        assert!(dir.path().join("config.toml").is_dir());
    }
}
