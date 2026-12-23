//! A second try of this server's own (`retryTerminalFailure`): when Codex gave
//! a turn up because its model is overloaded, or because an interrupt came too
//! late, a new turn without a prompt goes on in the same run.

use std::sync::Arc;

use serde_json::Value;
use talia_contracts::OrchestrationV2ProviderFailureClass as Class;
use talia_contracts::OrchestrationV2TurnItemStatus as TurnItemStatus;
use talia_model::*;
use talia_prims::js;
use talia_provider::failure::{FailureInput, provider_failure};
use talia_provider::{StartTurn, TurnFailure};
use tokio_util::sync::CancellationToken;

use super::failure::{self, Retry, retry_row};
use super::finish::{Ending, deadline, describe, interrupted};
use super::turn::{Phase, Turn};
use super::{Action, Events, Step};
use crate::params;

/// `CODEX_CAPACITY_MAX_RETRIES`
const CAPACITY: u64 = 5;
/// `CODEX_LATE_INTERRUPT_MAX_RETRIES`
const LATE_INTERRUPT: u64 = 2;
const FIRST_DELAY: u64 = 2_000;
const LONGEST_DELAY: u64 = 30_000;

/// How often a run was tried again, by reason.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Attempts {
    pub capacity: u64,
    pub late_interrupt: u64,
}

/// A failed turn that waits for its second try.
pub(super) struct Again {
    pub due: i64,
    ending: Ending,
    ended: Timestamp,
}

/// A failed turn whose place a new one takes, until Codex named that one.
pub(super) struct Continuation {
    /// What the end of the run needs of it, should the new turn not start.
    turn: Turn,
    failure: TurnFailure,
    retry: Retry,
    attempts: Attempts,
    prompt: Option<bool>,
    model_output: bool,
    permit: Permit,
}

/// Until when a second try may still be sent.
#[derive(Clone, Debug)]
pub(crate) struct Permit {
    /// Milliseconds since the Unix epoch.
    pub deadline: i64,
    /// A Stop came.
    pub stop: CancellationToken,
    /// The thread was unloaded after the Stop, so no answer will come.
    pub unloaded: CancellationToken,
}

/// `decodeLateInterrupt`: a proxy can refuse an interrupt after its response
/// ended. Codex reads that error at the next request, after it recorded the
/// steer.
fn is_late_interrupt(message: Option<&str>) -> bool {
    let Some(error) = message.and_then(|text| serde_json::from_str::<Value>(text).ok()) else {
        return false;
    };
    error["type"] == "error"
        && error["status"] == 400
        && error["error"]["type"] == "invalid_request_error"
        && error["error"]["message"] == "no active upstream websocket for response.interrupt"
}

/// `isDelegatedAppThread`
fn is_delegated(input: &StartTurn) -> bool {
    use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
    input.app_thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        || matches!(input.app_thread.delegated_from, Some(Some(_)))
}

/// The turn that goes on: the same run, without a prompt. A speed the user
/// chose during the failed one stays.
fn next(turn: &Turn) -> StartTurn {
    let mut input = StartTurn::clone(&turn.input);
    input.provider_turn_ordinal = turn.ordinal + 1;
    if let Some(tier) = turn.service_tier.as_deref().and_then(params::tier_option) {
        let options = input.model_selection.options.get_or_insert_default();
        options.retain(|it| !matches!(it.id.as_str(), "serviceTier" | "fastMode"));
        options.push(tier);
    }
    input
}

