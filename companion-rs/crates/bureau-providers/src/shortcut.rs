//! Running a shortcut: what each kind does, with the OS reduced to a few primitives.

use bureau_core::actions::ActionError;
use bureau_core::shortcuts::{Shortcut, ShortcutKind};

use crate::keys::parse_combo;

const MAX_URL: usize = 2048;

fn not_configured() -> ActionError {
    ActionError::new("not configured")
}

/// No control characters (a newline in a command line or URL is never meant), not empty.
fn plain(text: &str) -> Result<&str, ActionError> {
    let t = text.trim();
    if t.is_empty() || t.chars().any(char::is_control) {
        Err(not_configured())
    } else {
        Ok(t)
    }
}

pub(crate) fn check_url(target: &str) -> Result<&str, ActionError> {
    let url = plain(target)?;
    let lower = url.to_ascii_lowercase();
    if url.len() > MAX_URL || !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(not_configured());
    }
    // Quotes, angle brackets and spaces have no place in a URL, and are what breaks out of the
    // string a shell handler builds around it.
    if url
        .chars()
        .any(|c| c == '"' || c == '<' || c == '>' || c.is_whitespace())
    {
        return Err(not_configured());
    }
    Ok(url)
}

/// The program of a command line, by the `CommandLineToArgvW` rules for the first word: inside
/// double quotes up to the closing quote (no escapes), otherwise up to the first space or tab.
/// None for an empty line or an empty program. Pure, so it is tested on every OS.
pub fn first_arg(line: &str) -> Option<String> {
    let line = line.trim_start_matches([' ', '\t']);
    let first = if let Some(rest) = line.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        line.split([' ', '\t']).next().unwrap_or("")
    };
    (!first.is_empty()).then(|| first.to_string())
}

/// A command line whose program is an unquoted path with a space in it
/// (`C:\Program Files\X\x.exe --a`): Windows would try `C:\Program` first. `bureau doctor`
/// warns about it; running it is refused ("not configured") instead of starting something else.
///
/// Only when the first word itself looks like a path (it has `\`, `/` or `:`) and is followed
/// by more words ending in `.exe`: the space split a path. `wt -d C:\src pwsh.exe` and
/// `notepad C:\My Docs\a.txt` have a plain program name first and are fine.
pub fn unquoted_path_with_space(line: &str) -> bool {
    let line = line.trim();
    if line.starts_with('"') {
        return false;
    }
    let Some(first) = line.split([' ', '\t']).next() else {
        return false;
    };
    if !first.contains(['\\', '/', ':']) {
        return false;
    }
    // the path goes on past the first word: a space before the first `.exe`
    let lower = line.to_ascii_lowercase();
    lower
        .find(".exe")
        .is_some_and(|end| line[..end].contains([' ', '\t']))
}

/// Opens a web page in the person's browser (a pull request of the GitHub tab). The caller builds
/// and checks the URL (`check_url`); nothing the board sent is ever opened. An implementation
/// opens only an https web page, whatever it is handed. Nothing here goes through a shell.
pub trait UrlOpener: Send + Sync + 'static {
    fn open_url(&self, url: &str) -> Result<(), ActionError>;
}

