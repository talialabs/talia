//! Requests that the caller makes up itself: a call with one answer, and a stream that is followed.
//! The worker knows only their numbers, so that a new request of the app needs nothing new here.

use std::fmt;
use std::time::{Duration, SystemTime};

use serde_json::value::RawValue;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::opened::{ask_again_after, denied};
use super::{COMMAND_TIMEOUT, Ended, Event, Link, UPLOAD, Worker, random};
use crate::commands;
use crate::rpc::{Refusal, RequestId};
use crate::settings;
use crate::updates;

/// `_tag` of a refusal that did not come from the server: there is no connection, it broke, or the
/// time was over.
pub const NOT_REACHED: &str = "NotReached";
/// The words of a [`NOT_REACHED`] refusal of a call that was never sent.
pub const NOT_CONNECTED: &str = "Not connected.";
/// The words of a [`NOT_REACHED`] refusal of a change that was held back too long to be sent.
pub const NOT_SENT_LATE: &str = "Not sent: it took more than 15 seconds.";

const DISPATCH: &str = "orchestration.dispatchCommand";

impl Refusal {
    /// There was no connection, or no time left: nothing was sent, so nothing was done.
    /// [`NOT_REACHED`] alone also means that it may have been.
    #[must_use]
    pub fn never_sent(&self) -> bool {
        self.tag == NOT_REACHED && (self.text == NOT_CONNECTED || self.text == NOT_SENT_LATE)
    }
}

/// One request with one answer.
#[derive(Clone, PartialEq)]
pub struct Call {
    /// A method of the socket, or the path of a route ([`Call::is_posted`]).
    pub method: &'static str,
    pub payload: Value,
    /// Sent again when the connection broke before the answer: [`Call::repeatable`], and a read.
    pub(super) again: bool,
    /// It changes something.
    pub(super) changes: bool,
    pub(super) timeout: Duration,
    /// When the person pressed, where something was asked before this could be sent.
    since: Option<i64>,
    /// The payload carries a secret somebody typed, and `Debug` does not say it.
    private: bool,
}

impl fmt::Debug for Call {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = to.debug_struct("Call");
        shown.field("method", &self.method);
        if self.private {
            shown.field("payload", &"[private]");
        } else {
            shown.field("payload", &self.payload);
        }
        shown.field("again", &self.again).finish_non_exhaustive()
    }
}

impl Call {
    /// Something that only asks: after a broken connection it is asked again.
    #[must_use]
    pub fn read(method: &'static str, payload: Value) -> Self {
        Self {
            method,
            payload,
            again: true,
            changes: false,
            timeout: COMMAND_TIMEOUT,
            since: None,
            private: false,
        }
    }

    /// Keeps the payload out of `Debug`: it has a secret in it.
    #[must_use]
    pub fn private(mut self) -> Self {
        self.private = true;
        self
    }

    /// Something that changes something: sent once, and never later by itself. If the connection
    /// breaks before the answer, the answer is a refusal with [`NOT_REACHED`], and it may have been
    /// done.
    #[must_use]
    pub fn change(method: &'static str, payload: Value) -> Self {
        Self {
            again: false,
            changes: true,
            ..Self::read(method, payload)
        }
    }

    /// A command of `orchestration.dispatchCommand`: a [`Call::change`]. It gets a `commandId` if it
    /// has none.
    #[must_use]
    pub fn command(mut payload: Value) -> Self {
        if payload.get("commandId").is_none() {
            payload["commandId"] = json!(null);
        }
        Self::change(DISPATCH, payload)
    }

    /// May be sent again after a broken connection, within the time it waits for its answer. Only
    /// for a message of a person, which the server knows by its id and takes once, and for what is
    /// no press of a person at all. Everything else a person does is sent once: sent later, it could
    /// act on what has changed in between.
    #[must_use]
    pub fn repeatable(mut self) -> Self {
        self.again = true;
        self
    }

    /// Whether it changes nothing: it may as well be asked a moment later.
    pub(super) fn only_asks(&self) -> bool {
        !self.changes
    }

    /// Whether it is sent again after a broken connection.
    #[must_use]
    pub fn asks_again(&self) -> bool {
        self.again
    }

    /// The same call with another payload, for another machine to answer.
    #[must_use]
    pub fn to(&self, payload: Value) -> Self {
        Self {
            payload,
            ..self.clone()
        }
    }

    /// Sent once, whatever was said before: what changes something is never sent again.
    #[must_use]
    pub fn once(mut self) -> Self {
        self.again = false;
        self
    }

