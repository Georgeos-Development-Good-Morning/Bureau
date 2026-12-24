//! `bureau claude-setup`: add (or remove) Bureau's hooks and status line in
//! Claude Code's settings.json.
//!
//! Shows what it would change and writes nothing unless given `--write`. Existing hooks are kept
//! (ours is appended next to them); an existing status line is kept by wrapping it
//! (`bureau-cli claude-statusline --then "<your command>"`), and `--remove` puts it back. A backup
//! of settings.json is made before every write, and the file is replaced in one step
//! (`bureau_core::atomic`). A settings.json that isn't a JSON object, or has `hooks` of the wrong
//! shape, is never touched.
//!
//! The commands written are the path of the running program followed by `claude-hook` /
//! `claude-statusline`: the installer's `bureau-cli.exe`, so the hooks work without Bureau on the
//! PATH and keep working after a self-update (same folder, same file name).
//!
//! Differences from Python: the commands name this program instead of `python -P -m bureau`; the
//! note when a command is refreshed says "the program's path changed"; JSON integers beyond 64
//! bits are not kept exactly (Python's are); the file's permission bits are kept on Unix as
//! Python does, but a new file is written 0600 by `atomic::write` in both.

use std::path::{Path, PathBuf};

use bureau_core::atomic;
use bureau_core::claude::{DISABLED_MARKER, is_spool_file};
use bureau_core::command;
use serde_json::{Map, Value, json};

use crate::console::Console;

pub const HOOK_ACTION: &str = "claude-hook";
pub const STATUS_ACTION: &str = "claude-statusline";
/// The events Python's `claude-setup` hooks (the board also understands `SubagentStop`, which
/// Claude Code only sends when asked; Python never asked, so neither does this).
pub const EVENTS: [&str; 7] = [
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "Notification",
    "Stop",
];
const HOOK_TIMEOUT_S: u64 = 5;
/// A settings.json bigger than this is not one.
const MAX_SETTINGS_BYTES: u64 = 8 << 20;

#[derive(Debug, PartialEq, Eq)]
pub struct SetupError(pub String);

impl std::fmt::Display for SetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn err<T>(text: impl Into<String>) -> Result<T, SetupError> {
    Err(SetupError(text.into()))
}

/// `$CLAUDE_CONFIG_DIR/settings.json`, else `~/.claude/settings.json`.
pub fn settings_path() -> PathBuf {
    let base = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    base.unwrap_or_else(|| home().join(".claude"))
        .join("settings.json")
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

// ---- shell words ----------------------------------------------------------------------------

/// Python's `shlex.quote`.
pub fn shell_quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\"'\"'"))
}

const PUNCTUATION: &str = "();<>|&";

/// Python's `shlex.split` (POSIX rules, no comments); with `punctuation` also as
/// `shlex.shlex(..., posix=True, punctuation_chars=True)` with `whitespace_split` reads it, where
/// an unquoted `;`, `&&`, `|` ... ends a word and is a word of its own. None for what Python
/// raises on: an unclosed quote or a trailing backslash.
pub fn shell_split(text: &str, punctuation: bool) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => {
                if in_word {
                    out.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            '\\' => {
                word.push(chars.next()?);
                in_word = true;
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        ch => word.push(ch),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => {
                            let next = chars.next()?;
                            if next != '"' && next != '\\' {
                                word.push('\\');
                            }
                            word.push(next);
                        }
                        ch => word.push(ch),
                    }
                }
            }
            c if punctuation && PUNCTUATION.contains(c) => {
                if in_word {
                    out.push(std::mem::take(&mut word));
                    in_word = false;
                }
                let mut run = String::from(c);
                while let Some(&p) = chars.peek() {
                    if !PUNCTUATION.contains(p) {
                        break;
                    }
                    run.push(p);
                    chars.next();
                }
                out.push(run);
            }
            c => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(word);
    }
    Some(out)
}

// ---- the commands ---------------------------------------------------------------------------

/// The program path, quoted for the shell Claude Code uses (`sh -c`, or Git Bash on Windows; and
/// PowerShell when Git Bash is missing). No quoted form works in both shells, but a plain
/// forward-slash path does, so on Windows it is left bare whenever that is safe.
pub fn program_command(exe: &str, windows: bool) -> String {
    if windows {
        let path = exe.replace('\\', "/");
        if !path.is_empty()
            && path
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_./:-".contains(c))
        {
            return path;
        }
        let quoted = shell_quote(&path);
        return if quoted == path {
            format!("'{path}'")
        } else {
            quoted
        };
    }
    shell_quote(exe)
}

/// True when a generated Windows command is quoted and so only runs under Git Bash.
pub fn windows_needs_git_bash(command: &str) -> bool {
    command.starts_with(['\'', '"'])
}

/// The command-line program to run for a hook: the running program, unless that is the tray app
/// (`Bureau.exe`), which has a `bureau-cli.exe` beside it that does hooks.
pub fn hook_program(current: &Path) -> PathBuf {
    if current.file_name().is_some_and(|n| n == "Bureau.exe") {
        return current.with_file_name("bureau-cli.exe");
    }
    current.to_path_buf()
}

/// (hook command, status-line command) for the program at `exe`.
pub fn commands(exe: &Path, windows: bool) -> (String, String) {
    let prefix = program_command(&exe.to_string_lossy(), windows);
    (
        format!("{prefix} {HOOK_ACTION}"),
        format!("{prefix} {STATUS_ACTION}"),
    )
}

/// What `commands` gives for the running program.
pub fn current_commands() -> (String, String) {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("bureau"));
    commands(&hook_program(&exe), cfg!(windows))
}

/// What to merge by hand into settings.json.
pub fn snippet(hook_cmd: &str, status_cmd: &str) -> Value {
    let mut hooks = Map::new();
    for ev in EVENTS {
        hooks.insert(ev.into(), json!([{ "hooks": [hook_handler(hook_cmd)] }]));
    }
    json!({ "hooks": hooks, "statusLine": { "type": "command", "command": status_cmd } })
}

