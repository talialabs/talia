//! What apps want of the link, on its way to the keeper. The keeper alone
//! changes the link; the routes hand it their work here and wait for the answer.
//! So a client that hangs up changes nothing, and two that come at once take
//! turns.

use std::collections::VecDeque;
use std::fs::File;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, oneshot, watch};

use crate::files::{FileError, Files, Link, Wish};
use crate::request::{HostRequest, Stands};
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
    /// It was never begun with.
    #[error("the server is still at work on what came before it")]
    Busy,
    /// The program of the tunnel before it does not end.
    #[error("the tunnel before it is still open")]
    StillOpen,
    /// The link is there, and the service has not said all that it takes.
    #[error("the service has not answered yet")]
    Overdue,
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
    id: u64,
    pub brought: Brought,
    /// Which [`Now::turn`] it is of.
    pub turn: u64,
    /// When it has to be begun with, for an app that hung up as well.
    begins: Duration,
    /// When the app has to have an answer, on the clock that never goes back.
    pub until: Duration,
    pub answer: oneshot::Sender<Linked>,
}

/// An act that was handed in.
pub(crate) struct Pending {
    pub id: u64,
    pub answer: oneshot::Receiver<Linked>,
}

#[derive(Default)]
struct Now {
    waiting: VecDeque<Act>,
    /// How many were handed in.
    acts: u64,
    /// The wish that there was at the last look, or that was written since. The
    /// commands change it without a word to the server.
    wish: Option<String>,
    /// [`Files::ends`] at that time; none before the first look.
    ends: Option<u64>,
    /// Counts up whenever somebody else ended the wish or said another. What was
    /// brought before that is not wanted any more.
    turn: u64,
}

impl Now {
    /// Somebody else said something newer than all that waits.
    fn overtake(&mut self) {
        self.turn += 1;
        for act in self.waiting.drain(..) {
            let _ = act.answer.send(Err(NotLinked::Superseded));
        }
    }
}

/// Every change of the wish is made under [`Files::lock_wish`], so that an end is
/// never lost between a look at it and what is written then.
pub(crate) struct Desk {
    /// Held while the files are read and written that it speaks of, so that both
    /// say the same.
    now: Mutex<Now>,
    unlinks: watch::Sender<u64>,
    /// How many of these the keeper has followed.
    followed: watch::Sender<u64>,
    news: Notify,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            now: Mutex::default(),
            unlinks: watch::channel(0).0,
            followed: watch::channel(0).0,
            news: Notify::new(),
        }
    }
}

impl Desk {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands `brought` to the keeper.
    pub(crate) fn bring(
        &self,
        files: &Files,
        brought: Brought,
        [begins, until]: [Duration; 2],
    ) -> Result<Pending, FileError> {
        let _one = files.lock_wish()?;
        // What was ended before this does not end it. A wish that cannot be read
        // makes way for that of this link.
        let _ = self.notice(files);
        let (answer, answered) = oneshot::channel();
        let mut now = self.now();
        now.acts += 1;
        let act = Act {
            id: now.acts,
            brought,
            turn: now.turn,
            begins,
            until,
            answer,
        };
        let pending = Pending {
            id: act.id,
            answer: answered,
        };
        now.waiting.push_back(act);
        self.news.notify_one();
        Ok(pending)
    }

    /// The next one that is still wanted and has not waited too long at `time`.
    pub(crate) fn take(&self, files: &Files, time: Duration) -> Option<Act> {
        self.sort_out(files, time);
        self.now().waiting.pop_front()
    }

    /// Answers those that are not wanted any more or have waited too long.
    fn sort_out(&self, files: &Files, time: Duration) {
        let _ = self.notice(files);
        let mut now = self.now();
        for act in std::mem::take(&mut now.waiting) {
            if time < act.begins {
                now.waiting.push_back(act);
            } else {
                let _ = act.answer.send(Err(NotLinked::Busy));
            }
        }
    }

    /// Whether the act was still waiting. It is not taken up any more.
    pub(crate) fn withdraw(&self, id: u64) -> bool {
        let mut now = self.now();
        let before = now.waiting.len();
        now.waiting.retain(|act| act.id != id);
        now.waiting.len() < before
    }

    /// Whether a link waits at `time` that is wanted and `is_such`.
    pub(crate) fn awaits(
        &self,
        files: &Files,
        time: Duration,
        is_such: impl Fn(&Brought) -> bool,
    ) -> bool {
        self.sort_out(files, time);
        self.now().waiting.iter().any(|act| is_such(&act.brought))
    }

    /// The wish there is now. If somebody else ended or changed it, that counts
    /// from here on. For the keeper, and for others under [`Files::lock_wish`].
    pub(crate) fn notice(&self, files: &Files) -> Result<Option<Wish>, FileError> {
        let mut now = self.now();
        // One that cannot be read, as when root made it, says nothing. That the
        // wish is gone still does.
        let ends = files.ends().ok().or(now.ends);
        let was_ended = now.ends.is_some() && ends != now.ends;
        now.ends = ends;
        let wish = files.wish();
        let since = match &wish {
            Ok(wish) => wish.as_ref().map(|wish| wish.since.clone()),
            Err(_) => now.wish.clone(),
        };
        // An older talia only takes the wish away.
        let was_ended = was_ended || (now.wish.is_some() && since.is_none());
        if was_ended || now.wish != since {
            now.wish = since;
            now.overtake();
        }
        if was_ended {
            self.ended();
        }
        wish
    }

