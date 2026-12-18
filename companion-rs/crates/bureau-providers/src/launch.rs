//! What a launched command line may be, and the environment it gets. Pure (no OS calls), so it
//! is tested on every platform; `windows::shortcuts` feeds it the real values.

use bureau_core::actions::ActionError;

use crate::shortcut::unquoted_path_with_space;

/// The virtual-key code `VkKeyScanW` found for a character, when the character is that key
/// pressed on its own. The high byte is the Shift/Ctrl/Alt state the character needs (`+` is
/// Shift and `=` on a US layout): such a character is refused rather than pressed as a different
/// key, which would change what the combo does. None too for -1 and for "no such key" (0xFF).
pub fn vk_if_unshifted(scanned: i16) -> Option<u8> {
    let scanned = scanned as u16;
    let (vk, state) = ((scanned & 0xFF) as u8, (scanned >> 8) as u8);
    (scanned != 0xFFFF && vk != 0xFF && state == 0).then_some(vk)
}

/// An absolute Windows path: `X:\...`, `X:/...` or `\\server\share`. A drive-relative `X:foo`,
/// a bare name and an empty string are not.
pub fn is_absolute_windows(p: &str) -> bool {
    let b = p.as_bytes();
    let drive =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    drive || p.starts_with(r"\\")
}

/// The folders a program name is looked for in, in order: the system folder, the Windows folder,
/// then the absolute entries of PATH (quotes removed; relative, empty and duplicate entries
/// skipped). Never the current folder and never the folder of the application.
pub fn search_dirs(system: &str, windows: &str, path_var: &str) -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    let mut add = |d: &str| {
        let d = d.trim().trim_matches('"').trim_end_matches(['\\', '/']);
        // keep a root such as `C:\` readable: it lost its only separator above
        let d = if d.len() == 2 && d.ends_with(':') {
            format!("{d}\\")
        } else {
            d.to_string()
        };
        if is_absolute_windows(&d)
            && !d.contains('\0')
            && !d.contains(';')
            && !dirs.iter().any(|x| x.eq_ignore_ascii_case(&d))
        {
            dirs.push(d);
        }
    };
    add(system);
    add(windows);
    for entry in path_var.split(';') {
        add(entry);
    }
    dirs
}

/// A name that is looked up (not a path): no separator and no drive, so it can never be read
/// as something relative to a folder of ours.
pub fn is_bare_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['\\', '/', ':', '\0'])
}

/// A program Windows starts as itself: `.exe` or `.com`, after the trailing dots and spaces that
/// Windows drops from a file name. Anything else (`.bat`, `.cmd`, ...) would be run by
/// `cmd.exe`, which reads `&`, `|` and `%VAR%` in the line.
pub fn is_native_program(path: &str) -> bool {
    let name = path.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    name.ends_with(".exe") || name.ends_with(".com")
}

/// A path with a `:` past its drive prefix (`X:` or `\\?\X:`): an NTFS alternate data stream
/// (`x.bat:y.exe`), which would let a name that ends in `.exe` be something else.
pub fn has_stream_marker(path: &str) -> bool {
    let rest = path.strip_prefix(r"\\?\").unwrap_or(path);
    let b = rest.as_bytes();
    let rest = if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        &rest[2..]
    } else {
        rest
    };
    rest.contains(':')
}

/// Whether an `app` shortcut whose target is an absolute path may be opened by the shell: a
/// program (`.exe`, `.com`), a shortcut file (`.lnk`) or a folder, never a stream, and never
/// anything the shell would hand to `cmd.exe` (`.bat`, `.cmd`) or to a script host. URLs and
/// bare app names are not checked here (the caller only asks about absolute paths).
pub fn app_path_allowed(path: &str, is_dir: bool) -> bool {
    if has_stream_marker(path) {
        return false;
    }
    let name = path.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    is_dir || is_native_program(path) || name.ends_with(".lnk")
}

/// A folder as the shell is asked to open it: with a trailing separator. Without one, the shell's
/// "open" verb on `C:\x\bureau` can start a sibling `C:\x\bureau.cmd`, `.bat` or `.exe` (it
/// looks for a program of that name first); with one, only the folder can match.
pub fn folder_target(path: &str) -> String {
    if path.ends_with(['\\', '/']) {
        path.to_string()
    } else {
        format!("{path}\\")
    }
}

