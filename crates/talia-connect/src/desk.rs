//! What apps want of the link, on its way to the keeper. The keeper alone
//! changes the link; the routes hand it their work here and wait for the answer.
//! So a client that hangs up changes nothing, and two that come at once take
//! turns.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::sync::{Notify, oneshot, watch};

use crate::files::{FileError, Files};
use crate::service::ServiceError;

/// The tunnel that the service told an app of. Its run token is not kept: the
/// server asks the service for the tunnel itself, as nobody says to an app what
/// name it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offered {
    pub id: Option<String>,
    pub name: Option<String>,
}

/// A link that an app brings, checked as far as it can be without the service.
/// No `Debug`: it holds a secret.
pub(crate) struct Brought {
    /// An origin without a slash at its end.
    pub service: String,
    pub issuer: String,
    pub user: String,
    pub credential: String,
    /// As PEM.
    pub service_key: String,
    /// None for a link that only tells the account what the agents do.
    pub tunnel: Option<Offered>,
}

/// The `cloudflared` that holds the tunnel open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Runs {
    pub pid: u32,
    pub tunnel: Offered,
}

/// Why a link that an app brought is not in use.
#[derive(Debug, thiserror::Error)]
pub(crate) enum NotLinked {
    #[error("the machine is linked with another account")]
    AnotherAccount,
    /// Somebody ended it or made another one meanwhile.
    #[error("another act took its place")]
    Superseded,
    /// The service does not know the link, or wants another tunnel.
    #[error("the service did not confirm the tunnel")]
    Unconfirmed,
    #[error("{0}")]
    Service(ServiceError),
    #[error("cloudflared does not run: {why}")]
    NotStarted {
        failure: &'static str,
        why: String,
        tunnel: Offered,
    },
    #[error(transparent)]
    File(#[from] FileError),
    /// This server could not say who it is.
    #[error("{0}")]
    Own(String),
}

pub(crate) type Linked = Result<Option<Runs>, NotLinked>;

pub(crate) struct Act {
    pub brought: Brought,
    /// How often an app had ended the link before.
    pub unlinks: u64,
    pub answer: oneshot::Sender<Linked>,
}

pub(crate) struct Desk {
    waiting: Mutex<VecDeque<Act>>,
    /// Held while the wish is changed, so that an end is never lost between a
    /// look at it and what is written then.
    writing: Mutex<()>,
    unlinks: watch::Sender<u64>,
    /// How many of these the keeper has followed.
    followed: watch::Sender<u64>,
    news: Notify,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            waiting: Mutex::default(),
            writing: Mutex::default(),
            unlinks: watch::channel(0).0,
            followed: watch::channel(0).0,
            news: Notify::new(),
        }
    }
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Desk {
    /// Hands `brought` to the keeper.
    pub(crate) fn bring(&self, brought: Brought) -> oneshot::Receiver<Linked> {
        let (answer, answered) = oneshot::channel();
        let unlinks = self.unlinks();
        locked(&self.waiting).push_back(Act {
            brought,
            unlinks,
            answer,
        });
        self.news.notify_one();
        answered
    }

    pub(crate) fn take(&self) -> Option<Act> {
        locked(&self.waiting).pop_front()
    }

    pub(crate) fn is_waiting(&self) -> bool {
        !locked(&self.waiting).is_empty()
    }

    pub(crate) fn writes(&self) -> MutexGuard<'_, ()> {
        locked(&self.writing)
    }

    /// Nobody wants a link any more. What an app brought before this is not
    /// taken up either. Says which end it is, for [`Self::follows`].
    pub(crate) fn unlink(&self, files: &Files) -> Result<u64, FileError> {
        let _one = self.writes();
        files.forget_wish()?;
        files.forget_preferences()?;
        self.unlinks.send_modify(|count| *count += 1);
        self.news.notify_one();
        Ok(self.unlinks())
    }

    pub(crate) fn unlinks(&self) -> u64 {
        *self.unlinks.borrow()
    }

    pub(crate) fn ends(&self) -> watch::Receiver<u64> {
        self.unlinks.subscribe()
    }

    /// The files were followed as they were after this many ends.
    pub(crate) fn has_followed(&self, unlinks: u64) {
        self.followed.send_if_modified(|now| {
            let is_new = unlinks > *now;
            *now = unlinks.max(*now);
            is_new
        });
    }

    /// Until the keeper has done what this end asks for.
    pub(crate) async fn follows(&self, unlink: u64) {
        let mut followed = self.followed.subscribe();
        // It is as old as this desk.
        let _ = followed.wait_for(|count| *count >= unlink).await;
    }

    /// Until there is something to do.
    pub(crate) async fn news(&self) {
        self.news.notified().await;
    }
}
