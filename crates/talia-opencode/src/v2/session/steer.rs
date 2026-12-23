//! Steering (`steerTurn`, `adapter.ts`): a message sent into a running turn
//! waits in OpenCode's inbox until the model reads it. A turn whose execution
//! ends before that stays open for the execution that reads it.

use std::sync::Arc;

use hyper::Method;
use serde_json::{Value, json};
use talia_model::*;
use talia_prims::timeout;
use talia_provider::{AdapterError, AdapterEvent, SteerStatus, SteerTurn};

use super::turn::End;
use super::{CLEAR_REJECTIONS, CONFIRM, INVENTORY, Refused, Shared, State, cause, encoded};
use crate::session::Out;
use crate::v2::api::Failure;

/// What the inbox ids of steers begin with.
const PREFIX: &str = "msg_t3_steer_";

/// A message that waits to be read.
#[derive(Clone)]
pub(super) struct Steer {
    thread: ThreadId,
    run: RunId,
    message: MessageId,
}

impl Steer {
    fn event(&self, status: SteerStatus, at_prompt_start: bool) -> AdapterEvent {
        AdapterEvent::SteerUpdated {
            thread: self.thread.clone(),
            run: self.run.clone(),
            message: self.message.clone(),
            status,
            at_prompt_start,
        }
    }
}

impl State {
    /// Whether the turn of `native` goes on without an execution: OpenCode works
    /// towards a goal, or the model has yet to read a steer. One
    /// whose submission's outcome is unknown does not hold it: it may never
    /// have arrived (`shouldHoldTurn`).
    pub(super) fn holds_turn(&self, native: &str) -> bool {
        let Some(thread) = self.threads.get(native) else {
            return false;
        };
        let steers = thread.turn.iter().flat_map(|turn| turn.steers.keys());
        steers.into_iter().any(|id| !thread.stranded.contains(id)) || self.goal_holds(native)
    }

    /// An execution of the turn ended. A steer that was not read starts another
    /// one, which the turn owns too, and so does an active goal
    /// (`endExecution`). True when OpenCode has to be asked whether it still
    /// is: it can pause a goal without a word.
    pub(super) fn end_execution(&mut self, out: &mut Out, native: &str, end: End) -> bool {
        if matches!(end, End::Completed)
            && self.holds_turn(native)
            && let Some(turn) = self.threads.get_mut(native).and_then(|it| it.turn.as_mut())
        {
            turn.held_end = Some(end);
            return self.goal_holds(native) && self.doubt_goal(native);
        }
        self.finish(out, native, end);
        false
    }

    /// `endIfSettled`. A Stop asked for since the execution ended is how the
    /// turn ended.
    pub(super) fn end_if_settled(&mut self, out: &mut Out, native: &str) {
        if self.holds_turn(native) {
            return;
        }
        let turn = self.threads.get(native).and_then(|it| it.turn.as_ref());
        let held = turn.and_then(|it| Some((it.held_end.clone()?, it.interrupted)));
        if let Some((end, stopped)) = held {
            let end = if stopped { End::Interrupted } else { end };
            self.finish(out, native, end);
        }
    }

    /// OpenCode's inbox gave the message to the model, or dropped it. False
    /// when it is no steer.
    pub(super) fn steer_left(
        &mut self,
        out: &mut Out,
        native: &str,
        id: &str,
        delivered: bool,
    ) -> bool {
        let Some(thread) = self.threads.get_mut(native) else {
            return false;
        };
        let Some(turn) = thread.turn.as_mut() else {
            return false;
        };
        let Some(steer) = turn.steers.shift_remove(id) else {
            return false;
        };
        thread.stranded.shift_remove(id);
        turn.settled_inbox.insert(id.to_owned());
        if delivered {
            out.push(steer.event(SteerStatus::Completed, true));
            return true;
        }
        // A Stop settles what was not read with the engine's own notice.
        if !turn.interrupted {
            out.push(steer.event(SteerStatus::Cancelled, false));
        }
        self.end_if_settled(out, native);
        true
    }
}