/// Whether the app's own settings window may ask the shell to open `path` for editing: an
/// absolute path to a `.toml` file (config.toml), with no control characters and no stream
/// marker. The path is built by the app from its config folder, never taken from the web view;
/// this is the second lock.
pub fn document_allowed(path: &str) -> bool {
    let name = path.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    is_absolute_windows(path)
        && !path.chars().any(char::is_control)
        && !has_stream_marker(path)
        && name.ends_with(".toml")
}

/// Refuses a line whose program is an unquoted path with a space (Windows would try the part
/// before the first space first). The reason is the board's `not configured`; the log says why.
pub fn check_command_line(line: &str) -> Result<(), ActionError> {
    if unquoted_path_with_space(line) {
        tracing::warn!("unquoted path: a command whose program path has a space must be quoted");
        return Err(ActionError::new("not configured"));
    }
    Ok(())
}

/// The environment block for `CreateProcessW`: `vars` (name, value, as UTF-16) without the
/// names in `without` (compared ignoring ASCII case), each as `NAME=VALUE\0`, then a final `\0`.
pub fn env_block(vars: &[(Vec<u16>, Vec<u16>)], without: &[&str]) -> Vec<u16> {
    let hidden = |name: &[u16]| {
        without.iter().any(|w| {
            let w: Vec<u16> = w.encode_utf16().collect();
            w.len() == name.len()
                && w.iter().zip(name).all(|(a, b)| {
                    let up = |c: u16| if (97..=122).contains(&c) { c - 32 } else { c };
                    up(*a) == up(*b)
                })
        })
    };
    let mut block = Vec::new();
    for (name, value) in vars {
        if hidden(name) {
            continue;
        }
        block.extend_from_slice(name);
        block.push(u16::from(b'='));
        block.extend_from_slice(value);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0); // an empty block is two NULs
    }
    block.push(0);
    block
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_is_opened_with_a_trailing_separator() {
        use super::folder_target as f;
        assert_eq!(f(r"C:\x\bureau"), r"C:\x\bureau\");
        assert_eq!(f(r"C:\x\bureau\"), r"C:\x\bureau\");
        assert_eq!(f("C:/x/bureau/"), "C:/x/bureau/");
        assert_eq!(f(r"\\srv\share"), r"\\srv\share\");
    }

    #[test]
    fn only_an_absolute_toml_file_may_be_opened_for_editing() {
        use super::document_allowed as ok;
        assert!(ok(r"C:\Users\me\AppData\Roaming\bureau\config.toml"));
        assert!(ok(r"\\server\share\config.TOML"));
        for bad in [
            "config.toml",
            r"C:config.toml",
            r"C:\x\run.exe",
            r"C:\x\a.toml.exe",
            r"C:\x\a.toml:evil.exe",
            "C:\\x\\a.toml\n",
            r"C:\x\a.bat",
            "https://x.example/a.toml",
            "",
        ] {
            assert!(!ok(bad), "{bad:?}");
        }
    }

    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn the_search_path_is_system_windows_then_absolute_path_entries() {
        let dirs = search_dirs(
            r"C:\Windows\System32",
            r"C:\Windows",
            r#";.;bin;C:\Tools\;"D:\My Apps";C:\windows;..\x;C:rel;\\srv\share\bin;;"#,
        );
        assert_eq!(
            dirs,
            [
                r"C:\Windows\System32",
                r"C:\Windows",
                r"C:\Tools",
                r"D:\My Apps",
                r"\\srv\share\bin"
            ]
        );
    }

    #[test]
    fn an_empty_path_gives_just_the_two_windows_folders_and_never_the_current_folder() {
        assert_eq!(
            search_dirs(r"C:\Windows\System32", r"C:\Windows", ""),
            [r"C:\Windows\System32", r"C:\Windows"]
        );
        assert!(search_dirs("", "", ".;;").is_empty());
        assert_eq!(search_dirs("", "", r"C:\"), [r"C:\"]);
    }

    #[test]
    fn a_character_that_needs_shift_is_not_pressed_as_another_key() {
        assert_eq!(vk_if_unshifted(0x00BD), Some(0xBD), "minus: no modifier");
        assert_eq!(vk_if_unshifted(0x01BB), None, "plus is shift and the = key");
        assert_eq!(vk_if_unshifted(0x02BB), None, "ctrl state");
        assert_eq!(vk_if_unshifted(-1), None);
        assert_eq!(vk_if_unshifted(0x00FF), None, "no such key");
        assert_eq!(vk_if_unshifted(0x0141), None, "'A' needs shift");
    }

    #[test]
    fn only_a_bare_name_is_looked_up() {
        assert!(is_bare_name("code"));
        assert!(is_bare_name("notepad.exe"));
        for bad in [
            "",
            r"tools\x.exe",
            "tools/x.exe",
            "C:x.exe",
            r"C:\x.exe",
            "a\0b",
        ] {
            assert!(!is_bare_name(bad), "{bad}");
        }
    }

    #[test]
    fn only_exe_and_com_run_as_themselves() {
        for ok in [
            r"C:\a\x.exe",
            r"C:\a\X.EXE",
            r"C:\a\x.com",
            r"C:\a\x.exe. .",
        ] {
            assert!(is_native_program(ok), "{ok}");
        }
        for bad in [
            r"C:\a\x.bat",
            r"C:\a\x.cmd.",
            "C:\\a\\x.CMD  ",
            r"C:\a\x.vbs",
            r"C:\a\x",
            r"C:\a\x.exe.bat",
            r"C:\a\x.exe:stream",
            "",
        ] {
            assert!(!is_native_program(bad), "{bad}");
        }
    }

    #[test]
    fn a_stream_marker_is_only_a_colon_past_the_drive() {
        for bad in [
            r"C:\a\x.bat:y.exe",
            r"\\?\C:\a\x.bat:y.exe",
            r"C:\a:b\x.exe",
            r"\\srv\share\x.exe:s",
        ] {
            assert!(has_stream_marker(bad), "{bad}");
        }
        for ok in [
            r"C:\a\x.exe",
            r"\\?\C:\a\x.exe",
            r"\\srv\share\x.exe",
            "x.exe",
        ] {
            assert!(!has_stream_marker(ok), "{ok}");
        }
    }

    #[test]
    fn an_app_path_is_a_program_a_link_or_a_folder() {
        for ok in [
            r"C:\a\x.exe",
            r"C:\a\x.COM",
            r"C:\a\x.lnk",
            "C:\\a\\x.lnk. ",
        ] {
            assert!(app_path_allowed(ok, false), "{ok}");
        }
        assert!(app_path_allowed(r"C:\a\folder.bat", true), "a folder");
        for bad in [
            r"C:\a\x.bat",
            r"C:\a\x.cmd",
            r"C:\a\x.vbs",
            r"C:\a\x.bat:y.exe",
            r"C:\a\x.txt",
        ] {
            assert!(!app_path_allowed(bad, false), "{bad}");
        }
    }

    #[test]
    fn an_unquoted_path_with_a_space_is_refused_with_a_fixed_reason() {
        let nc = Err(ActionError::new("not configured"));
        assert_eq!(check_command_line(r"D:\Dev Tools\sync.exe --now"), nc);
        assert_eq!(check_command_line(r"C:\Program Files\X\x.exe"), nc);
        assert_eq!(
            check_command_line(r#""D:\Dev Tools\sync.exe" --now"#),
            Ok(())
        );
        assert_eq!(check_command_line(r"D:\Tools\sync.exe --now"), Ok(()));
        assert_eq!(check_command_line("code --new-window"), Ok(()));
        // a plain program name first: the space is between arguments
        assert_eq!(check_command_line(r"wt -d C:\src pwsh.exe"), Ok(()));
        assert_eq!(check_command_line(r"notepad C:\My Docs\a.txt"), Ok(()));
    }

    #[test]
    fn the_environment_block_drops_the_secrets_and_keeps_the_rest_in_order() {
        let vars = vec![
            (w("=C:"), w(r"C:\x")),
            (w("Path"), w(r"C:\Windows")),
            (w("bureau_token"), w("secret")),
            (w("BUREAU_STM_KEY"), w("k")),
            (w("TEMP"), w(r"C:\t")),
        ];
        let block = env_block(&vars, &["BUREAU_TOKEN", "BUREAU_STM_KEY"]);
        let text = String::from_utf16(&block).unwrap();
        assert_eq!(text, "=C:=C:\\x\0Path=C:\\Windows\0TEMP=C:\\t\0\0");
        assert!(!text.to_ascii_lowercase().contains("secret"));
    }

    #[test]
    fn an_empty_environment_is_two_nuls() {
        assert_eq!(env_block(&[], &[]), [0, 0]);
        assert_eq!(env_block(&[(w("A"), w("b"))], &["a"]), [0, 0]);
    }
}
