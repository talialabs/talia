//! What an agent does once its prompt is answered, for the agents that go on
//! then (`deferFinalizeForBackgroundWork`, `enablePostSettleContinuation` and
//! `subagentsOutlivingPrompt` of `adapter.ts`). The turn is held open while its
//! commands and subagents work and its reply is not over, and what the agent
//! says with no turn to hold it asks for one.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_model::*;
use talia_provider::{AdapterEvent, AwaitTasks, ContinuationDelivery, ContinuationRequest};

use super::emit::Emit;
use super::roster::Roster;
use super::subagents::Subagent;
use super::turn::{Ending, Turn, status_name};
use super::watch::{Silent, Watched};
use super::{Shared, State, native_id};
use crate::flavor::{
    COMMAND_HOLD, ChildrenAtWork, ChildrenQuery, Flavor, Outliving, SharedFlavor, SubagentReport,
    SubagentStatus,
};
use crate::js::{Object, text as text_of};
use crate::model::{CallStatus, ToolCall};
use crate::runtime::Runtime;
use crate::update::{Speaker, Update};

/// `ACP_DEFERRED_FINALIZE_DEBOUNCE`: how long after the last word a turn with
/// nothing left to wait for ends.
const DEBOUNCE: i64 = 3_000;
/// `ACP_OPEN_REPLY_QUIET_LIMIT`: how long a reply that is not over is waited for.
const QUIET: i64 = 120_000;
/// `ACP_SUBAGENT_TRANSCRIPT_POLL_MS`: when working subagents are looked at.
const POLL: [i64; 3] = [1_000, 2_000, 5_000];
/// `ACP_PARKED_SUBAGENT_POLL_MS`
const PARKED_POLL: i64 = 3_000;

/// A running turn's part in this.
#[derive(Debug, Default)]
pub(crate) struct Held {
    /// How the prompt was answered; the turn ends so.
    pub settled: Option<Ending>,
    pub reply_open: bool,
    finalize_at: Option<i64>,
    /// Counts the times the end was put off, so that one that is being decided
    /// can tell.
    armed: u64,
    poll_at: Option<i64>,
    polls: usize,
    /// When something was last heard of the agent.
    pub heard: i64,
    /// The silence of the commands is counted from here.
    quiet_since: i64,
    /// The agent said during the turn that it works, so that its saying it is
    /// idle ends the turn (`workAccepted`).
    pub work_accepted: bool,
    /// A turn the agent asked for, with no prompt, which only that can end.
    pub awaits_idle: bool,
    /// The commands that are no longer waited for; they run on.
    pub given_up: HashSet<String>,
    /// The watch over a silent prompt.
    pub watched: Watched,
}

impl Held {
    /// The silence of the commands is counted from `now`.
    pub fn quiet_since(&mut self, now: i64) {
        self.quiet_since = now;
    }

    /// The agent is given more to say.
    pub fn unsettle(&mut self) {
        self.settled = None;
        self.finalize_at = None;
        self.poll_at = None;
        self.armed += 1;
    }
}

/// Why a turn was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Waker {
    /// The agent said something, or asks something.
    Provider,
    /// The records show a sleeping subagent at work again.
    Worker,
}

struct Waiting {
    runtime: Arc<Runtime>,
    id: Value,
    method: String,
    params: Object,
}

/// The session's part, which lasts beyond a turn.
#[derive(Default)]
pub(super) struct Background {
    /// The subagents that are idle, by session and launching call.
    idle: HashMap<String, IndexMap<String, Subagent>>,
    parked_at: Option<i64>,
    /// What the agent said with no turn to hold it.
    wake: Vec<Object>,
    asked: Option<Waker>,
    generation: u64,
    /// The requests of the agent that wait for that turn.
    waiting: Vec<Waiting>,
    /// Where a turn of this session goes.
    pub route: Option<(ThreadId, ProviderThreadId)>,
    /// The user stopped the work: nothing of it starts a turn, until a turn
    /// does (`stoppedRunQuarantine`).
    pub stopped: bool,
    /// The turns that ended with a command they waited for no more, which
    /// still runs (`detachedUnawaitedTools`). Their rows are kept up.
    pub released: Vec<Turn>,
    /// Which of those commands the thread is said to wait for.
    pub roster: Roster,
}

impl Background {
    /// The subagents that are idle, with their native session and task.
    pub(super) fn idle_subagents(&self) -> impl Iterator<Item = (&str, &str, &Subagent)> {
        self.idle.iter().flat_map(|(session, idle)| {
            idle.iter()
                .map(move |(task, subagent)| (session.as_str(), task.as_str(), subagent))
        })
    }

    /// Keeps what was said with no turn for the one that is asked for.
    pub(super) fn keep(&mut self, params: &Object) {
        self.wake.push(params.clone());
    }

    /// Whether requests of the agent wait for a turn.
    pub(super) fn has_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(super) fn idle_subagent(&mut self, session: &str, task: &str) -> Option<&mut Subagent> {
        self.idle.get_mut(session)?.get_mut(task)
    }
}

