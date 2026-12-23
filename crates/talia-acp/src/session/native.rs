//! Steering with the agent's own request (`steerTurn` with `steering`), the
//! wait for an agent that drops what comes too early
//! (`cancelAfterPromptStarts`) and what names a turn to fork from
//! (`forkFromTurn`).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_claude::prompt::{is_slash_command, text_with_attachments};
use talia_model::*;
use talia_provider::{AdapterError, AppContext, ForkThread, SteerTurn};
use tokio::sync::watch;

use super::{Shared, State, Told};
use crate::flavor::SharedFlavor;
use crate::js::Object;
use crate::prompt::note;
use crate::runtime::Runtime;

/// `STEER_DELIVERY_BOUND`
const DELIVERY: Duration = Duration::from_secs(2);

/// What a steer or a Stop that waits on the agent hears from it.
#[derive(Default)]
pub(super) struct Waited {
    /// The queued messages the agent said it has read.
    read: HashSet<String>,
    heard: watch::Sender<()>,
}

impl State {
    /// Takes from an update what somebody may wait for.
    pub(super) fn hear(&mut self, flavor: &SharedFlavor, session: &str, params: &Object) {
        let Some(update) = params.get("update") else {
            return;
        };
        let mut news = false;
        if let Some(id) = flavor.steering().and_then(|it| it.injected(update)) {
            self.waited.read.insert(id);
            news = true;
        }
        if let Some(start) = flavor.prompt_start()
            && let Some(turn) = self.turn.as_mut()
            && turn.session == session
            && !turn.running
            && start.shows(update)
        {
            turn.running = true;
            news = true;
        }
        if let Some(fork) = flavor.turn_fork()
            && let Some(turn) = self.turn.as_mut()
            && turn.session == session
            && turn.native_prompt.is_none()
        {
            turn.native_prompt = fork.native_turn(update);
        }
        if news {
            self.waited.heard.send_replace(());
        }
    }
}

impl Shared {
    /// The `_meta` that makes `session/fork` stop at the turn asked for, or
    /// none for a fork of the session as it is (`forkFromTurnMetaFor`).
    pub(super) fn fork_meta(
        &self,
        runtime: &Runtime,
        input: &ForkThread,
    ) -> Result<Option<Value>, AdapterError> {
        let Some(wanted) = &input.turn else {
            return Ok(None);
        };
        let source = &input.source.id;
        let turns = input.source_turns.iter();
        let turns: Vec<&ProviderTurn> = turns
            .filter(|turn| &turn.provider_thread_id == source)
            .collect();
        let head_only = || {
            let text = "ACP session/fork can only fork the current session head";
            self.adapter.protocol(text)
        };
        let target = turns.iter().find(|turn| turn.id == *wanted);
        let target = target.ok_or_else(head_only)?;
        if turns.iter().all(|turn| turn.ordinal <= target.ordinal) {
            return Ok(None);
        }
        let fork =
            self.adapter.flavor.turn_fork().filter(|fork| {
                runtime.session_can("fork") && fork.supported(&runtime.initialized())
            });
        // The name of the turn as the agent gave it, and none of another's.
        let named = serde_json::to_value(&target.native_turn_ref).unwrap_or_default();
        let ours = named["driver"] == self.adapter.driver.as_str() && named["strength"] == "strong";
        let native = named["nativeId"].as_str().filter(|_| ours);
        let (fork, native) = fork.zip(native).ok_or_else(head_only)?;
        Ok(Some(fork.meta(native)))
    }

    /// Waits for what `done` tells of the state, at most `bound`, and not
    /// past the answer of the prompt.
    async fn await_agent(&self, runtime: &Runtime, bound: Duration, done: impl Fn(&State) -> bool) {
        let mut heard = self.lock().waited.heard.subscribe();
        let wait = async {
            while !done(&self.lock()) {
                tokio::select! {
                    news = heard.changed() => if news.is_err() { break },
                    () = runtime.answered() => break,
                }
            }
        };
        let clock = &*self.adapter.host.env.clock;
        let _ = talia_prims::clock::timeout(clock, bound, wait).await;
    }

    /// Holds a Stop until the agent started the prompt of `id`, or the bound
    /// has passed since it was sent (`promptStillRunsAfterHold`). False when
    /// the prompt was answered meanwhile: there is nothing to cancel.
    pub(super) async fn still_prompts(&self, runtime: &Runtime, id: &ProviderTurnId) -> bool {
        let Some(start) = self.adapter.flavor.prompt_start() else {
            return true;
        };
        let posted = {
            let state = self.lock();
            let turn = state.turn.as_ref().filter(|turn| &turn.id == id);
            turn.filter(|turn| !turn.running).map(|turn| turn.posted)
        };
        let Some(posted) = posted else {
            return true;
        };
        let now = self.adapter.host.env.now().epoch_millis();
        let past = Duration::from_millis(u64::try_from(now - posted).unwrap_or(0));
        let left = start.bound().saturating_sub(past);
        self.await_agent(runtime, left, |state| started(state, id))
            .await;
        runtime.is_prompting()
    }

