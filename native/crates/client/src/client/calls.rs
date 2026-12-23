//! Requests that the caller makes up itself: a call with one answer, and a stream that is followed.
//! The worker knows only their numbers, so that a new request of the app needs nothing new here.

use std::fmt;
use std::time::Duration;

use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::{COMMAND_TIMEOUT, Ended, Event, Link, Worker, random};
use crate::commands;
use crate::rpc::{Refusal, RequestId};

/// `_tag` of a refusal that did not come from the server: there is no connection, it broke, or the
/// time was over.
pub const NOT_REACHED: &str = "NotReached";
/// The words of a [`NOT_REACHED`] refusal of a call that was never sent.
pub const NOT_CONNECTED: &str = "Not connected.";

const DISPATCH: &str = "orchestration.dispatchCommand";

impl Refusal {
    /// There was no connection: nothing was sent, so nothing was done. [`NOT_REACHED`] alone also
    /// means that it may have been.
    #[must_use]
    pub fn never_sent(&self) -> bool {
        self.tag == NOT_REACHED && self.text == NOT_CONNECTED
    }
}

/// One request with one answer.
#[derive(Clone, PartialEq)]
pub struct Call {
    pub method: &'static str,
    pub payload: Value,
    /// Sent again when the connection broke before the answer.
    pub(super) again: bool,
    pub(super) timeout: Duration,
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
            timeout: COMMAND_TIMEOUT,
            private: false,
        }
    }

    /// Keeps the payload out of `Debug`: it has a secret in it.
    #[must_use]
    pub fn private(mut self) -> Self {
        self.private = true;
        self
    }

    /// Something that changes something: never done twice. If the connection breaks before the
    /// answer, the answer is a refusal with [`NOT_REACHED`], and it may have been done.
    #[must_use]
    pub fn change(method: &'static str, payload: Value) -> Self {
        Self {
            again: false,
            ..Self::read(method, payload)
        }
    }

    /// A command of `orchestration.dispatchCommand`. It gets a `commandId` if it has none; the server
    /// does it once however often it arrives, so it is sent again after a broken connection.
    #[must_use]
    pub fn command(mut payload: Value) -> Self {
        if payload.get("commandId").is_none() {
            payload["commandId"] = json!(null);
        }
        Self::read(DISPATCH, payload)
    }

    /// Whether it is sent again after a broken connection.
    #[must_use]
    pub fn asks_again(&self) -> bool {
        self.again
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
}

impl Follow {
    /// Stays until it is given up: every new connection asks again and says [`News::Again`] first.
    #[must_use]
    pub fn always(method: &'static str, payload: Value) -> Self {
        Self {
            method,
            payload,
            again: true,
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
    /// A new connection asks from the start: what came before counts no more.
    Again,
    Values(Vec<Value>),
    /// There is nothing more to come. A [`Follow::once`] whose connection broke ends with
    /// [`NOT_REACHED`].
    Ended(Option<Refusal>),
}

pub(super) struct Followed {
    number: u64,
    follow: Follow,
    request: Option<RequestId>,
    /// It was asked before, on another connection.
    asked: bool,
}

pub(super) fn not_reached(text: &str) -> Refusal {
    Refusal {
        tag: NOT_REACHED.to_owned(),
        text: text.to_owned(),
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
        let reason = "The connection broke before the server answered.";
        let commands = std::mem::take(&mut self.commands);
        for mut command in commands {
            command.request = None;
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
    pub(super) fn follow_values(&self, request: RequestId, values: &[Box<RawValue>]) -> bool {
        let Some(index) = self.followed(request) else {
            return false;
        };
        let number = self.followed[index].number;
        let values = values.iter();
        let values = values.filter_map(|value| serde_json::from_str(value.get()).ok());
        let news = News::Values(values.collect());
        self.tell(Event::Streamed { number, news });
        true
    }

    /// True if the stream that ended was one of the caller's.
    pub(super) fn follow_ended(&mut self, request: RequestId, why: Option<&Refusal>) -> bool {
        let Some(index) = self.followed(request) else {
            return false;
        };
        let number = self.followed.remove(index).number;
        let news = News::Ended(why.cloned());
        self.tell(Event::Streamed { number, news });
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tokio::sync::{mpsc, watch};
    use tokio::time::Instant;

    use super::*;
    use crate::client::{Command, Origin, View};
    use crate::connection::State;
    use crate::store::Session;

    #[test]
    fn a_change_is_not_kept_for_the_next_connection_even_if_it_was_never_written() {
        let (_actions, inbox) = mpsc::unbounded_channel();
        let (publisher, _view) = watch::channel(View {
            connection: State::START,
            retry_in: Default::default(),
            shell: Arc::default(),
            thread: None,
            changes: None,
            run: None,
            details: Arc::default(),
            catalog: Arc::default(),
            branches: Arc::default(),
        });
        let (events, mut said) = mpsc::unbounded_channel();
        let mut worker = Worker {
            session: Session {
                origin: "http://127.0.0.1:1".to_owned(),
                environment_id: String::new(),
                label: String::new(),
                token: String::new(),
            },
            trust: crate::transport::Trust::default(),
            wake: Arc::new(|| {}),
            inbox,
            publisher,
            events,
            state: State::START,
            shell: Default::default(),
            thread: None,
            details: Default::default(),
            run: None,
            commands: Vec::new(),
            followed: Vec::new(),
            watches: Default::default(),
            kept: None,
        };
        // What a write that failed leaves behind: no request.
        for (number, call) in [
            Call::change("server.updateSettings", json!({})),
            Call::read("server.getConfig", json!({})),
        ]
        .into_iter()
        .enumerate()
        {
            worker.commands.push(Command {
                method: call.method,
                payload: call.payload,
                request: None,
                deadline: Instant::now(),
                origin: Origin::Called {
                    number: number as u64,
                },
                again: call.again,
            });
        }
        worker.lose_calls();
        let refused = not_reached("The connection broke before the server answered.");
        assert_eq!(
            said.try_recv().ok(),
            Some(Event::Answered {
                number: 0,
                answer: Err(refused)
            })
        );
        assert_eq!(said.try_recv().ok(), None);
        let kept: Vec<_> = worker.commands.iter().map(|one| one.method).collect();
        assert_eq!(kept, ["server.getConfig"]);
    }
}
