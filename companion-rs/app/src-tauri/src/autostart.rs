//! Start with Windows: one value in the per-user `Run` key. The key is injectable so tests use
//! `HKCU\Software\BureauTest\...` and never the real one.

use std::io;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteKeyW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::core::PCWSTR;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "Bureau";
const TEST_ROOT: &str = r"Software\BureauTest";
const TEST_ROOT_PREFIX: &str = r"Software\BureauTest\";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn os_error(code: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(code.0 as i32)
}

/// What Windows runs at sign-in: the program, quoted. A path with a quote in it is refused
/// (it could not be quoted safely).
pub fn command_line(exe: &Path) -> io::Result<String> {
    let text = exe.to_string_lossy();
    if text.contains('"') || text.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the program's path can't be quoted",
        ));
    }
    Ok(format!("\"{text}\""))
}

pub struct Autostart {
    key: String,
}

impl Autostart {
    /// The real `Run` key of the signed-in user.
    pub fn system() -> Self {
        Self {
            key: RUN_KEY.into(),
        }
    }

    /// Any other key under HKCU (tests).
    pub fn at(key: &str) -> Self {
        Self { key: key.into() }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn enable(&self, exe: &Path) -> io::Result<()> {
        let data = wide(&command_line(exe)?);
        let (key, name) = (wide(&self.key), wide(VALUE_NAME));
        // SAFETY: all strings are NUL-terminated and outlive the call; the size is in bytes.
        let code = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                u32::try_from(data.len() * 2).map_err(|_| io::Error::other("too long"))?,
            )
        };
        if code.0 == 0 {
            Ok(())
        } else {
            Err(os_error(code))
        }
    }

    /// Removes the value; fine if it was not there.
    pub fn disable(&self) -> io::Result<()> {
        let (key, name) = (wide(&self.key), wide(VALUE_NAME));
        // SAFETY: NUL-terminated strings that outlive the call.
        let code = unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
            )
        };
        if code.0 == 0 || code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            Ok(())
        } else {
            Err(os_error(code))
        }
    }

    /// The command line saved, if any.
    pub fn value(&self) -> Option<String> {
        let (key, name) = (wide(&self.key), wide(VALUE_NAME));
        let mut size = 0u32;
        // SAFETY: the first call only asks for the size.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut size),
            )
        };
        if code.0 != 0 || size == 0 || size > 65_536 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: `buf` holds `size` bytes.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if code.0 != 0 {
            return None;
        }
        let units = (size as usize / 2).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..units]);
        Some(text.trim_end_matches('\0').to_string())
    }

    /// Whether the Run value is this program's own command line: a value named `Bureau` that
    /// runs something else is not ours and does not read as on.
    pub fn is_enabled(&self, exe: &Path) -> bool {
        match (self.value(), command_line(exe)) {
            (Some(saved), Ok(ours)) => saved.eq_ignore_ascii_case(&ours),
            _ => false,
        }
    }

    /// Deletes the (empty) key itself: for tests that made one. Refuses the real `Run` key.
    pub fn remove_key(&self) -> io::Result<()> {
        if self.key.eq_ignore_ascii_case(RUN_KEY) {
            return Err(io::Error::other("not removing the real Run key"));
        }
        let delete = |key: &str| {
            let key = wide(key);
            // SAFETY: NUL-terminated string that outlives the call.
            unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) }
        };
        let code = delete(&self.key);
        if code.0 != 0 && code != ERROR_FILE_NOT_FOUND {
            return Err(os_error(code));
        }
        // A test key lives under `Software\BureauTest`: take that too once it is empty
        // (it is not deleted while another test's key is still in it).
        if self.key.starts_with(TEST_ROOT_PREFIX) {
            let _ = delete(TEST_ROOT);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key that exists only for the test and is deleted at the end, even on a panic.
    struct TestKey(Autostart);
    impl TestKey {
        fn new(tag: &str) -> Self {
            let key = format!(r"Software\BureauTest\{tag}-{}", std::process::id());
            assert!(key.starts_with(r"Software\BureauTest\"));
            Self(Autostart::at(&key))
        }
    }
    impl Drop for TestKey {
        fn drop(&mut self) {
            let _ = self.0.disable();
            let _ = self.0.remove_key();
        }
    }

    #[test]
    fn the_value_is_written_read_and_removed() {
        let t = TestKey::new("roundtrip");
        let exe = Path::new(r"C:\Program Files\Bureau\Bureau.exe");
        assert!(!t.0.is_enabled(exe));
        t.0.enable(exe).unwrap();
        assert_eq!(
            t.0.value().as_deref(),
            Some(r#""C:\Program Files\Bureau\Bureau.exe""#)
        );
        assert!(t.0.is_enabled(exe));
        t.0.enable(Path::new(r"C:\x\Bureau.exe")).unwrap(); // overwrites
        assert!(
            !t.0.is_enabled(exe),
            "a value for another program is not ours"
        );
        assert_eq!(t.0.value().as_deref(), Some(r#""C:\x\Bureau.exe""#));
        t.0.disable().unwrap();
        assert!(!t.0.is_enabled(exe));
        t.0.disable().unwrap(); // already gone: fine
        t.0.remove_key().unwrap();
        // the key is gone too: nothing was left in the registry
        assert!(!t.0.is_enabled(exe));
    }

    #[test]
    fn a_path_with_a_quote_is_refused() {
        assert!(command_line(Path::new(r#"C:\a"b\Bureau.exe"#)).is_err());
        assert!(command_line(Path::new("")).is_err());
    }

    #[test]
    fn the_real_run_key_is_never_deleted_by_the_test_helper() {
        assert!(Autostart::system().remove_key().is_err());
    }
}
