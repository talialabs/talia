//! A prompt the agent does not answer, or answers with an error it did not
//! say (`watchPromptInactivity`, `retireFinishedSilentPrompt` and the outcome
//! of `followPrompt`).

use std::sync::Arc;
use std::time::Duration;

use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_model::*;
use talia_provider::failure::{FailureInput, provider_failure};

use super::turn::Ending;
use super::{Shared, State};
use crate::flavor::{BackgroundActivity, OutcomeCheck, PromptFault, PromptOutcome, SharedFlavor};

/// The longest the watchdog sleeps at once, and how much later than that it may
/// wake before the machine is taken to have slept: that is not the agent's
/// silence.
const SLICE: i64 = 60_000;
const SLEPT: i64 = 10_000;
/// How long one look into the agent's record may take.
const CHECK: Duration = Duration::from_secs(5);

/// `ACP_PROMPT_ACTIVITY_UPDATES`
const ACTIVITY: [&str; 14] = [
    "agent_message",
    "agent_message_chunk",
    "agent_thought",
    "agent_thought_chunk",
    "tool_call",
    "tool_call_update",
    "tool_call_content_chunk",
    "terminal_output_chunk",
    "terminal_update",
    "plan",
    "plan_update",
    "plan_removed",
    "compaction_update",
    "compaction_summary_chunk",
];

/// A turn's part in this.
#[derive(Debug, Default)]
pub(crate) struct Watched {
    /// The check of the turn's first prompt, and that of its latest.
    first: Option<Arc<dyn OutcomeCheck>>,
    latest: Option<Arc<dyn OutcomeCheck>>,
    /// The turn was sent on once after an error.
    resumed: bool,
    /// The prompt that is not answered yet.
    open: Option<usize>,
    /// When it was last heard of, and when the watchdog last looked.
    progress: i64,
    looked: i64,
    /// What has said something, counted.
    activity: u64,
    /// What the work beside the prompt had done at the last look.
    tokens: Option<Vec<String>>,
    /// When the record is asked whether the reply is complete.
    verify: Option<Verify>,
}

#[derive(Debug, Clone, Copy)]
struct Verify {
    at: i64,
    prompt: usize,
    activity: u64,
}

/// What is taken down before a prompt is sent.
#[derive(Default)]
pub(crate) struct Sent {
    check: Option<Arc<dyn OutcomeCheck>>,
    tokens: Option<Vec<String>>,
}

impl Watched {
    /// A prompt is out. `steered` for one into the turn.
    pub fn sent(&mut self, sequence: usize, sent: Sent, now: i64, steered: bool) {
        if !steered {
            self.resumed = false;
            self.first.clone_from(&sent.check);
        } else if self.first.is_none() {
            self.first.clone_from(&sent.check);
        }
        self.latest = sent.check;
        // Replacing a prompt that is not answered records no progress.
        if self.open.is_none() {
            self.progress = now;
            self.looked = now;
            self.tokens = sent.tokens;
        }
        self.open = Some(sequence);
        self.verify = None;
    }

    pub fn answered(&mut self, sequence: usize) {
        if self.open == Some(sequence) {
            self.open = None;
            self.verify = None;
        }
    }

    pub fn progress(&mut self, now: i64) {
        self.progress = now;
    }

    /// When the timer has to look again.
    pub fn due(&self, inactivity: Option<i64>) -> Option<i64> {
        let silent = inactivity
            .filter(|_| self.open.is_some())
            .map(|timeout| (self.progress + timeout).min(self.looked + SLICE));
        [silent, self.verify.map(|verify| verify.at)]
            .into_iter()
            .flatten()
            .min()
    }
}

/// What has come due.
#[derive(Default)]
pub(crate) struct Silent {
    /// The prompt may have been silent too long.
    pub inactive: Option<(ProviderTurnId, usize)>,
    /// The reply ended and the prompt was not answered.
    pub unsettled: Option<(ProviderTurnId, usize, u64)>,
}

