//! `bureau omp-setup`: show omp (oh-my-pi) agent sessions on the board's Agents
//! page.
//!
//! Writes one small omp extension (`bureau.ts` in omp's user extensions folder, the text is
//! `omp_extension.ts`). On a few agent events it runs the same `claude-hook` command as Claude
//! Code, with a Claude-shaped event on stdin plus `"agent": "omp"`, so the board's Agents page
//! shows omp sessions next to Claude Code's, marked "omp":
//!
//! ```text
//! agent starts a turn          -> UserPromptSubmit           -> Working
//! the `ask` tool asks you      -> PermissionRequest          -> Has a question
//! you answered                 -> PostToolUse                -> Working
//! the turn ends                -> Notification(idle_prompt)  -> Waiting for you
//! session starts / switches    -> SessionStart
//! session closes               -> SessionEnd                 -> gone
//! ```
//!
//! An open session is waiting for you between turns, so it stays on the board: every
//! `HEARTBEAT_MIN` minutes the extension sends its last state again. That also brings it back
//! when the companion has missed an event.
//!
//! Only the main agent counts (subagents and advisors are skipped). What leaves omp is the event
//! name, a SHA-256 of the session id, the project folder's name and the tool name; prompts, tool
//! input and replies never do.
//!
//! The extension starts this program (the path of the running `bureau-cli`, see
//! `claude_setup::hook_program`) with the arguments `["claude-hook"]`, with no shell, so there is
//! no quoting.
//!
//! Shows what it would write and writes nothing unless given `--write`.

use std::path::{Path, PathBuf};

use bureau_core::atomic;
use bureau_core::command;

use crate::claude_setup::{spool_off, spool_on};
use crate::console::Console;

pub const EXTENSION_FILE: &str = "bureau.ts";
const MARK: &str = "Written by `bureau omp-setup`";
/// The companion forgets a working session after 30 minutes without an event (one that waits for
/// you, after 8 hours).
const HEARTBEAT_MIN: u64 = 5;
const TEMPLATE: &str = include_str!("omp_extension.ts");

/// omp's user extensions folder (`PI_CODING_AGENT_DIR` moves the agent folder).
pub fn extensions_dir() -> PathBuf {
    let agent = std::env::var_os("PI_CODING_AGENT_DIR")
        .filter(|v| !v.is_empty())
        .map(|v| expand_home(&v.to_string_lossy()));
    agent
        .unwrap_or_else(|| home().join(".omp").join("agent"))
        .join("extensions")
}

