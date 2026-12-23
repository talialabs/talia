//! The end of a turn: `turn/completed`, a Stop, a retry that takes too long,
//! or the app-server's own end (`finalizeCodexTurn`).

use std::collections::HashSet;

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ProviderFailureClass as Class;
use talia_contracts::OrchestrationV2TurnItemStatus as TurnItemStatus;
use talia_model::*;
use talia_provider::failure::{FailureInput, RETRY_BUDGET, failure_item, provider_failure};
use talia_provider::{AdapterEvent, Disposition, StartTurn, TerminalStatus, TurnFailure};

use super::failure::{self, LatestFailure, Retry, retry_row};
use super::turn::{Phase, Turn};
use super::{Action, Events, Orphan, Step, compaction, items, records, time_of};
use crate::limits;

/// How a turn ended.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ending {
    pub status: &'static str,
    pub prompt_dropped: bool,
    pub message: Option<String>,
    pub info: Value,
    /// The replies Codex says the turn has.
    pub reported: HashSet<String>,
    /// Another turn takes its place at once.
    pub run_goes_on: bool,
}

impl Ending {
    pub fn interrupted() -> Self {
        Self {
            status: "interrupted",
            ..Self::default()
        }
    }
}

/// A failed turn that waits for the account's limits.
pub(super) struct Waiting {
    turn: Box<Turn>,
    failure: Box<TurnFailure>,
}

/// When Codex has retried for long enough.
pub(super) fn deadline(retry: &Retry) -> i64 {
    let budget = i64::try_from(RETRY_BUDGET.as_millis()).unwrap_or(i64::MAX);
    retry.started_at.epoch_millis().saturating_add(budget)
}

pub(super) fn terminal(turn: &Turn, status: TerminalStatus, prompt_dropped: bool) -> AdapterEvent {
    AdapterEvent::TurnTerminal {
        provider_thread: turn.provider_thread.id.clone(),
        turn: turn.id.clone(),
        run_ordinal: turn.input.run_ordinal,
        status,
        disposition: Disposition::Reusable,
        prompt_dropped,
        retained_requests: None,
    }
}

/// The end of a run that was stopped.
pub(super) fn interrupted(turn: &Turn) -> AdapterEvent {
    let reason = turn.hook_stop.clone();
    terminal(turn, TerminalStatus::Interrupted { reason }, false)
}

impl Events {
    pub(super) fn turn_completed(
        &mut self,
        thread: &str,
        native: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let id = native["id"].as_str().unwrap_or_default();
        if self
            .orphans
            .get(thread)
            .is_some_and(|orphan| orphan.turn == id)
        {
            self.orphans.remove(thread);
        }
        let Some(turn) = self.active(id) else {
            return;
        };
        let items = native["items"].as_array().into_iter().flatten();
        let of_kind = |kind: &'static str| items.clone().filter(move |item| item["type"] == kind);
        let status = match native["status"].as_str() {
            Some("completed") if turn.interrupting => "interrupted",
            Some("completed") => "completed",
            Some("interrupted") => "interrupted",
            _ => "failed",
        };
        let ending = Ending {
            status,
            // Codex can take a turn and be stopped before it records the prompt.
            prompt_dropped: native["status"] == "interrupted"
                && turn.prompt == Some(true)
                && of_kind("userMessage").next().is_none(),
            message: native["error"]["message"].as_str().map(str::to_owned),
            info: native["error"]["codexErrorInfo"].clone(),
            reported: of_kind("agentMessage")
                .filter_map(|item| item["id"].as_str().map(str::to_owned))
                .collect(),
            run_goes_on: false,
        };
        let ended = time_of(&native["completedAt"], now);
        if !self.tries_again(id, &ending, ended, now, step) {
            self.finish(id, ending, ended, now, step);
        }
    }

