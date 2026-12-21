//! What upstream keeps in an Effect `Cache` with a time to live, where the
//! staleness shows in an answer.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use talia_prims::Clock;

const CAPACITY: usize = 2_048;

#[derive(Debug)]
pub(crate) struct Ttl<K, V>(Mutex<HashMap<K, (V, Duration)>>);

impl<K, V> Default for Ttl<K, V> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

impl<K: Eq + Hash + Clone, V: Clone> Ttl<K, V> {
    pub fn get(&self, clock: &dyn Clock, key: &K) -> Option<V> {
        let entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (value, expires) = entries.get(key)?;
        (clock.monotonic() < *expires).then(|| value.clone())
    }

    pub fn put(&self, clock: &dyn Clock, key: K, value: V, lives: Duration) {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = clock.monotonic();
        if entries.len() >= CAPACITY {
            entries.retain(|_, (_, expires)| now < *expires);
        }
        if entries.len() >= CAPACITY {
            entries.clear();
        }
        entries.insert(key, (value, now + lives));
    }

    pub fn remove(&self, key: &K) {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        entries.remove(key);
    }
}