fn hook_handler(command: &str) -> Value {
    json!({"type": "command", "command": command, "timeout": HOOK_TIMEOUT_S})
}

/// Is this handler a Bureau one for `action`: exactly `<program> [-P|-I] [-m bureau] <action>`
/// (older installs ran Python), or for the status line also `--then <command>`? A command that
/// merely mentions Bureau, or chains something after it, is someone else's.
pub fn is_ours(handler: &Value, action: &str) -> bool {
    let Some(h) = handler.as_object() else {
        return false;
    };
    if h.get("type").is_some_and(|t| t.as_str() != Some("command")) {
        return false;
    }
    let Some(command) = h.get("command").and_then(Value::as_str) else {
        return false;
    };
    let Some(parts) = shell_split(command, true).filter(|p| !p.is_empty()) else {
        return false;
    };
    // `$HOME/bureau-cli` or `` `x`/bureau `` is a shell expansion, not a program we wrote.
    if parts[0].contains(['$', '`']) {
        return false;
    }
    let exe = parts[0]
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_lowercase()
        .trim_end_matches(".exe")
        .to_string();
    let ours = exe == "bureau-cli" || exe == "bureau";
    let python = {
        let digits = exe
            .strip_prefix("pythonw")
            .or_else(|| exe.strip_prefix("python"));
        digits.is_some_and(|d| {
            d.is_empty()
                || (d.chars().all(|c| c.is_ascii_digit() || c == '.')
                    && d.starts_with(|c: char| c.is_ascii_digit())
                    && d.split('.').count() <= 2
                    && d.split('.').all(|p| !p.is_empty()))
        })
    };
    if !(ours || python) {
        return false;
    }
    let mut args: &[String] = &parts[1..];
    if matches!(args.first().map(String::as_str), Some("-P" | "-I")) {
        args = &args[1..];
    }
    if args.len() >= 2 && args[0] == "-m" && args[1] == "bureau" {
        args = &args[2..];
    } else if !ours {
        return false;
    }
    if args == [action] {
        return true;
    }
    if action != STATUS_ACTION || args.first().map(String::as_str) != Some(action) {
        return false;
    }
    (args.len() == 3 && args[1] == "--then") || (args.len() == 2 && args[1].starts_with("--then="))
}

/// The wrapped command in `... claude-statusline --then '<cmd>'`, if any.
fn then_of(command: &str) -> Option<String> {
    let parts = shell_split(command, false)?;
    // Only what follows the action word: `claude-statusline --then <cmd>`.
    let at = parts.iter().position(|p| p == STATUS_ACTION)?;
    let next = parts.get(at + 1)?;
    if next == "--then" {
        return parts.get(at + 2).cloned();
    }
    next.strip_prefix("--then=").map(str::to_string)
}

fn hooks_of(group: &Value) -> Option<&Vec<Value>> {
    group.as_object()?.get("hooks")?.as_array()
}

fn has_ours(groups: Option<&Value>) -> bool {
    groups.and_then(Value::as_array).is_some_and(|gs| {
        gs.iter()
            .filter_map(hooks_of)
            .flatten()
            .any(|h| is_ours(h, HOOK_ACTION))
    })
}

fn command_of(h: &Value) -> &str {
    h.get("command").and_then(Value::as_str).unwrap_or("")
}

/// settings + our hooks and status line. Idempotent; never drops anything of the user's.
pub fn merge(
    settings: &Value,
    hook_cmd: &str,
    status_cmd: &str,
) -> Result<(Value, Vec<String>), SetupError> {
    let Some(settings) = settings.as_object() else {
        return err("settings.json is not a JSON object");
    };
    let mut out = settings.clone();
    let mut notes = Vec::new();
    let hooks = out
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(hooks) = hooks.as_object_mut() else {
        return err("\"hooks\" in settings.json is not an object; not touching it");
    };
    let (mut added, mut updated) = (Vec::new(), Vec::new());
    for event in EVENTS {
        match hooks.get(event) {
            Some(g) if !g.is_array() => {
                return err(format!(
                    "\"hooks.{event}\" in settings.json is not a list; not touching it"
                ));
            }
            _ => {}
        }
        if has_ours(hooks.get(event)) {
            // Already installed: refresh the command if the program moved.
            if let Some(Value::Array(groups)) = hooks.get_mut(event) {
                for group in groups {
                    let Some(Value::Array(list)) = group.get_mut("hooks") else {
                        continue;
                    };
                    for h in list {
                        if is_ours(h, HOOK_ACTION) && command_of(h) != hook_cmd {
                            h["command"] = Value::String(hook_cmd.to_string());
                            if !updated.contains(&event) {
                                updated.push(event);
                            }
                        }
                    }
                }
            }
            continue;
        }
        let group = json!({ "hooks": [hook_handler(hook_cmd)] });
        match hooks.get_mut(event) {
            Some(Value::Array(groups)) => groups.push(group),
            _ => {
                hooks.insert(event.into(), Value::Array(vec![group]));
            }
        }
        added.push(event);
    }
    if !added.is_empty() {
        notes.push(format!("hooks: added for {}", added.join(", ")));
    }
    if !updated.is_empty() {
        notes.push(format!(
            "hooks: updated the command for {} (the program's path changed)",
            updated.join(", ")
        ));
    }
    if added.is_empty() && updated.is_empty() {
        notes.push("hooks: already installed".into());
    }

    let current = out.get("statusLine").filter(|v| !v.is_null()).cloned();
    match current {
        None => {
            out.insert(
                "statusLine".into(),
                json!({"type": "command", "command": status_cmd}),
            );
            notes.push("status line: added (shows the model and your plan usage)".into());
        }
        Some(cur) if is_ours(&cur, STATUS_ACTION) => {
            let then = then_of(command_of(&cur));
            let want = match &then {
                None => status_cmd.to_string(),
                Some(t) => format!("{status_cmd} --then {}", shell_quote(t)),
            };
            if command_of(&cur) != want {
                let mut updated = cur.clone();
                updated["command"] = Value::String(want);
                out.insert("statusLine".into(), updated);
                notes.push("status line: updated the command (the program's path changed)".into());
            } else {
                notes.push("status line: already installed".into());
            }
        }
        Some(cur)
            if cur.get("type").and_then(Value::as_str) == Some("command")
                && cur.get("command").is_some_and(Value::is_string) =>
        {
            let mut wrapped = cur.clone();
            wrapped["command"] = Value::String(format!(
                "{status_cmd} --then {}",
                shell_quote(command_of(&cur))
            ));
            out.insert("statusLine".into(), wrapped);
            notes.push(
                "status line: you already have one; it is kept and still shows, Bureau only \
                 reads the usage numbers on the way (wrapped with --then)"
                    .into(),
            );
        }
        Some(_) => notes.push(
            "status line: left alone (not a command status line); usage won't be shown".into(),
        ),
    }
    Ok((Value::Object(out), notes))
}