    /// The person pressed at `at` (milliseconds): what limits how late a change may leave counts
    /// from then, not from now.
    #[must_use]
    pub fn since(mut self, at: i64) -> Self {
        self.since = Some(at);
        self
    }

    #[must_use]
    pub fn pressed_at(&self) -> Option<i64> {
        self.since
    }

    /// Waits no longer than this for the answer.
    #[must_use]
    pub fn at_most(mut self, limit: Duration) -> Self {
        self.timeout = self.timeout.min(limit);
        self
    }

    /// How long it waits for its answer.
    #[must_use]
    pub fn waits(&self) -> Duration {
        self.timeout
    }

    /// Waits this long for the answer instead of a minute.
    #[must_use]
    pub fn within(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// With the id that [`Call::command`] left open.
    pub(super) fn ready(mut self) -> Self {
        if self.method == DISPATCH && self.payload["commandId"].is_null() {
            self.payload["commandId"] = json!(commands::id("command", random()));
        }
        self
    }
}

/// One request with a stream of answers.
#[derive(Clone, Debug, PartialEq)]
pub struct Follow {
    pub method: &'static str,
    pub payload: Value,
    /// Asked again with every new connection.
    again: bool,
    /// Asked again after the server has failed it.
    retry: bool,
}

impl Follow {
    /// Stays until it is given up: every new connection asks again and says [`News::Again`] first.
    #[must_use]
    pub fn always(method: &'static str, payload: Value) -> Self {
        Self {
            method,
            payload,
            again: true,
            retry: false,
        }
    }

    /// [`Follow::always`] that is also asked again, after a moment, when the server fails it:
    /// [`News::Ended`] with [`STALLED`], and then [`News::Again`].
    #[must_use]
    pub fn retrying(method: &'static str, payload: Value) -> Self {
        Self {
            retry: true,
            ..Self::always(method, payload)
        }
    }