/// `run` only means the shortcut started (the browser was asked, the process was created): the
/// board says "Started", never "Done". Nothing here goes through a shell.
pub trait ShortcutRunner: Send + Sync + 'static {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["shortcuts"]
    }
    /// The virtual-key code for a character that is no letter or digit, on the current layout.
    fn vk_for_char(&self, c: char) -> Option<u8>;
    fn send_keys(&self, vks: &[u8]) -> Result<(), ActionError>;
    fn open_url(&self, url: &str) -> Result<(), ActionError>;
    fn open_app(&self, app: &str) -> Result<(), ActionError>;
    fn run_command(&self, line: &str) -> Result<(), ActionError>;
    fn lock(&self) -> Result<(), ActionError>;

    /// Whether the microphone is muted; None when there is none, or this OS can't say.
    fn mic_muted(&self) -> Option<bool> {
        None
    }
    /// Mutes the microphone, or unmutes it when it is muted.
    fn toggle_mic(&self) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }

    fn run(&self, s: &Shortcut) -> Result<(), ActionError> {
        // The target can hold a token (a URL with a key, a command line): never logged here.
        tracing::info!(
            "shortcut {} ({:?})",
            bureau_core::text::printable(&s.id, 32),
            s.kind
        );
        match s.kind {
            ShortcutKind::Url => self.open_url(check_url(&s.target)?),
            ShortcutKind::Keys => {
                let vks = parse_combo(&s.target, &|c| self.vk_for_char(c))?;
                self.send_keys(&vks)
            }
            ShortcutKind::Command => self.run_command(plain(&s.target)?),
            ShortcutKind::App => self.open_app(plain(&s.target)?),
            ShortcutKind::Lock => self.lock(),
            ShortcutKind::Mic => self.toggle_mic(),
            ShortcutKind::Unknown => Err(ActionError::new("not supported")),
        }
    }
}