/// settings without our hooks; the status line we wrapped is put back.
pub fn remove(settings: &Value) -> Result<(Value, Vec<String>), SetupError> {
    let Some(settings) = settings.as_object() else {
        return err("settings.json is not a JSON object");
    };
    let mut out = settings.clone();
    let mut notes = Vec::new();
    let mut removed = 0usize;
    if let Some(Value::Object(hooks)) = out.get_mut("hooks") {
        let events: Vec<String> = hooks.keys().cloned().collect();
        for event in events {
            let Some(Value::Array(groups)) = hooks.get(&event).cloned() else {
                continue;
            };
            let mut kept_groups = Vec::new();
            let (before_event, had_groups) = (removed, !groups.is_empty());
            for mut group in groups {
                if let Some(Value::Array(list)) = group.get_mut("hooks") {
                    let before = list.len();
                    list.retain(|h| !is_ours(h, HOOK_ACTION));
                    removed += before - list.len();
                    // Only a group that we emptied goes; the person's own empty one stays.
                    if list.is_empty() && before > 0 {
                        continue;
                    }
                }
                kept_groups.push(group);
            }
            if kept_groups.is_empty() && had_groups && removed > before_event {
                hooks.shift_remove(&event);
            } else {
                hooks.insert(event, Value::Array(kept_groups));
            }
        }
        if hooks.is_empty() && removed > 0 {
            out.shift_remove("hooks");
        }
    }
    notes.push(if removed > 0 {
        format!("hooks: removed {removed}")
    } else {
        "hooks: none of ours found".into()
    });
    if let Some(cur) = out.get("statusLine").cloned()
        && is_ours(&cur, STATUS_ACTION)
    {
        match then_of(command_of(&cur)).filter(|p| !p.is_empty()) {
            Some(previous) => {
                let mut restored = cur.clone();
                restored["command"] = Value::String(previous);
                out.insert("statusLine".into(), restored);
                notes.push("status line: your previous one is back".into());
            }
            None => {
                out.shift_remove("statusLine");
                notes.push("status line: removed".into());
            }
        }
    }
    Ok((Value::Object(out), notes))
}

/// What `bureau doctor` shows: which of our hooks are installed in settings.json.
pub struct Status {
    pub settings: String,
    pub hooks: Vec<&'static str>,
    pub statusline: String,
}

/// Read-only look at settings.json.
pub fn status(path: &Path) -> Status {
    let none = |settings: String| Status {
        settings,
        hooks: Vec::new(),
        statusline: "none".into(),
    };
    let settings = match read_settings(path) {
        Ok(None) => return none("not found".into()),
        Ok(Some(s)) => s,
        Err(_) => return none("unreadable".into()),
    };
    let hooks = settings.get("hooks").and_then(Value::as_object);
    let installed = EVENTS
        .into_iter()
        .filter(|e| has_ours(hooks.and_then(|h| h.get(*e))))
        .collect();
    let line = match settings.get("statusLine").filter(|v| !v.is_null()) {
        None => "none".to_string(),
        Some(sl) if is_ours(sl, STATUS_ACTION) => {
            if then_of(command_of(sl)).is_some() {
                "bureau (wrapping yours)".into()
            } else {
                "bureau".into()
            }
        }
        Some(_) => "someone else's (usage not collected)".into(),
    };
    Status {
        settings: "found".into(),
        hooks: installed,
        statusline: line,
    }
}

/// Whether Claude Code reports to Bureau from these settings. A file that can't be read is taken
/// to: it can't be told, and `omp-setup --remove` must not clear what is still in use.
pub fn reports(path: &Path) -> bool {
    let s = status(path);
    s.settings == "unreadable" || !s.hooks.is_empty() || s.statusline.starts_with("bureau")
}

/// settings.json as JSON: None when there is no file; an error text when it can't be used.
fn read_settings(path: &Path) -> Result<Option<Value>, String> {
    Ok(read_settings_raw(path)?.map(|(value, _)| value))
}