    fn ended(&self) {
        self.unlinks.send_modify(|count| *count += 1);
        self.news.notify_one();
    }

    /// For [`Self::link`]: whatever is said from here on is newer.
    pub(crate) fn turn(&self, files: &Files) -> u64 {
        let _ = self.notice(files);
        self.now().turn
    }

    /// Keeps `link` and that it is wanted, unless somebody else said something
    /// newer since `turn`, or the request that it is of is not open any more.
    /// `token`: of its tunnel, if it is known. Says how many ends there were
    /// before it.
    pub(crate) fn link(
        &self,
        files: &Files,
        turn: u64,
        link: &Link,
        wish: &Wish,
        token: Option<&str>,
    ) -> Result<Option<u64>, FileError> {
        let _one = files.lock_wish()?;
        let _ = self.notice(files);
        let request = files.open_request();
        let request = match &wish.request {
            Some(id) => match request?.filter(|request| request.id == *id) {
                None => return Ok(None),
                request => request,
            },
            None => None,
        };
        {
            let mut now = self.now();
            if now.turn != turn {
                return Ok(None);
            }
            // Where this breaks off, nobody wants a link, and what there is of
            // one goes.
            files.forget_wish()?;
            now.wish = None;
        }
        files.make_room()?;
        match token {
            Some(token) => files.set_link_and_token(link, token)?,
            None => files.set_link(link)?,
        }
        files.set_wish(wish)?;
        let mut now = self.now();
        // An end that did not get the lock did not wait for this.
        if now.turn != turn || files.ends().ok() != now.ends {
            files.forget_wish()?;
            return Ok(None);
        }
        now.wish = Some(wish.since.clone());
        if let Some(request) = request {
            let request = HostRequest {
                status: Stands::Linked,
                last_error: None,
                wish: now.wish.clone(),
                ..request
            };
            // Else the service says it when it is asked next.
            if let Err(error) = files.set_request(&request) {
                tracing::warn!("{error}");
            }
        }
        Ok(Some(self.unlinks()))
    }

    /// Nobody wants a link any more. What an app brought before this is not
    /// taken up either, nor what this machine asked for. Says which end it is,
    /// for [`Self::follows`], and what the service should hear of. `_one`: from
    /// [`Files::lock_to_end`].
    pub(crate) fn unlink(
        &self,
        files: &Files,
        _one: Option<File>,
    ) -> Result<(u64, Option<HostRequest>), FileError> {
        let request = files.open_request().ok().flatten();
        let gone;
        {
            let mut now = self.now();
            files.forget_wish()?;
            now.wish = None;
            let forgotten = files.forget_request();
            // What is known here counts, also when that cannot be written.
            gone = match files.count_end() {
                Ok(ends) => {
                    now.ends = Some(ends);
                    Ok(())
                }
                Err(error) => {
                    tracing::warn!("{error}");
                    // One of the two has to end the request.
                    forgotten
                }
            };
            now.overtake();
            self.ended();
        }
        let unlinks = self.unlinks();
        gone?;
        files.forget_preferences()?;
        Ok((unlinks, request))
    }

    /// What `read` finds, and how many ends there were before it.
    pub(crate) fn with_ends<T>(
        &self,
        files: &Files,
        read: impl FnOnce(&Files) -> Result<T, FileError>,
    ) -> Result<(T, u64), FileError> {
        let _one = files.lock_wish()?;
        let _ = self.notice(files);
        Ok((read(files)?, self.unlinks()))
    }

    /// Does `write` unless there was an end since `unlinks`. Whether it did.
    pub(crate) fn unless_ended(
        &self,
        files: &Files,
        unlinks: u64,
        write: impl FnOnce(&Files) -> Result<(), FileError>,
    ) -> Result<bool, FileError> {
        let _one = files.lock_wish()?;
        let _ = self.notice(files);
        if self.unlinks() != unlinks {
            return Ok(false);
        }
        write(files)?;
        Ok(true)
    }

    pub(crate) fn unlinks(&self) -> u64 {
        *self.unlinks.borrow()
    }

    pub(crate) fn ends(&self) -> watch::Receiver<u64> {
        self.unlinks.subscribe()
    }

    /// The way in was closed after this many ends.
    pub(crate) fn has_followed(&self, unlinks: u64) {
        self.followed.send_if_modified(|now| {
            let is_new = unlinks > *now;
            *now = unlinks.max(*now);
            is_new
        });
    }

    /// Whether there was an end that was not followed yet.
    pub(crate) fn is_behind(&self) -> bool {
        *self.followed.borrow() < self.unlinks()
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