impl State {
    /// A notification of the turn's session or of one of its subagents.
    pub(super) fn watch_update(&mut self, session: &str, kind: Option<&str>, now: i64) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        let ours = turn.session == session || turn.has_subagent_session(session);
        if ours && kind.is_some_and(|kind| ACTIVITY.contains(&kind)) {
            turn.held.watched.progress(now);
            if turn.session == session {
                turn.held.watched.activity += 1;
            }
        }
    }

    /// A reply ended: the prompt that carried it should be answered soon.
    pub(super) fn watch_reply_end(&mut self, flavor: &SharedFlavor, now: i64) {
        let Some(grace) = flavor.reply_verify_grace() else {
            return;
        };
        if self.work.follows {
            return;
        }
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        let watched = &mut turn.held.watched;
        let grace = i64::try_from(grace.as_millis()).unwrap_or(i64::MAX);
        watched.verify = watched
            .open
            .filter(|_| watched.latest.is_some() && !turn.interrupted)
            .map(|prompt| Verify {
                at: now.saturating_add(grace),
                prompt,
                activity: watched.activity,
            });
    }

    /// Takes what is due of the above.
    pub(super) fn silent(&mut self, flavor: &SharedFlavor, now: i64) -> Silent {
        let mut silent = Silent::default();
        let Some(turn) = self.turn.as_mut().filter(|turn| !turn.interrupted) else {
            return silent;
        };
        let watched = &mut turn.held.watched;
        if let Some(verify) = watched.verify.filter(|verify| verify.at <= now) {
            watched.verify = None;
            silent.unsettled = Some((turn.id.clone(), verify.prompt, verify.activity));
        }
        let timeout = flavor.inactivity_timeout();
        let timeout = timeout.map(|it| i64::try_from(it.as_millis()).unwrap_or(i64::MAX));
        if let (Some(timeout), Some(prompt)) = (timeout, watched.open)
            && watched.due(Some(timeout)).is_some_and(|due| due <= now)
        {
            // Timers fire late after a sleeping machine wakes.
            if now - watched.looked > SLICE + SLEPT {
                watched.progress = now;
            }
            watched.looked = now;
            if watched.progress + timeout <= now {
                silent.inactive = Some((turn.id.clone(), prompt));
            }
        }
        silent
    }

    /// `promptInactivityPaused`: something is waited for, of the agent or of
    /// the user. `but` says which calls do not count.
    fn paused(&self, but: impl Fn(&crate::model::ToolCall) -> bool) -> bool {
        !self.requests.is_empty()
            || self.turn.as_ref().is_some_and(|turn| {
                turn.has_working_subagents()
                    || turn.tools.values().any(|call| {
                        !matches!(
                            call.status,
                            Some(
                                crate::model::CallStatus::Completed
                                    | crate::model::CallStatus::Failed
                            )
                        ) && !but(call)
                    })
            })
    }

    /// The turn whose prompt `sequence` is still not answered.
    fn waits(&mut self, id: &ProviderTurnId, sequence: usize) -> Option<&mut super::turn::Turn> {
        self.turn.as_mut().filter(|turn| {
            &turn.id == id && !turn.interrupted && turn.held.watched.open == Some(sequence)
        })
    }
}

/// The record's word, unless it takes too long.
async fn looked_up(
    clock: &dyn talia_prims::clock::Clock,
    check: &dyn OutcomeCheck,
    stop_reason: &str,
    now: Option<i64>,
) -> Option<PromptOutcome> {
    let asked = check.check(stop_reason, now);
    let outcome = talia_prims::clock::timeout(clock, CHECK, asked).await;
    outcome.flatten()
}

impl Shared {
    /// A read of the agent's record, unless it takes too long.
    pub(super) async fn within<T>(&self, read: impl Future<Output = Option<T>>) -> Option<T> {
        let clock = &*self.adapter.host.env.clock;
        let read = talia_prims::clock::timeout(clock, CHECK, read).await;
        read.flatten()
    }