/// The same, with the exact bytes that were parsed (what a backup must hold).
fn read_settings_raw(path: &Path) -> Result<Option<(Value, Vec<u8>)>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if meta.len() > MAX_SETTINGS_BYTES {
        return Err("too big to be a settings file".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    let value = serde_json::from_str::<Value>(text).map_err(|e| e.to_string())?;
    Ok(Some((value, bytes)))
}

/// A whole number of 2^53 or more that was read as a float (it didn't fit 64 bits): writing it
/// back would change it.
fn has_big_number(v: &Value) -> bool {
    const LIMIT: f64 = 9_007_199_254_740_992.0; // 2^53
    match v {
        Value::Number(n) => {
            !n.is_i64()
                && !n.is_u64()
                && n.as_f64()
                    .is_some_and(|f| f.fract() == 0.0 && f.abs() >= LIMIT)
        }
        Value::Array(a) => a.iter().any(has_big_number),
        Value::Object(o) => o.values().any(has_big_number),
        _ => false,
    }
}

// ---- files ----------------------------------------------------------------------------------

/// settings.json as Python writes it: two-space indent, non-ASCII kept, a final newline. Written
/// through a symbolic link to the real file, replaced in one step, with the old file's
/// permission bits kept (Unix).
fn write_json(path: &Path, data: &Value) -> std::io::Result<()> {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut text = serde_json::to_string_pretty(data).map_err(std::io::Error::other)?;
    text.push('\n');
    #[cfg(unix)]
    let mode = std::fs::metadata(&real).ok().map(|m| m.permissions());
    atomic::write(&real, text.as_bytes())?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        std::fs::set_permissions(&real, mode)?;
    }
    Ok(())
}

/// Creates the private spool folder: the hooks (Claude Code's and omp's) write only into an
/// existing one. Clears the "disabled" marker `--remove` leaves.
pub fn spool_on(spool: &Path) -> std::io::Result<()> {
    atomic::refuse_link(spool)?;
    if !spool.exists()
        && let Err(e) = bureau_core::private::create_private_dir(spool)
        && !spool.is_dir()
    {
        return Err(e);
    }
    atomic::refuse_link(spool)?;
    let marker = spool.join(DISABLED_MARKER);
    atomic::refuse_link(&marker)?;
    match std::fs::remove_file(&marker) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Removes the spool's own files and the folder. If other files stop it from going, a marker is
/// left so the hooks stop writing.
pub fn spool_off(spool: &Path) -> std::io::Result<()> {
    atomic::refuse_link(spool)?;
    if !spool.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(spool)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(is_spool_file(&name) || name == DISABLED_MARKER) {
            continue;
        }
        let path = entry.path();
        let plain = std::fs::symlink_metadata(&path)
            .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink());
        if plain && atomic::refuse_link(&path).is_ok() {
            let _ = std::fs::remove_file(&path);
        }
    }
    if std::fs::remove_dir(spool).is_err() {
        atomic::write(&spool.join(DISABLED_MARKER), b"disabled\n")?;
    }
    Ok(())
}

