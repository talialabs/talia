use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use talia_model::ThreadId;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// One async lock per key, handed over in the order callers asked
/// (`packages/shared/src/KeyedLock.ts`). A key nobody holds costs nothing.
pub struct KeyedLocks<K> {
    locks: Mutex<HashMap<K, Weak<AsyncMutex<()>>>>,
}

impl<K> Default for KeyedLocks<K> {
    fn default() -> Self {
        Self {
            locks: Mutex::default(),
        }
    }
}

impl<K: Eq + Hash> KeyedLocks<K> {
    pub async fn lock(&self, key: K) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
            let held = locks.get(&key).and_then(Weak::upgrade);
            held.unwrap_or_else(|| {
                locks.retain(|_, lock| lock.strong_count() > 0);
                let lock = Arc::new(AsyncMutex::new(()));
                locks.insert(key, Arc::downgrade(&lock));
                lock
            })
        };
        lock.lock_owned().await
    }
}

impl KeyedLocks<ThreadId> {
    pub async fn thread(&self, thread_id: ThreadId) -> ThreadGuard {
        let held = self.lock(thread_id.clone()).await;
        ThreadGuard {
            thread_id,
            _held: held,
        }
    }
}

/// Proof that the caller holds a thread's command lock. A function that must
/// only run under the lock takes `&ThreadGuard` instead of a thread id, and
/// cannot take the lock again by mistake.
pub struct ThreadGuard {
    thread_id: ThreadId,
    _held: OwnedMutexGuard<()>,
}

impl ThreadGuard {
    pub fn thread_id(&self) -> &ThreadId {
        &self.thread_id
    }
}

/// The place of a command among the messages to its thread and a person's Stop,
/// who go in the order they came. Kept until it is dropped.
#[derive(Default)]
pub struct Place(pub Option<OwnedMutexGuard<()>>);

impl Place {
    /// Lets those behind it go first. For whoever is about to wait for long: a
    /// Stop may be what ends that wait.
    pub fn leave(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn waiters_get_the_lock_in_order_and_other_keys_do_not_wait() {
        let locks = Arc::new(KeyedLocks::<u8>::default());
        let order = Arc::new(Mutex::new(Vec::new()));
        let first = locks.lock(1).await;
        let _other = locks.lock(2).await;
        let mut waiting = Vec::new();
        for n in 0..3 {
            let (locks, order) = (Arc::clone(&locks), Arc::clone(&order));
            waiting.push(tokio::spawn(async move {
                let _held = locks.lock(1).await;
                order.lock().expect("order").push(n);
            }));
            tokio::task::yield_now().await;
        }
        assert!(order.lock().expect("order").is_empty());
        drop(first);
        for task in waiting {
            task.await.expect("runs");
        }
        assert_eq!(*order.lock().expect("order"), [0, 1, 2]);
    }
}
