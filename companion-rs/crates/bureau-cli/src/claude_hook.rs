//! `bureau claude-hook` and `bureau claude-statusline` (claude_hook.py): what Claude Code runs on
//! every prompt, tool call and status-line refresh. They read stdin, drop at most one small file
//! into the spool folder (`bureau_core::claude`), and never get in Claude's way: the hook prints
//! nothing and always exits 0; the status line always prints a line.
//!
//! These start before logging, config or the async runtime: a hook is a short-lived process that
//! must be fast and silent.
//!
//! # The one shell
//!
//! `claude-statusline --then "<command>"` runs the user's previous status-line command, which
//! `claude-setup` copied from their own `~/.claude/settings.json`, with the same stdin, and
//! prints its output instead of ours. Claude Code runs that command through a shell, so this does
//! too, exactly as Claude Code would: Git Bash (`bash -c`) on Windows when it is installed, else
//! `cmd /c`; `sh -c` elsewhere. This is the one documented exception to "no shell" in AGENTS.md
//! (Security requirements). The command comes from the user's own settings file, never from the
//! board, the spool or a hook payload, and nothing else in the companion starts a shell. Its
//! output is limited to 1 MiB and its run to 10 s, and a command that overruns is killed
//! (with everything it started, on Windows).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use bureau_core::claude::{
    Chain, MAX_STDIN_BYTES, default_line, hook_event, now_seconds, parse_json, read_stdin,
    spool_dir, status_event, write_event,
};
use bureau_core::paths::config_dir;

/// The previous status line's longest run and output.
const THEN_TIMEOUT: Duration = Duration::from_secs(10);
const THEN_MAX_BYTES: usize = 1 << 20;
/// A status line's stdin is small; more than this is not one.
const STATUS_STDIN_BYTES: usize = 1 << 20;

/// A hook must never get in Claude's way, not even by printing a panic.
fn silence_panics() {
    std::panic::set_hook(Box::new(|_| {}));
}

/// `bureau claude-hook`: never prints, never fails, always exits 0.
pub fn hook_main() -> ExitCode {
    silence_panics();
    let _ = std::panic::catch_unwind(|| {
        let chain = bureau_providers::focus::hook_chain;
        run_hook(
            std::io::stdin().lock(),
            &spool_dir(&config_dir()),
            now_seconds(),
            Some(&chain),
        );
    });
    ExitCode::SUCCESS
}

/// One hook run over any input and spool folder.
pub fn run_hook(input: impl Read, spool: &Path, now: f64, chain: Option<&dyn Fn() -> Chain>) {
    let Some(raw) = read_stdin(input, MAX_STDIN_BYTES) else {
        return; // too big: drained, dropped
    };
    if let Some(obj) = parse_json(&raw)
        && let Some(event) = hook_event(&obj, now, chain)
    {
        let _ = write_event(&event, spool);
    }
}

/// `bureau claude-statusline [--then CMD]`: record usage, print a status line.
pub fn statusline_main(args: &[String]) -> ExitCode {
    silence_panics();
    let _ = std::panic::catch_unwind(|| {
        let mut out = std::io::stdout().lock();
        run_statusline(
            args,
            std::io::stdin().lock(),
            &mut out,
            &spool_dir(&config_dir()),
            now_seconds(),
            &run_then,
        );
    });
    ExitCode::SUCCESS
}

/// The command after `--then` (or `--then=`), if any.
pub fn then_command(args: &[String]) -> Option<String> {
    let mut then = None;
    for (i, arg) in args.iter().enumerate() {
        if arg == "--then" && i + 1 < args.len() {
            then = Some(args[i + 1].clone());
        } else if let Some(rest) = arg.strip_prefix("--then=") {
            then = Some(rest.to_string());
        }
    }
    then
}

/// The user's own status-line command run over the raw stdin: its output, None if it failed.
pub type Then = dyn Fn(&str, &[u8]) -> Option<Vec<u8>>;

