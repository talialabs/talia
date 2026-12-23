//! What one share may have on its way at once. Everybody who has the cookie of
//! a share counts together, however many requests they send.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use talia_contracts::GuestShareId;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

/// Requests that are answered or wait for it, and connections whose last answer
/// was one: each may hold a socket and an open file. A browser has six
/// connections, and many more requests at once over a tunnel.
pub(crate) const ANSWERS: usize = 64;
/// Streams of the thread and of commands together. Upstream has no limit; a
/// page opens one, and one more for each running command that is unfolded.
pub(crate) const STREAMS: usize = 8;
/// A message with its files is held in memory until it is stored.
const MESSAGES: usize = 1;
/// Answers that are made at the same time, of one share and of all together; the
/// others wait for their turn. Half of the database's readers, which the owner
/// needs too.
pub(crate) const TURNS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Answer,
    Stream,
    Message,
}

/// What a share has on its way.
struct Open {
    taken: HashMap<Kind, usize>,
    turns: Arc<Semaphore>,
    /// Cancelled when nothing is open any more, and by [`Limits::cut`].
    ended: CancellationToken,
    is_watched: bool,
}

impl Default for Open {
    fn default() -> Self {
        Self {
            taken: HashMap::new(),
            turns: Arc::new(Semaphore::new(TURNS)),
            ended: CancellationToken::new(),
            is_watched: false,
        }
    }
}

type Shares = HashMap<GuestShareId, Open>;

#[derive(Clone)]
pub(crate) struct Limits {
    shares: Arc<Mutex<Shares>>,
    /// The turns of all shares together.
    turns: Arc<Semaphore>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            shares: Arc::default(),
            turns: Arc::new(Semaphore::new(TURNS)),
        }
    }
}

/// Leave to make one answer, until it is dropped.
pub(crate) struct Turn {
    _of_share: OwnedSemaphorePermit,
    _of_all: OwnedSemaphorePermit,
}

/// One place, until it is dropped.
pub(crate) struct Place {
    limits: Limits,
    share_id: GuestShareId,
    kind: Kind,
}

impl Limits {
    fn all(&self) -> MutexGuard<'_, Shares> {
        self.shares.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None` while the share has all it may have.
    pub(crate) fn take(&self, share_id: &GuestShareId, kind: Kind) -> Option<Place> {
        let most = match kind {
            Kind::Answer => ANSWERS,
            Kind::Stream => STREAMS,
            Kind::Message => MESSAGES,
        };
        let mut all = self.all();
        let taken = { all.entry(share_id.clone()).or_default() }
            .taken
            .entry(kind)
            .or_default();
        // At least one is taken then, so nothing empty stays behind.
        if *taken >= most {
            return None;
        }
        *taken += 1;
        Some(Place {
            limits: self.clone(),
            share_id: share_id.clone(),
            kind,
        })
    }

    #[cfg(test)]
    pub(crate) fn taken(&self, share_id: &GuestShareId, kind: Kind) -> usize {
        let all = self.all();
        let taken = all.get(share_id).and_then(|open| open.taken.get(&kind));
        taken.copied().unwrap_or_default()
    }

    /// Ends every connection of the share, whether anybody reads there or not.
    /// Whoever comes after that starts afresh.
    pub(crate) fn cut(&self, share_id: &GuestShareId) {
        if let Some(open) = self.all().get_mut(share_id) {
            std::mem::take(&mut open.ended).cancel();
            open.is_watched = false;
        }
    }
}

impl Place {
    fn with<T>(&self, look: impl FnOnce(&mut Open) -> T) -> T {
        look(self.limits.all().entry(self.share_id.clone()).or_default())
    }

    /// Waits until the share may make one more answer. Only [`TURNS`] of a share
    /// wait among all of them, so a busy one does not keep the others waiting.
    pub(crate) async fn turn(&self) -> Option<Turn> {
        let turns = self.with(|open| Arc::clone(&open.turns));
        let of_share = turns.acquire_owned().await.ok()?;
        let all = Arc::clone(&self.limits.turns);
        Some(Turn {
            _of_share: of_share,
            _of_all: all.acquire_owned().await.ok()?,
        })
    }

    /// What ends the connection the place is for, and whether nobody watches the
    /// share yet: whoever is told so has to.
    pub(crate) fn ended(&self) -> (CancellationToken, bool) {
        self.with(|open| {
            let was_watched = std::mem::replace(&mut open.is_watched, true);
            (open.ended.clone(), !was_watched)
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut all = self.limits.all();
        let Some(open) = all.get_mut(&self.share_id) else {
            return;
        };
        if let Some(taken) = open.taken.get_mut(&self.kind) {
            *taken -= 1;
        }
        if open.taken.values().all(|taken| *taken == 0) {
            open.ended.cancel();
            all.remove(&self.share_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt as _;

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
        assert!(limits.all().is_empty());
    }

    #[tokio::test]
    async fn all_shares_together_have_as_many_turns_as_one() {
        let limits = Limits::default();
        let place = |name: &str| {
            let id = GuestShareId::new(name).expect("an id");
            limits.take(&id, Kind::Answer).expect("a place")
        };
        let (one, two) = (place("one"), place("two"));
        let mut turns = Vec::new();
        for _ in 0..TURNS {
            turns.push(one.turn().await);
        }
        assert!(two.turn().now_or_never().is_none());
        // The next turn is the other's, though the busy one waits for more.
        let mut more = Box::pin(one.turn());
        assert!((&mut more).now_or_never().is_none());
        turns.pop();
        assert!(two.turn().now_or_never().flatten().is_some());
    }

    #[test]
    fn a_share_is_watched_once_while_it_has_anything_open() {
        let limits = Limits::default();
        let id = GuestShareId::new("one").expect("an id");
        let first = limits.take(&id, Kind::Answer).expect("a place");
        let second = limits.take(&id, Kind::Answer).expect("a place");
        let (ended, is_first) = first.ended();
        assert!(is_first && !second.ended().1);
        limits.cut(&id);
        assert!(ended.is_cancelled());
        // Whoever comes after a cut is not cut by it, and is watched again.
        let (ended, is_first) = second.ended();
        assert!(is_first && !ended.is_cancelled());
        drop((first, second));
        assert!(ended.is_cancelled());
    }
}