    /// `readPromptBackgroundActivity`: a read that fails or hangs reports
    /// none, so that a silent prompt is still given up.
    async fn activity(&self, session: &str, since: i64) -> Option<BackgroundActivity> {
        let flavor = &self.adapter.flavor;
        self.within(flavor.background_activity(session, since))
            .await
    }

    /// What is taken down before a prompt of `native` is sent. `turn` for one
    /// into the turn.
    pub(super) async fn before_prompt(&self, native: &str, steered: bool) -> Sent {
        let flavor = &self.adapter.flavor;
        let (first, since) = {
            let state = self.lock();
            let turn = state.turn.as_ref().filter(|_| steered);
            let first = turn.and_then(|turn| turn.held.watched.first.clone());
            (first, state.launched)
        };
        // A send and a Stop wait behind this: a disk that hangs must not.
        let watch = flavor.watch_prompt(native, first.as_deref());
        let check = self.within(watch).await;
        let tokens = match flavor.inactivity_timeout() {
            Some(_) => self.activity(native, since).await,
            None => None,
        };
        Sent {
            check,
            tokens: tokens.map(|activity| activity.progress),
        }
    }

    /// What the record says of an answered prompt, if the turn still waits
    /// for it.
    pub(super) async fn outcome(
        &self,
        id: &ProviderTurnId,
        sequence: usize,
        stop_reason: &str,
    ) -> Option<Box<PromptFault>> {
        if matches!(stop_reason, "cancelled" | "error") {
            return None;
        }
        let check = {
            let state = self.lock();
            let turn = state.turn.as_ref().filter(|turn| &turn.id == id)?;
            if turn.prompts != sequence || turn.interrupted {
                return None;
            }
            turn.held.watched.latest.clone()?
        };
        let clock = &*self.adapter.host.env.clock;
        match looked_up(clock, &*check, stop_reason, Some(clock.now_millis())).await? {
            PromptOutcome::Failed(fault) => Some(fault),
            PromptOutcome::Completed => None,
        }
    }

    /// The turn failed behind an answer that said nothing of it: it is sent on
    /// once, and fails otherwise.
    pub(super) async fn hidden_failure(
        self: &Arc<Self>,
        id: &ProviderTurnId,
        sequence: usize,
        fault: PromptFault,
        steers: bool,
    ) {
        let again = self.update(|state, out, now| {
            let resume = fault.resume_with.filter(|_| steers)?;
            let turn = state.turn.as_mut().filter(|turn| &turn.id == id)?;
            if turn.prompts != sequence || turn.interrupted || turn.held.watched.resumed {
                return None;
            }
            turn.held.watched.resumed = true;
            let input = turn.input.clone();
            let session = turn.session.clone();
            state.retrying(&session, fault.failure.clone(), out, now);
            Some((input, resume))
        });
        if let Some((input, resume)) = again {
            let mut message = input.message;
            resume.clone_into(&mut message.text);
            message.attachments.clear();
            let steer = talia_provider::SteerTurn {
                thread_id: input.thread_id,
                run_id: input.run_id,
                provider_thread: input.provider_thread,
                provider_turn_id: id.clone(),
                message,
                model_selection: None,
                app_context: Vec::new(),
                requeued_if_unread: false,
            };
            // Not here: the steer waits for what this one is the answer of.
            let shared = Arc::clone(self);
            let id = id.clone();
            tokio::spawn(async move {
                if let Err(error) = shared.steer(steer, false).await {
                    tracing::warn!(%error, "an ACP turn could not be sent on");
                    shared.close_transcripts(&id).await;
                    shared.fail_hidden(&id, sequence, &fault);
                }
            });
            return;
        }
        self.close_transcripts(id).await;
        self.fail_hidden(id, sequence, &fault);
    }