/// What an update leaves to be done, with the state unlocked.
pub(super) enum Follow {
    /// The agent's records may say something new of the subagents.
    Look,
    /// A reply ended. The subagents are looked at before the thread is told
    /// what was used.
    ReplyEnded {
        session: String,
        updates: Vec<Update>,
    },
    Wake,
    /// An agent that says its work is idle with a turn open.
    Settle,
}

/// A subagent as it was when its records were asked about.
struct Candidate {
    task: String,
    status: SubagentStatus,
    epoch: u32,
}

#[derive(Default)]
struct Due {
    finalize: Option<(ProviderTurnId, u64)>,
    poll: bool,
    parked: bool,
    silent: Silent,
}

/// `acpPostSettleWakeEvidence`
fn is_output(update: &Update) -> bool {
    match update {
        Update::Text { text, .. } => !talia_prims::js::trim(text).is_empty(),
        Update::Thought { text, .. } => !text.is_empty(),
        Update::ToolCall(_) | Update::Plan { .. } => true,
        _ => says_something(update),
    }
}

/// Whether it is a whole message of the agent with something in it.
pub(super) fn says_something(update: &Update) -> bool {
    matches!(
        update,
        Update::Message { speaker: Speaker::Agent | Speaker::Thought, text, .. }
            if !text.is_empty()
    )
}

/// `acpPostSettleContinuationOfferEvidence`: what asks for a turn. A tool that
/// still runs does not.
fn asks_for_turn(update: &Update, flavor: &dyn Flavor) -> bool {
    match update {
        Update::Text { .. } => is_output(update),
        Update::ToolCall(call) => {
            let status = flavor.normalize_call(*call.clone()).status;
            status.is_some_and(CallStatus::is_terminal)
        }
        _ => false,
    }
}

fn answer_nothing(waiting: &Waiting) {
    let answer = if waiting.method == "session/request_permission" {
        crate::permission::outcome(None)
    } else {
        json!({"action": "cancel"})
    };
    waiting.runtime.respond(waiting.id.clone(), Ok(answer));
}

impl Turn {
    /// `hasDeferredBackgroundWork`: a command or subagent still works.
    fn holds(&self, flavor: &dyn Flavor) -> bool {
        self.running_commands(|call| flavor.outlives_prompt(call)) || self.has_working_subagents()
    }

    /// Whether a call that is still waited for runs and `which` says so.
    pub(super) fn running_commands(&self, which: impl Fn(&ToolCall) -> bool) -> bool {
        self.tools.values().any(|call| {
            status_name(call.status) == "running"
                && !self.held.given_up.contains(&call.id)
                && which(call)
        })
    }
}

impl State {
    /// Whether something is waited for before the turn can end.
    pub(super) fn holds(&self, flavor: &SharedFlavor) -> bool {
        !self.requests.is_empty()
            || !self.background.waiting.is_empty()
            || self.turn.as_ref().is_some_and(|turn| turn.holds(&**flavor))
    }

    /// Puts the end of an answered turn off again (`rearmDeferredFinalize`).
    pub(super) fn rearm(&mut self, flavor: &SharedFlavor, now: i64) {
        let holds = self.holds(flavor);
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if turn.held.settled.is_none() || turn.interrupted {
            return;
        }
        let held = &mut turn.held;
        held.armed += 1;
        let wait = if held.reply_open { QUIET } else { DEBOUNCE };
        held.finalize_at = (!holds).then(|| now + wait);
        self.schedule_poll(now);
    }

