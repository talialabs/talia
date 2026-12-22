//! The goals of `/goal`. Codex goes on with an active one in turns it starts
//! itself, one after the other: they belong to the run that asked for them,
//! which ends when the goal does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ProviderGoal as Goal;
use talia_contracts::OrchestrationV2ProviderGoalStatus as Status;
use talia_model::*;
use talia_prims::js;
use talia_provider::{AdapterEvent, StartTurn, TerminalStatus};

use super::again::Attempts;
use super::finish::terminal;
use super::records::{self, Stage};
use super::turn::{Phase, Turn};
use super::{Action, Events, Orphan, Step, messages, record, time_of};

/// `CODEX_GOAL_CONTINUATION_GRACE`: Codex starts the next turn of a goal
/// milliseconds after the last one.
const GRACE: i64 = 5_000;

/// A turn that ended well while its goal goes on. Nobody hears of its end
/// until it is clear what comes next.
pub(super) struct Hold {
    turn: Turn,
    /// The record of the ended turn.
    record: Value,
    due: i64,
}

/// A paused goal that is made active once a turn of this server runs.
struct Activation {
    id: u64,
    stopped: bool,
    /// The objective of a goal that paused for a wake.
    wake: Option<String>,
}

/// A thread that was loaded to go on with a run that a restart cut off
/// (`restartLoads`).
#[derive(Clone, Debug)]
pub(crate) struct Load {
    pub id: u64,
    pub run: RunId,
    pub loaded: bool,
    pub ended: bool,
}

#[derive(Default)]
pub(super) struct Goals {
    /// By native thread, as everything here. `None`: it has no goal.
    known: HashMap<String, Option<Goal>>,
    /// Counts what was said of each goal.
    revisions: HashMap<String, u64>,
    holds: HashMap<String, Hold>,
    /// Holds that end once their goal is paused.
    claimed: HashMap<String, Hold>,
    activations: HashMap<String, Activation>,
    /// How many Stops are at work. A held run must not end meanwhile.
    stops: HashMap<String, u32>,
    paused_for_wake: HashSet<String>,
    loads: HashMap<String, Load>,
    /// Threads whose goal passes through states nobody is to see.
    quiet: HashSet<String>,
    /// Whether the end of a delegated task will wake the thread.
    wakes: HashSet<String>,
    next: u64,
}

impl Goals {
    fn is_active(&self, native: &str) -> bool {
        let goal = self.known.get(native).and_then(Option::as_ref);
        goal.is_some_and(|goal| goal.status == Status::Active)
    }

    pub(super) fn is_stopping(&self, native: &str) -> bool {
        self.stops.contains_key(native)
    }

    fn stop(&mut self, native: &str) {
        *self.stops.entry(native.to_owned()).or_default() += 1;
    }

    fn stop_over(&mut self, native: &str) {
        if let Some(stops) = self.stops.get_mut(native) {
            *stops -= 1;
            if *stops == 0 {
                self.stops.remove(native);
            }
        }
    }

    pub(super) fn wakeups(&self) -> impl Iterator<Item = i64> {
        let holds = self.holds.iter();
        holds
            .filter(|(native, _)| !self.is_stopping(native))
            .map(|(_, hold)| hold.due)
    }

    /// Whether the end of a turn of the thread is held back.
    pub(super) fn holds_ends(&self, native: &str) -> bool {
        let activation = self.activations.get(native);
        self.is_active(native) || activation.is_some_and(|it| !it.stopped)
    }

    fn learn(&mut self, native: &str, goal: Option<Goal>) {
        *self.revisions.entry(native.to_owned()).or_default() += 1;
        self.known.insert(native.to_owned(), goal);
    }

    fn next_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

/// `providerGoalFromCodex`.
pub(crate) fn read(goal: &Value) -> Option<Goal> {
    let status = match goal["status"].as_str()? {
        "usageLimited" => "usage_limited",
        "budgetLimited" => "budget_limited",
        status => status,
    };
    let count = |key: &str| goal[key].as_i64().unwrap_or(0).max(0);
    let objective = js::trim(goal["objective"].as_str()?);
    if objective.is_empty() {
        return None;
    }
    let goal = record(json!({
        "objective": objective,
        "status": status,
        "tokensUsed": count("tokensUsed"),
        "tokenBudget": goal["tokenBudget"],
        "timeUsedSeconds": count("timeUsedSeconds"),
    }));
    goal.inspect_err(|error| tracing::warn!(%error, "Codex reported a goal nobody can read"))
        .ok()
}

/// `describeCodexGoal`.
pub(crate) fn describe(goal: &Goal) -> String {
    let status = match goal.status {
        Status::Active => "active",
        Status::Paused => "paused",
        Status::Blocked => "blocked",
        Status::UsageLimited => "usage limited",
        Status::BudgetLimited => "budget limited",
        Status::Complete => "complete",
    };
    format!("Goal {status}: {}", goal.objective.as_str())
}

impl Events {
    /// `None`: nobody said whether the thread has one.
    pub fn goal(&self, native: &str) -> Option<Option<&Goal>> {
        self.goals.known.get(native).map(Option::as_ref)
    }

