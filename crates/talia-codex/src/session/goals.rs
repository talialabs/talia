//! `/goal`: the commands, and what Codex is asked for so that a goal is only at
//! work while a run owns it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_codex_client::codes;
use talia_contracts::OrchestrationV2DelegatedCompletionCohortDisposition as Disposition;
use talia_contracts::OrchestrationV2DelegatedCompletionTaskDeliveryState as Delivery;
use talia_contracts::OrchestrationV2ProviderGoal as Goal;
use talia_contracts::OrchestrationV2ProviderGoalStatus as GoalStatus;
use talia_kernel::RecordFilter;
use talia_model::*;
use talia_prims::clock::timeout;
use talia_provider::{StartTurn, TurnMessage};
use talia_rules::GoalCommand;

use super::{Failed, Shared, TEN_SECONDS, required_native_id};
use crate::events::{GoalTurn, Step, describe_goal, read_goal};

/// `MAX_THREAD_GOAL_OBJECTIVE_CHARS`
const LONGEST_OBJECTIVE: usize = 4_000;
/// Leaves time to interrupt the turn when Codex never confirms the pause.
const PAUSE_FOR_STOP: Duration = Duration::from_secs(1);
const NO_GOAL: &str = "No goal is set.";
const NOT_PAUSED: &str = "Codex did not pause the stopped goal; the new turn was not started.";

/// `withRestartGoalContext`: Codex records the turns a restart cut off as
/// interrupted on purpose, so an empty turn reads as a wish to stop the goal.
pub(super) fn with_goal(message: &TurnMessage, objective: &str) -> TurnMessage {
    let context = format!(
        "This thread's goal was not paused or changed, and it is still active. Do not call create_goal. For context, the goal is: {objective}"
    );
    let mut message = message.clone();
    message.text = match message.text.as_str() {
        "" => context,
        text => format!("{text}\n\n{context}"),
    };
    message
}

/// `delegatedTaskWillWake`
fn a_task_will_wake(records: &ThreadRecords) -> bool {
    let thread = &records.thread;
    if thread.archived_at.is_some() || thread.deleted_at.is_some() {
        return false;
    }
    records.subagents.iter().any(|task| {
        use talia_contracts::OrchestrationV2SubagentOrigin as Origin;
        use talia_contracts::OrchestrationV2SubagentStatus as Status;
        let works = matches!(
            task.status,
            Status::Pending | Status::Running | Status::Waiting
        );
        let delivery = task.completion_delivery.as_ref().and_then(Option::as_ref);
        let is_told = delivery.is_some_and(|delivery| {
            matches!(
                delivery.state,
                Delivery::Acknowledged | Delivery::Delivered | Delivery::Disposed
            )
        });
        let run = records.runs.iter();
        let run = run.filter(|run| Some(&run.id) == task.run_id.as_ref());
        let is_open = run.take(1).any(|run| {
            let cohort = run.delegated_completion.as_ref().and_then(Option::as_ref);
            cohort.is_none_or(|cohort| cohort.disposition == Disposition::Open)
        });
        task.origin == Origin::AppOwned && works && !is_told && is_open
    })
}

impl Failed {
    /// `isCodexGoalsUnsupportedError`: the feature is off, or Codex is older.
    fn is_without_goals(&self) -> bool {
        self.refusal().is_some_and(|error| {
            error.code == codes::METHOD_NOT_FOUND
                || error.code == codes::INVALID_REQUEST
                    && (error.message == "goals feature is disabled"
                        || error
                            .message
                            .starts_with("Invalid request: unknown variant"))
        })
    }
}

/// While it lives, nobody sees the states a goal passes through.
struct Hidden {
    shared: Arc<Shared>,
    native: String,
    /// The run that read the thread's events is over.
    session_scoped: bool,
}

impl Drop for Hidden {
    fn drop(&mut self) {
        let (native, session_scoped) = (&self.native, self.session_scoped);
        self.shared
            .update(|state, now| state.events.goal_shown(native, session_scoped, now));
    }
}