    fn schedule_poll(&mut self, now: i64) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        let works = turn.held.settled.is_some() && turn.has_working_subagents();
        let held = &mut turn.held;
        if !works {
            held.poll_at = None;
            held.polls = 0;
        } else if held.poll_at.is_none() {
            held.poll_at = Some(now + POLL[held.polls.min(POLL.len() - 1)]);
        }
    }

    /// The prompt was answered and the turn goes on.
    pub(super) fn hold(
        &mut self,
        flavor: &SharedFlavor,
        pending_reply: bool,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        self.with_turn(out, now, |_, turn, emit| {
            if pending_reply {
                turn.held.reply_open = true;
                if let Some(boundary) = turn.boundary.as_mut() {
                    boundary.resumed();
                }
            } else {
                turn.settle_steers(emit, turn.held.settled == Some(Ending::Completed));
            }
            turn.close_texts(emit);
        });
        let now = now.epoch_millis();
        if let Some(turn) = self.turn.as_mut() {
            turn.held.quiet_since = now;
        }
        self.rearm(flavor, now);
    }

    /// A request of the agent was answered: it goes on with its reply.
    pub(super) fn resumed(&mut self, flavor: &SharedFlavor, now: i64) {
        if !flavor.works_after_prompt() {
            return;
        }
        if let Some(turn) = self.turn.as_mut() {
            turn.held.watched.progress(now);
            if flavor.reply_ends_with_usage() {
                turn.held.reply_open = true;
            }
            if let Some(boundary) = turn.boundary.as_mut() {
                boundary.resumed();
            }
        }
        self.rearm(flavor, now);
    }

    /// The agent said something of the turn's session.
    pub(super) fn heard(&mut self, flavor: &SharedFlavor, updates: &[Update], now: i64) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        turn.held.heard = now;
        let held = &turn.held;
        // A command that only reports on itself does not reopen a reply.
        let progress = |call: &ToolCall| {
            !held.reply_open
                && matches!(call.status, None | Some(CallStatus::InProgress))
                && turn
                    .tools
                    .get(&call.id)
                    .is_some_and(|known| flavor.holds_as_command(known))
        };
        let reopens = updates.iter().any(|update| match update {
            Update::ToolCall(call) => !progress(call),
            update => is_output(update),
        });
        if reopens {
            turn.held.reply_open = true;
        }
    }

    /// Takes in an update that came with no turn. Whether it asks for one.
    pub(super) fn buffer(
        &mut self,
        flavor: &SharedFlavor,
        params: &Object,
        updates: &[Update],
    ) -> Option<bool> {
        if !updates.iter().any(is_output) {
            return None;
        }
        self.background.wake.push(params.clone());
        Some(
            updates
                .iter()
                .any(|update| asks_for_turn(update, &**flavor)),
        )
    }

    /// Keeps the end of a reply with the output it ends.
    pub(super) fn buffer_reply_end(&mut self, params: &Object) {
        if !self.background.wake.is_empty() {
            self.background.wake.push(params.clone());
        }
    }

    /// Holds a request that came with no turn, if this agent asks such things.
    pub(super) fn keep_waiting(
        &mut self,
        flavor: &SharedFlavor,
        session: Option<&str>,
        runtime: &Arc<Runtime>,
        request: (&Value, &str, &Object),
    ) -> bool {
        let open = self.active.as_deref();
        if !(flavor.works_after_prompt() || self.work.follows)
            || self.turn.is_some()
            || self.restart
            || self.background.stopped
            || open.is_none()
            || session.is_some_and(|session| open != Some(session))
        {
            return false;
        }
        let (id, method, params) = request;
        self.background.waiting.push(Waiting {
            runtime: Arc::clone(runtime),
            id: id.clone(),
            method: method.to_owned(),
            params: params.clone(),
        });
        true
    }

    /// Gives up everything that waits on this agent's process. The rows of
    /// commands that were given up end with it: as stopped, unless the caller
    /// has said before how (`end_released`).
    pub(super) fn forget_background(&mut self, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        for waiting in std::mem::take(&mut self.background.waiting) {
            answer_nothing(&waiting);
        }
        self.background.wake.clear();
        self.background.asked = None;
        self.background.generation += 1;
        self.background.parked_at = None;
        self.end_children(SubagentStatus::Interrupted, out, now);
        self.work.forget();
        self.end_released(out, now, "interrupted");
        self.end_carried(out, now);
        self.drop_lists(out, now);
        let idle = std::mem::take(&mut self.background.idle);
        let mut emit = Emit {
            names: &self.names,
            now,
            out,
        };
        for mut subagent in idle.into_values().flat_map(IndexMap::into_values) {
            if subagent.parked {
                subagent.park(&mut emit, false);
            }
        }
    }

    /// Stop: nothing of what was going on may start a turn or join a later
    /// one (`quarantineStoppedRun`). Said before the agent is told, as its
    /// last words can come before its answer to that.
    pub(super) fn quarantine(&mut self, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        if let Some(turn) = &mut self.turn {
            turn.subagents_end = true;
        }
        self.forget_background(out, now);
        self.background.stopped = true;
        self.background.route = None;
    }

    /// The turn waits, or no longer waits, for the commands that run. A call
    /// names no task, so any id stands for all of them. Returns the ids that
    /// changed something.
    fn await_commands(
        &mut self,
        flavor: &SharedFlavor,
        session: &str,
        input: &AwaitTasks,
        now: i64,
    ) -> Vec<String> {
        let Some(turn) = self.turn.as_mut().filter(|turn| turn.session == session) else {
            return Vec::new();
        };
        let running: Vec<String> = turn
            .tools
            .values()
            .filter(|call| status_name(call.status) == "running" && flavor.outlives_prompt(call))
            .map(|call| call.id.clone())
            .filter(|id| input.awaited || !turn.held.given_up.contains(id))
            .collect();
        if running.is_empty() {
            return Vec::new();
        }
        if input.awaited {
            for id in &running {
                turn.held.given_up.remove(id);
            }
        } else {
            turn.held.given_up.extend(running);
            self.rearm(flavor, now);
        }
        let mut matched = Vec::new();
        for id in &input.task_ids {
            if !matched.contains(id) {
                matched.push(id.clone());
            }
        }
        matched
    }

    /// Keeps a turn that ended, for as long as a command it gave up runs.
    pub(super) fn release(&mut self, turn: Turn) {
        if !turn.held.given_up.is_empty() {
            self.background.released.push(turn);
        }
    }

    /// Whether a turn that is over still has a command running.
    pub(super) fn has_released(&self) -> bool {
        !self.background.released.is_empty()
    }

    /// A call that is waited for no more reports on the row of its own turn
    /// (`projectDetachedUnawaitedTool`). Returns what is left of `updates`,
    /// and whether such a call ended.
    pub(super) fn released_update(
        &mut self,
        flavor: &SharedFlavor,
        session: &str,
        updates: Vec<Update>,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) -> (Vec<Update>, bool) {
        let mut rest = Vec::new();
        let mut ended = false;
        for update in updates {
            let owner = match &update {
                Update::ToolCall(call)
                    if !(self.turn.as_ref())
                        .is_some_and(|turn| turn.tools.contains_key(&call.id)) =>
                {
                    self.background.released.iter().position(|turn| {
                        turn.session == session && turn.held.given_up.contains(&call.id)
                    })
                }
                _ => None,
            };
            let (Some(at), Update::ToolCall(call)) = (owner, &update) else {
                rest.push(update);
                continue;
            };
            let mut emit = Emit {
                names: &self.names,
                now,
                out,
            };
            let turn = &mut self.background.released[at];
            let normalize = |call| flavor.normalize_call(call);
            turn.tool(&mut emit, call, None, normalize, |_| None, &mut None);
            let status = turn.tools.get(&call.id).and_then(|known| known.status);
            let runs = matches!(status_name(status), "pending" | "running");
            if !runs {
                ended = true;
                turn.held.given_up.remove(&call.id);
                if turn.held.given_up.is_empty() {
                    self.background.released.remove(at);
                }
            }
            self.heard_of_left(&call.id, status, now.epoch_millis());
        }
        (rest, ended)
    }

    /// The commands that were given up die with their process; nothing else
    /// would end their rows (`endReleasedTools`).
    pub(super) fn end_released(
        &mut self,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
        status: &'static str,
    ) {
        let mut emit = Emit {
            names: &self.names,
            now,
            out,
        };
        for mut turn in std::mem::take(&mut self.background.released) {
            let running: Vec<ToolCall> = turn
                .tools
                .values()
                .filter(|call| turn.held.given_up.contains(&call.id))
                .filter(|call| matches!(status_name(call.status), "pending" | "running"))
                .cloned()
                .collect();
            for call in running {
                turn.tool(
                    &mut emit,
                    &call,
                    Some(status),
                    |call| call,
                    |_| None,
                    &mut None,
                );
            }
        }
    }

    /// Keeps the turn's idle subagents for the turns to come.
    pub(super) fn keep_idle(&mut self, turn: &Turn, now: i64) {
        let idle = self
            .background
            .idle
            .entry(turn.session.clone())
            .or_default();
        for (task, subagent) in &turn.subagents {
            if subagent.status() == SubagentStatus::Idle {
                idle.insert(task.clone(), subagent.clone());
            } else {
                idle.shift_remove(task);
            }
        }
        self.watch_parked_from(now);
    }

    fn watch_parked_from(&mut self, now: i64) {
        let mut idle = self.background.idle.values().flat_map(IndexMap::values);
        if !idle.any(|subagent| subagent.parked) {
            self.background.parked_at = None;
        } else if self.background.parked_at.is_none() {
            self.background.parked_at = Some(now + PARKED_POLL);
        }
    }

    /// Whether the session does something although no turn may show it
    /// (`sessionHasPendingBackgroundWork`).
    pub(super) fn has_background_work(&self) -> bool {
        let turn = self.turn.as_ref();
        turn.is_some_and(|turn| !self.requests.is_empty() || turn.has_working_subagents())
            || !self.background.wake.is_empty()
            || self.background.asked.is_some()
            || self.carried.iter().any(Subagent::is_working)
            || self.runs_left()
            || self.works_on_its_own()
    }

    /// Whether this turn is one the agent asked for, and what it had said.
    pub(super) fn take_wake(&mut self, session: &str) -> (Option<Waker>, Vec<Object>) {
        self.background.roster.taken();
        let mut wake = std::mem::take(&mut self.background.wake);
        wake.retain(|params| text_of(params, "sessionId") == Some(session));
        (self.background.asked.take(), wake)
    }

    /// A turn of the user's starts. What the agent said meanwhile waits for the
    /// turn that was asked for it, if one was.
    pub(super) fn drop_wake(&mut self) {
        if self.background.asked.is_none() || self.background.wake.is_empty() {
            self.background.asked = None;
            self.background.wake.clear();
            self.background.roster.taken();
            // A request that is on its way is not dispatched.
            self.background.generation += 1;
        }
    }

    /// The requests that waited for a turn.
    pub(super) fn take_waiting(&mut self) -> Vec<(Arc<Runtime>, Value, String, Object)> {
        std::mem::take(&mut self.background.waiting)
            .into_iter()
            .map(|it| (it.runtime, it.id, it.method, it.params))
            .collect()
    }

    /// Whether subagents sleep that the turn of `session` has to look at.
    pub(super) fn has_idle(&self, session: &str) -> bool {
        let idle = self.background.idle.get(session);
        idle.is_some_and(|idle| !idle.is_empty())
    }

    fn open_turn(&self, id: &ProviderTurnId) -> Option<&Turn> {
        let turn = self.turn.as_ref();
        turn.filter(|turn| &turn.id == id && !turn.interrupted)
    }

    /// Takes on the subagents the agent's records show and the turn does not.
    fn adopt(
        &mut self,
        id: &ProviderTurnId,
        outliving: Vec<Outliving>,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        if self.open_turn(id).is_none() {
            return;
        }
        self.with_turn(out, now, |state, turn, emit| {
            let known = state.background.idle.get(&turn.session);
            for child in outliving {
                if known.is_some_and(|known| known.contains_key(&child.task))
                    || turn.knows_subagent(&child.task, &child.session)
                {
                    continue;
                }
                let status = if child.parked {
                    SubagentStatus::Idle
                } else {
                    SubagentStatus::Running
                };
                let report = SubagentReport {
                    task: child.task,
                    prompt: child.prompt,
                    title: Some(child.title),
                    model: None,
                    status,
                    session: Some(child.session),
                    result: None,
                };
                turn.subagent_parked(emit, report, child.parked);
            }
            state.keep_idle(turn, emit.now.epoch_millis());
        });
    }

    /// The subagents of `session` whose records may have something to say.
    fn candidates(
        &self,
        id: &ProviderTurnId,
        allow_idle: bool,
    ) -> Option<(Vec<Candidate>, ChildrenQuery)> {
        let turn = self.open_turn(id)?;
        let idle = self.background.idle.get(&turn.session);
        let here = turn.subagents.iter().filter(|(task, subagent)| {
            turn.can_idle(task, subagent.status(), allow_idle)
                || subagent.status() == SubagentStatus::Idle
        });
        let slept = idle
            .into_iter()
            .flatten()
            .filter(|(task, _)| !turn.subagents.contains_key(*task));
        Some(ask_about(&turn.session, here.chain(slept))).filter(|(all, _)| !all.is_empty())
    }

    /// Whether the subagent is still as it was when it was asked about.
    fn stands(&self, id: &ProviderTurnId, candidate: &Candidate) -> bool {
        self.open_turn(id).is_some_and(|turn| {
            let found = turn.subagents.get(&candidate.task).or_else(|| {
                self.background
                    .idle
                    .get(&turn.session)?
                    .get(&candidate.task)
            });
            found.is_some_and(|it| it.status() == candidate.status && it.epoch == candidate.epoch)
        })
    }

    /// The candidates that the report ends, by native session and task.
    fn going_idle(
        &self,
        id: &ProviderTurnId,
        candidates: &[Candidate],
        reported: &ChildrenAtWork,
        allow_idle: bool,
    ) -> Vec<(String, String)> {
        let Some(turn) = self.open_turn(id) else {
            return Vec::new();
        };
        candidates
            .iter()
            .filter(|candidate| {
                turn.can_idle(&candidate.task, candidate.status, allow_idle)
                    && !reported.at_work.contains(&candidate.task)
            })
            .map(|candidate| (turn.session.clone(), candidate.task.clone()))
            .collect()
    }

    /// `applyOutlivingSubagentsReport`
    fn apply(
        &mut self,
        id: &ProviderTurnId,
        candidates: &[Candidate],
        reported: &ChildrenAtWork,
        allow_idle: bool,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        if self.open_turn(id).is_none() {
            return;
        }
        self.with_turn(out, now, |state, turn, emit| {
            let session = turn.session.clone();
            for candidate in candidates {
                let task = &candidate.task;
                let here = turn.subagents.contains_key(task);
                let found = turn
                    .subagents
                    .get(task)
                    .or_else(|| state.background.idle.get(&session)?.get(task));
                let Some(mut subagent) = found
                    .filter(|it| it.status() == candidate.status && it.epoch == candidate.epoch)
                    .cloned()
                else {
                    continue;
                };
                if let Some(workers) = reported.workers.get(task) {
                    subagent.workers = Some(workers.clone());
                }
                let at_work = reported.at_work.contains(task);
                let parked = reported.parked.contains(task);
                let idles = turn.can_idle(task, subagent.status(), allow_idle);
                if !idles && subagent.status() == SubagentStatus::Idle {
                    if at_work {
                        if let Some(idle) = state.background.idle.get_mut(&session) {
                            idle.shift_remove(task);
                        }
                        turn.resume_subagent(emit, subagent);
                        continue;
                    }
                    // Only a recorded kill or stop unparks; records that cannot be
                    // read prove nothing.
                    let next = parked || (subagent.parked && !reported.ended.contains(task));
                    if next != subagent.parked {
                        subagent.park(emit, next);
                    }
                }
                if here {
                    turn.subagents.insert(task.clone(), subagent);
                } else if let Some(idle) = state.background.idle.get_mut(&session) {
                    idle.insert(task.clone(), subagent);
                }
                if idles && !at_work {
                    turn.idle_subagent(emit, task, parked);
                }
            }
            state.keep_idle(turn, emit.now.epoch_millis());
        });
    }

    fn due(
        &mut self,
        shared: &Shared,
        now: i64,
        out: &mut Vec<AdapterEvent>,
        at: Timestamp,
    ) -> Due {
        let flavor = &shared.adapter.flavor;
        let mut due = Due::default();
        self.release_silent(now, out, at);
        if self.background.parked_at.is_some_and(|at| at <= now) {
            self.background.parked_at = None;
            due.parked = true;
        }
        due.silent = self.silent(flavor, now);
        let holds = self.holds(flavor);
        let Some(turn) = self.turn.as_mut() else {
            return due;
        };
        if turn.held.poll_at.is_some_and(|at| at <= now) {
            turn.held.poll_at = None;
            turn.held.polls += 1;
            due.poll = true;
        }
        if turn.held.finalize_at.is_some_and(|at| at <= now) {
            turn.held.finalize_at = None;
            if !holds && !turn.interrupted {
                due.finalize = Some((turn.id.clone(), turn.held.armed));
            }
        }
        if let Some(ending) = turn.held.settled
            && self.command_is_silent(flavor, now)
        {
            self.finish(shared, ending, None, out, at);
        }
        due
    }

    /// `schedulePostSettleHoldExpiry`: a command that has said nothing for long
    /// is no longer waited for, and runs on.
    fn command_is_silent(&mut self, flavor: &SharedFlavor, now: i64) -> bool {
        let asked = !self.requests.is_empty() || !self.background.waiting.is_empty();
        let Some(turn) = self.turn.as_mut() else {
            return false;
        };
        let since = turn.held.quiet_since.max(turn.held.heard);
        if now < since + hold_millis()
            || !turn.running_commands(|call| flavor.holds_as_command(call))
        {
            return false;
        }
        let other = turn.running_commands(|call| {
            flavor.outlives_prompt(call) && !flavor.holds_as_command(call)
        });
        if asked || other || turn.has_working_subagents() || turn.interrupted {
            turn.held.quiet_since = now;
            return false;
        }
        let silent: Vec<String> = turn
            .tools
            .values()
            .filter(|call| status_name(call.status) == "running" && flavor.holds_as_command(call))
            .map(|call| call.id.clone())
            .collect();
        turn.held.given_up.extend(silent.clone());
        self.background.roster.expire(silent);
        true
    }

    /// When the timer has to look again, besides for text.
    pub(super) fn next_background_due(&self, flavor: &SharedFlavor) -> Option<i64> {
        let turn = self.turn.as_ref();
        let held = turn.and_then(|turn| {
            let command = (turn.held.settled.is_some()
                && turn.running_commands(|call| flavor.holds_as_command(call)))
            .then(|| turn.held.quiet_since.max(turn.held.heard) + hold_millis());
            let timeout = flavor.inactivity_timeout();
            let timeout = timeout.map(|it| i64::try_from(it.as_millis()).unwrap_or(i64::MAX));
            let watched = turn.held.watched.due(timeout);
            let watched = watched.filter(|_| !turn.interrupted);
            [turn.held.finalize_at, turn.held.poll_at, command, watched]
                .into_iter()
                .flatten()
                .min()
        });
        let left = self.background.roster.next_release();
        [held, self.background.parked_at, left]
            .into_iter()
            .flatten()
            .min()
    }
}