    fn fail_hidden(self: &Arc<Self>, id: &ProviderTurnId, sequence: usize, fault: &PromptFault) {
        self.update(|state, out, now| {
            let turn = state.turn.as_mut().filter(|turn| &turn.id == id);
            let Some(turn) = turn.filter(|turn| turn.prompts == sequence && !turn.interrupted)
            else {
                return;
            };
            turn.broken = fault.broken;
            turn.subagents_heard = true;
            state.restart = true;
            state.with_turn(out, now, |_, turn, emit| {
                turn.end_tools(emit, "failed", false)
            });
            let failure = Some(fault.failure.clone());
            state.finish(self, Ending::Failed, failure, out, now);
        });
    }

    /// `retireInactivePrompt`
    pub(super) async fn retire_inactive(self: &Arc<Self>, id: &ProviderTurnId, sequence: usize) {
        let flavor = &self.adapter.flavor;
        let Some(timeout) = flavor.inactivity_timeout() else {
            return;
        };
        let asked = {
            let mut state = self.lock();
            let since = state.launched;
            let turn = state.waits(id, sequence);
            turn.map(|turn| (turn.session.clone(), since))
        };
        let Some((session, since)) = asked else {
            return;
        };
        // Read before the lock, so that nothing waits for it.
        let activity = self.activity(&session, since).await;
        let _transition = self.transitions.lock().await;
        let retired = self.update(|state, out, now| {
            let at = now.epoch_millis();
            let paused = state.paused(|_| false);
            let turn = state.waits(id, sequence)?;
            let millis = i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX);
            let watched = &mut turn.held.watched;
            if watched.progress + millis > at {
                return None;
            }
            let before = watched.tokens.take();
            watched.tokens = activity.as_ref().map(|it| it.progress.clone());
            let advanced = activity.as_ref().is_some_and(|activity| {
                let new = |token: &String| !before.as_ref().is_some_and(|it| it.contains(token));
                activity.holds_deadline || activity.progress.iter().any(new)
            });
            if advanced || paused {
                watched.progress = at;
                return None;
            }
            watched.open = None;
            watched.verify = None;
            let check = watched.latest.clone();
            let stops_work = watched.tokens.is_some();
            // From here on nothing the agent says is of this turn.
            state.restart = true;
            state.quarantine(out, now);
            state.cancel_requests(out, now);
            state.with_turn(out, now, |_, turn, emit| {
                turn.end_tools(emit, "failed", false)
            });
            Some((state.runtime.take(), check, stops_work))
        });
        let Some((runtime, check, stops_work)) = retired else {
            return;
        };
        let clock = &*self.adapter.host.env.clock;
        let recorded = match check {
            Some(check) => looked_up(clock, &*check, "end_turn", None).await,
            None => None,
        };
        if stops_work || !matches!(recorded, Some(PromptOutcome::Completed)) {
            self.close_transcripts(id).await;
        }
        self.update(|state, out, now| {
            let Some(turn) = state.turn.as_mut().filter(|turn| &turn.id == id) else {
                return;
            };
            // Retiring stops the work the last look saw, so a complete reply
            // does not make the turn complete then.
            if matches!(recorded, Some(PromptOutcome::Completed)) && !stops_work {
                state.finish(self, Ending::Completed, None, out, now);
                return;
            }
            let failure = match recorded {
                Some(PromptOutcome::Failed(fault)) => {
                    turn.broken = fault.broken;
                    fault.failure
                }
                _ => silent_for(flavor, timeout),
            };
            state.finish(self, Ending::Failed, Some(failure), out, now);
        });
        tracing::warn!("a silent ACP prompt was given up");
        if let Some(runtime) = runtime {
            runtime.kill();
            runtime.gone().await;
        }
    }

    /// `retireFinishedSilentPrompt`
    pub(super) async fn retire_unsettled(
        self: &Arc<Self>,
        id: &ProviderTurnId,
        sequence: usize,
        activity: u64,
    ) {
        let flavor = &self.adapter.flavor;
        let detaches = {
            let runtime = self.runtime();
            runtime.is_some_and(|it| flavor.steers_with_prompt(&it.initialized()))
        };
        // Calls that can be left running do not keep the prompt.
        let detachable = |call: &crate::model::ToolCall| detaches && flavor.holds_as_command(call);
        let stands = |state: &mut State| {
            let open = !state.paused(detachable);
            let turn = state.waits(id, sequence)?;
            let quiet = turn.held.watched.activity == activity && !turn.held.reply_open;
            let deferred =
                turn.running_commands(|call| flavor.outlives_prompt(call) && !detachable(call));
            let check = turn.held.watched.latest.clone()?;
            (open && quiet && !deferred).then(|| (turn.session.clone(), check))
        };
        let asked = {
            let mut state = self.lock();
            let since = state.launched;
            stands(&mut state).map(|(session, _)| (session, since))
        };
        let Some((session, since)) = asked else {
            return;
        };
        let beside = self.activity(&session, since).await;
        let _transition = self.transitions.lock().await;
        self.reconcile(true).await;
        let asked = stands(&mut self.lock());
        let Some((session, check)) = asked else {
            return;
        };
        let clock = &*self.adapter.host.env.clock;
        let recorded = looked_up(clock, &*check, "end_turn", None).await;
        if !matches!(recorded, Some(PromptOutcome::Completed)) {
            return;
        }
        let pending = flavor.has_pending_reply(&session);
        let pending = talia_prims::clock::timeout(clock, CHECK, pending).await;
        if pending.unwrap_or(true) {
            return;
        }
        let model = self.within(flavor.executed_model(&session)).await;
        let runtime = self.update(|state, out, now| {
            stands(state)?;
            let turn = state.turn.as_mut()?;
            turn.executed_model = model;
            turn.held.watched.open = None;
            let running: Vec<String> = turn
                .tools
                .values()
                .filter(|call| {
                    super::turn::status_name(call.status) == "running" && detachable(call)
                })
                .map(|call| call.id.clone())
                .collect();
            // The agent and its commands live on, and the next turn can send a
            // prompt without cancelling them.
            if !running.is_empty() || state.has_released() {
                if let Some(turn) = state.turn.as_mut() {
                    let left = running
                        .iter()
                        .filter(|id| !turn.held.given_up.contains(*id));
                    let left: Vec<String> = left.cloned().collect();
                    turn.held.given_up.extend(running);
                    state.background.roster.await_left(left, now.epoch_millis());
                }
                state.finish(self, Ending::Completed, None, out, now);
                return None;
            }
            // Ending the process would end the swarm's work: the watchdog
            // keeps watching it.
            if beside.is_some() {
                if let Some(turn) = state.turn.as_mut() {
                    turn.held.watched.open = Some(sequence);
                }
                return None;
            }
            state.restart = true;
            state.quarantine(out, now);
            state.cancel_requests(out, now);
            state.finish(self, Ending::Completed, None, out, now);
            state.runtime.take()
        });
        if let Some(runtime) = runtime {
            tracing::warn!("an ACP prompt was complete but never answered");
            runtime.kill();
            runtime.gone().await;
        }
    }
}

/// What a turn that is given up says when the record says nothing.
fn silent_for(flavor: &SharedFlavor, timeout: Duration) -> ProviderFailure {
    let minutes = ((timeout.as_secs() + 30) / 60).max(1);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    let message = format!(
        "{} sent nothing for {minutes} {unit}, so T3 Code stopped the turn and restarted the agent. Send a message to continue.",
        flavor.harness()
    );
    provider_failure(FailureInput {
        class: Some(FailureClass::ProviderError),
        message: Some(&message),
        ..FailureInput::default()
    })
}
