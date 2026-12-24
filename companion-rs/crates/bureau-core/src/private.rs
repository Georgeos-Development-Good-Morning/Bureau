//! Folders and files only the current user may use: config.toml and every other file
//! `atomic::write` replaces, the staging folder of a self-update and the publisher's private key.
//!
//! On unix that is mode 0700 / 0600. On Windows it is an explicit, protected DACL with one
//! entry, the current user's SID with full control: the folder's parent's entries are not
//! inherited (so Administrators and other users get nothing from the parent), and
//! `is_owner_only` reads the DACL back to prove it. The pure parts (the SDDL text, the folders'
//! names, the refusals) are plain functions so they are tested on every platform.

use std::io;
use std::path::{Path, PathBuf};

use crate::paths::Os;

pub const ELEVATED_REFUSAL: &str = "Bureau is running with administrator rights, so it won't update itself: the installer would run with them too. Close this window and run it again as your normal user.";

/// SDDL for a protected DACL (`P`: nothing is inherited from the parent) with one allow entry,
/// full control (`FA`) for `sid`. A folder's entry is inherited by what is created inside it
/// (`OICI`), so the installer written there is as private as the folder.
pub fn owner_only_sddl(sid: &str, container: bool) -> String {
    let inherit = if container { "OICI" } else { "" };
    format!("D:P(A;{inherit};FA;;;{sid})")
}

/// Refuse when the process is elevated.
pub fn refuse_if_elevated(elevated: bool) -> io::Result<()> {
    if elevated {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            ELEVATED_REFUSAL,
        ))
    } else {
        Ok(())
    }
}

/// The folder an installer is staged in, per user and never the shared temporary folder:
/// `%LOCALAPPDATA%\Bureau\updates` (Windows), `~/Library/Application Support/Bureau/updates`
/// (macOS), `$XDG_DATA_HOME/bureau/updates` or `~/.local/share/bureau/updates` (Linux).
pub fn updates_dir() -> PathBuf {
    updates_dir_from(|name| std::env::var_os(name), Os::current())
}

pub fn updates_dir_from(get: impl Fn(&str) -> Option<std::ffi::OsString>, os: Os) -> PathBuf {
    let var = |name: &str| get(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = || {
        let (first, second) = if os == Os::Windows {
            ("USERPROFILE", "HOME")
        } else {
            ("HOME", "USERPROFILE")
        };
        var(first).or_else(|| var(second)).unwrap_or_default()
    };
    match os {
        Os::Windows => var("LOCALAPPDATA")
            .unwrap_or_else(|| home().join("AppData").join("Local"))
            .join("Bureau")
            .join("updates"),
        Os::MacOs => home()
            .join("Library")
            .join("Application Support")
            .join("Bureau")
            .join("updates"),
        Os::Linux => var("XDG_DATA_HOME")
            .unwrap_or_else(|| home().join(".local").join("share"))
            .join("bureau")
            .join("updates"),
    }
}

/// A new folder inside `parent` (created if missing) that only this user can enter: 0700, or on
/// Windows a protected owner-only DACL set before anything is written in it. Fails if `path`
/// exists.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    #[allow(unused_mut)] // only unix sets a mode
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    #[cfg(windows)]
    if let Err(e) = win::restrict_to_owner(path, true) {
        let _ = std::fs::remove_dir(path);
        return Err(e);
    }
    Ok(())
}

/// A new, empty file only this user can use (0600; on Windows made with a protected owner-only
/// DACL, so nobody can open it before it is private), opened for writing. Fails if `path` exists.
pub fn create_private_file(path: &Path) -> io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        win::create_owner_only_file(path)
    }
    #[cfg(not(windows))]
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)
    }
}

/// True when only the owner can use `path`: no group or other bits (unix), or a protected DACL
/// holding one allow entry for the current user (Windows). Anything else, an error included, is
/// not private.
pub fn is_owner_only(path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(std::fs::metadata(path)?.permissions().mode() & 0o077 == 0)
    }
    #[cfg(windows)]
    {
        win::dacl_is_owner_only(path, true)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(false)
    }
}

/// True when this process runs with an elevated (administrator) token. Always false off Windows.
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    {
        win::is_elevated()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The system directory (`C:\Windows\System32`), the working directory an installer is started
/// in so that nothing in a folder an attacker could write is found by its DLL search. `/`
/// elsewhere.
pub fn system_dir() -> PathBuf {
    #[cfg(windows)]
    {
        win::system_dir().unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32"))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/")
    }
}

