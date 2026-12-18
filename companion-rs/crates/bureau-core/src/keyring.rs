//! Python keyring's naming rules over any credential store, so the Rust companion reads and
//! writes the entries the Python companion made (and the reverse).

use std::collections::HashMap;
use std::io;
use std::sync::Mutex;

#[derive(Clone, PartialEq, Eq)]
pub struct StoredCred {
    pub user: String,
    pub value: String,
}

impl std::fmt::Debug for StoredCred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredCred")
            .field("user", &self.user)
            .field("value", &format_args!("<redacted>"))
            .finish()
    }
}

/// A credential's secret bytes as text, as Python keyring's `DecodingCredential` reads them:
/// UTF-16LE (one leading BOM stripped), else UTF-8 (also for an odd length), else an error.
pub fn decode_blob(blob: &[u8]) -> io::Result<String> {
    if blob.len().is_multiple_of(2) {
        let units: Vec<u16> = blob
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        if let Ok(text) = String::from_utf16(&units) {
            return Ok(text.strip_prefix('\u{FEFF}').unwrap_or(&text).to_string());
        }
    }
    String::from_utf8(blob.to_vec())
        .map_err(|_| io::Error::other("credential is neither UTF-16 nor UTF-8 text"))
}

pub trait CredentialStore {
    fn read(&self, target: &str) -> io::Result<Option<StoredCred>>;
    fn write(&self, target: &str, user: &str, value: &str) -> io::Result<()>;
    fn delete(&self, target: &str) -> io::Result<()>;
    /// Held by `Keyring::set` from its read to its last write, so the settings window and a
    /// `bureau` command in another process can't lose one another's entry. Taken last: whoever
    /// holds it takes no other lock (pairing holds `pairing.lock` when it saves). None: the
    /// store belongs to this process alone.
    fn lock(&self) -> io::Result<Option<std::fs::File>> {
        Ok(None)
    }
}

pub struct Keyring<S> {
    store: S,
    service: String,
}