/// One status-line run; `then` runs the user's own command over the raw stdin (None: it failed).
pub fn run_statusline(
    args: &[String],
    input: impl Read,
    out: &mut impl Write,
    spool: &Path,
    now: f64,
    then: &Then,
) {
    let raw = read_stdin(input, STATUS_STDIN_BYTES);
    let obj = raw.as_deref().and_then(parse_json);
    if let Some(event) = obj.as_ref().and_then(|o| status_event(o, now)) {
        let _ = write_event(&event, spool);
    }
    let text = then_command(args)
        .and_then(|command| then(&command, raw.as_deref().unwrap_or(b"")))
        .unwrap_or_else(|| {
            let line = obj.as_ref().map_or_else(|| "Claude".into(), default_line);
            format!("{line}\n").into_bytes()
        });
    let _ = out.write_all(&text);
    let _ = out.flush();
}

/// Git for Windows' `bash.exe`. Not `bash` on the PATH: on a machine with WSL that can be
/// `C:\Windows\System32\bash.exe`, which Claude Code does not use. Not `git` found through the
/// current folder either (a repository with its own `git.bat` and `bin\bash.exe` would pick the
/// shell that runs `--then`): only `git.exe` in an absolute PATH folder counts.
#[cfg_attr(not(windows), allow(dead_code))] // only Windows looks for it; tested everywhere
pub fn git_bash(path_var: &str, program_files: &str, sep: char) -> Option<PathBuf> {
    git_bash_with(path_var, program_files, sep, &|p| p.is_file(), &|p| {
        plain(std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
    })
}

/// Windows' resolved paths come with a `\\?\` prefix that a path for a shell doesn't want:
/// `\\?\C:\x` is `C:\x` (a `\\?\UNC\` path is left as it is).
fn plain(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn git_bash_with(
    path_var: &str,
    program_files: &str,
    sep: char,
    is_file: &dyn Fn(&Path) -> bool,
    resolve: &dyn Fn(&Path) -> PathBuf,
) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    for dir in path_var.split(sep) {
        let dir = dir.trim().trim_matches('"');
        let dir = Path::new(dir);
        if dir.as_os_str().is_empty() || !dir.is_absolute() {
            continue;
        }
        let git = dir.join("git.exe");
        if is_file(&git) {
            let resolved = resolve(&git);
            found.extend(
                resolved
                    .ancestors()
                    .skip(1)
                    .take(3)
                    .map(|up| up.join("bin").join("bash.exe")),
            );
            break;
        }
    }
    found.push(
        Path::new(program_files)
            .join("Git")
            .join("bin")
            .join("bash.exe"),
    );
    found.into_iter().find(|p| is_file(p))
}

/// The user's own status-line command through a shell, as Claude Code would run it (see the
/// module notes: the one place this program uses a shell).
pub fn run_then(command: &str, input: &[u8]) -> Option<Vec<u8>> {
    run_through_shell(command, input, THEN_TIMEOUT, THEN_MAX_BYTES)
}

#[cfg(windows)]
fn shell(command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let path = std::env::var("PATH").unwrap_or_default();
    let files = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    // Claude Code runs status lines with Git Bash on Windows when it has one.
    if let Some(bash) = git_bash(&path, &files, ';') {
        let mut c = Command::new(bash);
        c.arg("-c").arg(command);
        return c;
    }
    // No Git Bash: the command processor, as a shell string gets everywhere else on Windows.
    let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
    let mut c = Command::new(comspec);
    c.raw_arg("/c").raw_arg(format!("\"{command}\""));
    c
}

#[cfg(not(windows))]
fn shell(command: &str) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c").arg(command);
    c
}

