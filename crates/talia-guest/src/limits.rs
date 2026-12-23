//! What one share may have on its way at once. Everybody who has the cookie of
//! a share counts together, however many requests they send.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use talia_contracts::GuestShareId;

/// Streams of the thread and of commands together. Upstream has no limit; a
/// page opens one, and one more for each running command that is unfolded.
pub(crate) const STREAMS: usize = 8;
/// A message with its files is held in memory until it is stored.
const MESSAGES: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Stream,
    Message,
}

type Key = (GuestShareId, Kind);

#[derive(Clone, Default)]
pub(crate) struct Limits(Arc<Mutex<HashMap<Key, usize>>>);

/// One place, until it is dropped.
pub(crate) struct Place {
    limits: Limits,
    key: Key,
}

impl Limits {
    fn taken(&self) -> MutexGuard<'_, HashMap<Key, usize>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None` while the share has all it may have.
    pub(crate) fn take(&self, share_id: &GuestShareId, kind: Kind) -> Option<Place> {
        let most = match kind {
            Kind::Stream => STREAMS,
            Kind::Message => MESSAGES,
        };
        let key = (share_id.clone(), kind);
        let mut all = self.taken();
        let taken = all.entry(key.clone()).or_default();
        if *taken >= most {
            return None;
        }
        *taken += 1;
        Some(Place {
            limits: self.clone(),
            key,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut all = self.limits.taken();
        if let Some(taken) = all.get_mut(&self.key) {
            *taken -= 1;
            if *taken == 0 {
                all.remove(&self.key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_has_its_places_and_takes_none_of_another() {
        let limits = Limits::default();
        let id = |name: &str| GuestShareId::new(name).expect("an id");
        let mut open: Vec<_> = (0..STREAMS)
            .map(|_| limits.take(&id("one"), Kind::Stream).expect("a place"))
            .collect();
        assert!(limits.take(&id("one"), Kind::Stream).is_none());
        let others = (
            limits.take(&id("one"), Kind::Message).expect("a place"),
            limits.take(&id("two"), Kind::Stream).expect("a place"),
        );
        assert!(limits.take(&id("one"), Kind::Message).is_none());
        open.pop();
        open.push(limits.take(&id("one"), Kind::Stream).expect("its place"));
        drop((open, others));
        assert!(limits.taken().is_empty());
    }
}