fn hold_millis() -> i64 {
    i64::try_from(Duration::as_millis(&COMMAND_HOLD)).unwrap_or(i64::MAX)
}

fn ask_about<'a>(
    session: &str,
    subagents: impl Iterator<Item = (&'a String, &'a Subagent)>,
) -> (Vec<Candidate>, ChildrenQuery) {
    let mut candidates = Vec::new();
    let mut query = ChildrenQuery {
        session: session.to_owned(),
        ..ChildrenQuery::default()
    };
    for (task, subagent) in subagents {
        candidates.push(Candidate {
            task: task.clone(),
            status: subagent.status(),
            epoch: subagent.epoch,
        });
        query.tasks.push(task.clone());
        let own = || subagent.session().map(|it| vec![it.to_owned()]);
        if let Some(workers) = subagent.workers.clone().or_else(own) {
            query.sessions.insert(task.clone(), workers);
        }
        if subagent.parked {
            query.parked.push(task.clone());
        }
    }
    (candidates, query)
}

impl Shared {
    /// `awaitBackgroundTasks`
    pub(super) fn await_commands(&self, input: &AwaitTasks) -> Vec<String> {
        let flavor = &self.adapter.flavor;
        let native = native_id(&input.provider_thread);
        let Some(session) = native.filter(|_| flavor.awaits_background_tasks()) else {
            return Vec::new();
        };
        self.update(|state, _, now| {
            state.await_commands(flavor, session, input, now.epoch_millis())
        })
    }