/// Runs `command` through the shell with `input` on stdin; its whole stdout, or None when it
/// couldn't start, ran past `timeout`, or wrote more than `max_bytes`. A failure kills it.
fn run_through_shell(
    command: &str,
    input: &[u8],
    timeout: Duration,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let mut cmd = shell(command);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    #[cfg(windows)]
    let job = job::KillOnClose::new(&child);
    let deadline = Instant::now() + timeout;

    if let Some(mut stdin) = child.stdin.take() {
        let data = input.to_vec();
        // On its own thread: a command that never reads must not hold us up.
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }
    let (tx, rx) = mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut buf = [0u8; 65536];
            let result = loop {
                match stdout.read(&mut buf) {
                    Ok(0) => break Some(out),
                    Ok(n) => {
                        out.extend_from_slice(&buf[..n]);
                        if out.len() > max_bytes {
                            break None; // too much output
                        }
                    }
                    Err(_) => break None,
                }
            };
            let _ = tx.send(result);
        });
    }
    let output = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
        .flatten();
    let finished = output.is_some() && wait_until(&mut child, deadline);
    if !finished {
        #[cfg(windows)]
        if let Some(job) = &job {
            job.kill();
        }
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    output
}

/// True once the child has exited, false if it hasn't by `deadline`.
fn wait_until(child: &mut std::process::Child, deadline: Instant) -> bool {
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => return false,
        }
    }
}

