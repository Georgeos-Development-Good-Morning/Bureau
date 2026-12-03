//! Python keyring's naming rules over any credential store, so the Rust companion reads and
//! writes the entries the Python companion made (and the reverse).

use std::collections::HashMap;
use std::io;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCred {
    pub user: String,
    pub value: String,
}

pub trait CredentialStore {
    fn read(&self, target: &str) -> io::Result<Option<StoredCred>>;
    fn write(&self, target: &str, user: &str, value: &str) -> io::Result<()>;
    fn delete(&self, target: &str) -> io::Result<()>;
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