    /// Ends turns whose retries took too long. Codex goes on with them, so
    /// they are interrupted.
    pub(super) fn end_stalled(&mut self, now: Timestamp, step: &mut Step) {
        let stalled: Vec<String> = self
            .turns
            .iter()
            .filter(|(_, turn)| turn.phase == Phase::Active && !turn.interrupting)
            .filter(|(_, turn)| turn.again.is_none())
            .filter(|(_, turn)| {
                let retry = turn.retry.as_ref();
                retry.is_some_and(|retry| deadline(retry) <= now.epoch_millis())
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stalled {
            let Some(turn) = self.turns.get_mut(&id) else {
                continue;
            };
            let Some(retry) = turn.retry.clone() else {
                continue;
            };
            regex!(QUOTA, r"(?i)(?-u:\b)you['’]ve hit your usage limit(?-u:\b)");
            let code = retry.failure.code.as_ref().map(|code| code.as_str());
            let is_429 = retry.failure.class == Class::TransportError
                && code == retry.code.as_deref()
                && failure::http_status(&retry.info) == Some(429);
            let says_quota = is_429 && QUOTA.is_match(retry.failure.message.as_str());
            let mut failure = retry.failure;
            failure.retryable = Some(false);
            if says_quota {
                failure.class = Class::UsageLimit;
            }
            turn.failure.get_or_insert(LatestFailure {
                message: retry.message,
                code: retry.code,
                info: retry.info,
                needs_quota_check: is_429 && !says_quota,
                failure,
            });
            let (thread, queued) = (turn.native_thread.clone(), turn.queued);
            // The next prompt has to wait for the end of this turn.
            let orphan = Orphan {
                turn: id.clone(),
                interrupt_on_start: queued,
            };
            self.orphans.insert(thread.clone(), orphan);
            let ending = Ending {
                status: "failed",
                ..Ending::default()
            };
            self.finish(&id, ending, now, now, step);
            if !queued {
                step.actions.push(Action::Interrupt {
                    native_thread: thread,
                    turn: id,
                });
            }
        }
    }

    /// Whether a turn nobody owns still runs on the thread.
    pub fn has_orphan(&self, thread: &str) -> bool {
        self.orphans.contains_key(thread)
    }

    /// The turn of an earlier run that is still open on the thread. The runs
    /// of a thread follow each other, so nobody waits for it any more.
    pub fn left_open(&mut self, native_thread: &str, input: &StartTurn) -> Option<ProviderTurnId> {
        let turn = self.turns.values().find(|turn| {
            turn.phase == Phase::Active
                && turn.native_thread == native_thread
                && turn.subagent.is_none()
                && turn.input.thread_id == input.thread_id
                && turn.input.attempt_id != input.attempt_id
        })?;
        let (id, native) = (turn.id.clone(), turn.native.clone());
        self.orphaned.push(native);
        Some(id)
    }

    /// `finalizeCodexTurn`.
    pub(super) fn finish(
        &mut self,
        id: &str,
        ending: Ending,
        ended: Timestamp,
        now: Timestamp,
        step: &mut Step,
    ) {
        let status = ending.status;
        let completed = status == "completed";
        let Some(turn) = self.active(id) else {
            return;
        };
        turn.change_kinds.clear();
        let retry = turn.retry.take();
        let elsewhere = { retry.as_ref() }
            .and_then(|it| it.place.as_ref())
            .map(|place| place.provider_turn != turn.id);
        if let Some(retry) = &retry
            && !ending.run_goes_on
            && (elsewhere.is_some() || status != "failed" || turn.subagent.is_some())
        {
            let status = match status {
                "completed" => TurnItemStatus::Completed,
                // The failure has a row of its own, below the turn it ended.
                "failed" if elsewhere == Some(true) => TurnItemStatus::Interrupted,
                "failed" => TurnItemStatus::Failed,
                _ => TurnItemStatus::Interrupted,
            };
            step.row(retry_row(turn, retry, status, ended), None);
        }
        let latest = turn.latest_message.clone();
        let async_messages = turn.async_messages.clone();
        if !completed && !ending.run_goes_on {
            let run = self.run_of(id);
            self.terminalized.extend(run);
        }
        // A reply that never ended and that a later one took the place of, as
        // after a lost stream, is dropped.
        let abandoned = |item: &str| {
            !ending.reported.contains(item)
                && latest.as_deref().is_some_and(|latest| latest != item)
                && !async_messages.contains(item)
        };
        for update in self.messages.finish(id, abandoned) {
            self.show_message(&update, now, step);
        }
        for update in self.reasoning.finish(id, |_| false) {
            self.show_reasoning(&update, now, step);
        }
        for update in self.plans.finish(id, |_| false) {
            self.show_plan(&update, now, step);
        }
        self.forget_reasoning(id);
        let Some(turn) = self.turns.get_mut(id) else {
            return;
        };
        let compactions: Vec<String> = turn.compactions.keys().cloned().collect();
        for item in compactions {
            compaction::show(turn, &item, status, ended, step);
        }
        items::project_images(turn, now, step);
        if completed {
            items::image_state(turn, step);
        } else {
            items::cancel_images(turn, now, step);
        }
        let thread = turn.native_thread.clone();
        let model = self.executed_model(&thread, id);
        let used = self
            .usage
            .entry(thread)
            .or_default()
            .finish(id, completed, model.as_deref());
        let Some(turn) = self.turns.get_mut(id) else {
            return;
        };
        let mut record = records::provider_turn(turn, status, Some(ended));
        record["turnTokenUsage"] = used;
        if ending.prompt_dropped {
            record["promptDropped"] = json!(true);
        }
        if let Some(model) = model {
            record["model"] = json!(model);
        }
        // A run whose goal goes on is not over, and nobody hears of this end
        // until it is clear what comes next.
        let is_held =
            completed && turn.subagent.is_none() && self.goals.holds_ends(&turn.native_thread);
        let record = match is_held {
            true => Some(record),
            false => {
                step.turn(&turn.thread, record);
                None
            }
        };
        self.child_ended(id, status, ended, now, step);
        let Some(turn) = self.turns.get_mut(id) else {
            return;
        };
        if !completed {
            items::end_commands(turn, status, ended, |_| true, step);
            items::end_captures(turn, ended, step);
        }
        // A completed turn does not say how what it left unfinished went.
        let unfinished = if completed { "cancelled" } else { status };
        items::end_searches(turn, unfinished, ended, step);
        items::end_file_changes(turn, unfinished, ended, step);
        items::end_tools(turn, unfinished, ended, !completed, step);
        if turn.subagent.is_some() {
            self.leave(id, completed, step);
            self.end_waiting_runs(step);
            return;
        }
        if ending.run_goes_on {
            self.leave(id, completed, step);
            return;
        }
        let failed = (status == "failed").then(|| {
            let snapshot = self.limits.as_ref();
            describe(turn, &ending, retry.as_ref(), snapshot, &self.zone, ended)
        });
        let reason = turn.hook_stop.clone();
        let status = if completed {
            TerminalStatus::Completed { reason }
        } else {
            TerminalStatus::Interrupted { reason }
        };
        let end = terminal(turn, status, ending.prompt_dropped);
        // `emitOrDeferRootTerminal`: a failure leaves the subagents at work. A
        // Stop ends them too, and the run has to hear of that before its end.
        let told = turn.outline();
        if let Some(record) = record {
            self.hold_goal(told, record, now, step);
            self.leave(id, completed, step);
            return;
        }
        let run = self.run_over(id);
        self.startup.rests(&told.native_thread);
        let has_children = self.has_active_children(&run);
        match failed {
            Some(mut failure) => {
                failure.child_turns_continue = has_children;
                self.fail(told, failure, now, step);
            }
            None if !completed && has_children => self.deferred.push((run, end)),
            None => {
                step.events.push(end);
                if completed {
                    step.actions.push(Action::suggest(&told));
                }
            }
        }
        self.leave(id, completed, step);
    }

    /// `run` are its native turns.
    pub(super) fn has_active_children(&self, run: &[String]) -> bool {
        let mut turns = self.turns.values();
        turns.any(|turn| turn.phase == Phase::Active && self.descends(turn, run))
    }

    /// `flushReadyRootTerminals`.
    fn end_waiting_runs(&mut self, step: &mut Step) {
        for (run, end) in std::mem::take(&mut self.deferred) {
            if self.has_active_children(&run) {
                self.deferred.push((run, end));
            } else {
                step.events.push(end);
            }
        }
    }

    /// Keeps a finished turn as long as something of it goes on.
    fn leave(&mut self, id: &str, completed: bool, step: &mut Step) {
        let Some(turn) = self.turns.get_mut(id) else {
            return;
        };
        if completed && turn.has_background_work() {
            turn.phase = Phase::Settled;
            if !turn.commands.is_empty() {
                step.actions.push(Action::SettleCommands {
                    native_thread: turn.native_thread.clone(),
                    turn: id.to_owned(),
                });
            }
        } else if turn.interrupting {
            turn.phase = Phase::Over;
        } else {
            self.forget(id);
        }
    }

    /// Lets go of a turn. One whose subagents go on is kept for what they ask.
    pub(super) fn forget(&mut self, id: &str) {
        let Some(turn) = self.turns.shift_remove(id) else {
            return;
        };
        if self.owns_subagents(id) {
            self.ended.insert(id.to_owned(), turn);
        }
    }

    /// `emitRootTerminal` of a failure: a limit whose reset nobody named is
    /// told once the account was asked.
    pub(super) fn fail(
        &mut self,
        turn: Turn,
        failure: TurnFailure,
        now: Timestamp,
        step: &mut Step,
    ) {
        let snapshot = self.limits.as_ref();
        let check = turn.failure.as_ref().is_some_and(|it| it.needs_quota_check);
        let known = &failure.failure;
        let waits = if check {
            let limit = limits::exhausted(snapshot, Some(now));
            limit.and_then(|limit| limit.reset_at).is_none()
        } else {
            known.class == Class::UsageLimit
                && known.reset_at.as_ref().and_then(Option::as_ref).is_none()
                && !failure::is_sharing_limit(known)
                && limits::exhausted(snapshot, None)
                    .and_then(|limit| limit.reset_at)
                    .is_none()
        };
        if waits {
            self.waiting.push(Waiting {
                turn: Box::new(turn),
                failure: Box::new(failure),
            });
            step.actions.push(Action::ReadLimits {
                revision: self.limits_revision,
            });
        } else {
            self.publish(&turn, failure, now, step);
        }
    }

    /// The answer to [`Action::ReadLimits`], or nothing when there was none.
    pub fn limits_read(&mut self, revision: u64, read: Option<&Value>, now: Timestamp) -> Step {
        let mut step = Step::default();
        // What a notification said meanwhile is newer.
        if let Some(read) = read
            && revision == self.limits_revision
        {
            self.limits = limits::merge(self.limits.as_ref(), read);
        }
        for waiting in std::mem::take(&mut self.waiting) {
            self.publish(&waiting.turn, *waiting.failure, now, &mut step);
        }
        step
    }

    /// `publishRootTerminal`.
    fn publish(&mut self, turn: &Turn, mut ended: TurnFailure, now: Timestamp, step: &mut Step) {
        let snapshot = self.limits.as_ref();
        let known = &mut ended.failure;
        if turn.failure.as_ref().is_some_and(|it| it.needs_quota_check) {
            match limits::exhausted(snapshot, Some(now)) {
                Some(limit) => {
                    known.class = Class::UsageLimit;
                    known.reset_at = Some(limit.reset_at);
                }
                None => {
                    let message = format!(
                        "The provider rate-limited the request and the retry timed out.\n{}",
                        known.message.as_str()
                    );
                    *known = provider_failure(FailureInput {
                        class: Some(Class::ProviderError),
                        code: known.code.as_ref().map(|code| code.as_str()),
                        message: Some(&message),
                        retryable: Some(false),
                        ..FailureInput::default()
                    });
                }
            }
        } else if known.class == Class::UsageLimit {
            let named = known.reset_at.take().flatten();
            known.reset_at = Some(named.or_else(|| failure::reset_at(known, snapshot, None)));
        }
        let (failure, ordinal, id) = (
            ended.failure.clone(),
            ended.item_ordinal,
            ended.item_id.clone(),
        );
        let status = TerminalStatus::Failed(Box::new(ended));
        step.events.push(terminal(turn, status, false));
        if failure.class == Class::UsageLimit {
            let place = failure::place(turn, id, ordinal);
            let row = failure_item(place, failure, None, None, now);
            self.limited.insert(turn.provider_thread.id.clone(), row);
        }
    }

    /// The turns a Stop of this one ends, which are marked as being stopped.
    /// With `restart` it also ends what a finished turn left running. Nothing
    /// when there is no such turn.
    pub fn stopping(
        &mut self,
        turn: &ProviderTurnId,
        thread: &ProviderThreadId,
        restart: bool,
        of_goal: &[String],
    ) -> (Vec<String>, Vec<StopTarget>) {
        let mut targets = Vec::new();
        let turn = &self.latest(turn);
        for it in self.turns.values_mut() {
            let active = it.phase == Phase::Active;
            let left = it.phase == Phase::Settled
                && (restart && it.provider_thread.id == *thread || of_goal.contains(&it.native));
            if (active && it.id == *turn) || left {
                targets.push(StopTarget::of(it));
            }
        }
        let roots = targets.iter().flat_map(|it| self.run_of(&it.turn));
        let mut roots: Vec<String> = roots.collect();
        roots.extend(of_goal.iter().cloned());
        // Also those an earlier Stop marked, which may not have come to them.
        targets.extend(self.stop_where(|events, turn| events.descends(turn, &roots)));
        (roots, targets)
    }

    /// The turns that run among these and below them, without those `told`.
    pub fn stopping_late(&mut self, roots: &[String], told: &HashSet<String>) -> Vec<StopTarget> {
        self.stop_where(|events, turn| {
            !told.contains(&turn.native) && events.is_at_work(turn, roots)
        })
    }

    fn is_at_work(&self, turn: &Turn, roots: &[String]) -> bool {
        turn.phase == Phase::Active && (roots.contains(&turn.native) || self.descends(turn, roots))
    }

    /// All that run among these turns and below them.
    pub fn at_work(&self, roots: &[String]) -> Vec<String> {
        let turns = self.turns.values();
        let left = turns.filter(|turn| self.is_at_work(turn, roots));
        left.map(|turn| turn.native.clone()).collect()
    }

    /// Those of all subagents of a thread, whichever turn started them.
    pub fn stopping_children_of(&mut self, thread: &ProviderThreadId) -> Vec<StopTarget> {
        self.stop_where(|events, turn| {
            turn.phase == Phase::Active && events.descends_from(turn, thread)
        })
    }

    fn stop_where(&mut self, is_one: impl Fn(&Self, &Turn) -> bool) -> Vec<StopTarget> {
        let found: Vec<String> = { self.turns.iter() }
            .filter(|(_, turn)| turn.phase != Phase::Over)
            .filter(|(_, turn)| is_one(self, turn))
            .map(|(id, _)| id.clone())
            .collect();
        let mut targets = Vec::new();
        for id in found {
            if let Some(turn) = self.turns.get_mut(&id) {
                targets.push(StopTarget {
                    ..StopTarget::of(turn)
                });
            }
        }
        targets
    }

    /// Whether Codex still has to end one of these turns, or to begin it.
    pub fn is_running(&self, turns: &[String]) -> bool {
        self.of(turns).any(|turn| turn.phase == Phase::Active)
    }

    pub fn is_queued(&self, turn: &str) -> bool {
        { self.turns.get(turn) }.is_some_and(|turn| turn.phase == Phase::Active && turn.queued)
    }

    fn of<'a>(&'a self, turns: &'a [String]) -> impl Iterator<Item = &'a Turn> {
        turns.iter().filter_map(|turn| self.turns.get(turn))
    }

    /// Ends turns here, whether or not Codex did.
    pub fn closed(&mut self, turns: &[String], now: Timestamp) -> Step {
        let mut step = Step::default();
        for id in turns {
            self.finish(id, Ending::interrupted(), now, now, &mut step);
        }
        step
    }

    /// The Stop is done: ends what Codex did not, and what a finished turn left.
    pub fn stopped(&mut self, turns: &[String], now: Timestamp) -> Step {
        let mut step = Step::default();
        for id in turns {
            self.finish(id, Ending::interrupted(), now, now, &mut step);
            let Some(turn) = self.turns.get_mut(id) else {
                continue;
            };
            if turn.phase == Phase::Settled {
                items::end_commands(turn, "interrupted", now, |_| true, &mut step);
                turn.commands.clear();
                items::end_tools(turn, "interrupted", now, true, &mut step);
                items::end_captures(turn, now, &mut step);
                items::cancel_images(turn, now, &mut step);
            }
        }
        self.stop_over(turns);
        step
    }

    /// The Stop is over, whether or not it worked.
    pub fn stop_over(&mut self, turns: &[String]) {
        for id in turns {
            let Some(turn) = self.turns.get_mut(id) else {
                continue;
            };
            turn.interrupting = false;
            if turn.phase == Phase::Over {
                self.forget(id);
            } else {
                self.release(id);
            }
        }
    }

    /// The thread was unloaded: a Stop Codex never confirmed is over.
    pub fn unloaded(&mut self, thread: &ProviderThreadId, native: &str, now: Timestamp) -> Step {
        let mut step = Step::default();
        self.orphans.remove(native);
        let turns: Vec<String> = { self.turns.iter() }
            .filter(|(_, turn)| {
                let stopping = turn.phase == Phase::Active && turn.interrupting;
                stopping && turn.provider_thread.id == *thread
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in turns {
            self.finish(&id, Ending::interrupted(), now, now, &mut step);
        }
        step
    }

    /// Whether anything runs, in a turn or after one.
    pub fn is_busy(&self, thread: Option<&ProviderThreadId>) -> bool {
        if thread.is_none() && (self.has_running_subagent() || !self.continuing.is_empty()) {
            return true;
        }
        self.turns.values().any(|turn| {
            // A turn kept only to route a late end of a command whose outcome
            // nobody told is not pending work.
            let works = turn.phase == Phase::Active || turn.has_background_work();
            works && thread.is_none_or(|thread| turn.provider_thread.id == *thread)
        })
    }

    /// Whether a turn left something running on the thread, or has a subagent
    /// that works.
    pub fn has_background_work(&self, thread: &ProviderThreadId) -> bool {
        self.turns.values().any(|turn| {
            let left = turn.phase == Phase::Settled && turn.has_background_work();
            if turn.provider_thread.id == *thread {
                return left;
            }
            let works = turn.phase == Phase::Active || left;
            works && self.descends_from(turn, thread)
        })
    }
}

/// One turn a Stop ends.
#[derive(Clone, Debug)]
pub(crate) struct StopTarget {
    pub turn: String,
    pub native_thread: String,
    /// It runs, so that Codex has to be told.
    pub active: bool,
    /// Codex has not begun it.
    pub queued: bool,
    /// Another Stop has not ended it yet.
    pub joined: bool,
}

impl StopTarget {
    fn of(turn: &mut Turn) -> Self {
        let joined = std::mem::replace(&mut turn.interrupting, true);
        Self {
            turn: turn.native.clone(),
            native_thread: turn.native_thread.clone(),
            active: turn.phase == Phase::Active,
            queued: turn.queued,
            joined,
        }
    }
}

/// The failure of `makeRootTerminalEvent`.
pub(super) fn describe(
    turn: &mut Turn,
    ending: &Ending,
    retry: Option<&Retry>,
    snapshot: Option<&Value>,
    zone: &talia_prims::datetime::Zone,
    ended: Timestamp,
) -> TurnFailure {
    let message = ending.message.as_deref();
    let code = failure::code_of(&ending.info);
    let class = failure::terminal_class(&ending.info, code);
    // What was reported before: message, code, error info and failure.
    let reported = turn.failure.as_ref();
    let before = reported
        .map(|it| (&it.message, &it.code, &it.info, &it.failure))
        .or(retry.map(|it| (&it.message, &it.code, &it.info, &it.failure)));
    // An end that only says that Codex gave up does not replace it.
    let says_why = code.is_some() && !failure::needs_evidence(&ending.info, code);
    let same = before.filter(|(said, coded, _, failure)| {
        message.is_none_or(|message| message == said.as_str())
            && (code.is_none() || code == coded.as_deref())
            && (!says_why || failure.class == class)
    });
    let mut failure = match same {
        Some((.., failure)) => failure.clone(),
        None => failure::failure(
            FailureInput {
                message,
                code,
                class: Some(class),
                ..FailureInput::default()
            },
            &json!(message),
        ),
    };
    let own_code = failure.code.as_ref().map(|code| code.as_str().to_owned());
    let vague = failure::needs_evidence(&ending.info, own_code.as_deref())
        && failure.class == Class::ProviderError
        && reported.is_none_or(|it| {
            it.failure.class == Class::TransportError
                || failure::needs_evidence(&it.info, it.code.as_deref())
        });
    let lost_stream = retry.is_some_and(|retry| {
        message.is_some()
            && message == retry.details.as_deref()
            && failure::terminal_class(&retry.info, retry.code.as_deref()) == Class::TransportError
    }) || reported.is_some_and(|it| {
        it.failure.class == Class::TransportError && message == Some(it.message.as_str())
    });
    let matches = before.filter(|(said, _, _, known)| {
        same.is_some()
            || (!says_why
                && (message == Some(said.as_str()) || message == Some(known.message.as_str())))
    });
    let status = failure::http_status(&ending.info)
        .or_else(|| matches.and_then(|(_, _, info, _)| failure::http_status(info)));
    if vague && lost_stream {
        failure.class = Class::TransportError;
    }
    if failure.class == Class::UsageLimit {
        failure.reset_at = Some(failure::reset_at(&failure, snapshot, Some((ended, zone))));
    }
    let key = failure::failure_key(turn);
    TurnFailure {
        failure,
        item_ordinal: turn.position(&key, ended).ordinal,
        item_id: failure::failure_item_id(turn),
        rate_limited: (status == Some(429)).then_some(true),
        model_cooldown: None,
        retry: retry.map(|retry| retry.retry.clone()),
        retry_started_at: retry.map(|retry| retry.started_at),
        child_turns_continue: false,
    }
}