impl Events {
    /// Whether the failed turn is tried again, which it then waits for.
    pub(super) fn tries_again(
        &mut self,
        id: &str,
        ending: &Ending,
        ended: Timestamp,
        now: Timestamp,
        step: &mut Step,
    ) -> bool {
        let uuid = self.uuids.v4();
        let Some(turn) = self.active(id) else {
            return false;
        };
        let words = &turn.input.message;
        let compacts =
            words.attachments.is_empty() && js::to_lower_case(js::trim(&words.text)) == "/compact";
        if ending.status != "failed" || turn.subagent.is_some() || compacts {
            return false;
        }
        let latest = turn.failure.as_ref();
        let code = if ending.info.is_null() {
            latest.and_then(|it| it.code.as_deref())
        } else {
            failure::code_of(&ending.info)
        };
        let message = { ending.message.as_deref() }.or(latest.map(|it| it.message.as_str()));
        let before = turn.attempts;
        // A new turn has no prompt that Codex could record, so only its output
        // shows that it got anywhere.
        let is_late = code == Some("other")
            && turn.prompt != Some(true)
            && (turn.model_output || (before.late_interrupt == 0 && turn.prompt == Some(false)))
            && is_late_interrupt(message);
        if code != Some("serverOverloaded") && !is_late {
            return false;
        }
        if turn.again.is_some() {
            return true;
        }
        let (tried, max) = match is_late {
            true => (before.late_interrupt, LATE_INTERRUPT),
            false => (before.capacity, CAPACITY),
        };
        let attempt = tried + 1;
        if attempt > max || turn.interrupting {
            return false;
        }
        let mut delay = (FIRST_DELAY << (attempt - 1)).min(LONGEST_DELAY);
        // Tasks that an agent handed out together must not come back together.
        if !is_late && words.created_by == "agent" && is_delegated(&turn.input) {
            let chance = u64::from_str_radix(uuid.get(..8).unwrap_or_default(), 16);
            delay = (delay + chance.unwrap_or(0) % 1_000).min(LONGEST_DELAY);
        }
        let due = now.epoch_millis() + i64::try_from(delay).unwrap_or(i64::MAX);
        if turn.retry.as_ref().is_some_and(|it| deadline(it) <= due) {
            return false;
        }
        let failure = provider_failure(FailureInput {
            message: { latest.map(|it| it.failure.message.as_str()) }.or(ending.message.as_deref()),
            code,
            class: Some(Class::ProviderError),
            retryable: Some(true),
            ..FailureInput::default()
        });
        let message = message
            .unwrap_or("Selected model is at capacity.")
            .to_owned();
        let code = code.map(str::to_owned);
        let previous = turn.retry.take();
        let (id, started_at, ordinal, place) = match previous {
            Some(it) => (it.id, it.started_at, it.ordinal, it.place),
            None => {
                let ordinal = turn.position(&failure::failure_key(turn), now).ordinal;
                (failure::failure_item_id(turn), now, ordinal, None)
            }
        };
        let place = place.unwrap_or_else(|| failure::place(turn, id.clone(), ordinal));
        let retry = Retry {
            message,
            code,
            details: None,
            info: Value::Null,
            retry: ProviderRetry {
                attempt,
                max_attempts: Some(max),
                retry_delay_ms: Some(delay),
            },
            failure,
            started_at,
            ordinal,
            id,
            place: Some(place),
        };
        step.row(retry_row(turn, &retry, TurnItemStatus::Running, now), None);
        turn.retry = Some(retry);
        match is_late {
            true => turn.attempts.late_interrupt = attempt,
            false => turn.attempts.capacity = attempt,
        }
        turn.again = Some(Again {
            due,
            ending: ending.clone(),
            ended,
        });
        true
    }