    pub fn active_goal(&self, native: &str) -> Option<&Goal> {
        let goal = self.goal(native).flatten();
        goal.filter(|goal| goal.status == Status::Active)
    }

    /// Changes with everything that is said of the goal.
    pub fn goal_revision(&self, native: &str) -> u64 {
        self.goals.revisions.get(native).copied().unwrap_or(0)
    }

    /// The thread of the app whose run goes on with its goal when this turn
    /// ends well.
    pub fn goal_goes_on(&self, native: &str, turn: &str) -> Option<ThreadId> {
        let turn = self.turns.get(turn)?;
        let is_held =
            turn.phase == Phase::Active && turn.subagent.is_none() && self.goals.holds_ends(native);
        is_held.then(|| turn.input.thread_id.clone())
    }

    /// `goalsByNativeThread.set`: the answer to what this server asked.
    pub fn goal_set(&mut self, native: &str, goal: Option<Goal>) {
        self.goals.learn(native, goal);
    }

    /// `recordNativeGoal`: what Codex said by itself, or was asked for.
    /// `previous` is what the app shows.
    pub fn goal_reported(&mut self, native: &str, goal: Option<Goal>, previous: Option<&Goal>) {
        let root = self.startup.root(native);
        let previous = previous.or_else(|| root.and_then(|root| root.goal.as_ref()));
        let goals = &mut self.goals;
        if let Some(activation) = goals.activations.get_mut(native)
            && goal.as_ref().is_none_or(|goal| {
                Some(goal.objective.as_str()) != activation.wake.as_deref()
                    || matches!(goal.status, Status::Active | Status::Complete)
            })
        {
            activation.wake = None;
        }
        match goal.as_ref().filter(|goal| goal.status == Status::Paused) {
            None => {
                goals.paused_for_wake.remove(native);
            }
            Some(goal) => {
                let waited = previous.is_some_and(|before| {
                    before.status == Status::Paused
                        && matches!(before.resume_on_wake, Some(Some(_)))
                        && before.objective == goal.objective
                });
                if waited && !goals.known.contains_key(native) {
                    goals.paused_for_wake.insert(native.to_owned());
                }
            }
        }
        goals.learn(native, goal);
    }

    /// `emitGoalUpdate`: the thread's record with the goal it has now.
    pub fn show_goal(&mut self, native: &str, session_scoped: bool, now: Timestamp) -> Step {
        let mut step = Step::default();
        let goals = &self.goals;
        let Some(goal) = goals.known.get(native) else {
            return step;
        };
        if goals.quiet.contains(native) {
            return step;
        }
        let mut goal = goal.clone();
        if let Some(goal) = &mut goal
            && goal.status == Status::Paused
            && goals.paused_for_wake.contains(native)
        {
            goal.resume_on_wake = Some(Some(talia_contracts::lit::True));
        }
        let Some(root) = self.startup.root_mut(native) else {
            return step;
        };
        if root.goal.as_ref() == goal.as_ref() {
            return step;
        }
        *root.goal = goal;
        root.updated_at = now;
        step.events.push(AdapterEvent::ThreadUpdated {
            thread: Box::new(root.clone()),
            pending_background_work: None,
            session_scoped,
            retained_native_turn_ids: None,
        });
        step
    }

    /// The goal passes through states until [`Self::goal_shown`].
    pub fn hide_goal(&mut self, native: &str) {
        self.goals.quiet.insert(native.to_owned());
    }

    /// `releaseGoalUpdates`.
    pub fn goal_shown(&mut self, native: &str, session_scoped: bool, now: Timestamp) -> Step {
        self.goals.quiet.remove(native);
        self.show_goal(native, session_scoped, now)
    }

    /// `thread/goal/updated` and `thread/goal/cleared`.
    pub(super) fn goal_changed(
        &mut self,
        native: &str,
        goal: Option<Goal>,
        now: Timestamp,
        step: &mut Step,
    ) {
        let goes_on = { goal.as_ref() }.is_some_and(|goal| goal.status == Status::Active);
        self.goal_reported(native, goal, None);
        step.extend(self.show_goal(native, false, now));
        if !goes_on {
            self.release_goal(native, step);
        }
    }