    /// `reconcileOutlivingSubagents`: asks the agent's records which subagents
    /// still work.
    pub(super) async fn reconcile(self: &Arc<Self>, allow_idle: bool) {
        let flavor = &self.adapter.flavor;
        if !flavor.works_after_prompt() {
            return;
        }
        let _one = self.looking.lock().await;
        let open = {
            let state = self.lock();
            let turn = state.turn.as_ref().filter(|turn| !turn.interrupted);
            turn.map(|turn| (turn.id.clone(), turn.session.clone()))
        };
        let Some((id, session)) = open else {
            return;
        };
        let outliving = flavor.outliving_subagents(&session).await;
        self.update(|state, out, now| {
            let held = state.holds(flavor);
            state.adopt(&id, outliving, out, now);
            if held != state.holds(flavor) {
                state.rearm(flavor, now.epoch_millis());
            }
        });
        let asked = self.lock().candidates(&id, allow_idle);
        let Some((candidates, query)) = asked else {
            return;
        };
        let reported = flavor.children_at_work(query).await;
        // What a subagent has said is written before the news that it is over.
        let _draining = self.draining.lock().await;
        let over = self
            .lock()
            .going_idle(&id, &candidates, &reported, allow_idle);
        let mut said = self.last_transcripts(over).await;
        let searched = self.searched();
        self.update(|state, out, now| {
            let held = state.holds(flavor);
            for candidate in &candidates {
                let key = (session.clone(), candidate.task.clone());
                if let Some(read) = said.shift_remove(&key)
                    && state.stands(&id, candidate)
                {
                    state.write_transcript(&key, true, read, &searched, out, now);
                }
                let one = std::slice::from_ref(candidate);
                state.apply(&id, one, &reported, allow_idle, out, now);
            }
            if held != state.holds(flavor) {
                state.rearm(flavor, now.epoch_millis());
            }
        });
    }