    /// Something that is done and tells how far it is, such as a commit with a push. Never asked twice.
    #[must_use]
    pub fn once(method: &'static str, payload: Value) -> Self {
        Self {
            again: false,
            ..Self::always(method, payload)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// Asked from the start once more, on a new connection or after a [`STALLED`] end: what came
    /// before counts no more.
    Again,
    Values(Vec<Value>),
    /// There is nothing more to come. A [`Follow::once`] whose connection broke ends with
    /// [`NOT_REACHED`].
    Ended(Option<Refusal>),
}

/// The tag of an [`News::Ended`] after which there is more: the server failed a [`Follow::retrying`],
/// which is asked again by itself and then says [`News::Again`].
pub const STALLED: &str = "Stalled";

pub(super) struct Followed {
    number: u64,
    follow: Follow,
    request: Option<RequestId>,
    /// It was asked before, on another connection.
    asked: bool,
    /// How often in a row the server has failed it.
    failed: u32,
    again_at: Option<Instant>,
}

pub(super) fn not_reached(text: &str) -> Refusal {
    Refusal {
        tag: NOT_REACHED.to_owned(),
        text: text.to_owned(),
    }
}

impl Followed {
    /// It ends with the connection.
    pub(super) fn is_once(&self) -> bool {
        !self.follow.again
    }
}

impl Worker {
    /// There is no connection.
    pub(super) fn call_offline(&self, number: u64) {
        self.tell(Event::Answered {
            number,
            answer: Err(not_reached(NOT_CONNECTED)),
        });
    }

    pub(super) fn follow_later(&mut self, number: u64, follow: Follow) {
        if follow.again {
            self.followed.push(Followed {
                number,
                follow,
                request: None,
                asked: false,
                failed: 0,
                again_at: None,
            });
        } else {
            let news = News::Ended(Some(not_reached(NOT_CONNECTED)));
            self.tell(Event::Streamed { number, news });
        }
    }

    pub(super) async fn follow(
        &mut self,
        link: &mut Link,
        number: u64,
        follow: Follow,
    ) -> Result<(), Ended> {
        // Known first: a stream whose request could not be written is asked for again.
        self.followed.push(Followed {
            number,
            follow,
            request: None,
            asked: true,
            failed: 0,
            again_at: None,
        });
        let Some(followed) = self.followed.last_mut() else {
            return Ok(());
        };
        let follow = &followed.follow;
        followed.request = Some(link.request(follow.method, &follow.payload).await?);
        Ok(())
    }

    /// Returns the request to end.
    pub(super) fn unfollow(&mut self, number: u64) -> Option<RequestId> {
        let index = { self.followed.iter() }.position(|one| one.number == number)?;
        self.followed.remove(index).request
    }

    /// A new connection.
    pub(super) async fn follow_again(&mut self, link: &mut Link) -> Result<(), Ended> {
        let mut again = Vec::new();
        for followed in &mut self.followed {
            followed.again_at = None;
            let follow = &followed.follow;
            followed.request = Some(link.request(follow.method, &follow.payload).await?);
            if std::mem::replace(&mut followed.asked, true) {
                again.push(followed.number);
            }
        }
        for number in again {
            let news = News::Again;
            self.tell(Event::Streamed { number, news });
        }
        Ok(())
    }

    /// The connection is gone: what may not be asked twice has failed.
    pub(super) fn lose_calls(&mut self) {
        let reason = super::posted::BROKE;
        let commands = std::mem::take(&mut self.commands);
        for mut command in commands {
            command.request = None;
            // Pictures that are sent again are sent within a message's minute, or not at all.
            if command.method == UPLOAD {
                command.deadline = Instant::now() + COMMAND_TIMEOUT;
                command.until = Some(SystemTime::now() + COMMAND_TIMEOUT);
            }
            // One that may not be asked twice is not kept either, even if it was never written:
            // sent later, it could overwrite what has changed in between.
            if command.again {
                self.commands.push(command);
            } else {
                self.unsent(command.origin, not_reached(reason));
            }
        }
        for mut followed in std::mem::take(&mut self.followed) {
            followed.request = None;
            if followed.follow.again {
                self.followed.push(followed);
            } else {
                let number = followed.number;
                let news = News::Ended(Some(not_reached(reason)));
                self.tell(Event::Streamed { number, news });
            }
        }
    }

    fn followed(&self, request: RequestId) -> Option<usize> {
        { self.followed.iter() }.position(|one| one.request == Some(request))
    }

    /// True if the chunk belonged to a stream of the caller's.
    pub(super) fn follow_values(&mut self, request: RequestId, values: &[Box<RawValue>]) -> bool {
        let Some(index) = self.followed(request) else {
            return false;
        };
        self.followed[index].failed = 0;
        let number = self.followed[index].number;
        let values = values.iter();
        let values = values.filter_map(|value| serde_json::from_str(value.get()).ok());
        let mut values: Vec<Value> = values.collect();
        if let Some(said) = &self.installation
            && [settings::SUBSCRIBE, updates::LIFECYCLE]
                .contains(&self.followed[index].follow.method)
        {
            values
                .iter_mut()
                .for_each(|event| updates::complete(event, said));
        }
        if let Some(kept) = &mut self.kept
            && self.followed[index].follow.method == settings::SUBSCRIBE
        {
            values.iter().for_each(|event| kept.config_item(event));
        }
        if self.followed[index].follow.method == settings::SUBSCRIBE {
            self.hear_addresses(&mut values);
        }
        let news = News::Values(values);
        self.tell(Event::Streamed { number, news });
        true
    }

    /// True if the stream that ended was one of the caller's.
    pub(super) fn follow_ended(&mut self, request: RequestId, why: Option<&Refusal>) -> bool {
        let Some(index) = self.followed(request) else {
            return false;
        };
        let followed = &mut self.followed[index];
        let again = why.filter(|why| followed.follow.retry && !denied(why));
        let (number, news) = match again {
            Some(why) => {
                followed.request = None;
                followed.again_at = Some(Instant::now() + ask_again_after(followed.failed));
                followed.failed += 1;
                let stalled = Refusal {
                    tag: STALLED.to_owned(),
                    text: why.text.clone(),
                };
                (followed.number, News::Ended(Some(stalled)))
            }
            None => {
                let number = self.followed.remove(index).number;
                (number, News::Ended(why.cloned()))
            }
        };
        self.tell(Event::Streamed { number, news });
        true
    }

    /// The soonest of the failed streams that are to be asked for again.
    pub(super) fn follows_again_at(&self) -> Option<Instant> {
        self.followed.iter().filter_map(|one| one.again_at).min()
    }

    pub(super) async fn ask_follows_again(&mut self, link: &mut Link) -> Result<(), Ended> {
        let now = Instant::now();
        let mut asked = Vec::new();
        for followed in &mut self.followed {
            if followed.again_at.is_some_and(|at| at <= now) {
                followed.again_at = None;
                let follow = &followed.follow;
                followed.request = Some(link.request(follow.method, &follow.payload).await?);
                asked.push(followed.number);
            }
        }
        for number in asked {
            let news = News::Again;
            self.tell(Event::Streamed { number, news });
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests;
