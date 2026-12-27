//! Connections that have answered and wait for the next request, so that a picture need not open one
//! of its own: that and the question who is there are two ways to the server and back.
//!
//! They belong to one connection of the client ([`Gate::open`](super::keys::Gate::open)) and end with
//! it. So they are of one machine, one way, one sign-in and one network. On each the server has said
//! who it is. They hold nothing of the session: each request brings its own.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::client::conn::http1::SendRequest;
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

/// `None` once the client's connection is over.
#[derive(Clone)]
pub(super) struct Idle(Arc<Mutex<Option<Vec<Checked>>>>);

impl Default for Idle {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Some(Vec::new()))))
    }
}

impl Idle {
    fn all(&self) -> MutexGuard<'_, Option<Vec<Checked>>> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(all) = &mut *all {
            all.retain(|one| {
                let is_young = one.since.elapsed() < WAITS && one.at.elapsed() < GOOD_FOR;
                is_young && !one.sender.is_closed()
            });
        }
        all
    }

    /// The one that was used last.
    pub(super) fn take(&self, origin: &str) -> Option<Checked> {
        let mut all = self.all();
        let all = all.as_mut()?;
        let at = all.iter().rposition(|one| one.origin == origin)?;
        Some(all.remove(at))
    }

    /// It has been asked something. Once the answer is read to its end, it waits for the next.
    pub(super) fn give_back(&self, mut one: Checked) {
        let idle = self.clone();
        tokio::spawn(async move {
            // An error when it closed, also because nobody wanted the rest of the answer.
            if one.sender.ready().await.is_err() {
                return;
            }
            one.since = Instant::now();
            if let Some(all) = &mut *idle.all() {
                if all.len() == MOST {
                    all.remove(0);
                }
                all.push(one);
            }
            // Closes it, if it still waits.
            tokio::time::sleep(WAITS).await;
            drop(idle.all());
        });
    }

    /// Closes those that wait: they may be dead.
    pub(super) fn clear(&self) {
        if let Some(all) = &mut *self.all() {
            all.clear();
        }
    }

    /// The same, and those that come back later are closed as well.
    pub(super) fn end(&self) {
        *self.all() = None;
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.all().as_ref().map_or(0, Vec::len)
    }
}

#[cfg(test)]
mod tests {
    use hyper_util::rt::TokioIo;
    use tokio::io::{AsyncReadExt as _, DuplexStream};

    use super::*;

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
        assert!(idle.take("http://there.example").is_none());
        let here = idle.take("http://here.example").expect("it waits");
        assert!(idle.take("http://here.example").is_none());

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
}