/// A Stop at work on a thread: no run of its goal ends meanwhile.
pub(super) struct GoalStop {
    shared: Arc<Shared>,
    native: String,
}

impl Drop for GoalStop {
    fn drop(&mut self) {
        self.shared.update(|state, _| {
            state.events.goal_stop_over(&self.native);
            Step::default()
        });
    }
}

/// A paused goal that is made active once a turn of this server runs.
struct Activation {
    shared: Arc<Shared>,
    native: String,
    id: u64,
    failed: bool,
}

impl Activation {
    fn is_over(&self) -> bool {
        let events = &self.shared.lock().events;
        events.is_activation_over(&self.native, self.id)
    }
}

impl Drop for Activation {
    fn drop(&mut self) {
        self.shared.update(|state, now| {
            { &mut state.events }.activated(&self.native, self.id, self.failed, now)
        });
    }
}

/// A thread that is being loaded, with the goal it may have.
pub(super) struct Loading {
    shared: Arc<Shared>,
    native: String,
    before: Option<ProviderThread>,
    /// The load that goes on with a run a restart cut off.
    load: Option<u64>,
    /// A lost answer may still have loaded the thread, so the load stays.
    failed: bool,
}

impl Loading {
    /// The thread, with the goal Codex reported meanwhile.
    pub(super) fn done(mut self, thread: ProviderThread) -> ProviderThread {
        self.failed = false;
        self.shared.update(|state, now| {
            if let Some(id) = self.load
                && let Some(load) = state.events.goal_load_mut(&self.native, id)
            {
                load.loaded = true;
            }
            state.events.startup.knows(&self.native, &thread);
            state.events.goal_shown(&self.native, false, now)
        });
        let events = &self.shared.lock().events;
        let known = events.startup.root(&self.native);
        known.cloned().unwrap_or(thread)
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        if !self.failed {
            return;
        }
        self.shared.update(|state, now| {
            if let Some(before) = &self.before {
                state.events.startup.knows(&self.native, before);
            }
            state.events.goal_shown(&self.native, false, now)
        });
    }
}

impl Shared {
    fn hides_goal(self: &Arc<Self>, native: &str, session_scoped: bool) -> Hidden {
        self.lock().events.hide_goal(native);
        Hidden {
            shared: Arc::clone(self),
            native: native.to_owned(),
            session_scoped,
        }
    }

    /// `thread/goal/set`, as long as Codex takes.
    async fn set_goal(&self, native: &str, mut change: Value) -> Result<Option<Goal>, Failed> {
        change["threadId"] = json!(native);
        let answer = { self.client.request("thread/goal/set", Some(change)) }.await?;
        Ok(read_goal(&answer["goal"]))
    }

    async fn pause(&self, native: &str) -> Result<Option<Goal>, Failed> {
        self.set_goal(native, json!({ "status": "paused" })).await
    }

    /// `None`, and a line in the log, when Codex did not do it in time.
    async fn pause_within(&self, limit: Duration, native: &str) -> Option<Option<Goal>> {
        let clock = &self.adapter.host.env.clock;
        match timeout(&**clock, limit, self.pause(native)).await {
            Some(Ok(goal)) => return Some(goal),
            Some(Err(error)) => tracing::warn!(%error, "Codex did not pause a goal"),
            None => tracing::warn!("Codex did not pause a goal in time"),
        }
        None
    }

    /// `pauseClaimedGoal`
    pub(super) async fn pause_goal(self: Arc<Self>, native: String, waits_for_wake: bool) {
        let paused = self.pause_within(TEN_SECONDS, &native).await;
        self.update(|state, now| {
            { &mut state.events }.goal_paused(&native, paused, waits_for_wake, now)
        });
    }