/// A Windows job that ends everything the status-line command started when it is killed or closed
/// (Python's `_win32_job_for`).
#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    pub struct KillOnClose(HANDLE);

    impl KillOnClose {
        pub fn new(child: &std::process::Child) -> Option<Self> {
            // SAFETY: a new job, configured and given the child's own process handle; closed on
            // any failure and in `Drop`.
            unsafe {
                let job = CreateJobObjectW(None, None).ok()?;
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                let handle = HANDLE(child.as_raw_handle());
                if set.is_err() || AssignProcessToJobObject(job, handle).is_err() {
                    let _ = CloseHandle(job);
                    return None;
                }
                Some(Self(job))
            }
        }

        pub fn kill(&self) {
            // SAFETY: the job handle is ours and open.
            let _ = unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    impl Drop for KillOnClose {
        fn drop(&mut self) {
            // SAFETY: closes the handle `new` made, once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::fs;

    const T0: f64 = 1_800_000_000.0;
    const SID: &str = "3f2a91c0-aaaa-bbbb-cccc-ddddeeeeffff";

    fn spool_files(spool: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(spool)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        v.sort();
        v
    }

    fn status() -> Value {
        json!({"session_id": SID, "cwd": "/x/bureau", "model": {"id": "claude-opus", "display_name": "Opus"},
            "rate_limits": {"five_hour": {"used_percentage": 42.4, "resets_at": T0 + 7200.0},
                            "seven_day": {"used_percentage": 18, "resets_at": T0 + 401000.0}}})
    }

    fn run_status(spool: &Path, input: &[u8], args: &[&str], then: &Then) -> String {
        let mut out = Vec::new();
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        run_statusline(&args, input, &mut out, spool, T0, then);
        String::from_utf8(out).unwrap()
    }

    fn no_then(_: &str, _: &[u8]) -> Option<Vec<u8>> {
        panic!("--then was not asked for")
    }

    #[test]
    fn the_hook_writes_one_file_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let input = json!({"session_id": SID, "hook_event_name": "Stop", "cwd": "/home/u/bureau",
                           "prompt": "SECRET"});
        run_hook(input.to_string().as_bytes(), dir.path(), T0, None);
        let [f] = spool_files(dir.path()).try_into().unwrap();
        let text = fs::read_to_string(f).unwrap();
        assert!(text.contains("\"Stop\"") && !text.contains("SECRET"));
    }

    /// With this OS's real process chain (on Windows: the parents of this test, with when each was
    /// created, so "Show on PC" can find the terminal).
    #[test]
    fn the_real_chain_goes_into_the_event_where_the_os_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let input = json!({"session_id": SID, "hook_event_name": "PermissionRequest",
                           "cwd": "C:\\x\\bureau", "tool_name": "Bash"});
        let chain = bureau_providers::focus::hook_chain;
        run_hook(input.to_string().as_bytes(), dir.path(), T0, Some(&chain));
        let [f] = spool_files(dir.path())
            .try_into()
            .expect("one event was written");
        let ev: Value = serde_json::from_str(&fs::read_to_string(f).unwrap()).unwrap();
        assert_eq!(ev["project"], "bureau");
        if cfg!(windows) {
            let pids = ev["pids"]
                .as_array()
                .expect("a Windows hook records its parents");
            assert!(!pids.is_empty() && pids.len() <= 12);
            assert!(ev["pid_times"].is_object());
        } else {
            assert!(ev.get("pids").is_none());
        }
        assert!(serde_json::to_string(&ev).unwrap().len() <= 4096);
    }

    #[test]
    fn a_hook_with_garbage_or_too_much_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        run_hook(&b"{oops"[..], dir.path(), T0, None);
        run_hook(&b""[..], dir.path(), T0, None);
        let big = vec![b' '; MAX_STDIN_BYTES + 1];
        run_hook(&big[..], dir.path(), T0, None);
        assert!(spool_files(dir.path()).is_empty());
    }

    #[test]
    fn the_status_line_records_usage_and_prints_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let out = run_status(dir.path(), status().to_string().as_bytes(), &[], &no_then);
        assert_eq!(out, "Opus \u{b7} 5h 42% \u{b7} 7d 18%\n");
        let ev: Value =
            serde_json::from_str(&fs::read_to_string(&spool_files(dir.path())[0]).unwrap())
                .unwrap();
        assert_eq!(
            (ev["event"].clone(), ev["session"].clone()),
            (json!("StatusLine"), json!("3f2a91c0"))
        );
    }

    #[test]
    fn without_rate_limits_nothing_is_written_and_garbage_still_prints() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = status();
        s.as_object_mut().unwrap().remove("rate_limits");
        assert_eq!(
            run_status(dir.path(), s.to_string().as_bytes(), &[], &no_then),
            "Opus\n"
        );
        assert!(spool_files(dir.path()).is_empty());
        assert_eq!(run_status(dir.path(), b"{oops", &[], &no_then), "Claude\n");
    }

    #[test]
    fn the_then_command_is_found_in_both_spellings() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(then_command(&a(&["--then", "x y"])), Some("x y".into()));
        assert_eq!(then_command(&a(&["--then=x y"])), Some("x y".into()));
        assert_eq!(then_command(&a(&["--then"])), None);
        assert_eq!(then_command(&a(&["--host", "h"])), None);
    }

    #[test]
    fn a_failed_then_falls_back_to_the_default_line() {
        let dir = tempfile::tempdir().unwrap();
        let fail = |_: &str, _: &[u8]| None;
        let out = run_status(
            dir.path(),
            status().to_string().as_bytes(),
            &["--then", "whatever"],
            &fail,
        );
        assert_eq!(out, "Opus \u{b7} 5h 42% \u{b7} 7d 18%\n");
        // and what it gave is relayed as it is, with the raw input
        let relay = |cmd: &str, input: &[u8]| {
            assert_eq!(cmd, "mine");
            assert!(String::from_utf8_lossy(input).contains("Opus"));
            Some(b"mine\n".to_vec())
        };
        let out = run_status(
            dir.path(),
            status().to_string().as_bytes(),
            &["--then", "mine"],
            &relay,
        );
        assert_eq!(out, "mine\n");
        assert_eq!(
            spool_files(dir.path()).len(),
            2,
            "usage is recorded either way"
        );
    }

    #[cfg(unix)]
    #[test]
    fn then_runs_the_users_command_with_the_same_stdin() {
        let input = status().to_string();
        let got = run_then("cat", input.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(got).unwrap(), input);
    }

    #[cfg(unix)]
    #[test]
    fn then_end_to_end_prints_what_the_command_printed() {
        let dir = tempfile::tempdir().unwrap();
        let out = run_status(
            dir.path(),
            status().to_string().as_bytes(),
            &["--then", "cat > /dev/null; echo from-the-shell"],
            &run_then,
        );
        assert_eq!(out, "from-the-shell\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_overruns_or_floods_is_given_up_on() {
        let started = Instant::now();
        assert_eq!(
            run_through_shell("sleep 30", b"", Duration::from_millis(300), 100),
            None
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(
            run_through_shell("yes | head -c 100000", b"", Duration::from_secs(5), 1000),
            None,
            "more output than allowed"
        );
        assert_eq!(
            run_through_shell("printf abc", b"", Duration::from_secs(5), 1000),
            Some(b"abc".to_vec())
        );
        // a command that never reads its stdin doesn't hold us up
        let big = vec![b'x'; 1 << 20];
        assert_eq!(
            run_through_shell("printf done", &big, Duration::from_secs(5), 1000),
            Some(b"done".to_vec())
        );
    }

    /// The user's own command through Git Bash (or `cmd /c` without it), on this PC.
    #[cfg(windows)]
    #[test]
    fn then_runs_through_the_windows_shell() {
        let got = run_then("echo mine", b"").expect("the shell ran it");
        assert_eq!(String::from_utf8_lossy(&got).trim(), "mine");
        let started = Instant::now();
        let slow = run_through_shell(
            "ping -n 30 127.0.0.1",
            b"",
            Duration::from_millis(400),
            THEN_MAX_BYTES,
        );
        assert_eq!(slow, None);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the overrun was waited out"
        );
    }

    #[test]
    fn the_verbatim_prefix_is_dropped_from_drive_paths_only() {
        assert_eq!(
            plain(PathBuf::from(r"\\?\C:\Git\bin")),
            PathBuf::from(r"C:\Git\bin")
        );
        let unc = PathBuf::from(r"\\?\UNC\srv\share");
        assert_eq!(plain(unc.clone()), unc);
        assert_eq!(plain(PathBuf::from("/usr/bin")), PathBuf::from("/usr/bin"));
    }

    #[test]
    fn git_bash_ignores_wsl_and_the_current_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bash = root.join("Git").join("bin").join("bash.exe");
        let git = root.join("Git").join("cmd").join("git.exe");
        fs::create_dir_all(bash.parent().unwrap()).unwrap();
        fs::create_dir_all(git.parent().unwrap()).unwrap();
        fs::write(&bash, "").unwrap();
        fs::write(&git, "").unwrap();
        // a "WSL" bash that must not be picked, earlier in the PATH
        let wsl = root.join("System32");
        fs::create_dir_all(&wsl).unwrap();
        fs::write(wsl.join("bash.exe"), "").unwrap();
        let path = format!(
            "{};relative;{}",
            wsl.display(),
            git.parent().unwrap().display()
        );
        // (found through git.exe's resolved location: the same file, however Windows spells it)
        let found = git_bash(&path, "/nowhere", ';').unwrap();
        let same =
            |a: &Path, b: &Path| fs::canonicalize(a).unwrap() == fs::canonicalize(b).unwrap();
        assert!(same(&found, &bash), "{found:?}");
        assert!(!found.to_string_lossy().starts_with(r"\\?\"), "{found:?}");
        // a relative PATH entry (the current folder) with its own git.exe is not trusted
        let here = tempfile::tempdir_in(".").unwrap();
        fs::write(here.path().join("git.exe"), "").unwrap();
        let rel = here
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert_eq!(git_bash(&rel, "/nowhere", ';'), None);
        // no git on the PATH: the usual install folder
        let files = root.display().to_string();
        assert_eq!(git_bash("", &files, ';'), Some(bash));
        assert_eq!(git_bash("", "/nowhere", ';'), None);
    }
}