    /// Whether the end of a delegated task will start a turn of the thread.
    pub fn goal_wakes(&mut self, native: &str, wakes: bool) {
        match wakes {
            true => self.goals.wakes.insert(native.to_owned()),
            false => self.goals.wakes.remove(native),
        };
    }

    /// The part of `emitOrDeferRootTerminal` for a goal that goes on. A turn of
    /// Codex would only say that the delegated task still runs, so then the goal
    /// waits for its end.
    pub(super) fn hold_goal(
        &mut self,
        turn: Turn,
        record: Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let native = turn.native_thread.clone();
        let hold = Hold {
            turn,
            record,
            due: now.epoch_millis() + GRACE,
        };
        self.goals.holds.insert(native.clone(), hold);
        if self.goals.wakes.contains(&native) {
            self.claim_goal(&native, true, step);
        }
    }

    /// `claimGoalHold`: a goal must not read as active once its run ends. What
    /// Codex starts while it is paused belongs to nobody.
    fn claim_goal(&mut self, native: &str, waits_for_wake: bool, step: &mut Step) -> bool {
        let goals = &mut self.goals;
        if goals.is_stopping(native) || !goals.is_active(native) {
            return false;
        }
        let Some(hold) = goals.holds.remove(native) else {
            return false;
        };
        goals.stop(native);
        goals.claimed.insert(native.to_owned(), hold);
        step.actions.push(Action::PauseGoal {
            native_thread: native.to_owned(),
            waits_for_wake,
        });
        true
    }

    /// The answer to [`Action::PauseGoal`], `None` when there was none.
    pub fn goal_paused(
        &mut self,
        native: &str,
        answer: Option<Option<Goal>>,
        waits_for_wake: bool,
        now: Timestamp,
    ) -> Step {
        let mut step = Step::default();
        if let Some(goal) = answer {
            let paused = { goal.as_ref() }.is_some_and(|goal| goal.status == Status::Paused);
            self.goal_set(native, goal);
            if waits_for_wake && paused {
                self.goals.paused_for_wake.insert(native.to_owned());
            }
            step.extend(self.show_goal(native, false, now));
        }
        if let Some(hold) = self.goals.claimed.remove(native) {
            self.settle_goal(hold, true, &mut step);
        }
        self.goals.stop_over(native);
        step
    }

    /// Ends the runs Codex did not go on with in time.
    pub(super) fn end_goals(&mut self, now: Timestamp, step: &mut Step) {
        let due: Vec<String> = { self.goals.holds.iter() }
            .filter(|(native, hold)| {
                hold.due <= now.epoch_millis() && !self.goals.is_stopping(native)
            })
            .map(|(native, _)| native.clone())
            .collect();
        for native in due {
            if self.claim_goal(&native, false, step) {
                tracing::warn!(native, "Codex did not go on with its goal");
            } else {
                self.release_goal(&native, step);
            }
        }
    }

    /// `releaseGoalHold`.
    pub(super) fn release_goal(&mut self, native: &str, step: &mut Step) {
        if self.goals.is_stopping(native) {
            return;
        }
        if let Some(hold) = self.goals.holds.remove(native) {
            self.settle_goal(hold, true, step);
        }
    }

    /// `settleGoalHold`.
    fn settle_goal(&mut self, hold: Hold, completed: bool, step: &mut Step) {
        let Hold { turn, record, .. } = hold;
        step.turn(&turn.thread, record);
        let reason = turn.hook_stop.clone();
        let status = match completed {
            true => TerminalStatus::Completed { reason },
            false => TerminalStatus::Interrupted { reason },
        };
        step.events.push(terminal(&turn, status, false));
        let run = self.run_over(&turn.native);
        if !completed {
            self.terminalized.extend(run);
        }
        self.startup.rests(&turn.native_thread);
        if completed {
            step.actions.push(Action::suggest(&turn));
        }
    }