fn home() -> PathBuf {
    let var = |n: &str| {
        std::env::var_os(n)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let (first, second) = if cfg!(windows) {
        ("USERPROFILE", "HOME")
    } else {
        ("HOME", "USERPROFILE")
    };
    var(first).or_else(|| var(second)).unwrap_or_default()
}

/// `~` and `~/x` as the person's home folder.
pub fn expand_home(text: &str) -> PathBuf {
    match text.strip_prefix('~') {
        Some("") => home(),
        Some(rest) if rest.starts_with(['/', '\\']) => home().join(&rest[1..]),
        _ => PathBuf::from(text),
    }
}

/// The extension with the program at `exe` (started without a shell, so no quoting).
pub fn extension_source(exe: &Path) -> String {
    let program = serde_json::to_string(&exe.to_string_lossy()).unwrap_or_default();
    TEMPLATE
        .replace("\r\n", "\n")
        .replace("__HOOK_ARGS__", "[\"claude-hook\"]")
        .replace("__HEARTBEAT_MS__", &(HEARTBEAT_MIN * 60_000).to_string())
        .replace("__PROGRAM__", &program)
}

fn is_ours(text: &str) -> bool {
    text.starts_with(&format!("// {MARK} "))
}

/// Bureau's extension is in `dir` (omp's extensions folder).
pub fn is_installed(dir: &Path) -> bool {
    std::fs::read(dir.join(EXTENSION_FILE)).is_ok_and(|b| is_ours(&String::from_utf8_lossy(&b)))
}

/// `bureau omp-setup`: returns the exit code. `dir` is omp's extensions folder, `spool` the
/// Claude hooks' spool, `claude` whether Claude Code's hooks or status line still report through
/// it.
#[allow(clippy::too_many_arguments)]
pub fn run(
    write: bool,
    undo: bool,
    dir: &Path,
    spool: &Path,
    claude: bool,
    exe: &Path,
    con: &mut dyn Console,
) -> i32 {
    let path = dir.join(EXTENSION_FILE);
    con.say(&format!("omp extension: {}", path.display()));
    let existing = match atomic::refuse_link(&path).and_then(|()| {
        if path.is_file() {
            std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned())
        } else {
            Ok(String::new())
        }
    }) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    let ours = is_ours(&existing);
    if path.exists() && !ours {
        eprintln!("error: that file isn't Bureau's; move it away first");
        return 1;
    }
    if undo {
        if !ours {
            con.say("  not installed");
            return 0;
        }
        if !write {
            con.say(&format!(
                "\nNothing removed. Run `{}` to delete it.",
                command::run("omp-setup --remove --write")
            ));
            return 0;
        }
        if let Err(e) = std::fs::remove_file(&path) {
            eprintln!("error: {e}");
            return 1;
        }
        con.say("  removed (new omp sessions no longer report to the board)");
        // Nobody reports any more: what they left goes too, as with `claude-setup --remove`.
        if !claude && let Err(e) = spool_off(spool) {
            eprintln!("error: {e}");
            return 1;
        }
        return 0;
    }

    let source = extension_source(exe);
    let current = ours && existing == source;
    if !write {
        if current {
            con.say("  already installed");
        } else {
            con.say(&format!(
                "  would write the extension (run `{}`)",
                command::run("omp-setup --write")
            ));
        }
        con.say(
            "\nThe board shows omp sessions on its Claude Code page, so Bureau's config.toml needs:\n\n[claude]\nenabled = true",
        );
        return 0;
    }
    let done = spool_on(spool).and_then(|()| {
        if current {
            return Ok(false);
        }
        atomic::write(&path, source.as_bytes()).map(|()| true)
    });
    match done {
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
        Ok(false) => {
            con.say("  already installed");
            0
        }
        Ok(true) => {
            con.say("  written. New omp sessions report to the board (restart running ones).");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;

    fn exe() -> PathBuf {
        PathBuf::from("/opt/bureau/bureau-cli")
    }

    fn go(dir: &Path, spool: &Path, write: bool, undo: bool) -> (i32, String) {
        with_claude(true, dir, spool, write, undo)
    }

    fn with_claude(
        claude: bool,
        dir: &Path,
        spool: &Path,
        write: bool,
        undo: bool,
    ) -> (i32, String) {
        let mut con = Script::default();
        let code = run(write, undo, dir, spool, claude, &exe(), &mut con);
        (code, con.output())
    }

    #[test]
    fn removing_the_last_reporter_clears_the_spool() {
        let tmp = tempfile::tempdir().unwrap();
        let (ext, spool) = (tmp.path().join("extensions"), tmp.path().join("spool"));
        assert_eq!(go(&ext, &spool, true, false).0, 0);
        assert_eq!(with_claude(false, &ext, &spool, false, true).0, 0);
        assert!(spool.is_dir(), "a dry run");
        assert_eq!(go(&ext, &spool, true, true).0, 0);
        assert!(spool.is_dir(), "Claude Code still reports");
        assert_eq!(go(&ext, &spool, true, false).0, 0);
        assert_eq!(with_claude(false, &ext, &spool, true, true).0, 0);
        assert!(!spool.exists());
    }

    #[test]
    fn setup_writes_removes_and_leaves_other_files_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let (ext, spool) = (tmp.path().join("extensions"), tmp.path().join("spool"));
        let file = ext.join(EXTENSION_FILE);

        assert_eq!(go(&ext, &spool, false, false).0, 0); // a dry run
        assert!(!file.exists() && !spool.exists() && !is_installed(&ext));

        assert_eq!(go(&ext, &spool, true, false).0, 0);
        assert!(file.is_file() && is_installed(&ext));
        // Without the spool `claude-hook` drops every event (omp set up before Claude).
        assert!(spool.is_dir());

        let (code, out) = go(&ext, &spool, true, false);
        assert_eq!(code, 0);
        assert!(out.contains("already installed"), "{out}");
        assert_eq!(
            go(&ext, &spool, false, false)
                .1
                .matches("already installed")
                .count(),
            1
        );

        let (code, out) = go(&ext, &spool, false, true);
        assert_eq!(code, 0);
        assert!(out.contains("Nothing removed") && file.exists(), "{out}");
        assert_eq!(go(&ext, &spool, true, true).0, 0);
        assert!(!file.exists());
        assert!(go(&ext, &spool, true, true).1.contains("not installed"));

        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(&file, "// someone else's extension\n").unwrap();
        assert!(!is_installed(&ext));
        assert_eq!(go(&ext, &spool, true, false).0, 1);
        assert_eq!(go(&ext, &spool, true, true).0, 1);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "// someone else's extension\n"
        );
    }

    #[test]
    fn a_changed_program_path_rewrites_our_own_file() {
        let tmp = tempfile::tempdir().unwrap();
        let (ext, spool) = (tmp.path().join("e"), tmp.path().join("s"));
        assert_eq!(go(&ext, &spool, true, false).0, 0);
        let mut con = Script::default();
        let moved = Path::new(r"C:\Users\me\AppData\Local\Programs\Bureau\bureau-cli.exe");
        assert_eq!(run(true, false, &ext, &spool, true, moved, &mut con), 0);
        let text = std::fs::read_to_string(ext.join(EXTENSION_FILE)).unwrap();
        assert!(text.contains(r#"const PROGRAM = "C:\\Users\\me\\AppData\\Local\\Programs\\Bureau\\bureau-cli.exe";"#), "{text}");
        assert!(con.output().contains("written"), "{}", con.output());
    }

    #[test]
    fn the_extension_runs_the_hook_without_a_shell_and_sends_only_what_it_should() {
        let source = extension_source(&exe());
        assert!(source.starts_with("// Written by `bureau omp-setup` "));
        assert!(source.contains("const HOOK_ARGS = [\"claude-hook\"];"));
        assert!(source.contains("const PROGRAM = \"/opt/bureau/bureau-cli\";"));
        assert!(source.contains("cwd: tmpdir()"));
        assert!(source.contains(r#"cwd: String(ctx?.cwd ?? "")"#));
        assert!(source.contains("300000"), "five minutes between heartbeats");
        assert!(!source.contains("__"), "a placeholder was left: {source}");
        assert!(!source.contains("shell: true") && !source.contains("PYTHON"));
        assert!(!source.contains('\r'));
    }

    #[test]
    fn the_extension_takes_a_path_with_quotes_and_dollars_as_plain_text() {
        let weird = Path::new("/x/a\"b $(c)`d`/bureau-cli");
        let source = extension_source(weird);
        assert!(
            source.contains(r#"const PROGRAM = "/x/a\"b $(c)`d`/bureau-cli";"#),
            "{source}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_extension_file_or_spool_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let (ext, spool) = (tmp.path().join("extensions"), tmp.path().join("spool"));
        std::fs::create_dir(&ext).unwrap();
        let (path, target) = (ext.join(EXTENSION_FILE), tmp.path().join("missing"));
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert_eq!(go(&ext, &spool, true, false).0, 1);
        assert!(
            std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(!target.exists());

        let tmp2 = tempfile::tempdir().unwrap();
        let real = tmp2.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let linked = tmp2.path().join("spool");
        std::os::unix::fs::symlink(&real, &linked).unwrap();
        assert_eq!(go(&tmp2.path().join("ext"), &linked, true, false).0, 1);
        assert!(!tmp2.path().join("ext").join(EXTENSION_FILE).exists());
    }

    #[test]
    fn a_leading_tilde_is_the_home_folder() {
        assert_eq!(expand_home("/a/b"), PathBuf::from("/a/b"));
        assert_eq!(expand_home("~x"), PathBuf::from("~x"));
        assert!(expand_home("~/x").ends_with("x"));
    }
}
