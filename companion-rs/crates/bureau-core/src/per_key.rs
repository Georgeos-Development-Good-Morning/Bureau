//! One shared thing per key, made the first time it is asked for and kept: a lock per light, a
//! turn per feed. Whoever holds the thing holds only that key's, never the whole map.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex};

pub struct PerKey<K, V>(Mutex<HashMap<K, Arc<V>>>);

impl<K, V> Default for PerKey<K, V> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

impl<K: Eq + Hash, V> PerKey<K, V> {
    /// `key`'s own thing; `make` makes it the first time.
    pub fn of(&self, key: K, make: impl FnOnce() -> V) -> Arc<V> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(key)
            .or_insert_with(|| Arc::new(make()))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_gets_the_same_thing_every_time_and_no_other_keys() {
        let map: PerKey<&str, Mutex<()>> = PerKey::default();
        let a = map.of("a", Mutex::default);
        assert!(Arc::ptr_eq(&a, &map.of("a", Mutex::default)));
        let held = a.lock().unwrap();
        assert!(map.of("a", Mutex::default).try_lock().is_err());
        assert!(map.of("b", Mutex::default).try_lock().is_ok());
        drop(held);
        assert!(map.of("a", Mutex::default).try_lock().is_ok());
    }
}