    /// A reply ended: what is known of the subagents first, then what was used.
    pub(super) async fn reply_ended(self: Arc<Self>, session: String, updates: Vec<Update>) {
        self.reconcile(true).await;
        self.update(|state, out, now| {
            state.session_state(&session, updates, out, now);
            state.rearm(&self.adapter.flavor, now.epoch_millis());
        });
    }

    /// `watchParkedSubagents`: a sleeping subagent wakes or dies with no word of
    /// the agent.
    async fn watch_parked(self: &Arc<Self>) {
        let flavor = &self.adapter.flavor;
        let sessions: Vec<String> = self.lock().background.idle.keys().cloned().collect();
        for session in sessions {
            let _one = self.looking.lock().await;
            let asked = {
                let state = self.lock();
                let parked = state.background.idle.get(&session).into_iter().flatten();
                let parked = parked.filter(|(_, subagent)| subagent.parked);
                let (candidates, mut query) = ask_about(&session, parked);
                query.parked_only = true;
                query.parked.clear();
                let turn = state.turn.as_ref().map(|turn| turn.id.clone());
                (turn, state.background.generation, candidates, query)
            };
            let (turn, generation, candidates, query) = asked;
            if candidates.is_empty() {
                continue;
            }
            let reported = flavor.children_at_work(query).await;
            if reported.at_work.is_empty() && reported.ended.is_empty() {
                continue;
            }
            let woke = self.update(|state, out, now| {
                if state.restart
                    || state.background.stopped
                    || state.active.as_deref() != Some(&session)
                    || state.background.generation != generation
                    || state.turn.as_ref().map(|turn| &turn.id) != turn.as_ref()
                {
                    return false;
                }
                if let Some(id) = &turn {
                    if state
                        .turn
                        .as_ref()
                        .is_some_and(|turn| turn.session == session)
                    {
                        state.apply(id, &candidates, &reported, false, out, now);
                        state.rearm(flavor, now.epoch_millis());
                    }
                    return false;
                }
                let mut emit = Emit {
                    names: &state.names,
                    now,
                    out,
                };
                let mut woke = false;
                let idle = state.background.idle.get_mut(&session);
                for candidate in &candidates {
                    let task = &candidate.task;
                    let Some(subagent) = idle.as_ref().and_then(|idle| idle.get(task)) else {
                        continue;
                    };
                    if !subagent.parked || subagent.epoch != candidate.epoch {
                        continue;
                    }
                    if reported.at_work.contains(task) && !reported.ended.contains(task) {
                        woke = true;
                    }
                }
                if let Some(idle) = idle {
                    for task in &reported.ended {
                        if let Some(subagent) = idle.get_mut(task).filter(|it| it.parked) {
                            subagent.park(&mut emit, false);
                        }
                    }
                }
                woke
            });
            if woke {
                self.offer(Waker::Worker);
            }
        }
        self.update(|state, _, now| state.watch_parked_from(now.epoch_millis()));
    }