    /// `steerTurn` of an agent with a request for it. As upstream it holds no
    /// lock over its waits, so that a Stop does not wait for a steer: during
    /// each of them the turn can end, be stopped or be followed by another.
    pub(super) async fn steer_natively(
        self: &Arc<Self>,
        input: SteerTurn,
    ) -> Result<(), AdapterError> {
        let flavor = &self.adapter.flavor;
        let (driver, thread) = (&self.adapter.driver, &input.provider_thread.id);
        let id = &input.provider_turn_id;
        let message = &input.message;
        // A message with attachments is left to the restart of the turn.
        let attached = !message.attachments.is_empty()
            && flavor
                .capabilities()
                .turns
                .active_steering_accepts_attachments
                == Some(Some(false));
        let Some(steering) = flavor.steering().filter(|_| !attached) else {
            return Err(AdapterError::SteerUnsupported {
                driver: driver.clone(),
                thread: thread.clone(),
            });
        };
        let failed = |cause: AdapterError| AdapterError::Steer {
            driver: driver.clone(),
            thread: thread.clone(),
            turn: id.clone(),
            cause: Some(Arc::new(cause)),
        };
        let inactive = || {
            let detail = format!("Provider turn {id} is not active and cannot be steered.");
            failed(self.adapter.protocol(detail))
        };
        let ended = || {
            let detail = format!("Provider turn {id} ended before it read the steering message.");
            failed(self.adapter.protocol(detail))
        };
        let runtime = self.runtime().ok_or_else(inactive)?;
        let running = |state: &State| {
            let turn = state.turn.as_ref();
            let turn = turn.filter(|turn| &turn.id == id && !turn.interrupted);
            turn.map(|turn| turn.session.clone())
        };
        let (native, over) = {
            let state = self.lock();
            let native = running(&state).ok_or_else(inactive)?;
            (native, state.turn_over.clone())
        };
        // An agent that drops an early cancel drops an early steer too.
        if let Some(start) = flavor.prompt_start() {
            tokio::select! {
                () = self.await_agent(&runtime, start.bound(), |state| started(state, id)) => {}
                () = over.cancelled() => {}
            }
        }

        let dir = &self.adapter.host.attachments_dir;
        let mut text = text_with_attachments(&message.text, &message.attachments, dir);
        let command = is_slash_command(talia_prims::js::trim_start(&message.text));
        let (unsent, compacted) = {
            let state = self.lock();
            let turn = state.turn.as_ref().filter(|turn| &turn.id == id);
            let told = state.told.get(&native);
            let seen = |entry: &&AppContext| {
                let offered = turn.and_then(|turn| turn.offered.get(&entry.key));
                let delivered = told.and_then(|told| told.notes.get(&entry.key));
                offered.or(delivered) == Some(&entry.text)
            };
            let notes = input.app_context.iter();
            let unsent = notes.filter(|entry| !command && !seen(entry));
            (
                unsent.cloned().collect::<Vec<AppContext>>(),
                told.map_or(0, |told| told.compactions),
            )
        };
        if !unsent.is_empty() {
            let notes: Vec<String> = unsent.iter().map(note).collect();
            let notes = notes.join("\n");
            text = match text.is_empty() {
                true => notes,
                false => format!("{notes}\n\n{text}"),
            };
        }

        let (method, params) = steering.request(&native, &text);
        let request = {
            // Under the lock that a Stop marks the turn with: the message is
            // written before the cancel, or not at all.
            let state = self.lock();
            running(&state).ok_or_else(inactive)?;
            runtime.request(method, params)
        };
        // Upstream waits for this answer as long as the process lives. Here
        // the thread's next turn would wait behind the steer for as long, so
        // it is given up a while after the turn has nothing left to read it.
        let unanswered = async {
            tokio::select! {
                () = over.cancelled() => {}
                () = runtime.answered() => {}
            }
            self.adapter.host.env.clock.sleep(DELIVERY).await;
        };
        let answer: Result<Value, _> = tokio::select! {
            biased;
            answer = request => answer,
            () = unanswered => return Err(ended()),
        };
        let queued = answer.and_then(|answer| steering.queued(&answer));
        let queued = queued.map_err(|error| failed(self.protocol_of(error)))?;
        let mut read = true;
        if let Some(queued) = queued {
            // The agent reads a steer at its next step. One that lands after
            // the last step is dropped, and the turn ends right after; the
            // message is then sent as a follow-up.
            let heard = self.await_agent(&runtime, DELIVERY, |state| {
                state.waited.read.contains(&queued)
            });
            tokio::select! {
                () = heard => {}
                () = over.cancelled() => {}
            }
            read = self.lock().waited.read.remove(&queued);
            // A prompt that runs once this turn is over is another turn's.
            if !read && (over.is_cancelled() || !runtime.is_prompting()) {
                return Err(ended());
            }
        }
        // A steer still unread at the bound may yet be dropped.
        if read && !unsent.is_empty() {
            let mut state = self.lock();
            if running(&state).is_some() {
                let sent = unsent.into_iter().map(|entry| (entry.key, entry.text));
                let sent: Vec<(String, String)> = sent.collect();
                let known = state.told.get(&native);
                if known.map_or(0, |told| told.compactions) == compacted
                    && let Some(turn) = state.turn.as_mut()
                {
                    turn.offered.extend(sent.clone());
                }
                let told = Told {
                    notes: sent.into_iter().collect(),
                    compactions: compacted,
                    ..Told::default()
                };
                state.remember_told(&native, told);
            }
        }
        Ok(())
    }
}

/// Whether there is nothing more to wait for before a cancel or a steer.
fn started(state: &State, id: &ProviderTurnId) -> bool {
    let turn = state.turn.as_ref().filter(|turn| &turn.id == id);
    turn.is_none_or(|turn| turn.running)
}