// ---- where a key must not be written ---------------------------------------------------

/// True when `path`, or a folder above it, holds `.git` (a folder, or the file a worktree has):
/// a secret written there is one `git add .` from a commit.
pub fn inside_git_work_tree(path: &Path) -> bool {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    abs.ancestors().skip(1).any(|dir| dir.join(".git").exists())
}

/// True for a Windows drive seen from WSL (`/mnt/c/...`), where file modes are usually not
/// enforced: `chmod 600` there proves nothing.
pub fn is_wsl_drvfs_path(path: &Path) -> bool {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut parts = abs.components().skip(1);
    matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(mnt)), Some(std::path::Component::Normal(drive)))
            if mnt == "mnt" && drive.len() == 1
    )
}

#[cfg(windows)]
mod win {
    use std::io;
    use std::path::{Path, PathBuf};

    use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    };
    use windows::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetTokenInformation,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
        SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
    };
    use windows::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{BOOL, PCWSTR, PWSTR};

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn other(e: impl std::fmt::Display) -> io::Error {
        io::Error::other(e.to_string())
    }

    /// The process token, closed on drop.
    struct Token(HANDLE);

    impl Token {
        fn open() -> io::Result<Self> {
            let mut h = HANDLE::default();
            // SAFETY: the pseudo-handle of this process is always valid; `h` is closed by Drop.
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h) }.map_err(other)?;
            Ok(Self(h))
        }
    }

    impl Drop for Token {
        fn drop(&mut self) {
            // SAFETY: `self.0` came from OpenProcessToken and is closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// The current user's TOKEN_USER in a buffer that also holds the SID it points to (u64
    /// words, so the structure is aligned for its pointer).
    fn user_buffer() -> io::Result<Vec<u64>> {
        let token = Token::open()?;
        let mut needed = 0u32;
        // SAFETY: a first call with no buffer only reports the size needed.
        let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut needed) };
        let mut words = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        // SAFETY: the buffer is at least `needed` bytes and 8-aligned.
        unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                Some(words.as_mut_ptr().cast()),
                (words.len() * 8) as u32,
                &mut needed,
            )
        }
        .map_err(other)?;
        Ok(words)
    }

    /// The SID inside a buffer from `user_buffer` (valid while the buffer lives).
    fn sid_of(words: &[u64]) -> PSID {
        // SAFETY: a successful GetTokenInformation(TokenUser) left a TOKEN_USER at the start.
        unsafe { (*words.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    /// The SID (as `S-1-5-21-...`) of the current user.
    fn user_sid_string() -> io::Result<String> {
        let words = user_buffer()?;
        let mut text = PWSTR::null();
        // SAFETY: the SID is valid while `words` lives; the string is freed with LocalFree.
        unsafe { ConvertSidToStringSidW(sid_of(&words), &mut text) }.map_err(other)?;
        // SAFETY: `text` is a NUL-terminated string from the call above.
        let s = unsafe { text.to_string() }.map_err(other);
        // SAFETY: allocated by ConvertSidToStringSidW.
        unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
        s
    }

    /// The owner-only security descriptor, freed on drop.
    struct OwnerOnly(PSECURITY_DESCRIPTOR);

    impl OwnerOnly {
        fn new(container: bool) -> io::Result<Self> {
            let sddl = super::owner_only_sddl(&user_sid_string()?, container);
            let sddl = wide(std::ffi::OsStr::new(&sddl));
            let mut sd = PSECURITY_DESCRIPTOR::default();
            // SAFETY: `sddl` is NUL-terminated; `sd` is freed by Drop.
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    PCWSTR(sddl.as_ptr()),
                    SDDL_REVISION_1,
                    &mut sd,
                    None,
                )
            }
            .map_err(other)?;
            Ok(Self(sd))
        }
    }

    impl Drop for OwnerOnly {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
        }
    }

    /// A new file, opened for writing and shared as `std::fs` does, that has the owner-only DACL
    /// from the start.
    pub fn create_owner_only_file(path: &Path) -> io::Result<std::fs::File> {
        use std::os::windows::io::FromRawHandle;
        let sd = OwnerOnly::new(false)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0.0,
            bInheritHandle: BOOL(0),
        };
        let p = wide(path.as_os_str());
        // SAFETY: `p` is NUL-terminated; `attributes` and the descriptor in it outlive the call.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(p.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                Some(&attributes),
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        // The Win32 code in the HRESULT, so callers can tell "already exists".
        .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
        // SAFETY: a file handle just opened, owned by nobody else.
        Ok(unsafe { std::fs::File::from_raw_handle(handle.0) })
    }

    pub fn restrict_to_owner(path: &Path, container: bool) -> io::Result<()> {
        let sd = OwnerOnly::new(container)?;
        let (mut present, mut defaulted) = (BOOL(0), BOOL(0));
        let mut dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: `sd` holds the valid descriptor made above.
        unsafe { GetSecurityDescriptorDacl(sd.0, &mut present, &mut dacl, &mut defaulted) }
            .map_err(other)?;
        if !present.as_bool() || dacl.is_null() {
            return Err(other("the owner-only descriptor has no DACL"));
        }
        let p = wide(path.as_os_str());
        // SAFETY: `p` is NUL-terminated and `dacl` points into `sd`, alive until it is dropped.
        let err = unsafe {
            SetNamedSecurityInfoW(
                PCWSTR(p.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(dacl),
                None,
            )
        };
        if err.0 != 0 {
            return Err(io::Error::from_raw_os_error(err.0 as i32));
        }
        Ok(())
    }

    /// One allow entry for the current user; with `require_protected` also a DACL that inherits
    /// nothing (a file made inside a private folder has the entry but inherited, so not protected).
    pub fn dacl_is_owner_only(path: &Path, require_protected: bool) -> io::Result<bool> {
        let words = user_buffer()?;
        let me = sid_of(&words);

        let p = wide(path.as_os_str());
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `p` is NUL-terminated; `sd` is freed with LocalFree below and `dacl` points
        // into it.
        let err = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(p.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut dacl),
                None,
                &mut sd,
            )
        };
        if err.0 != 0 {
            return Err(io::Error::from_raw_os_error(err.0 as i32));
        }
        let verdict = (|| -> io::Result<bool> {
            let (mut control, mut revision) = (0u16, 0u32);
            // SAFETY: `sd` is the valid descriptor returned above.
            unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut revision) }
                .map_err(other)?;
            if (require_protected && control & SE_DACL_PROTECTED.0 == 0) || dacl.is_null() {
                return Ok(false);
            }
            let mut info = ACL_SIZE_INFORMATION::default();
            // SAFETY: `dacl` is valid; `info` is the structure this class fills.
            unsafe {
                GetAclInformation(
                    dacl,
                    (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
                    std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                    AclSizeInformation,
                )
            }
            .map_err(other)?;
            if info.AceCount != 1 {
                return Ok(false);
            }
            let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
            // SAFETY: index 0 exists (AceCount is 1).
            unsafe { GetAce(dacl, 0, &mut ace) }.map_err(other)?;
            // SAFETY: an ACE starts with its header; type 0 is ACCESS_ALLOWED_ACE.
            let header = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
            if header.Header.AceType != 0 {
                return Ok(false);
            }
            // The SID starts at `SidStart` inside the ACE.
            let sid = PSID(std::ptr::addr_of!(header.SidStart).cast_mut().cast());
            // SAFETY: both pointers are valid SIDs.
            Ok(unsafe { EqualSid(me, sid) }.is_ok())
        })();
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(Some(HLOCAL(sd.0))) };
        verdict
    }

    pub fn is_elevated() -> bool {
        let Ok(token) = Token::open() else {
            // Not knowing is not a licence: treat it as elevated.
            return true;
        };
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        // SAFETY: `elevation` is the structure this class fills.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
        };
        ok.is_err() || elevation.TokenIsElevated != 0
    }

    pub fn system_dir() -> Option<PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        let mut buf = [0u16; 260];
        // SAFETY: the buffer's length is passed with it.
        let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn the_descriptor_has_one_entry_and_inherits_nothing() {
        assert_eq!(
            owner_only_sddl("S-1-5-21-1-2-3-1001", true),
            "D:P(A;OICI;FA;;;S-1-5-21-1-2-3-1001)"
        );
        assert_eq!(
            owner_only_sddl("S-1-5-21-1-2-3-1001", false),
            "D:P(A;;FA;;;S-1-5-21-1-2-3-1001)"
        );
    }

    #[test]
    fn an_elevated_process_is_refused_with_a_reason() {
        assert!(refuse_if_elevated(false).is_ok());
        let e = refuse_if_elevated(true).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("administrator"), "{e}");
    }

    fn dir(env: &[(&str, &str)], os: Os) -> PathBuf {
        let map: HashMap<String, std::ffi::OsString> = env
            .iter()
            .map(|(k, v)| (k.to_string(), (*v).into()))
            .collect();
        updates_dir_from(|n| map.get(n).cloned(), os)
    }

    #[test]
    fn updates_are_staged_in_the_users_own_data_folder_never_temp() {
        assert_eq!(
            dir(
                &[("LOCALAPPDATA", r"C:\Users\a\AppData\Local")],
                Os::Windows
            ),
            Path::new(r"C:\Users\a\AppData\Local")
                .join("Bureau")
                .join("updates")
        );
        assert_eq!(
            dir(&[("USERPROFILE", "/u/a")], Os::Windows),
            Path::new("/u/a/AppData/Local/Bureau/updates")
        );
        assert_eq!(
            dir(&[("XDG_DATA_HOME", "/x")], Os::Linux),
            Path::new("/x/bureau/updates")
        );
        assert_eq!(
            dir(&[("HOME", "/h"), ("XDG_DATA_HOME", "")], Os::Linux),
            Path::new("/h/.local/share/bureau/updates")
        );
        assert_eq!(
            dir(&[("HOME", "/h")], Os::MacOs),
            Path::new("/h/Library/Application Support/Bureau/updates")
        );
    }

    #[test]
    fn a_git_work_tree_is_found_from_any_depth_below_it() {
        let root = tempfile::tempdir().unwrap();
        let deep = root.path().join("a").join("b");
        std::fs::create_dir_all(&deep).unwrap();
        assert!(!inside_git_work_tree(&deep.join("key")));
        std::fs::create_dir(root.path().join(".git")).unwrap();
        assert!(inside_git_work_tree(&deep.join("key")));
        assert!(inside_git_work_tree(&root.path().join("key")));
        // A worktree's `.git` is a file.
        let wt = tempfile::tempdir().unwrap();
        std::fs::write(wt.path().join(".git"), "gitdir: x").unwrap();
        assert!(inside_git_work_tree(&wt.path().join("sub").join("key")));
    }

    #[cfg(unix)]
    #[test]
    fn a_drive_seen_from_wsl_is_recognised() {
        assert!(is_wsl_drvfs_path(Path::new("/mnt/c/Users/a/key")));
        assert!(is_wsl_drvfs_path(Path::new("/mnt/d/key")));
        assert!(!is_wsl_drvfs_path(Path::new("/mnt/wsl/key")));
        assert!(!is_wsl_drvfs_path(Path::new("/home/a/key")));
        assert!(!is_wsl_drvfs_path(Path::new("/mnt")));
    }

    #[cfg(unix)]
    #[test]
    fn private_things_are_mode_0700_and_0600() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let d = root.path().join("a").join("staging");
        create_private_dir(&d).unwrap();
        assert_eq!(
            std::fs::metadata(&d).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(is_owner_only(&d).unwrap());
        assert!(
            create_private_dir(&d).is_err(),
            "an existing folder is not reused"
        );
        let f = d.join("key");
        drop(create_private_file(&f).unwrap());
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(is_owner_only(&f).unwrap());
        assert!(create_private_file(&f).is_err(), "never overwritten");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(!is_owner_only(&f).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn a_private_folder_and_file_have_a_protected_owner_only_dacl() {
        let root = tempfile::tempdir().unwrap();
        // A fresh temp folder has the inherited, multi-entry DACL: not private.
        let plain = root.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        assert!(
            !is_owner_only(&plain).unwrap(),
            "an inherited DACL is not owner-only"
        );

        let d = root.path().join("staging");
        create_private_dir(&d).unwrap();
        assert!(
            is_owner_only(&d).unwrap(),
            "the DACL read back is protected and owner-only"
        );
        // What is made inside is as private (the entry is inherited).
        let inside = d.join("file");
        std::fs::write(&inside, b"x").unwrap();
        assert!(
            win::dacl_is_owner_only(&inside, false).unwrap(),
            "the entry is inherited: still the user alone"
        );
        assert!(
            !is_owner_only(&inside).unwrap(),
            "inherited, so not 'protected' itself"
        );
        // The user can still use it.
        assert_eq!(std::fs::read(&inside).unwrap(), b"x");

        let f = root.path().join("key");
        drop(create_private_file(&f).unwrap());
        assert!(is_owner_only(&f).unwrap());
        let e = create_private_file(&f).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "never overwritten");
    }

    #[cfg(windows)]
    #[test]
    fn the_system_directory_is_a_real_folder() {
        assert!(system_dir().is_dir());
    }
}