impl<S: CredentialStore> Keyring<S> {
    pub fn new(store: S, service: &str) -> Self {
        Self {
            store,
            service: service.to_string(),
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    fn compound(&self, user: &str) -> String {
        format!("{user}@{}", self.service)
    }

    /// The value saved for `user`, and the target it was found under (for `bureau doctor`).
    pub fn find(&self, user: &str) -> io::Result<Option<(String, String)>> {
        if let Some(c) = self.store.read(&self.service)?
            && c.user == user
        {
            return Ok(Some((c.value, self.service.clone())));
        }
        let target = self.compound(user);
        Ok(self.store.read(&target)?.map(|c| (c.value, target)))
    }

    pub fn get(&self, user: &str) -> io::Result<Option<String>> {
        Ok(self.find(user)?.map(|(value, _)| value))
    }

    pub fn set(&self, user: &str, value: &str) -> io::Result<()> {
        let _one_at_a_time = self.store.lock()?;
        if let Some(existing) = self.store.read(&self.service)? {
            self.store.write(
                &self.compound(&existing.user),
                &existing.user,
                &existing.value,
            )?;
        }
        self.store.write(&self.service, user, value)
    }
}

/// For tests, and for systems without a keychain.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, StoredCred>>);

impl CredentialStore for MemoryStore {
    fn read(&self, target: &str) -> io::Result<Option<StoredCred>> {
        Ok(self.0.lock().unwrap().get(target).cloned())
    }
    fn write(&self, target: &str, user: &str, value: &str) -> io::Result<()> {
        self.0.lock().unwrap().insert(
            target.into(),
            StoredCred {
                user: user.into(),
                value: value.into(),
            },
        );
        Ok(())
    }
    fn delete(&self, target: &str) -> io::Result<()> {
        self.0.lock().unwrap().remove(target);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn decode_blob_follows_python_keyring() {
        assert_eq!(decode_blob(&[]).unwrap(), "");
        assert_eq!(decode_blob(&utf16("tökén-1")).unwrap(), "tökén-1");
        assert_eq!(decode_blob(&utf16("\u{FEFF}abc")).unwrap(), "abc");
        // odd length: cannot be UTF-16, so UTF-8
        assert_eq!(decode_blob(b"abc").unwrap(), "abc");
        // even length that is not valid UTF-16 (lone surrogate): falls back to UTF-8
        assert!(decode_blob(&[0x00, 0xD8, b'a', b'b']).is_err());
        assert_eq!(decode_blob(&[0x61, 0x00, 0x62]).unwrap(), "a\0b");
        // garbage
        assert!(decode_blob(&[0xFF, 0xFE, 0xFD]).is_err());
    }

    #[test]
    fn stored_cred_debug_hides_the_value() {
        let c = StoredCred {
            user: "board-token".into(),
            value: "s3cr3t-value".into(),
        };
        let shown = format!("{c:?}");
        assert!(!shown.contains("s3cr3t-value"), "{shown}");
        assert!(
            shown.contains("board-token") && shown.contains("<redacted>"),
            "{shown}"
        );
    }

    fn ring() -> Keyring<MemoryStore> {
        Keyring::new(MemoryStore::default(), "bureau")
    }

    #[test]
    fn reads_the_plain_target_when_its_user_matches() {
        let k = ring();
        k.store().write("bureau", "board-token", "T1").unwrap();
        k.store()
            .write("github-token@bureau", "github-token", "G1")
            .unwrap();
        assert_eq!(k.get("board-token").unwrap().as_deref(), Some("T1"));
        assert_eq!(k.get("github-token").unwrap().as_deref(), Some("G1"));
        assert_eq!(k.get("govee-api-key").unwrap(), None);
    }

    #[test]
    fn falls_back_to_the_compound_target() {
        let k = ring();
        k.store().write("bureau", "github-token", "G1").unwrap();
        k.store()
            .write("board-token@bureau", "board-token", "T0")
            .unwrap();
        assert_eq!(k.get("board-token").unwrap().as_deref(), Some("T0"));
    }

    /// Two programs saving different entries at once: whichever comes second finds the first's
    /// entry in the plain target and moves it aside, so both are there afterwards.
    #[test]
    fn two_programs_saving_at_once_lose_nothing() {
        use std::sync::Arc;
        use std::time::Duration;
        struct Slow(Arc<MemoryStore>, std::path::PathBuf);
        impl CredentialStore for Slow {
            fn read(&self, target: &str) -> io::Result<Option<StoredCred>> {
                let found = self.0.read(target);
                std::thread::sleep(Duration::from_millis(20)); // wide enough to interleave
                found
            }
            fn write(&self, target: &str, user: &str, value: &str) -> io::Result<()> {
                self.0.write(target, user, value)
            }
            fn delete(&self, target: &str) -> io::Result<()> {
                self.0.delete(target)
            }
            fn lock(&self) -> io::Result<Option<std::fs::File>> {
                crate::atomic::lock_file(&self.1, Duration::from_secs(10), "busy").map(Some)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryStore::default());
        let program = || {
            let slow = Slow(store.clone(), dir.path().join("keychain.lock"));
            Keyring::new(slow, "bureau")
        };
        let users = [
            "board-token",
            "github-token",
            "govee-api-key",
            "stm-api-key",
        ];
        std::thread::scope(|s| {
            for user in users {
                let ring = program();
                s.spawn(move || ring.set(user, &format!("value of {user}")).unwrap());
            }
        });
        for user in users {
            let got = program().get(user).unwrap();
            assert_eq!(got, Some(format!("value of {user}")));
        }
    }

    #[test]
    fn set_moves_the_previous_holder_aside_like_python() {
        let k = ring();
        k.set("board-token", "T1").unwrap();
        k.set("github-token", "G1").unwrap();
        assert_eq!(
            k.store().read("bureau").unwrap().unwrap(),
            StoredCred {
                user: "github-token".into(),
                value: "G1".into()
            }
        );
        assert_eq!(
            k.store().read("board-token@bureau").unwrap().unwrap().value,
            "T1"
        );
        assert_eq!(k.get("board-token").unwrap().as_deref(), Some("T1"));
        assert_eq!(k.get("github-token").unwrap().as_deref(), Some("G1"));
    }
}