    /// `offerContinuationRun`: asks for a turn of the agent's own.
    pub(super) fn offer(self: &Arc<Self>, waker: Waker) {
        let request = self.update(|state, _, _| {
            let background = &mut state.background;
            if background.stopped {
                return None;
            }
            if background.asked.is_some() {
                background.roster.claim(true);
                return None;
            }
            if state.restart || self.ended.is_cancelled() {
                return None;
            }
            let (thread_id, provider_thread_id) = state.background.route.clone()?;
            state.background.asked = Some(waker);
            state.background.generation += 1;
            state.background.roster.claim(false);
            Some((thread_id, provider_thread_id, state.background.generation))
        });
        let Some((thread_id, provider_thread_id, generation)) = request else {
            return;
        };
        let shared = Arc::downgrade(self);
        let asking = shared.clone();
        self.adapter.host.continuations.offer(ContinuationRequest {
            delivery: ContinuationDelivery::Buffered,
            thread_id,
            provider_thread_id,
            driver: self.adapter.driver.clone(),
            detail: None,
            notification: None,
            current: Arc::new(move || {
                asking.upgrade().is_some_and(|shared| {
                    let state = shared.lock();
                    let background = &state.background;
                    background.generation == generation
                        && background.asked.is_some()
                        && !background.stopped
                })
            }),
            retire: Arc::new(move || {
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                shared.update(|state, out, now| {
                    let background = &mut state.background;
                    if background.generation != generation || background.asked.is_none() {
                        return;
                    }
                    // Only the request is over: what the agent said and asked
                    // stays for the next one (`clearOwner`).
                    background.asked = None;
                    state.unlist_claimed(out, now);
                });
            }),
        });
    }

