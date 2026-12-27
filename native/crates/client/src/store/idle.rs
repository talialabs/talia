//! Connections that have answered and wait for the next request, so that a picture need not open one
//! of its own: that and the question who is there are two ways to the server and back. Some are opened
//! ahead, before anything is asked for (`Keys::connect_ahead`).
//!
//! They belong to one connection of the client ([`Gate::open`](super::keys::Gate::open)) and end with
//! it. So they are of one machine, one way, one sign-in and one network. On each the server has said
//! who it is. They hold nothing of the session: each request brings its own.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::client::conn::http1::SendRequest;
use tokio::sync::watch;
use tokio::time::Instant;

/// More than the app gets at the same time.
const MOST: usize = 6;
/// The server closes one that waits for 100 seconds, a proxy maybe sooner.
const WAITS: Duration = Duration::from_secs(60);
/// So long after the server said on it who it is, it is asked again, on a new one.
const GOOD_FOR: Duration = Duration::from_secs(5 * 60);

/// One on which the server at `origin` has said who it is.
pub(super) struct Checked {
    pub(super) sender: SendRequest<Full<Bytes>>,
    origin: String,
    /// When it said so.
    at: Instant,
    /// Since when it waits.
    since: Instant,
}

impl Checked {
    pub(super) fn now(origin: &str, sender: SendRequest<Full<Bytes>>) -> Self {
        let now = Instant::now();
        Self {
            sender,
            origin: origin.to_owned(),
            at: now,
            since: now,
        }
    }
}

#[derive(Default)]
struct Pool {
    waiting: Vec<Checked>,
    /// How many are being opened ahead ([`Idle::expect`]).
    coming: usize,
    /// How many requests wait for one of those.
    hoping: usize,
}

impl Pool {
    /// The one that was used last.
    fn take(&mut self, origin: &str) -> Option<Checked> {
        let at = self.waiting.iter().rposition(|one| one.origin == origin)?;
        Some(self.waiting.remove(at))
    }
}

#[derive(Clone)]
pub(super) struct Idle {
    /// `None` once the client's connection is over.
    pool: Arc<Mutex<Option<Pool>>>,
    /// One that was coming is here, or will not come.
    news: watch::Sender<()>,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            pool: Arc::new(Mutex::new(Some(Pool::default()))),
            news: watch::Sender::new(()),
        }
    }
}

/// The place of one that is being opened. It is free again when this is dropped.
pub(super) struct Coming(Idle);

impl Coming {
    /// It is open and checked, and waits for the first request. Ends when it has waited for too long.
    pub(super) async fn is_here(self, one: Checked) {
        let idle = self.0.clone();
        let waits = idle.keep(one).await;
        drop(self);
        if waits {
            idle.close_old().await;
        }
    }
}

impl Drop for Coming {
    fn drop(&mut self) {
        if let Some(pool) = &mut *self.0.pool() {
            pool.coming -= 1;
        }
        self.0.news.send_replace(());
    }
}

/// A request that waits for one that is coming, until it has an answer to that.
struct Hoping(Option<Idle>);

impl Hoping {
    fn is_over(&mut self, pool: &mut Pool) {
        pool.hoping -= 1;
        self.0 = None;
    }
}

impl Drop for Hoping {
    /// Nobody wants what was asked for any more.
    fn drop(&mut self) {
        let Some(idle) = self.0.take() else {
            return;
        };
        if let Some(pool) = &mut *idle.pool() {
            pool.hoping -= 1;
        }
    }
}

impl Idle {
    fn pool(&self) -> MutexGuard<'_, Option<Pool>> {
        let mut pool = self.pool.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pool) = &mut *pool {
            pool.waiting.retain(|one| {
                let is_young = one.since.elapsed() < WAITS && one.at.elapsed() < GOOD_FOR;
                is_young && !one.sender.is_closed()
            });
        }
        pool
    }

    /// One that waits, or the next that comes, if one is coming for this request. None: it needs one of
    /// its own.
    pub(super) async fn next(&self, origin: &str) -> Option<Checked> {
        let mut news = self.news.subscribe();
        let mut hoping = {
            let mut pool = self.pool();
            let pool = pool.as_mut()?;
            if let Some(one) = pool.take(origin) {
                return Some(one);
            }
            if pool.hoping >= pool.coming {
                return None;
            }
            pool.hoping += 1;
            Hoping(Some(self.clone()))
        };
        loop {
            news.changed().await.ok()?;
            let mut pool = self.pool();
            let pool = pool.as_mut()?;
            let one = pool.take(origin);
            if one.is_some() || pool.hoping > pool.coming {
                hoping.is_over(pool);
                return one;
            }
        }
    }

    /// Places for new ones, until `most` wait or come.
    pub(super) fn expect(&self, most: usize) -> Vec<Coming> {
        let mut pool = self.pool();
        let Some(pool) = &mut *pool else {
            return Vec::new();
        };
        let missing = most.saturating_sub(pool.waiting.len() + pool.coming);
        pool.coming += missing;
        (0..missing).map(|_| Coming(self.clone())).collect()
    }

    /// It has been asked something. Once the answer is read to its end, it waits for the next.
    pub(super) fn give_back(&self, one: Checked) {
        let idle = self.clone();
        tokio::spawn(async move {
            if idle.keep(one).await {
                idle.close_old().await;
            }
        });
    }

    /// Whether it waits now.
    async fn keep(&self, mut one: Checked) -> bool {
        // An error when it closed, also because nobody wanted the rest of the answer.
        if one.sender.ready().await.is_err() {
            return false;
        }
        one.since = Instant::now();
        let mut pool = self.pool();
        let Some(pool) = &mut *pool else {
            return false;
        };
        if pool.waiting.len() == MOST {
            pool.waiting.remove(0);
        }
        pool.waiting.push(one);
        true
    }

    /// Closes the one that began to wait now, if it still does then.
    async fn close_old(&self) {
        tokio::time::sleep(WAITS).await;
        drop(self.pool());
    }

    /// Closes those that wait: they may be dead.
    pub(super) fn clear(&self) {
        if let Some(pool) = &mut *self.pool() {
            pool.waiting.clear();
        }
    }

    /// The same, and those that come later are closed as well.
    pub(super) fn end(&self) {
        *self.pool() = None;
        self.news.send_replace(());
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.pool().as_ref().map_or(0, |pool| pool.waiting.len())
    }
}

