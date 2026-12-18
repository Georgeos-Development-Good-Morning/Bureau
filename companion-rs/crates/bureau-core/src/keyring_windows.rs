//! Windows Credential Manager (CredReadW / CredWriteW / CredDeleteW), as Python keyring uses it.

use std::io;

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::keyring::{CredentialStore, StoredCred, decode_blob};

const COMMENT: &str = "Stored using python-keyring";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn not_found(e: &windows::core::Error) -> bool {
    e.code() == ERROR_NOT_FOUND.to_hresult()
}

/// How long a save waits for another program's.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

pub struct WinCredStore;

impl CredentialStore for WinCredStore {
    /// A file beside config.toml: every Bureau program of this person uses the same folder.
    fn lock(&self) -> io::Result<Option<std::fs::File>> {
        crate::atomic::lock_file(
            &crate::paths::config_dir().join("keychain.lock"),
            LOCK_WAIT,
            "another Bureau program is saving to the keychain; try again in a moment",
        )
        .map(Some)
    }

    fn read(&self, target: &str) -> io::Result<Option<StoredCred>> {
        let t = wide(target);
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `t` is NUL-terminated and outlives the call; `p` is freed with CredFree below.
        match unsafe { CredReadW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None, &mut p) } {
            Err(e) if not_found(&e) => return Ok(None),
            Err(e) => return Err(io::Error::other(e)),
            Ok(()) => {}
        }
        // SAFETY: CredReadW succeeded, so `p` points to a valid CREDENTIALW until CredFree.
        let result = unsafe {
            let c = &*p;
            // A null pointer or a zero size is an empty secret: never build a slice from it.
            let blob: &[u8] = if c.CredentialBlob.is_null() || c.CredentialBlobSize == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
            };
            let user = if c.UserName.is_null() {
                String::new()
            } else {
                c.UserName.to_string().unwrap_or_default()
            };
            decode_blob(blob).map(|value| StoredCred { user, value })
        };
        // SAFETY: `p` came from CredReadW.
        unsafe { CredFree(p as *const _) };
        result.map(Some)
    }

    fn write(&self, target: &str, user: &str, value: &str) -> io::Result<()> {
        let mut t = wide(target);
        let mut u = wide(user);
        let mut comment = wide(COMMENT);
        let mut blob: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let blob_size = u32::try_from(blob.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "credential is too large"))?;
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(t.as_mut_ptr()),
            Comment: PWSTR(comment.as_mut_ptr()),
            CredentialBlobSize: blob_size,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_ENTERPRISE,
            UserName: PWSTR(u.as_mut_ptr()),
            ..Default::default()
        };
        // SAFETY: every pointer in `cred` points into a buffer alive until after the call.
        unsafe { CredWriteW(&cred, 0) }.map_err(io::Error::other)
    }

    fn delete(&self, target: &str) -> io::Result<()> {
        let t = wide(target);
        // SAFETY: `t` is NUL-terminated and outlives the call.
        match unsafe { CredDeleteW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Err(e) if !not_found(&e) => Err(io::Error::other(e)),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyring::Keyring;

    /// Deletes the test's three targets even when an assertion fails.
    struct Cleanup(String);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            for target in [
                self.0.clone(),
                format!("board-token@{}", self.0),
                format!("github-token@{}", self.0),
            ] {
                let _ = WinCredStore.delete(&target);
            }
        }
    }

    #[test]
    fn round_trips_through_credential_manager() {
        let service = format!("bureau-test-{}", std::process::id());
        let _cleanup = Cleanup(service.clone());
        let k = Keyring::new(WinCredStore, &service);
        k.set("board-token", "tökén-1").unwrap();
        k.set("github-token", "g-2").unwrap();
        k.set("empty-secret", "").unwrap();
        assert_eq!(k.get("board-token").unwrap().as_deref(), Some("tökén-1"));
        assert_eq!(k.get("github-token").unwrap().as_deref(), Some("g-2"));
        assert_eq!(k.get("empty-secret").unwrap().as_deref(), Some(""));
        assert_eq!(k.get("nothing-here").unwrap(), None);
    }
}