    /// Does what has come due of the above.
    pub(super) async fn tick(self: &Arc<Self>) {
        let now = self.adapter.host.env.clock.now_millis();
        let due = self.update(|state, out, at| {
            state.with_turn(out, at, |_, turn, emit| turn.flush_texts(emit));
            state.due(self, now, out, at)
        });
        if due.poll {
            self.reconcile(true).await;
            self.update(|state, _, now| state.schedule_poll(now.epoch_millis()));
        }
        if due.parked {
            self.watch_parked().await;
        }
        self.read_transcripts().await;
        if let Some((id, sequence)) = due.silent.inactive {
            self.retire_inactive(&id, sequence).await;
        }
        if let Some((id, sequence, activity)) = due.silent.unsettled {
            self.retire_unsettled(&id, sequence, activity).await;
        }
        if let Some((id, armed)) = due.finalize {
            self.finalize_held(&id, armed).await;
        }
    }

    /// The quiet time of an answered turn is over.
    async fn finalize_held(self: &Arc<Self>, id: &ProviderTurnId, armed: u64) {
        let flavor = &self.adapter.flavor;
        let asked = {
            let state = self.lock();
            let turn = state.open_turn(id);
            turn.map(|turn| (turn.session.clone(), turn.held.reply_open))
        };
        let Some((session, reply_open)) = asked else {
            return;
        };
        let pending = !reply_open && flavor.has_pending_reply(&session).await;
        self.note_model(id).await;
        self.update(|state, out, now| {
            let holds = state.holds(flavor);
            let Some(turn) = state.turn.as_mut() else {
                return;
            };
            if &turn.id != id || turn.interrupted || turn.held.armed != armed || holds {
                return;
            }
            let ending = turn.held.settled.unwrap_or(Ending::Completed);
            if pending {
                turn.held.reply_open = true;
                if let Some(boundary) = turn.boundary.as_mut() {
                    boundary.resumed();
                }
                state.rearm(flavor, now.epoch_millis());
            } else {
                state.finish(self, ending, None, out, now);
            }
        });
    }

    /// The process is gone with the turn's prompt answered: nothing else would
    /// fail it (`handleRuntimeTerminationAtGeneration`).
    pub(super) fn fails_held(state: &mut State, flavor: &SharedFlavor) -> bool {
        // Such a turn may have no prompt that would fail with the process.
        if state.work.follows && state.turn.is_some() {
            return true;
        }
        let holds = state.holds(flavor);
        let waits = |turn: &Turn| turn.held.awaits_idle && !turn.interrupted;
        if state.turn.as_ref().is_some_and(waits) {
            return true;
        }
        flavor.works_after_prompt()
            && state.turn.as_ref().is_some_and(|turn| {
                let cancelled = turn.held.settled == Some(Ending::Cancelled) && !turn.interrupted;
                turn.held.settled.is_some() && (cancelled || holds || turn.held.reply_open)
            })
    }
}