    /// Ends the turns whose second try is due, and asks for the new ones.
    pub(super) fn start_again(&mut self, now: Timestamp, step: &mut Step) {
        let due: Vec<String> = { self.turns.iter() }
            .filter(|(_, turn)| turn.phase == Phase::Active && !turn.interrupting)
            .filter(|(_, turn)| !self.goals.is_stopping(&turn.native_thread))
            .filter(|(_, turn)| {
                { turn.again.as_ref() }.is_some_and(|again| again.due <= now.epoch_millis())
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            let snapshot = self.limits.as_ref();
            let Some(turn) = self.turns.get_mut(&id) else {
                continue;
            };
            let (Some(again), Some(retry)) = (turn.again.take(), turn.retry.clone()) else {
                continue;
            };
            let zone = &self.zone;
            let failure = describe(
                turn,
                &again.ending,
                Some(&retry),
                snapshot,
                zone,
                again.ended,
            );
            let native_thread = turn.native_thread.clone();
            let input = Arc::new(next(turn));
            let permit = Permit {
                deadline: deadline(&retry),
                stop: CancellationToken::new(),
                unloaded: CancellationToken::new(),
            };
            let continuation = Continuation {
                turn: turn.outline(),
                failure,
                attempts: turn.attempts,
                prompt: turn.prompt,
                model_output: turn.model_output,
                retry,
                permit: permit.clone(),
            };
            self.continuing.insert(native_thread.clone(), continuation);
            let ending = Ending {
                run_goes_on: true,
                ..again.ending
            };
            self.finish(&id, ending, again.ended, now, step);
            step.actions.push(Action::TryAgain {
                native_thread,
                input,
                permit,
            });
        }
    }

    /// The part of `registerRootTurn` for a second try. Says whether it is one.
    pub(super) fn continues(&mut self, native_thread: &str, turn: &mut Turn) -> bool {
        let Some(before) = self.continuing.remove(native_thread) else {
            return false;
        };
        turn.attempts = before.attempts;
        if before.retry.code.as_deref() == Some("serverOverloaded") {
            if before.prompt == Some(false) {
                turn.prompt = Some(false);
            }
            turn.model_output |= before.model_output;
        }
        turn.retry = Some(before.retry);
        self.follows(&before.turn, turn);
        true
    }

    /// The new turn did not start.
    pub fn again_refused(&mut self, native_thread: &str, now: Timestamp) -> Step {
        let mut step = Step::default();
        let Some(before) = self.continuing.remove(native_thread) else {
            return step;
        };
        let Continuation {
            turn,
            mut failure,
            retry,
            ..
        } = before;
        let is_stopped = before.permit.stop.is_cancelled();
        let status = match is_stopped {
            true => TurnItemStatus::Interrupted,
            false => TurnItemStatus::Failed,
        };
        step.row(retry_row(&turn, &retry, status, now), None);
        let run = self.run_over(&turn.native);
        self.terminalized.extend(run.iter().cloned());
        let has_children = self.has_active_children(&run);
        if !is_stopped {
            failure.child_turns_continue = has_children;
            self.fail(turn, failure, now, &mut step);
        } else if has_children {
            self.deferred.push((run, interrupted(&turn)));
        } else {
            step.events.push(interrupted(&turn));
        }
        step
    }

    /// The native turns of the run this one is of, oldest first.
    pub(super) fn run_of(&self, native: &str) -> Vec<String> {
        let mut runs = self.runs.iter();
        match runs.find(|run| run.iter().any(|(turn, _)| turn == native)) {
            Some(run) => run.iter().map(|(turn, _)| turn.clone()).collect(),
            None => vec![native.to_owned()],
        }
    }

    /// The same, for the last time.
    pub(super) fn run_over(&mut self, native: &str) -> Vec<String> {
        let run = self.run_of(native);
        self.runs
            .retain(|run| run.iter().all(|(turn, _)| turn != native));
        run
    }

    /// `next` goes on with the run of `before`.
    pub(super) fn follows(&mut self, before: &Turn, next: &Turn) {
        let next = (next.native.clone(), next.id.clone());
        let mut runs = self.runs.iter_mut();
        match runs.find(|run| run.iter().any(|(turn, _)| *turn == before.native)) {
            Some(run) => run.push(next),
            None => {
                let first = (before.native.clone(), before.id.clone());
                self.runs.push(vec![first, next]);
            }
        }
    }

    /// `latestRunTurnId`: callers can still name an earlier turn of the run.
    pub(super) fn latest(&self, turn: &ProviderTurnId) -> ProviderTurnId {
        let mut runs = self.runs.iter();
        let run = runs.find(|run| run.iter().any(|(_, id)| id == turn));
        let last = run.and_then(|run| run.last());
        last.map_or_else(|| turn.clone(), |(_, id)| id.clone())
    }

    /// Whether the run waits for a second try, or Codex has yet to name it.
    pub fn is_trying_again(&self, turn: &ProviderTurnId) -> bool {
        let latest = self.latest(turn);
        let mut turns = self.turns.values();
        turns.any(|it| it.id == latest && it.phase == Phase::Active && it.again.is_some())
            || self.is_starting_again(turn)
    }

    pub fn is_starting_again(&self, turn: &ProviderTurnId) -> bool {
        let latest = self.latest(turn);
        self.continuing.values().any(|it| it.turn.id == latest)
    }

    /// Whether a Stop of this turn has to wait until Codex names or begins one.
    pub fn awaits_start(&self, native_thread: Option<&str>, turn: &ProviderTurnId) -> bool {
        let latest = self.latest(turn);
        let mut turns = self.turns.values();
        native_thread.is_some_and(|native| self.continuing.contains_key(native))
            || turns.any(|it| it.id == latest && it.phase == Phase::Active && it.queued)
    }

    /// A Stop while the new turn starts: it is not sent any more. If it was,
    /// it has to be stopped once Codex named it. Gives the run's turns so far.
    pub fn stop_starting(&self, turn: &ProviderTurnId) -> Option<Vec<String>> {
        let latest = self.latest(turn);
        let mut all = self.continuing.values();
        let starting = all.find(|it| it.turn.id == latest)?;
        starting.permit.stop.cancel();
        Some(self.run_of(&starting.turn.native))
    }

    /// The thread is gone, so a second try that was stopped gets no answer.
    pub fn abandon_starting(&self, native_thread: &str) {
        if let Some(starting) = self.continuing.get(native_thread)
            && starting.permit.stop.is_cancelled()
        {
            starting.permit.unloaded.cancel();
        }
    }

    pub fn is_abandoned(&self, native_thread: &str) -> bool {
        { self.continuing.get(native_thread) }
            .is_some_and(|starting| starting.permit.unloaded.is_cancelled())
    }

    /// Ends a turn that a Stop found waiting, if it waited.
    pub fn end_waiting(&mut self, turn: &str, now: Timestamp) -> Step {
        let mut step = Step::default();
        if self.active(turn).is_some_and(|turn| turn.again.is_some()) {
            self.finish(turn, Ending::interrupted(), now, now, &mut step);
        }
        step
    }

    /// Codex took a new speed for the turns of a thread.
    pub fn tier_applied(&mut self, native_thread: &str, tier: &str) {
        for turn in self.turns.values_mut() {
            if turn.phase == Phase::Active && turn.native_thread == native_thread {
                turn.service_tier = Some(tier.to_owned());
            }
        }
    }
}