/// A copy of `data` (the bytes that were read from `path`) named `<name>.bureau-backup-<time>` (`-1`, `-2` ... if that exists), owner-only,
/// never over a file that is there.
pub fn backup(path: &Path, data: &[u8], now: f64) -> std::io::Result<PathBuf> {
    let stamp = crate::local_stamp(now);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let base = format!("{name}.bureau-backup-{stamp}");
    for n in 0.. {
        let target = path.with_file_name(if n == 0 {
            base.clone()
        } else {
            format!("{base}-{n}")
        });
        match bureau_core::private::create_private_file(&target) {
            Ok(mut file) => {
                use std::io::Write;
                if let Err(e) = file.write_all(data).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = std::fs::remove_file(&target);
                    return Err(e);
                }
                return Ok(target);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("the loop returns")
}

/// What one run of `claude-setup` is asked: `write` changes files, `undo` takes Bureau out.
pub struct Run<'a> {
    pub write: bool,
    pub undo: bool,
    pub path: &'a Path,
    pub spool: &'a Path,
    /// omp's extension is installed (`omp_setup::is_installed`): it reports through the same spool.
    pub omp: bool,
    pub now: f64,
    pub hook_cmd: &'a str,
    pub status_cmd: &'a str,
    pub windows: bool,
}

const ENABLE_HINT: &str = "[claude]\nenabled = true";

/// `bureau claude-setup`: returns the exit code.
pub fn run(r: &Run<'_>, con: &mut dyn Console) -> i32 {
    let (settings, original) = match read_settings_raw(r.path) {
        Ok(Some((s, bytes))) => (s, Some(bytes)),
        Ok(None) => (Value::Object(Map::new()), None),
        Err(why) => {
            eprintln!(
                "error: {} is not valid JSON ({why}); fix it first",
                r.path.display()
            );
            return 1;
        }
    };
    let result = if r.undo {
        remove(&settings)
    } else {
        merge(&settings, r.hook_cmd, r.status_cmd)
    };
    let (new, notes) = match result {
        Ok(x) => x,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    con.say(&format!("Claude Code settings: {}", r.path.display()));
    for n in &notes {
        con.say(&format!("  {n}"));
    }
    if r.windows && !r.undo && windows_needs_git_bash(r.hook_cmd) {
        con.say(
            "  note: this program's path has characters that need quoting, so these hooks only \
             run where Claude Code uses Git Bash (not PowerShell). Installing Git for Windows \
             fixes it.",
        );
    }
    if !r.write {
        if r.undo {
            con.say(&format!(
                "\nNothing written. Run `{}` to apply.",
                command::run("claude-setup --remove --write")
            ));
        } else {
            con.say(&format!(
                "\nMerge this into your settings.json (or run `{}`):\n",
                command::run("claude-setup --write")
            ));
            let text = serde_json::to_string_pretty(&snippet(r.hook_cmd, r.status_cmd))
                .unwrap_or_default();
            con.say(&text);
            con.say(&format!(
                "\nThen turn it on in Bureau's config.toml:\n\n{ENABLE_HINT}"
            ));
        }
        return 0;
    }
    // Only a file that would be rewritten has to survive the round trip.
    if new != settings && has_big_number(&settings) {
        let how = if r.undo {
            "remove Bureau's hooks and status line by hand"
        } else {
            "merge by hand (run without --write to see what to add)"
        };
        eprintln!(
            "error: {} holds a number too big to be kept exactly (2^53 or more); {how}",
            r.path.display()
        );
        return 1;
    }
    let done = (|| -> std::io::Result<()> {
        atomic::refuse_link(r.spool)?;
        if new != settings {
            // Nothing is written over a file that changed since it was read.
            let now_bytes = match std::fs::read(r.path) {
                Ok(b) => Some(b),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            };
            if now_bytes != original {
                return Err(std::io::Error::other(
                    "settings.json changed while it was being edited; nothing was written, run again",
                ));
            }
            if let Some(bytes) = &original {
                con.say(&format!(
                    "  backup: {}",
                    backup(r.path, bytes, r.now)?.display()
                ));
            }
            write_json(r.path, &new)?;
            con.say("  settings.json updated");
        } else {
            con.say("  settings.json already up to date");
        }
        if r.undo && r.omp {
            // omp's sessions come through the same folder.
            con.say(&format!(
                "  omp sessions are still reported (`{}` stops them)",
                command::run("omp-setup --remove --write")
            ));
            Ok(())
        } else if r.undo {
            spool_off(r.spool)
        } else {
            spool_on(r.spool)
        }
    })();
    if let Err(e) = done {
        eprintln!("error: {e}");
        return 1;
    }
    if !r.undo {
        con.say(&format!(
            "\nNew Claude Code sessions pick this up. Turn it on in Bureau's config.toml:\n\n{ENABLE_HINT}"
        ));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;

    const T0: f64 = 1_800_000_000.0;

    fn cmds() -> (String, String) {
        commands(Path::new("/opt/bureau/bureau-cli"), false)
    }

    #[test]
    fn claude_reports_while_anything_of_ours_is_in_its_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert!(!reports(&path));
        std::fs::write(&path, r#"{"hooks": {}}"#).unwrap();
        assert!(!reports(&path));
        let (hook, line) = cmds();
        std::fs::write(&path, snippet(&hook, &line).to_string()).unwrap();
        assert!(reports(&path));
        std::fs::write(&path, "{ not json").unwrap();
        assert!(reports(&path), "can't be told");
    }

    #[test]
    fn a_fresh_file_gets_the_snippet() {
        let (hook, stat) = cmds();
        assert_eq!(hook, "/opt/bureau/bureau-cli claude-hook");
        let (new, _) = merge(&json!({}), &hook, &stat).unwrap();
        assert_eq!(new, snippet(&hook, &stat));
        let events: Vec<&str> = new["hooks"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(events, EVENTS);
        assert_eq!(new["hooks"]["Stop"][0]["hooks"][0]["timeout"], 5);
    }

    #[test]
    fn existing_hooks_are_kept_and_the_merge_is_idempotent() {
        let (hook, stat) = cmds();
        let mine = json!({"type": "command", "command": "notify-send done"});
        let settings = json!({"model": "opus", "hooks": {
            "Stop": [{"hooks": [mine]}],
            "PreToolUse": [{"matcher": "Bash", "hooks": [mine]}]}});
        let (once, _) = merge(&settings, &hook, &stat).unwrap();
        let (twice, notes) = merge(&once, &hook, &stat).unwrap();
        assert_eq!(once, twice);
        assert!(
            notes.contains(&"hooks: already installed".to_string()),
            "{notes:?}"
        );
        assert_eq!(once["model"], "opus");
        assert_eq!(once["hooks"]["Stop"][0], json!({"hooks": [mine]}));
        assert_eq!(once["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(once["hooks"]["PreToolUse"], settings["hooks"]["PreToolUse"]);
        let (back, _) = remove(&twice).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn an_existing_status_line_is_wrapped_and_restored() {
        let (hook, stat) = cmds();
        let settings = json!({"statusLine": {"type": "command", "command": "~/bin/line.sh --x 'a b'", "padding": 0}});
        let (new, notes) = merge(&settings, &hook, &stat).unwrap();
        assert_eq!(new["statusLine"]["padding"], 0);
        assert!(
            new["statusLine"]["command"]
                .as_str()
                .unwrap()
                .starts_with(&format!("{stat} --then "))
        );
        assert!(notes.iter().any(|n| n.contains("already have one")));
        let (again, _) = merge(&new, &hook, &stat).unwrap();
        assert_eq!(again["statusLine"], new["statusLine"], "not wrapped twice");
        let (back, _) = remove(&new).unwrap();
        assert_eq!(back, settings);
        // A status line that isn't a command is left alone.
        let odd = json!({"statusLine": {"type": "static", "text": "x"}});
        let (kept, notes) = merge(&odd, &hook, &stat).unwrap();
        assert_eq!(kept["statusLine"], odd["statusLine"]);
        assert!(notes.iter().any(|n| n.contains("left alone")));
    }

    #[test]
    fn odd_shapes_are_refused_whole() {
        let (hook, stat) = cmds();
        assert!(merge(&json!({"hooks": {"Stop": "oops"}}), &hook, &stat).is_err());
        assert!(merge(&json!({"hooks": []}), &hook, &stat).is_err());
        assert!(merge(&json!([1]), &hook, &stat).is_err());
        assert!(remove(&json!("x")).is_err());
    }

    #[test]
    fn a_moved_program_refreshes_our_commands_without_duplicating() {
        let old = commands(Path::new("/old/bureau-cli"), false);
        let new = commands(Path::new("/new/bureau-cli"), false);
        let (mut first, _) = merge(&json!({}), &old.0, &old.1).unwrap();
        let line = format!("{} --then 'my-line.sh'", old.1);
        first["statusLine"]["command"] = Value::String(line);
        let (out, notes) = merge(&first, &new.0, &new.1).unwrap();
        for ev in EVENTS {
            let groups = out["hooks"][ev].as_array().unwrap();
            assert_eq!(groups.len(), 1, "{ev} duplicated");
            assert_eq!(groups[0]["hooks"][0]["command"], new.0.as_str());
        }
        assert_eq!(
            out["statusLine"]["command"],
            format!("{} --then my-line.sh", new.1)
        );
        assert!(notes.iter().any(|n| n.contains("updated")));
        let (again, notes2) = merge(&out, &new.0, &new.1).unwrap();
        assert_eq!(again, out);
        assert!(notes2.iter().any(|n| n.contains("already installed")));
    }

    #[test]
    fn windows_commands_are_plain_when_safe_and_quoted_only_when_they_must_be() {
        let (hook, _) = commands(
            Path::new(r"C:\Users\Me\AppData\Local\Programs\Bureau\bureau-cli.exe"),
            true,
        );
        assert_eq!(
            hook,
            "C:/Users/Me/AppData/Local/Programs/Bureau/bureau-cli.exe claude-hook"
        );
        assert!(!windows_needs_git_bash(&hook));
        let (hook, _) = commands(Path::new(r"C:\Users\Me Too\Bureau\bureau-cli.exe"), true);
        assert_eq!(hook, "'C:/Users/Me Too/Bureau/bureau-cli.exe' claude-hook");
        assert!(windows_needs_git_bash(&hook));
        // Shell metacharacters never reach a shell unquoted.
        let evil = program_command(r"C:\Mixed $VAR $(literal)`\bureau-cli.exe", true);
        assert!(evil.starts_with('\''));
        assert_eq!(
            shell_split(&evil, false).unwrap(),
            [r"C:/Mixed $VAR $(literal)`/bureau-cli.exe"]
        );
        let forced = program_command(r"C:\a@b\bureau-cli.exe", true);
        assert_eq!(forced, "'C:/a@b/bureau-cli.exe'");
    }

    #[test]
    fn the_tray_app_hands_hooks_to_the_command_line_program() {
        assert_eq!(
            hook_program(Path::new("/x/Bureau/Bureau.exe")),
            Path::new("/x/Bureau/bureau-cli.exe")
        );
        assert_eq!(hook_program(Path::new("/b/bureau")), Path::new("/b/bureau"));
    }

    #[test]
    fn only_commands_that_are_exactly_ours_are_ours() {
        let h = |c: &str| json!({"type": "command", "command": c});
        // Our own, and what the Python companion wrote.
        assert!(is_ours(&h("/x/bureau-cli claude-hook"), HOOK_ACTION));
        assert!(is_ours(
            &h("C:/x/Bureau/BUREAU-CLI.EXE claude-hook"),
            HOOK_ACTION
        ));
        assert!(is_ours(
            &h("/x/py/bin/python -P -m bureau claude-hook"),
            HOOK_ACTION
        ));
        assert!(is_ours(
            &h(r#""/opt/a b/python3.13" -m bureau claude-hook"#),
            HOOK_ACTION
        ));
        assert!(is_ours(
            &h("/x/bureau-cli claude-statusline --then 'a b'"),
            STATUS_ACTION
        ));
        assert!(is_ours(
            &h("/x/bureau-cli claude-statusline --then=x"),
            STATUS_ACTION
        ));
        // Someone else's.
        assert!(!is_ours(
            &h("sh wrapper.sh --label 'bureau claude-hook'"),
            HOOK_ACTION
        ));
        assert!(!is_ours(
            &h("python -m bureau claude-hook; other"),
            HOOK_ACTION
        ));
        assert!(!is_ours(
            &h("/x/bureau-cli claude-hook && other"),
            HOOK_ACTION
        ));
        assert!(!is_ours(&h("/x/bureau-cli claude-hook extra"), HOOK_ACTION));
        assert!(!is_ours(&h("/x/bureau-cli claude-statusline"), HOOK_ACTION));
        assert!(!is_ours(
            &h("/x/bureau-cli claude-hook --then x"),
            HOOK_ACTION
        ));
        assert!(
            !is_ours(&h("python claude-hook"), HOOK_ACTION),
            "python without -m bureau"
        );
        assert!(
            !is_ours(&h("/x/bureau-cli 'claude-hook"), HOOK_ACTION),
            "unclosed quote"
        );
        assert!(!is_ours(
            &json!({"type": "http", "command": "/x/bureau-cli claude-hook"}),
            HOOK_ACTION
        ));
        assert!(!is_ours(&json!({"command": 5}), HOOK_ACTION));
        assert!(!is_ours(&json!("bureau-cli claude-hook"), HOOK_ACTION));
        // A foreign handler sitting beside a legacy one of ours stays, ours is rewritten.
        let (hook, stat) = cmds();
        let wrapper = h("sh wrapper.sh --label 'bureau claude-hook'");
        let legacy = h(r#""/opt/a b/python3.13" -m bureau claude-hook"#);
        let (merged, _) = merge(
            &json!({"hooks": {"Stop": [{"hooks": [legacy, wrapper]}]}}),
            &hook,
            &stat,
        )
        .unwrap();
        assert_eq!(
            merged["hooks"]["Stop"][0]["hooks"][0]["command"],
            hook.as_str()
        );
        assert_eq!(merged["hooks"]["Stop"][0]["hooks"][1], wrapper);
    }

    #[test]
    fn shell_words_are_read_as_python_reads_them() {
        assert_eq!(shell_quote("plain-1.0/x"), "plain-1.0/x");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r#"'it'"'"'s'"#);
        assert_eq!(shell_quote(""), "''");
        for text in ["a b", "it's", "x;y", "$HOME `x`", "tab\there", "", "é"] {
            assert_eq!(shell_split(&shell_quote(text), false).unwrap(), [text]);
        }
        assert_eq!(
            shell_split("a 'b c' \"d\\\"e\" f\\ g", false).unwrap(),
            ["a", "b c", "d\"e", "f g"]
        );
        assert_eq!(
            shell_split("a;b && c", true).unwrap(),
            ["a", ";", "b", "&&", "c"]
        );
        assert_eq!(shell_split("a;b", false).unwrap(), ["a;b"]);
        assert_eq!(shell_split("a ''", false).unwrap(), ["a", ""]);
        assert!(shell_split("a 'b", false).is_none());
        assert!(shell_split("a\\", false).is_none());
    }

    fn files(dir: &Path) -> (PathBuf, PathBuf) {
        (dir.join("settings.json"), dir.join("spool"))
    }

    fn go(path: &Path, spool: &Path, write: bool, undo: bool) -> (i32, String) {
        go_with_omp(path, spool, write, undo, false)
    }

    fn go_with_omp(path: &Path, spool: &Path, write: bool, undo: bool, omp: bool) -> (i32, String) {
        let (hook, stat) = cmds();
        let mut con = Script::default();
        let code = run(
            &Run {
                write,
                undo,
                path,
                spool,
                omp,
                now: T0,
                hook_cmd: &hook,
                status_cmd: &stat,
                windows: false,
            },
            &mut con,
        );
        (code, con.output())
    }

    fn backups(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().contains(".bureau-backup-"))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn nothing_is_written_without_write_and_everything_is_undone_by_remove() {
        let dir = tempfile::tempdir().unwrap();
        let (path, spool) = files(dir.path());
        let original = "{\"theme\": \"dark\"}\n";
        std::fs::write(&path, original).unwrap();

        let (code, out) = go(&path, &spool, false, false);
        assert_eq!(code, 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        assert!(!spool.exists());
        assert!(
            out.contains("\"statusLine\"") && out.contains("[claude]"),
            "{out}"
        );

        let (code, out) = go(&path, &spool, true, false);
        assert_eq!(code, 0, "{out}");
        let b = backups(dir.path());
        assert_eq!(b.len(), 1);
        assert_eq!(std::fs::read_to_string(&b[0]).unwrap(), original);
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["theme"], "dark");
        assert!(written["statusLine"].is_object());
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("}\n"));
        assert!(spool.is_dir());
        assert_eq!(status(&path).hooks, EVENTS);
        assert_eq!(status(&path).statusline, "bureau");
        assert!(
            !std::fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with('.')),
            "a temp file was left"
        );

        let (code, out) = go(&path, &spool, true, false); // nothing to change
        assert_eq!(code, 0);
        assert!(out.contains("already up to date"), "{out}");
        assert_eq!(backups(dir.path()).len(), 1);

        let (code, out) = go(&path, &spool, true, true);
        assert_eq!(code, 0, "{out}");
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(back, json!({"theme": "dark"}));
        assert_eq!(backups(dir.path()).len(), 2, "the earlier backup is kept");
        assert!(!spool.exists());
    }

    #[test]
    fn a_missing_settings_file_is_created_without_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deeper").join("settings.json");
        let spool = dir.path().join("spool");
        let (code, out) = go(&path, &spool, true, false);
        assert_eq!(code, 0, "{out}");
        assert!(path.is_file());
        assert!(backups(&dir.path().join("deeper")).is_empty());
        assert!(!out.contains("backup:"), "{out}");
    }

    #[test]
    fn invalid_json_is_left_alone_and_nothing_else_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let (path, spool) = files(dir.path());
        for bad in ["{ not json", "", "[1, 2]", "\"text\""] {
            std::fs::write(&path, bad).unwrap();
            let (code, _) = go(&path, &spool, true, false);
            assert_eq!(code, 1, "{bad:?}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        }
        std::fs::write(&path, [0xFFu8, 0xFE, 0x00]).unwrap();
        assert_eq!(go(&path, &spool, true, false).0, 1);
        assert!(backups(dir.path()).is_empty());
        assert!(!spool.exists());
        // A hooks of the wrong shape: refused, file untouched.
        std::fs::write(&path, "{\"hooks\": {\"Stop\": 3}}").unwrap();
        assert_eq!(go(&path, &spool, true, false).0, 1);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"hooks\": {\"Stop\": 3}}"
        );
    }

    #[test]
    fn an_older_backup_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        let stamp = crate::local_stamp(T0);
        let taken = dir
            .path()
            .join(format!("settings.json.bureau-backup-{stamp}"));
        std::fs::write(&taken, "previous").unwrap();
        let made = backup(&path, &std::fs::read(&path).unwrap(), T0).unwrap();
        assert_eq!(std::fs::read_to_string(&taken).unwrap(), "previous");
        assert_eq!(std::fs::read_to_string(&made).unwrap(), "{}");
        assert!(made.to_string_lossy().ends_with("-1"));
    }

    #[test]
    fn the_spool_comes_and_goes_with_only_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path().join("spool");
        spool_on(&spool).unwrap();
        assert!(spool.is_dir());
        std::fs::write(spool.join("00000000000000000001-0123abcd.json"), "{}").unwrap();
        std::fs::write(spool.join("other.json"), "{}").unwrap();
        spool_off(&spool).unwrap();
        // Another file keeps the folder, and the hooks are told to stop.
        assert!(spool.join("other.json").exists());
        assert!(spool.join(DISABLED_MARKER).exists());
        assert!(!spool.join("00000000000000000001-0123abcd.json").exists());
        spool_on(&spool).unwrap();
        assert!(!spool.join(DISABLED_MARKER).exists());
        std::fs::remove_file(spool.join("other.json")).unwrap();
        spool_off(&spool).unwrap();
        assert!(!spool.exists());
        spool_off(&spool).unwrap(); // already gone
    }

    /// The spool is shared: taking Claude Code's hooks out must not stop omp's sessions.
    #[test]
    fn remove_leaves_the_spool_to_omp_when_its_extension_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        let (path, spool) = files(dir.path());
        assert_eq!(go(&path, &spool, true, false).0, 0);
        let event = spool.join("00000000000000000001-0123abcd.json");
        std::fs::write(&event, "{}").unwrap();
        let (code, out) = go_with_omp(&path, &spool, true, true, true);
        assert_eq!(code, 0);
        assert!(event.exists() && !spool.join(DISABLED_MARKER).exists());
        assert!(out.contains("omp"), "{out}");
        // Without omp the same command still clears it.
        assert_eq!(go(&path, &spool, true, true).0, 0);
        assert!(!spool.exists());
    }

    #[test]
    fn a_settings_json_that_is_a_link_is_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles").join("settings.json");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "{}").unwrap();
        let link = dir.path().join("settings.json");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&real, &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&real, &link).is_ok();
        if !linked {
            return; // symbolic links aren't available to this user
        }
        write_json(&link, &json!({"env": {"K": "é"}})).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let text = std::fs::read_to_string(&real).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({"env": {"K": "é"}})
        );
        assert!(text.contains('é'), "non-ASCII is kept as it is");
    }

    #[cfg(unix)]
    #[test]
    fn the_spool_is_owner_only_and_a_new_settings_file_too() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (path, spool) = files(dir.path());
        assert_eq!(go(&path, &spool, true, false).0, 0);
        assert_eq!(
            std::fs::metadata(&spool).unwrap().permissions().mode() & 0o077,
            0
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
            0
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_spool_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("elsewhere");
        std::fs::create_dir(&target).unwrap();
        let spool = dir.path().join("spool");
        std::os::unix::fs::symlink(&target, &spool).unwrap();
        assert!(spool_on(&spool).is_err());
        assert!(spool_off(&spool).is_err());
        let path = dir.path().join("settings.json");
        assert_eq!(go(&path, &spool, true, false).0, 1);
        assert!(
            !path.exists(),
            "nothing was written before the spool was refused"
        );
    }

    #[test]
    fn status_reads_without_changing_anything() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(status(&path).settings, "not found");
        std::fs::write(&path, "{ nope").unwrap();
        assert_eq!(status(&path).settings, "unreadable");
        let (hook, stat) = cmds();
        let mine = json!({"statusLine": {"type": "command", "command": "other.sh"}});
        std::fs::write(&path, mine.to_string()).unwrap();
        assert_eq!(
            status(&path).statusline,
            "someone else's (usage not collected)"
        );
        let (wrapped, _) = merge(&mine, &hook, &stat).unwrap();
        std::fs::write(&path, wrapped.to_string()).unwrap();
        assert_eq!(status(&path).statusline, "bureau (wrapping yours)");
    }

    #[test]
    fn remove_drops_only_what_it_emptied_not_the_persons_own_empty_entries() {
        let (hook, stat) = cmds();
        let settings = json!({"hooks": {
            "Stop": [{"hooks": []}],
            "Notification": []}});
        let (merged, _) = merge(&settings, &hook, &stat).unwrap();
        let (back, _) = remove(&merged).unwrap();
        assert_eq!(back["hooks"]["Stop"], json!([{"hooks": []}]));
        assert_eq!(
            back["hooks"].get("Notification"),
            None,
            "ours was alone there"
        );
        // Entries that were empty before Bureau came are left as they were.
        let own = json!({"hooks": {"Notification": [], "Stop": [{"hooks": []}]}});
        let (none_of_ours, _) = remove(&own).unwrap();
        assert_eq!(none_of_ours, own);
        // With none of ours in it, an empty `hooks` stays as the person wrote it.
        let (same, _) = remove(&json!({"hooks": {}})).unwrap();
        assert_eq!(same, json!({"hooks": {}}));
    }

    #[test]
    fn a_program_word_with_a_shell_expansion_is_not_ours() {
        for cmd in [
            "$HOME/bureau-cli claude-hook",
            "`pwd`/bureau-cli claude-hook",
            "${X}/bureau claude-hook",
        ] {
            assert!(
                !is_ours(&json!({"type": "command", "command": cmd}), HOOK_ACTION),
                "{cmd}"
            );
        }
        assert!(is_ours(
            &json!({"type": "command", "command": "/opt/bureau-cli claude-hook"}),
            HOOK_ACTION
        ));
    }

    #[test]
    fn the_wrapped_command_is_only_read_after_the_action_word() {
        let c = "/opt/bureau-cli claude-statusline --then 'echo hi'";
        assert_eq!(then_of(c).as_deref(), Some("echo hi"));
        assert_eq!(
            then_of("/opt/bureau-cli claude-statusline --then=foo").as_deref(),
            Some("foo")
        );
        // A `--then` before the action (an argument of the program) is not the wrapped command.
        assert_eq!(then_of("/opt/bureau-cli --then x claude-statusline"), None);
        assert_eq!(then_of("/opt/bureau-cli claude-statusline"), None);
        assert_eq!(then_of("/opt/bureau-cli claude-statusline --then"), None);
    }

    #[test]
    fn a_number_too_big_to_keep_exactly_is_refused_with_merge_by_hand() {
        let dir = tempfile::tempdir().unwrap();
        let (path, spool) = files(dir.path());
        let text = "{\"big\": 123456789012345678901234567890, \"theme\": \"dark\"}";
        std::fs::write(&path, text).unwrap();
        let (code, _) = go(&path, &spool, true, false);
        assert_eq!(code, 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(backups(dir.path()).is_empty() && !spool.exists());
        // A dry run still shows the snippet; and ordinary numbers (also 64-bit ones) are fine.
        assert_eq!(go(&path, &spool, false, false).0, 0);
        // Nothing of ours in it: nothing would be rewritten, so removing is fine.
        assert_eq!(go(&path, &spool, true, true).0, 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::write(&path, "{\"n\": 18446744073709551615, \"f\": 1.5}").unwrap();
        assert_eq!(go(&path, &spool, true, false).0, 0);
        let kept = std::fs::read_to_string(&path).unwrap();
        assert!(kept.contains("18446744073709551615"), "{kept}");
    }

    #[test]
    fn the_backup_holds_the_bytes_that_were_parsed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, b"changed since the read").unwrap();
        let made = backup(&path, b"{\"as\": \"parsed\"}", T0).unwrap();
        assert_eq!(std::fs::read(&made).unwrap(), b"{\"as\": \"parsed\"}");
    }
}