    /// A turn of a goal that no run owns must not work.
    pub(super) async fn stop_goal_turn(self: &Arc<Self>, native: &str, turn: &str, how: GoalTurn) {
        match how {
            GoalTurn::Keep => {}
            GoalTurn::EndLoad(load) => self.end_load(native, load, true).await,
            GoalTurn::Pause => {
                if let Err(error) = self.pause(native).await {
                    tracing::warn!(%error, "Codex did not pause a goal");
                }
            }
        }
        let params = json!({ "threadId": native, "turnId": turn });
        if let Err(error) = self.client.request("turn/interrupt", Some(params)).await {
            tracing::warn!(%error, "Codex did not stop a turn of a goal");
        }
    }

    pub(super) fn stops_goal(self: &Arc<Self>, native: &str) -> GoalStop {
        self.lock().events.stop_goal(native);
        GoalStop {
            shared: Arc::clone(self),
            native: native.to_owned(),
        }
    }

    /// `resolveGoalStopTarget`: the native turns of the run, and whether the run
    /// only waited for its goal, and so is over now.
    pub(super) async fn pause_for_stop(
        self: &Arc<Self>,
        native: &str,
        turn: &ProviderTurnId,
    ) -> (Vec<String>, bool) {
        let (mut turns, is_active) = self.lock().events.stopping_goal(native, turn);
        if is_active && let Some(goal) = self.pause_within(PAUSE_FOR_STOP, native).await {
            self.lock().events.goal_set(native, goal);
        }
        let mut was_held = false;
        self.update(|state, _| {
            let mut step = Step::default();
            was_held = { &mut state.events }.stopped_goal(native, turn, &mut turns, &mut step);
            step
        });
        (turns, was_held)
    }

    /// Before Codex says that a turn ended: whether its goal is to wait for a
    /// delegated task, whose end wakes the thread (`hasPendingWake`).
    pub(super) async fn goal_may_wait(&self, params: &Value) {
        let native = params["threadId"].as_str().unwrap_or_default();
        let turn = params["turn"]["id"].as_str().unwrap_or_default();
        let Some(thread) = self.lock().events.goal_goes_on(native, turn) else {
            return;
        };
        let wakes = match &self.adapter.host.reads {
            Some(reads) if self.mcp(Some(&thread)).is_some() => {
                let fields = [RecordField::Runs, RecordField::Subagents];
                let filter = RecordFilter::default();
                let records = reads.thread_records(&thread, &fields, filter).await;
                records.is_ok_and(|records| a_task_will_wake(&records))
            }
            _ => false,
        };
        self.lock().events.goal_wakes(native, wakes);
    }

    /// Codex goes on with an active goal right after it loaded the thread.
    pub(super) fn loads_goal(
        self: &Arc<Self>,
        native: &str,
        thread: &ProviderThread,
        run: Option<&RunId>,
    ) -> Loading {
        let events = &mut self.lock().events;
        let before = events.startup.root(native).cloned();
        events.startup.knows(native, thread);
        events.goal_loading(native, run);
        Loading {
            shared: Arc::clone(self),
            native: native.to_owned(),
            before,
            load: events.goal_load(native).map(|load| load.id),
            failed: true,
        }
    }

    /// `readUnreportedGoal`: Codex reports the goal after it answers the load.
    /// Its answer also comes after a turn it started before.
    async fn read_unreported_goal(self: &Arc<Self>, native: &str) -> Result<(), Failed> {
        if self.lock().events.goal(native).is_some() {
            return Ok(());
        }
        let params = json!({ "threadId": native });
        let goal = match self.request("thread/goal/get", params).await {
            Ok(answer) => read_goal(&answer["goal"]),
            Err(error) if error.is_without_goals() => None,
            Err(error) => {
                let state = self.lock();
                // What was reported meanwhile is the answer.
                if !state.retired && state.events.goal(native).is_some() {
                    return Ok(());
                }
                return Err(error);
            }
        };
        self.update(|state, now| {
            if state.events.goal(native).is_some() {
                return Step::default();
            }
            state.events.goal_reported(native, goal, None);
            state.events.show_goal(native, false, now)
        });
        Ok(())
    }