impl Shared {
    pub(super) async fn steer(self: &Arc<Self>, input: &SteerTurn) -> Result<(), AdapterError> {
        let native = self.native_id(&input.provider_thread)?;
        let turn_id = &input.provider_turn_id;
        let inactive = || self.protocol(format!("OpenCode turn {turn_id} is not active"));
        // The same message asks for the same inbox entry, so a retry adds none.
        let id = format!("{PREFIX}{native}:{}", input.message.message_id);
        let steer = Steer {
            thread: input.thread_id.clone(),
            run: input.run_id.clone(),
            message: input.message.message_id.clone(),
        };
        let (retry, directory) = {
            let mut state = self.lock();
            let thread = state.threads.get_mut(&native).ok_or_else(inactive)?;
            let turn = thread.turn.as_mut();
            let turn = turn.filter(|it| it.id == *turn_id && !it.interrupted);
            let turn = turn.ok_or_else(inactive)?;
            if turn.settled_inbox.contains(&id) {
                return Ok(());
            }
            turn.steers.insert(id.clone(), steer.clone());
            let retry = thread.stranded.shift_remove(&id);
            (retry, thread.directory.clone())
        };
        let mut submission = Submission {
            shared: self,
            native: &native,
            turn: turn_id,
            id: &id,
            uncertain: retry,
            over: false,
        };
        let (text, files) = self.prompt(&input.message).await;
        let skills = self.skills_mentioned(&directory, &input.message.text).await;
        // The turn may have gone, and an earlier attempt may have arrived,
        // while the files were read.
        let settled = self.update(|state, out| {
            let thread = state.threads.get_mut(&native);
            let Some(thread) = thread else {
                return Err(inactive());
            };
            let turn = thread.turn.as_mut().filter(|it| it.id == *turn_id);
            let Some(turn) = turn else {
                return Err(inactive());
            };
            if turn.settled_inbox.contains(&id) {
                return Ok(true);
            }
            if turn.interrupted {
                return Err(inactive());
            }
            // OpenCode can deliver before the request returns.
            if !retry {
                out.push(steer.event(SteerStatus::Pending, false));
            }
            Ok(false)
        })?;
        if settled {
            submission.over = true;
            return Ok(());
        }
        let mut body = json!({ "id": id, "text": text, "delivery": "steer" });
        if !files.is_empty() {
            body["files"] = Value::Array(files);
        }
        if !skills.is_empty() {
            body["skills"] = Value::Array(skills);
        }
        let path = format!("/api/session/{}/prompt", encoded(&native));
        // Given up from here on, it may have arrived.
        submission.uncertain = true;
        let Err(error) = self.call(Method::POST, &path, Some(body)).await else {
            submission.over = true;
            drop(submission);
            self.make_way(&native, turn_id, &id);
            return Ok(());
        };
        let refused = match &error {
            Failure::Refused { body, .. } => body["_tag"]
                .as_str()
                .is_some_and(|tag| CLEAR_REJECTIONS.contains(&tag)),
            Failure::Unauthorized => true,
            _ => false,
        };
        // What may have been taken stays, for the worker's retry or Stop.
        submission.uncertain = retry || !refused;
        drop(submission);
        Err(AdapterError::Steer {
            driver: self.driver().clone(),
            thread: input.provider_thread.id.clone(),
            turn: turn_id.clone(),
            cause: cause(Refused(error.to_string())),
        })
    }

    /// The step that reads the steer waits for the tools that run: OpenCode is
    /// asked to let those go on beside the turn that can. That it could not is
    /// no reason to send the message again.
    fn make_way(self: &Arc<Self>, native: &str, turn: &ProviderTurnId, id: &str) {
        let waits = {
            let state = self.lock();
            let running = state.threads.get(native).and_then(|it| it.turn.as_ref());
            running.is_some_and(|it| {
                it.id == *turn
                    && !it.interrupted
                    && it.steers.contains_key(id)
                    && it.can_background()
            })
        };
        if !waits {
            return;
        }
        let shared = Arc::clone(self);
        let path = format!("/api/session/{}/background", encoded(native));
        tokio::spawn(async move {
            if let Err(error) = shared.call(Method::POST, &path, None).await {
                tracing::warn!(%error, "could not move a tool of OpenCode to the background");
            }
        });
    }

    /// The steers that a session of talia's that is gone left in OpenCode's
    /// inbox. Its turn failed, so what they said is sent again. Upstream keeps
    /// them only as long as its process lives.
    pub(super) async fn find_stranded(&self, native: &str) {
        let path = format!("/api/session/{}/inbox", encoded(native));
        let api = self.api();
        let read = api.list(&path, None);
        let read = timeout(&*self.instance.host.env.clock, INVENTORY, read).await;
        let Some(Ok(waiting)) = read else {
            tracing::warn!("could not read the inbox of an OpenCode session");
            return;
        };
        let left = waiting.iter().filter_map(|it| it["id"].as_str());
        let left = left.filter(|id| id.starts_with(PREFIX)).map(str::to_owned);
        if let Some(thread) = self.lock().threads.get_mut(native) {
            thread.stranded.extend(left);
        }
    }

    /// Takes back what a turn that ended did not read: it would run before the
    /// next prompt (`cancelStrandedSteers`).
    pub(super) async fn cancel_stranded(&self, native: &str) {
        let stranded: Vec<String> = {
            let state = self.lock();
            let thread = state.threads.get(native);
            thread
                .map(|it| it.stranded.iter().cloned().collect())
                .unwrap_or_default()
        };
        for id in stranded {
            let path = format!("/api/session/{}/inbox/{}", encoded(native), encoded(&id));
            let cancel = self.call(Method::DELETE, &path, None);
            match timeout(&*self.instance.host.env.clock, CONFIRM, cancel).await {
                Some(Ok(_)) => {
                    if let Some(thread) = self.lock().threads.get_mut(native) {
                        thread.stranded.shift_remove(&id);
                    }
                }
                _ => tracing::warn!("could not take back an OpenCode steer"),
            }
        }
    }
}

/// A steer on its way to OpenCode. Whatever ends the way before it was taken
/// gives it up (`releaseSubmission`), also when nobody waits for it any more:
/// it would hold the turn open for ever.
struct Submission<'a> {
    shared: &'a Shared,
    native: &'a str,
    turn: &'a ProviderTurnId,
    id: &'a str,
    /// It may have arrived, so it is kept to be taken back, without holding
    /// the turn.
    uncertain: bool,
    /// It was taken, or read already.
    over: bool,
}

impl Drop for Submission<'_> {
    fn drop(&mut self) {
        if self.over {
            return;
        }
        self.shared.update(|state, out| {
            let Some(thread) = state.threads.get_mut(self.native) else {
                return;
            };
            let turn = thread.turn.as_mut().filter(|it| it.id == *self.turn);
            let Some(turn) = turn.filter(|it| it.steers.contains_key(self.id)) else {
                return;
            };
            if self.uncertain {
                thread.stranded.insert(self.id.to_owned());
            } else {
                turn.steers.shift_remove(self.id);
                thread.stranded.shift_remove(self.id);
            }
            state.end_if_settled(out, self.native);
        });
    }
}