    /// A turn Codex starts by itself: the next one of a goal, or one nobody
    /// asked for, which is stopped. `false`: it is something else.
    pub(super) fn goal_turn(
        &mut self,
        native: &str,
        turn: &Value,
        now: Timestamp,
        step: &mut Step,
    ) -> bool {
        let id = turn["id"].as_str().unwrap_or_default();
        if let Some(hold) = self.goals.holds.remove(native) {
            step.turn(&hold.turn.thread, hold.record);
            let before = hold.turn;
            let mut input = StartTurn::clone(&before.input);
            input.provider_turn_ordinal = before.ordinal + 1;
            let started = time_of(&turn["startedAt"], now);
            let mut next = Turn::new(Arc::new(input), id, native, started);
            next.attempts = Attempts {
                late_interrupt: before.attempts.late_interrupt,
                capacity: 0,
            };
            next.model_output = before.model_output;
            self.follows(&before, &next);
            self.begin(next, now, step);
            return true;
        }
        let stopping = self.goals.is_stopping(native);
        if self.startup.root(native).is_none() || !(self.goals.is_active(native) || stopping) {
            return false;
        }
        tracing::warn!(
            native,
            turn = id,
            "Codex started a turn of a goal without a run"
        );
        let load = self.goals.loads.get_mut(native);
        let how = match load {
            Some(load) if load.ended => {
                // This turn shows that Codex took a load whose run was over.
                load.loaded = true;
                GoalTurn::EndLoad(load.id)
            }
            // The run that was cut off goes on with the goal.
            Some(_) if !stopping => GoalTurn::Keep,
            _ => GoalTurn::Pause,
        };
        let orphan = Orphan {
            turn: id.to_owned(),
            interrupt_on_start: false,
        };
        self.orphans.insert(native.to_owned(), orphan);
        step.actions.push(Action::StopGoalTurn {
            native_thread: native.to_owned(),
            turn: id.to_owned(),
            how,
        });
        true
    }

    /// Whether the end of this run waits for the next turn of its goal.
    pub fn is_held(&self, turn: &ProviderTurnId) -> bool {
        let latest = self.latest(turn);
        self.goals.holds.values().any(|hold| hold.turn.id == latest)
    }

    /// A Stop begins; [`Self::goal_stop_over`] ends it.
    pub fn stop_goal(&mut self, native: &str) {
        self.goals.stop(native);
    }

    pub fn goal_stop_over(&mut self, native: &str) {
        self.goals.stop_over(native);
    }

    /// The first half of `resolveGoalStopTarget`: the native turns of the run,
    /// and whether its goal has to be paused.
    pub fn stopping_goal(&mut self, native: &str, turn: &ProviderTurnId) -> (Vec<String>, bool) {
        let turns = self.turns_of(turn);
        if let Some(activation) = self.goals.activations.get_mut(native) {
            activation.stopped = true;
        }
        (turns, self.goals.is_active(native))
    }

    /// The native turns of a run, also of one whose end is held back.
    fn turns_of(&self, turn: &ProviderTurnId) -> Vec<String> {
        let latest = self.latest(turn);
        let active = self.turns.values();
        let active = active.filter(|it| it.phase == Phase::Active && it.id == latest);
        let held = self.goals.holds.values().map(|hold| &hold.turn);
        let held = held.filter(|it| it.id == latest);
        match active.chain(held).next() {
            Some(turn) => self.run_of(&turn.native),
            None => { self.runs.iter() }
                .find(|run| run.iter().any(|(_, id)| *id == latest))
                .map(|run| run.iter().map(|(native, _)| native.clone()).collect())
                .unwrap_or_default(),
        }
    }

    /// The second half: Codex can have ended the turn, or begun another, while
    /// the goal was paused. Ends a run that is held back, and says so.
    pub fn stopped_goal(
        &mut self,
        native: &str,
        turn: &ProviderTurnId,
        turns: &mut Vec<String>,
        step: &mut Step,
    ) -> bool {
        for native in self.turns_of(turn) {
            if !turns.contains(&native) {
                turns.push(native);
            }
        }
        if !self.is_held(turn) {
            return false;
        }
        if let Some(hold) = self.goals.holds.remove(native) {
            self.settle_goal(hold, false, step);
        }
        true
    }

    /// A command of `/goal`, or a message to a thread whose goal waits for one,
    /// takes the goal over.
    pub fn goal_taken(&mut self, native: &str) {
        self.goals.paused_for_wake.remove(native);
        self.goals.loads.remove(native);
    }

    /// Whether the goal paused until something wakes the thread.
    pub fn goal_waits(&self, native: &str) -> bool {
        let goal = self.goals.known.get(native).and_then(Option::as_ref);
        self.goals.paused_for_wake.contains(native)
            && goal.is_some_and(|goal| goal.status == Status::Paused)
    }