#[cfg(test)]
mod tests {
    use hyper_util::rt::TokioIo;
    use tokio::io::{AsyncReadExt as _, DuplexStream};

    use super::*;

    const HERE: &str = "http://here.example";

    /// One to `origin`, and the server's end of it.
    async fn one(origin: &str) -> (Checked, DuplexStream) {
        let (near, far) = tokio::io::duplex(64);
        let opened = hyper::client::conn::http1::handshake(TokioIo::new(near)).await;
        let (sender, connection) = opened.expect("a connection");
        tokio::spawn(connection);
        (Checked::now(origin, sender), far)
    }

    #[tokio::test]
    async fn one_is_for_its_own_address_and_ends_with_the_clients_connection() {
        let idle = Idle::default();
        let (here, mut far) = one("http://here.example").await;
        idle.give_back(here);
        while idle.count() == 0 {
            tokio::task::yield_now().await;
        }
        assert!(idle.next("http://there.example").await.is_none());
        let here = idle.next(HERE).await.expect("it waits");
        assert!(idle.next(HERE).await.is_none());

        idle.end();
        idle.give_back(here);
        assert_eq!(far.read(&mut [0]).await.expect("the end"), 0);
        assert_eq!(idle.count(), 0);
    }

    /// The test's time runs ahead when everything waits.
    #[tokio::test(start_paused = true)]
    async fn one_that_nobody_wants_closes_by_itself() {
        let idle = Idle::default();
        let (one, mut far) = one("http://here.example").await;
        let began = Instant::now();
        idle.give_back(one);
        assert_eq!(far.read(&mut [0]).await.expect("the end"), 0);
        assert!(began.elapsed() >= WAITS);
    }

    #[tokio::test]
    async fn only_a_few_wait() {
        let idle = Idle::default();
        let mut far = Vec::new();
        for _ in 0..=MOST {
            let (one, end) = one("http://here.example").await;
            idle.give_back(one);
            far.push(end);
        }
        // The first to come makes room for the last.
        assert_eq!(far[0].read(&mut [0]).await.expect("the end"), 0);
        assert_eq!(idle.count(), MOST);
    }

    /// Has had its turn: it waits, or it is over.
    async fn turns() {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn a_request_waits_for_one_that_is_coming() {
        let idle = Idle::default();
        let mut coming = idle.expect(2);
        assert_eq!(coming.len(), 2);
        // Those are enough.
        assert!(idle.expect(2).is_empty());
        let ask = || {
            let idle = idle.clone();
            tokio::spawn(async move { idle.next(HERE).await.is_some() })
        };
        let (first, second) = (ask(), ask());
        turns().await;
        // A third needs one of its own.
        assert!(idle.next(HERE).await.is_none());
        assert!(!first.is_finished() && !second.is_finished());

        // One gets what comes, and the other goes on waiting for what still does.
        let (one, _far) = one(HERE).await;
        tokio::spawn(coming.remove(0).is_here(one));
        turns().await;
        assert!(first.is_finished() != second.is_finished());
        // That one could not be opened.
        drop(coming);
        let got = [
            first.await.expect("no panic"),
            second.await.expect("no panic"),
        ];
        assert!(got[0] != got[1], "{got:?}");
        assert_eq!(idle.expect(2).len(), 2);
    }

    #[tokio::test]
    async fn a_request_that_nobody_wants_leaves_the_one_that_is_coming_to_another() {
        let idle = Idle::default();
        let mut coming = idle.expect(1);
        let ask = || {
            let idle = idle.clone();
            tokio::spawn(async move { idle.next(HERE).await.is_some() })
        };
        let given_up = ask();
        turns().await;
        given_up.abort();
        assert!(given_up.await.is_err());
        let asked = ask();
        turns().await;
        assert!(!asked.is_finished());
        let (one, _far) = one(HERE).await;
        tokio::spawn(coming.remove(0).is_here(one));
        assert!(asked.await.expect("no panic"));
    }

    #[tokio::test]
    async fn one_that_comes_after_the_clients_connection_is_closed() {
        let idle = Idle::default();
        let mut coming = idle.expect(1);
        let asked = {
            let idle = idle.clone();
            tokio::spawn(async move { idle.next(HERE).await.is_some() })
        };
        turns().await;
        idle.end();
        assert!(!asked.await.expect("no panic"));
        assert!(idle.expect(2).is_empty());
        let (one, mut far) = one(HERE).await;
        coming.remove(0).is_here(one).await;
        assert_eq!(far.read(&mut [0]).await.expect("the end"), 0);
        assert_eq!(idle.count(), 0);
    }
}