    pub(super) async fn end_load_of(self: &Arc<Self>, native: &str, run: &RunId) {
        let load = self.lock().events.goal_load(native).cloned();
        if let Some(load) = load.filter(|load| load.run == *run) {
            self.end_load(native, load.id, true).await;
        }
    }

    /// `endRestartLoad`: the run did not take its goal over, so the goal pauses.
    async fn end_load(self: &Arc<Self>, native: &str, id: u64, run_ended: bool) {
        {
            let events = &mut self.lock().events;
            let Some(load) = events.goal_load_mut(native, id) else {
                return;
            };
            if !load.loaded {
                // The goal is not this server's to pause yet, and a Stop does
                // not wait for Codex.
                if run_ended {
                    load.ended = true;
                } else {
                    events.goal_load_over(native);
                }
                return;
            }
        }
        let _hidden = self.hides_goal(native, run_ended);
        let paused = self.pause_loaded(native, id).await;
        let events = &mut self.lock().events;
        // A retry of the run can own the load by now.
        let Some(load) = events.goal_load_mut(native, id) else {
            return;
        };
        if let Err(error) = paused {
            tracing::warn!(%error, "Codex did not pause a goal");
            // The goal can still be active, so whatever comes next pauses it.
            load.ended |= run_ended;
            if load.ended {
                return;
            }
        }
        events.goal_load_over(native);
    }

    async fn pause_loaded(self: &Arc<Self>, native: &str, id: u64) -> Result<(), Failed> {
        self.read_unreported_goal(native).await?;
        {
            let events = &mut self.lock().events;
            if events.goal_load_mut(native, id).is_none() || events.active_goal(native).is_none() {
                return Ok(());
            }
        }
        let params = json!({ "threadId": native, "status": "paused" });
        let answer = self.request("thread/goal/set", params).await?;
        let goal = read_goal(&answer["goal"]);
        self.lock().events.goal_reported(native, goal, None);
        Ok(())
    }

    /// `continuesRestartLoad`: whether the turn goes on with the goal of a run a
    /// restart cut off. Any other turn shows that nobody took the goal over.
    pub(super) async fn continues_load(
        self: &Arc<Self>,
        turn: &StartTurn,
        native: &str,
    ) -> Result<bool, Failed> {
        let load = self.lock().events.goal_load(native).cloned();
        let is_ended = load.as_ref().is_some_and(|load| load.ended && load.loaded);
        let is_other = turn.restart_continuation_of.is_none()
            && load.as_ref().map(|load| &load.run) != Some(&turn.run_id);
        if !is_ended && !is_other {
            // A turn Codex started on the load has to stop before this one.
            self.read_unreported_goal(native).await?;
            return Ok(true);
        }
        if let Some(load) = load {
            self.end_load(native, load.id, false).await;
            let events = &mut self.lock().events;
            if events.goal_load_mut(native, load.id).is_some() {
                return Err(Failed::Refused(NOT_PAUSED.to_owned()));
            }
        }
        Ok(false)
    }

    /// Whether this message is what the paused goal of the thread waits for.
    pub(super) async fn wakes_goal(
        self: &Arc<Self>,
        turn: &StartTurn,
        native: &str,
    ) -> Result<bool, Failed> {
        let shown = turn.provider_thread.goal.as_ref();
        let waited = shown.filter(|goal| {
            goal.status == GoalStatus::Paused && matches!(goal.resume_on_wake, Some(Some(_)))
        });
        if waited.is_some() && self.lock().events.goal(native).is_none() {
            let params = json!({ "threadId": native });
            let answer = self.request("thread/goal/get", params).await?;
            let goal = read_goal(&answer["goal"]);
            self.lock().events.goal_reported(native, goal, waited);
        }
        Ok(self.lock().events.goal_waits(native))
    }