    /// `activateGoal` begins: the end of a quick first turn is held back.
    pub fn activating(&mut self, native: &str) -> u64 {
        let id = self.goals.next_id();
        let waited = self.goals.paused_for_wake.remove(native);
        let goal = self.goals.known.get(native).and_then(Option::as_ref);
        let wake = goal.filter(|_| waited);
        let activation = Activation {
            id,
            stopped: false,
            wake: wake.map(|goal| goal.objective.as_str().to_owned()),
        };
        self.goals.activations.insert(native.to_owned(), activation);
        id
    }

    /// Whether a Stop, or a later activation, came between.
    pub fn is_activation_over(&self, native: &str, id: u64) -> bool {
        let activation = self.goals.activations.get(native);
        activation.is_none_or(|it| it.id != id || it.stopped)
    }

    pub fn activated(&mut self, native: &str, id: u64, failed: bool, now: Timestamp) -> Step {
        let mut step = Step::default();
        let own = |goals: &Goals| goals.activations.get(native).is_some_and(|it| it.id == id);
        if own(&self.goals) {
            let activation = self.goals.activations.remove(native);
            let goal = self.goals.known.get(native).and_then(Option::as_ref);
            let waits_again = failed
                && activation.is_some_and(|it| {
                    !it.stopped
                        && goal.is_some_and(|goal| {
                            goal.status == Status::Paused
                                && Some(goal.objective.as_str()) == it.wake.as_deref()
                        })
                });
            if waits_again {
                self.goals.paused_for_wake.insert(native.to_owned());
                step.extend(self.show_goal(native, false, now));
            }
        }
        if !self.goals.is_active(native) {
            self.release_goal(native, &mut step);
        }
        step
    }

    /// A thread is loaded, `for_run` to go on with a run a restart cut off. A
    /// load that ended without pausing its goal stays what it was.
    pub fn goal_loading(&mut self, native: &str, for_run: Option<&RunId>) {
        let id = self.goals.next_id();
        let loads = &mut self.goals.loads;
        match (loads.get_mut(native), for_run) {
            (Some(load), _) if load.ended => load.loaded = false,
            (_, None) => {
                loads.remove(native);
            }
            (_, Some(run)) => {
                let load = Load {
                    id,
                    run: run.clone(),
                    loaded: false,
                    ended: false,
                };
                loads.insert(native.to_owned(), load);
            }
        }
        self.hide_goal(native);
    }

    pub fn goal_load(&self, native: &str) -> Option<&Load> {
        self.goals.loads.get(native)
    }

    /// The load, if it still is this one.
    pub fn goal_load_mut(&mut self, native: &str, id: u64) -> Option<&mut Load> {
        let load = self.goals.loads.get_mut(native);
        load.filter(|load| load.id == id)
    }

    /// `retryRestartLoad`: another run goes on in place of the one it was for.
    pub fn goal_load_retried(&mut self, native: &str, run: &RunId, retry: &RunId) {
        let id = self.goals.next_id();
        let load = self.goals.loads.get_mut(native);
        if let Some(load) = load.filter(|load| load.run == *run && !load.ended) {
            load.id = id;
            load.run = retry.clone();
        }
    }

    pub fn goal_load_over(&mut self, native: &str) {
        self.goals.loads.remove(native);
    }

    /// `completeGoalCommandTurn`: a turn Codex never hears of. A changed goal
    /// says so itself, so not everyone has a `reply`.
    pub fn goal_answered(
        &mut self,
        native: &str,
        input: &Arc<StartTurn>,
        reply: Option<&str>,
        now: Timestamp,
    ) -> Step {
        let mut step = Step::default();
        let id = format!("goal-command:{}", input.attempt_id.as_str());
        let mut turn = Turn::new(Arc::clone(input), &id, native, now);
        let shown = |turn: &Turn, status, ended| {
            let mut record = records::provider_turn(turn, status, ended);
            record["nativeTurnRef"] = Value::Null;
            record
        };
        step.turn(&turn.thread, shown(&turn, "running", None));
        self.startup.knows(native, &input.provider_thread);
        step.extend(self.show_goal(native, false, now));
        if let Some(reply) = reply {
            let stage = Stage::ended("completed", now);
            let written = messages::artifacts(&mut turn, &id, reply, stage);
            step.node(written.node);
            step.message(written.message);
            step.item(written.item);
        }
        step.turn(&turn.thread, shown(&turn, "completed", Some(now)));
        let status = TerminalStatus::Completed { reason: None };
        step.events.push(terminal(&turn, status, false));
        self.startup.rests(native);
        step
    }
}

/// What happens to the goal whose turn is stopped.
#[derive(Clone, Copy, Debug)]
pub(crate) enum GoalTurn {
    Pause,
    Keep,
    /// The run it was loaded for ended.
    EndLoad(u64),
}