/// A runner that does nothing, for tests of the code around it.
#[doc(hidden)]
pub mod tests_support {
    use super::*;
    pub struct NoopRunner;
    impl ShortcutRunner for NoopRunner {
        fn vk_for_char(&self, _c: char) -> Option<u8> {
            None
        }
        fn send_keys(&self, _v: &[u8]) -> Result<(), ActionError> {
            Ok(())
        }
        fn open_url(&self, _u: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn open_app(&self, _a: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn run_command(&self, _l: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn lock(&self) -> Result<(), ActionError> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bureau_core::shortcuts::{Shortcut, ShortcutKind};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<String>>,
    }
    impl ShortcutRunner for Fake {
        fn vk_for_char(&self, c: char) -> Option<u8> {
            (c == '-').then_some(0xBD)
        }
        fn send_keys(&self, vks: &[u8]) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("keys {vks:?}"));
            Ok(())
        }
        fn open_url(&self, url: &str) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("url {url}"));
            Ok(())
        }
        fn open_app(&self, app: &str) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("app {app}"));
            Ok(())
        }
        fn run_command(&self, line: &str) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("command {line}"));
            Ok(())
        }
        fn lock(&self) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push("lock".into());
            Ok(())
        }
    }

    fn sc(kind: ShortcutKind, target: &str) -> Shortcut {
        Shortcut {
            id: "x".into(),
            label: "X".into(),
            kind,
            target: target.into(),
            icon: String::new(),
        }
    }

    fn run(kind: ShortcutKind, target: &str) -> (Result<(), ActionError>, Vec<String>) {
        let f = Fake::default();
        let r = f.run(&sc(kind, target));
        (r, f.calls.lock().unwrap().clone())
    }

    #[test]
    fn each_kind_reaches_its_primitive() {
        assert_eq!(run(ShortcutKind::Lock, "").1, ["lock"]);
        assert_eq!(run(ShortcutKind::App, "notepad").1, ["app notepad"]);
        assert_eq!(
            run(ShortcutKind::Command, "code --new-window").1,
            ["command code --new-window"]
        );
        assert_eq!(run(ShortcutKind::Keys, "ctrl+m").1, ["keys [17, 77]"]);
        assert_eq!(
            run(ShortcutKind::Url, "https://example.com/a?b=c").1,
            ["url https://example.com/a?b=c"]
        );
    }

    #[test]
    fn urls_are_http_or_https_only_and_plain() {
        for bad in [
            "",
            "ftp://x",
            "file:///c:/windows/system32/calc.exe",
            "javascript:alert(1)",
            "https://a\nb",
            "example.com",
        ] {
            let (r, calls) = run(ShortcutKind::Url, bad);
            assert_eq!(r, Err(ActionError::new("not configured")), "{bad:?}");
            assert!(calls.is_empty());
        }
        assert!(run(ShortcutKind::Url, "HTTPS://Example.com").0.is_ok());
        assert!(
            run(
                ShortcutKind::Url,
                &format!("https://x.com/{}", "a".repeat(2100))
            )
            .0
            .is_err(),
            "too long"
        );
    }

    #[test]
    fn a_url_with_quotes_brackets_or_spaces_is_refused() {
        for bad in [
            "https://x.com/a\"b",
            "https://x.com/<a>",
            "https://x.com/a>b",
            "https://x.com/a b",
            "https://x.com/a\tb",
            "https://x.com/a\u{a0}b",
        ] {
            let (r, calls) = run(ShortcutKind::Url, bad);
            assert_eq!(r, Err(ActionError::new("not configured")), "{bad:?}");
            assert!(calls.is_empty());
        }
    }

    #[test]
    fn the_program_is_the_first_word_by_the_argv_rules() {
        assert_eq!(first_arg("code --new-window").as_deref(), Some("code"));
        assert_eq!(first_arg("  code\t-n").as_deref(), Some("code"));
        assert_eq!(
            first_arg(r#""C:\Program Files\X\x.exe" --a"#).as_deref(),
            Some(r"C:\Program Files\X\x.exe")
        );
        assert_eq!(
            first_arg(r"C:\Program Files\X\x.exe --a").as_deref(),
            Some(r"C:\Program"),
            "unquoted: ends at the first space"
        );
        assert_eq!(first_arg(r#""a b"c d"#).as_deref(), Some("a b"));
        assert_eq!(
            first_arg(r#""unterminated path"#).as_deref(),
            Some("unterminated path")
        );
        assert_eq!(first_arg(""), None);
        assert_eq!(first_arg("   "), None);
        assert_eq!(first_arg(r#""" x"#), None, "an empty quoted program");
    }

    #[test]
    fn an_unquoted_path_with_spaces_is_spotted() {
        assert!(unquoted_path_with_space(r"C:\Program Files\X\x.exe --a"));
        assert!(!unquoted_path_with_space(
            r#""C:\Program Files\X\x.exe" --a"#
        ));
        assert!(!unquoted_path_with_space(r"C:\Tools\x.exe --a b"));
        assert!(!unquoted_path_with_space("code --new-window"));
        assert!(!unquoted_path_with_space("my tool.exe"), "no path part");
        // a plain program name first: the later words are arguments, not a split path
        assert!(!unquoted_path_with_space(r"wt -d C:\src pwsh.exe"));
        assert!(!unquoted_path_with_space(r"pwsh -c C:\x\y.exe"));
        assert!(!unquoted_path_with_space(r"notepad C:\My Docs\a.txt"));
        assert!(unquoted_path_with_space(r"D:\Dev Tools\sync.exe --now"));
    }

    #[test]
    fn an_empty_command_or_app_is_not_configured() {
        for kind in [ShortcutKind::Command, ShortcutKind::App] {
            for bad in ["", "   ", "a\u{0}b", "a\nb"] {
                let (r, calls) = run(kind, bad);
                assert_eq!(
                    r,
                    Err(ActionError::new("not configured")),
                    "{kind:?} {bad:?}"
                );
                assert!(calls.is_empty());
            }
        }
    }

    #[test]
    fn an_unknown_kind_is_not_supported() {
        assert_eq!(
            run(ShortcutKind::Unknown, "x").0,
            Err(ActionError::new("not supported"))
        );
    }

    #[test]
    fn a_bad_combo_sends_nothing() {
        let (r, calls) = run(ShortcutKind::Keys, "ctrl+nonsense");
        assert_eq!(r, Err(ActionError::new("not configured")));
        assert!(calls.is_empty());
    }

    #[test]
    fn the_runner_advertises_shortcuts() {
        assert_eq!(Fake::default().capabilities(), vec!["shortcuts"]);
    }
}