    /// `activateGoal`: Codex starts turns of an active goal itself, with the
    /// settings of the turn before, so the first one is this server's.
    pub(super) async fn activate_goal(
        self: &Arc<Self>,
        turn: StartTurn,
        native: &str,
        input: Vec<Value>,
    ) -> Result<(), Failed> {
        let (id, before) = {
            let events = &mut self.lock().events;
            (events.activating(native), events.goal_revision(native))
        };
        let mut activation = Activation {
            shared: Arc::clone(self),
            native: native.to_owned(),
            id,
            failed: true,
        };
        self.retitle(native, turn.app_thread.title.as_str()).await;
        self.send_new(native, turn, input, false).await?;
        let is_blocked = {
            let events = &self.lock().events;
            let goal = events.goal(native).flatten();
            // One that was blocked before is what the person wants to go on.
            events.goal_revision(native) != before
                && goal.is_some_and(|goal| goal.status == GoalStatus::Blocked)
        };
        if !activation.is_over() && !is_blocked {
            let goal = self.set_goal(native, json!({ "status": "active" })).await?;
            self.lock().events.goal_set(native, goal);
            if activation.is_over() {
                let goal = self.pause(native).await?;
                self.lock().events.goal_set(native, goal);
            }
        }
        activation.failed = false;
        Ok(())
    }

    /// `runGoalCommand`
    pub(super) async fn run_goal_command(
        self: &Arc<Self>,
        turn: StartTurn,
        command: GoalCommand,
    ) -> Result<(), Failed> {
        self.check_retired()?;
        if let GoalCommand::Set { objective } = &command {
            let length = objective.chars().count();
            if length > LONGEST_OBJECTIVE {
                return Err(Failed::Refused(format!(
                    "The goal objective is {length} characters; Codex supports at most {LONGEST_OBJECTIVE}. Shorten it and send /goal again. The current goal was not changed."
                )));
            }
        }
        let native = required_native_id(&turn.provider_thread)?.to_owned();
        let native = native.as_str();
        self.lock()
            .events
            .startup
            .knows(native, &turn.provider_thread);
        let of_thread = json!({ "threadId": native });
        let answer = {
            self.client
                .request("thread/goal/get", Some(of_thread.clone()))
        }
        .await?;
        let current = read_goal(&answer["goal"]);
        self.lock()
            .events
            .goal_reported(native, current.clone(), None);
        let answers = |reply: Option<&str>| {
            let turn = Arc::new(turn.clone());
            self.update(|state, now| state.events.goal_answered(native, &turn, reply, now));
            Ok(())
        };
        if command == GoalCommand::Show {
            let shown = current.as_ref().map(describe_goal);
            return answers(Some(shown.as_deref().unwrap_or(NO_GOAL)));
        }
        self.lock().events.goal_taken(native);
        let clear = || {
            self.client
                .request("thread/goal/clear", Some(of_thread.clone()))
        };
        match command {
            GoalCommand::Clear => {
                let answer = clear().await?;
                self.lock().events.goal_set(native, None);
                let was_set = answer["cleared"] == true;
                answers((!was_set).then_some(NO_GOAL))
            }
            GoalCommand::Set { objective } => {
                let _hidden = self.hides_goal(native, false);
                if current.is_some() {
                    clear().await?;
                }
                // Paused until this server's turn runs, or Codex starts one first.
                let change = json!({ "objective": objective, "status": "paused" });
                let goal = self.set_goal(native, change).await?;
                self.lock().events.goal_set(native, goal);
                // A bare objective is echoed, and "start this goal" gets a call
                // of create_goal, which fails.
                let mut message = turn.message.clone();
                message.text = format!(
                    "This thread's goal is already set. Do not call create_goal. Start working on it now: {objective}"
                );
                let input = self.input(&message).await?;
                self.activate_goal(turn, native, input).await
            }
            _ if current.is_none() => answers(Some(NO_GOAL)),
            GoalCommand::Pause => {
                let goal = self.pause(native).await?;
                self.lock().events.goal_set(native, goal);
                answers(None)
            }
            _ => self.activate_goal(turn, native, Vec::new()).await,
        }
    }
}
