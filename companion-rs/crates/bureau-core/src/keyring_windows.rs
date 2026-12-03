//! Windows Credential Manager (CredReadW / CredWriteW / CredDeleteW), as Python keyring uses it.

use std::io;

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::keyring::{CredentialStore, StoredCred};

const COMMENT: &str = "Stored using python-keyring";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn not_found(e: &windows::core::Error) -> bool {
    e.code() == ERROR_NOT_FOUND.to_hresult()
}

pub struct WinCredStore;

impl CredentialStore for WinCredStore {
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
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let units: Vec<u16> = blob
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect();
            let user = if c.UserName.is_null() {
                String::new()
            } else {
                c.UserName.to_string().unwrap_or_default()
            };
            String::from_utf16(&units).map(|value| StoredCred { user, value })
        };
        // SAFETY: `p` came from CredReadW.
        unsafe { CredFree(p as *const _) };
        result
            .map(Some)
            .map_err(|_| io::Error::other("credential is not valid UTF-16"))
    }

    fn write(&self, target: &str, user: &str, value: &str) -> io::Result<()> {
        let mut t = wide(target);
        let mut u = wide(user);
        let mut comment = wide(COMMENT);
        let mut blob: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(t.as_mut_ptr()),
            Comment: PWSTR(comment.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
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

    #[test]
    fn round_trips_through_credential_manager() {
        let service = format!("bureau-test-{}", std::process::id());
        let k = Keyring::new(WinCredStore, &service);
        k.set("board-token", "tökén-1").unwrap();
        k.set("github-token", "g-2").unwrap();
        assert_eq!(k.get("board-token").unwrap().as_deref(), Some("tökén-1"));
        assert_eq!(k.get("github-token").unwrap().as_deref(), Some("g-2"));
        assert_eq!(k.get("nothing-here").unwrap(), None);
        for target in [
            service.clone(),
            format!("board-token@{service}"),
            format!("github-token@{service}"),
        ] {
            WinCredStore.delete(&target).unwrap();
        }
        assert_eq!(WinCredStore.read(&service).unwrap(), None);
    }
}
