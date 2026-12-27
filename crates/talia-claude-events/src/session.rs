//! The state of one adapter session and the calls of the process side.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use talia_claude_cli::Message;
use talia_contracts::OrchestrationV2ProviderGoalStatus;
use talia_contracts::OrchestrationV2ProviderThreadStatus as ThreadStatus;
use talia_contracts::{
    OrchestrationV2ProviderThreadNativeMetadataClaudeAttachmentBudget, TrimmedNonEmptyString,
};
use talia_model::*;
use talia_provider::{AdapterEvent, SteerStatus};

use crate::api::*;
use crate::background::{Background, task_id, typed};
use crate::failure;
use crate::frames;
use crate::items::{Common, Status, Weak, driver, item, native_ref, non_blank};
use crate::subagents::Subagents;
use crate::text::Coalescer;
use crate::tools::ToolCall;
use crate::turn::{Frame, TurnState, adopt_native_thread, is_continuation};
use crate::usage::{self, Ledger};

pub(crate) type Goal = talia_contracts::OrchestrationV2ProviderGoal;

/// How the CLI tells which prompt a line answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EchoMode {
    Unknown,
    /// It confirmed the prompt's uuid, but no line named it yet.
    Acknowledged,
    /// The first line of an answer names it.
    Early,
    ResultOnly,
}

pub(crate) struct Process {
    pub id: ProcessId,
    pub native_thread_id: String,
    pub resumed: bool,
    pub requested_permission_mode: PermissionMode,
    /// What the first `init` said; the CLI can fall back from what was asked.
    pub opened_permission_mode: PermissionMode,
    pub received_init: bool,
    pub check_mcp: bool,
    pub cli_version: Option<String>,
    pub stopping: bool,
    pub echo: EchoMode,
    pub ledger: Option<Ledger>,
    /// Its last turn, running or not.
    pub last_turn: Option<ProviderTurnId>,
    /// Subagents that ran before it was opened, by task id.
    pub earlier_subagents: HashSet<String>,
    /// Subagents it still ran when another process took its place.
    pub handed_off: HashSet<String>,
}

impl Process {
    /// Nothing was written that could be resumed.
    pub fn left_no_session(&self) -> bool {
        !self.resumed && !self.received_init
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Budget {
    used: (u64, u64),
    compacting: Option<(u64, u64)>,
}

/// What upstream keeps for the whole adapter, so that it outlives a session,
/// which closes when its thread is idle. Every session of one adapter gets a
/// clone of the same one.
#[derive(Clone, Default)]
pub struct Memory(Arc<Mutex<Remembered>>);

#[derive(Default)]
struct Remembered {
    /// Claude Code's counts per model, by native thread.
    ledgers: HashMap<String, Ledger>,
    windows: HashMap<String, u64>,
    announced_auto: IndexSet<String>,
    announced_bypass: IndexSet<ThreadId>,
}

impl Memory {
    fn lock(&self) -> MutexGuard<'_, Remembered> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One adapter session as a state machine. See the crate's description for who
/// calls what.
pub struct ClaudeEvents {
    pub(crate) config: Config,
    pub(crate) out: Step,
    pub(crate) now: Timestamp,
    processes: u64,
    pub(crate) process: Option<Process>,
    /// Processes that were replaced or given up and have not exited.
    old_processes: Vec<Process>,
    pub(crate) active: Option<Box<TurnState>>,
    /// The last turn of each native thread, once it ended, and whether it
    /// completed: late lines of its subagents belong to it.
    ended: HashMap<String, (Box<TurnState>, bool)>,
    startup_phase: Option<String>,
    threads: HashMap<String, ProviderThread>,
    pub(crate) goals: HashMap<String, Option<Goal>>,
    titles: HashMap<String, Option<String>>,
    budgets: HashMap<String, Budget>,
    delivered: HashMap<String, IndexMap<String, String>>,
    /// Old native thread ids and what they became.
    moved: HashMap<String, String>,
    pub(crate) overage_included: Option<String>,
    pub(crate) reasoning: Coalescer,
    pub(crate) text: Coalescer,
    pub(crate) subagents: Subagents,
    pub(crate) subagent_calls: IndexMap<String, ToolCall>,
    /// The apps captured for calls whose results are not settled yet.
    pub(crate) apps: HashMap<String, Value>,
    pub(crate) latest_plans: HashMap<(ThreadId, bool), Plan>,
    pub(crate) task_lists: HashMap<String, Option<Vec<ListedTask>>>,
    pub(crate) held_plans: HashMap<String, String>,
    pub(crate) background: Background,
    /// The token of the next [`Action::OfferWake`].
    pub(crate) next_wake: u64,
    /// The line in hand starts a turn that Claude's own wakeup may have caused.
    pub(crate) scheduled_start: bool,
}

/// Keeps a set of announcements from growing for ever.
fn announce<T: std::hash::Hash + Eq>(known: &mut IndexSet<T>, new: T) -> bool {
    let first = known.insert(new);
    if known.len() > 1000 {
        known.shift_remove_index(0);
    }
    first
}

fn move_key<V>(map: &mut HashMap<String, V>, from: &str, to: &str) {
    if let Some(value) = map.remove(from) {
        map.insert(to.to_owned(), value);
    }
}

impl ClaudeEvents {
    pub fn new(config: Config) -> Self {
        Self {
            now: config.session.created_at,
            config,
            out: Step::default(),
            processes: 0,
            process: None,
            old_processes: Vec::new(),
            active: None,
            ended: HashMap::new(),
            startup_phase: None,
            threads: HashMap::new(),
            goals: HashMap::new(),
            titles: HashMap::new(),
            budgets: HashMap::new(),
            delivered: HashMap::new(),
            moved: HashMap::new(),
            overage_included: None,
            reasoning: Coalescer::default(),
            text: Coalescer::default(),
            subagents: Subagents::default(),
            subagent_calls: IndexMap::new(),
            apps: HashMap::new(),
            latest_plans: HashMap::new(),
            task_lists: HashMap::new(),
            held_plans: HashMap::new(),
            background: Background::default(),
            next_wake: 1,
            scheduled_start: false,
        }
    }

    // ---- The process ----

    /// What the session shows while a CLI starts (`startupPhase`), such as
    /// `launch`; `None` when that step is over.
    pub fn startup_phase(&mut self, phase: Option<&str>, now: Timestamp) -> Step {
        self.now = now;
        self.report_phase(phase);
        self.take()
    }

    /// The `startupPhase` of the session as a client should see it now, also
    /// before the first step was reported.
    pub fn shown_startup_phase(&self) -> Option<TrimmedNonEmptyString> {
        let launch = self.next_turn_launches().then_some("launch");
        self.startup_phase.as_deref().or(launch).and_then(non_blank)
    }

    /// A CLI was started, before its first line is read. It takes the place of
    /// the one before, whose background work ends with it.
    pub fn process_opened(&mut self, opened: OpenedProcess, now: Timestamp) -> (ProcessId, Step) {
        self.now = now;
        self.processes += 1;
        let id = ProcessId(self.processes);
        let running: HashSet<String> = self.subagents.running().map(str::to_owned).collect();
        if let Some(mut replaced) = self.process.take() {
            replaced.handed_off = running
                .difference(&replaced.earlier_subagents)
                .cloned()
                .collect();
            if replaced.native_thread_id != opened.native_thread_id {
                let native = &replaced.native_thread_id;
                self.clear_wake(native);
                self.reset_background(native, Some(ThreadStatus::Idle), false);
            }
            self.old_processes.push(replaced);
        }
        // The CLI does not say at its start that nothing runs.
        let native = &opened.native_thread_id;
        self.reset_background(native, Some(ThreadStatus::Active), false);
        self.process = Some(Process {
            id,
            ledger: if opened.resumed {
                self.config
                    .memory
                    .lock()
                    .ledgers
                    .get(&opened.native_thread_id)
                    .cloned()
            } else {
                Some(Ledger::new())
            },
            native_thread_id: opened.native_thread_id,
            resumed: opened.resumed,
            requested_permission_mode: opened.permission_mode.clone(),
            opened_permission_mode: opened.permission_mode,
            received_init: false,
            check_mcp: false,
            cli_version: None,
            stopping: false,
            echo: EchoMode::Unknown,
            last_turn: None,
            earlier_subagents: running,
            handed_off: HashSet::new(),
        });
        (id, self.take())
    }

    /// The process side is closing this CLI on purpose: its exit is not a
    /// failure.
    pub fn stopping(&mut self, process: ProcessId) {
        let old = self.old_processes.iter_mut();
        if let Some(process) = self.process.iter_mut().chain(old).find(|p| p.id == process) {
            process.stopping = true;
        }
    }

    /// The CLI is gone and all its lines were delivered. Ends the turn that ran
    /// on it, and its subagents.
    pub fn process_exited(
        &mut self,
        process: ProcessId,
        exit: ProcessExit,
        now: Timestamp,
    ) -> Step {
        self.now = now;
        if let Some(at) = self.old_processes.iter().position(|p| p.id == process) {
            let old = self.old_processes.remove(at);
            self.end_subagents_of_replaced(&old);
            return self.take();
        }
        if !self.process.as_ref().is_some_and(|p| p.id == process) {
            return self.take();
        }
        let mut turn = self.active.take();
        if turn.as_ref().is_some_and(|turn| !turn.held.is_empty()) {
            self.release_held_frames(&mut turn);
        }
        if let Some(closed) = self.process.take_if(|p| p.id == process) {
            self.end_closed_process(closed, &mut turn, exit.failure);
        }
        self.put_back(turn);
        self.take()
    }

    /// The live process.
    /// Servers were still starting when they were asked about: the next result
    /// asks again.
    pub fn check_mcp_again(&mut self, process: ProcessId) {
        if let Some(live) = self.process.as_mut().filter(|live| live.id == process) {
            live.check_mcp = true;
        }
    }

    pub fn live_process(&self) -> Option<ProcessId> {
        self.process.as_ref().map(|process| process.id)
    }

    /// The CLI's version, from its first `init`.
    pub fn cli_version(&self) -> Option<&str> {
        self.process.as_ref()?.cli_version.as_deref()
    }

    /// The mode the live process was opened with, as its first `init` said.
    pub fn opened_permission_mode(&self) -> Option<&str> {
        self.process
            .as_ref()
            .map(|process| process.opened_permission_mode.as_str())
    }

    /// The session id a native thread goes by now: `/clear` and a retry of the
    /// start change it.
    pub fn native_thread_id<'a>(&'a self, known: &'a str) -> &'a str {
        self.moved.get(known).map_or(known, String::as_str)
    }

    // ---- Turns ----

    /// The id every turn of this driver has.
    pub fn turn_id(attempt: &RunAttemptId) -> ProviderTurnId {
        derive::provider_turn(&driver(), &format!("turn:{attempt}"))
    }

    /// Attaches a turn to the live process. Call it before the prompt is
    /// written: the CLI can answer at once.
    /// A turn that resumes a stopped one can end here, with lines that waited:
    /// then [`Self::active_turn`] is `None` and there is no prompt to write.
    pub fn start_turn(&mut self, turn: Turn, now: Timestamp) -> Result<Step, TurnError> {
        if let Some(active) = &self.active {
            return Err(TurnError::PreviousTurnActive(active.id.clone()));
        }
        let Some(process) = self.process.as_mut().filter(|process| !process.stopping) else {
            return Err(TurnError::ProcessEnded);
        };
        self.now = now;
        let id = Self::turn_id(&turn.input.attempt_id);
        process.last_turn = Some(id.clone());
        let (process_id, native) = (process.id, process.native_thread_id.clone());
        let known = turn
            .input
            .provider_thread
            .native_thread_ref
            .as_ref()
            .and_then(|native| native.native_id.as_ref())
            .map(|native| native.as_str().to_owned());
        let mut thread = turn.input.provider_thread.clone();
        self.work(&native)
            .wakes
            .set_route(turn.input.thread_id.clone(), thread.id.clone());
        // The thread of a queued turn can be older than the end of a task.
        for task in typed(self.owed(&native)) {
            let known = &mut thread.pending_background_tasks;
            if !known.iter().any(|known| task_id(known) == task_id(&task)) {
                let mut tasks = known.to_vec();
                tasks.push(task);
                *known = tasks.into();
            }
        }
        let renewed = self.renew_marks(&native, &mut thread);
        self.remember_thread(thread);
        self.recall_metadata(&native, &turn.input.provider_thread);
        let mut state = Box::new(TurnState::new(
            turn,
            id,
            String::new(),
            native.clone(),
            process_id,
            now,
        ));
        state.native_turn_id = format!("turn:{}", state.input().attempt_id);
        if known.as_deref() != Some(&native) {
            state.adopt_native_thread(&native);
        }
        if state.turn.bypass_downgraded
            && !is_continuation(state.input())
            && announce(
                &mut self.config.memory.lock().announced_bypass,
                state.input().thread_id.clone(),
            )
        {
            let native_item = format!("bypass-policy-downgrade:{}", state.id);
            self.notice(
                &mut state,
                &native_item,
                "T3 could not confirm Claude bypass permissions here, so Full access is running with approval checks.",
            );
        }
        self.announce_auto_fallback(&mut state);
        self.emit(AdapterEvent::TurnUpdated {
            thread: None,
            turn: Box::new(state.record(Status::Running, None)),
            retained_requests: None,
        });
        let prompted = state.turn.prompt_uuid.is_some();
        let mut active = Some(state);
        if !prompted || active.as_ref().is_some_and(|turn| turn.input().resume) {
            self.drain_wake(&mut active);
        }
        if prompted && active.as_ref().is_some_and(|turn| !turn.ended) {
            self.work(&native).wakes.start_user_turn();
        }
        self.put_back(active);
        if !prompted || renewed {
            // As after a prompt, though this one weighs nothing. And the run
            // wrote its older copy of the thread.
            self.publish_thread(&native);
        }
        Ok(self.take())
    }

    /// The running turn, and what it was started with.
    pub fn active_turn(&self) -> Option<(&ProviderTurnId, &Turn)> {
        self.active.as_ref().map(|turn| (&turn.id, &turn.turn))
    }

    /// The user stopped the turn. Call it before the CLI is interrupted: how
    /// the turn ends depends on it. The turn ends with the CLI's result or with
    /// [`Self::process_exited`].
    pub fn interrupt(&mut self, turn: &ProviderTurnId) -> Result<(), TurnError> {
        match &mut self.active {
            Some(active) if active.id == *turn => {
                active.interrupted = true;
                Ok(())
            }
            _ => Err(TurnError::NotActive(turn.clone())),
        }
    }

    /// Registers a steer. Call it before the prompt is written: Claude can take
    /// it and end the turn before the write returns.
    pub fn steer(&mut self, steer: Steer, now: Timestamp) -> Result<Step, TurnError> {
        self.now = now;
        let Some(turn) = self
            .active
            .as_mut()
            .filter(|turn| turn.id == steer.turn && !turn.steers_closed)
        else {
            return Err(TurnError::EndedBeforeSteer(steer.turn));
        };
        turn.steered = true;
        turn.steer_uuids.insert(steer.prompt_uuid.clone());
        let status = steer_event(turn, &steer.message_id, SteerStatus::Pending, false);
        turn.pending_steers.insert(steer.prompt_uuid.clone(), steer);
        self.emit(status);
        Ok(self.take())
    }

    /// The steer was written to the CLI: what it carries counts from here on.
    pub fn steer_sent(&mut self, prompt_uuid: &str, now: Timestamp) -> Step {
        self.now = now;
        let Some(turn) = &mut self.active else {
            return Step::default();
        };
        let native = turn.native_thread_id.clone();
        if let Some(steer) = turn.pending_steers.get(prompt_uuid) {
            let (bytes, pages) = steer.attachments;
            let used = &mut self.budgets.entry(native.clone()).or_default().used;
            *used = (used.0 + bytes, used.1 + pages);
            if let Some(notes) = steer.app_context.clone() {
                let before = turn.app_context.replace(notes);
                turn.notes_before_steer
                    .insert(prompt_uuid.to_owned(), before);
            }
        }
        self.publish_thread(&native);
        self.take()
    }

    /// Claude dropped a steer unread: the next turn carries its files and notes.
    pub(crate) fn forget_steer(&mut self, turn: &mut TurnState, steer: &Steer) {
        if let Some(before) = turn.notes_before_steer.remove(&steer.prompt_uuid)
            && turn.app_context == steer.app_context
        {
            turn.app_context = before;
        }
        let native = turn.native_thread_id.clone();
        let used = &mut self.budgets.entry(native.clone()).or_default().used;
        used.0 = used.0.saturating_sub(steer.attachments.0);
        used.1 = used.1.saturating_sub(steer.attachments.1);
        // The caller holds the turn, so it is not in `self.active` now.
        self.publish_thread_of(&native, true);
    }

    /// The notes this turn's prompt and steers carried, if any did.
    pub fn app_context_of_turn(&self) -> Option<&IndexMap<String, String>> {
        self.active.as_ref()?.app_context.as_ref()
    }

    /// The steer could not be written to the CLI.
    pub fn steer_failed(&mut self, prompt_uuid: &str, now: Timestamp) -> Step {
        self.now = now;
        let steer = self
            .active
            .as_mut()
            .and_then(|turn| turn.pending_steers.shift_remove(prompt_uuid));
        if let (Some(turn), Some(steer)) = (&self.active, steer) {
            let native = turn.native_thread_id.clone();
            // Nobody read it; a person's steer shows the failure instead.
            let status = if steer.requeued_if_unread {
                SteerStatus::Cancelled
            } else {
                SteerStatus::Completed
            };
            let event = steer_event(turn, &steer.message_id, status, false);
            self.emit(event);
            self.publish_thread(&native);
        }
        self.take()
    }

    /// Notes of MCP apps that the prompt, or a steer, carried. They count as
    /// delivered when the turn completes.
    pub fn app_context_offered(&mut self, digests: IndexMap<String, String>) {
        if let Some(turn) = &mut self.active {
            turn.app_context = Some(digests);
        }
    }

    /// The conversation goes back to an earlier turn, which may not have the
    /// notes: they are offered again.
    pub fn app_context_forgotten(&mut self, native_thread_id: &str) {
        let native = self.native_thread_id(native_thread_id).to_owned();
        self.delivered.insert(native, IndexMap::new());
    }

    /// Which notes this conversation already has, by key.
    pub fn app_context_delivered(
        &self,
        native_thread_id: &str,
    ) -> Option<&IndexMap<String, String>> {
        self.delivered.get(native_thread_id)
    }

    /// The session's title was set in the CLI; `None` when that failed, so the
    /// next turn tries again. The next update of the thread carries it.
    pub fn title_applied(&mut self, native_thread_id: &str, title: Option<&str>) {
        let native = self.native_thread_id(native_thread_id).to_owned();
        self.titles.insert(native.clone(), title.map(str::to_owned));
        if let Some(thread) = self.threads.get(&native).cloned() {
            self.remember_thread(thread);
        }
    }

    /// The title the CLI knows for this session.
    pub fn applied_title(&self, native_thread_id: &str) -> Option<&str> {
        self.titles.get(native_thread_id)?.as_deref()
    }

    /// Bytes and PDF pages of the attachments the conversation holds.
    pub fn attachments_used(&self, native_thread_id: &str) -> (u64, u64) {
        self.budgets
            .get(native_thread_id)
            .map_or((0, 0), |budget| budget.used)
    }

    /// Sets [`Self::attachments_used`] after a prompt was accepted.
    pub fn set_attachments_used(
        &mut self,
        native_thread_id: &str,
        bytes: u64,
        pages: u64,
        now: Timestamp,
    ) -> Step {
        self.now = now;
        let native = self.native_thread_id(native_thread_id).to_owned();
        self.budgets.entry(native.clone()).or_default().used = (bytes, pages);
        self.publish_thread(&native);
        self.take()
    }

    /// A turn that did not get as far as [`Self::start_turn`] shows its thread
    /// too, like the ones that do.
    pub fn start_failed(&mut self, thread: &ProviderThread, now: Timestamp) -> Step {
        let known = thread.native_thread_ref.as_ref();
        let Some(native) = known.and_then(|native| native.native_id.as_ref()) else {
            return Step::default();
        };
        self.now = now;
        let native = self.native_thread_id(native.as_str()).to_owned();
        self.remember_thread(thread.clone());
        self.recall_metadata(&native, thread);
        self.publish_thread(&native);
        self.take()
    }

    /// The model the account's extra weekly limit is for, for its notice.
    pub fn set_overage_included(&mut self, model: Option<String>) {
        self.overage_included = model;
    }

    // ---- Lines and time ----

    /// One line of the CLI.
    pub fn message(&mut self, process: ProcessId, message: &Message, now: Timestamp) -> Step {
        self.run_timers(now);
        // A suggestion belongs to no turn; [`Self::prompt_suggestion`] offers it.
        if matches!(
            message.body,
            talia_claude_cli::message::Body::PromptSuggestion(_)
        ) {
            return self.take();
        }
        let mut turn = self.active.take();
        if let Some(frame) = self.arrived(process, message, &mut turn) {
            let init = frames::is_system(message, "init");
            self.receive(&mut turn, frame);
            if init && let Some(turn) = turn.as_mut().filter(|turn| !turn.ended) {
                self.announce_auto_fallback(turn);
            }
        }
        self.put_back(turn);
        self.take()
    }

    /// When [`Self::tick`] has something to do, if nothing else happens first.
    /// Ask again after every call.
    pub fn next_wakeup(&self) -> Option<Timestamp> {
        let turn = self
            .active
            .as_deref()
            .filter(|turn| turn.budget_failure.is_none());
        let after = |at: Timestamp| at.epoch_millis() + failure::RETRY_BUDGET_MS;
        [
            self.reasoning.due(),
            self.text.due(),
            turn.and_then(|turn| turn.unanswered_since).map(after),
            turn.and_then(|turn| turn.retry.as_ref())
                .map(|retry| after(retry.last_attempt_at)),
            turn.and_then(|turn| turn.wake_deadline)
                .map(Timestamp::epoch_millis),
            self.subagents.workflows.due(),
            self.subagents.follows.due(),
        ]
        .into_iter()
        .flatten()
        .min()
        .and_then(Timestamp::from_epoch_millis)
    }

    /// Streamed text that waited to be sent, and turns the CLI left without an
    /// answer.
    pub fn tick(&mut self, now: Timestamp) -> Step {
        self.run_timers(now);
        self.take()
    }

    fn run_timers(&mut self, now: Timestamp) {
        self.now = now;
        let is_due = |due: Option<i64>| due.is_some_and(|due| due <= now.epoch_millis());
        let mut turn = self.active.take();
        if let Some(turn) = &mut turn {
            let text_first = self.text.due() < self.reasoning.due();
            for text in [text_first, !text_first] {
                if text && is_due(self.text.due()) {
                    let updates = self.text.flush();
                    self.send_text(turn, updates);
                } else if !text && is_due(self.reasoning.due()) {
                    let updates = self.reasoning.flush();
                    self.send_reasoning(turn, updates);
                }
            }
            self.fail_if_silent(turn);
            self.end_if_never_opened(turn);
        } else {
            // Text of a turn that ended was sent with its end.
            if is_due(self.text.due()) {
                self.text.flush();
            }
            if is_due(self.reasoning.due()) {
                self.reasoning.flush();
            }
        }
        self.run_follow_timers(&mut turn);
        self.put_back(turn);
        self.run_workflow_timers();
    }

    // ---- For `canUseTool`, which the process side answers ----

    /// Whether root output waits for Claude to acknowledge the prompt. A
    /// question to the user has to let it out first: see
    /// [`Self::release_held`].
    pub fn holds_output(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|turn| !turn.held.is_empty())
    }

    /// Lets the held output out (`releaseHeldRootFrames`).
    pub fn release_held(&mut self, now: Timestamp) -> Step {
        self.now = now;
        let mut turn = self.active.take();
        self.release_held_frames(&mut turn);
        self.put_back(turn);
        self.take()
    }

    /// Claude asks whether it may use a tool. Shows the call, unless its
    /// `tool_use` block already did. While output is held it does nothing:
    /// [`Self::release_held`], then call it again.
    pub fn tool_requested(
        &mut self,
        tool_use_id: &str,
        name: &str,
        input: &Value,
        now: Timestamp,
    ) -> Step {
        self.now = now;
        let mut turn = self.active.take();
        if let Some(turn) = &mut turn {
            if name == "Agent" {
                self.remember_launch(turn, tool_use_id, input, None);
            } else if turn.held.is_empty() {
                self.ensure_tool_call(turn, tool_use_id, name, input, None, None, false);
            }
        }
        self.put_back(turn);
        self.take()
    }

    /// The input of `ExitPlanMode`: shows the plan, or keeps it until the held
    /// call is let out.
    pub fn plan_proposed(&mut self, tool_use_id: &str, input: &Value, now: Timestamp) -> Step {
        self.now = now;
        let mut turn = self.active.take();
        if let (Some(turn), Some(markdown)) = (&mut turn, crate::plans::proposed_plan(input)) {
            if self.held_tool_uses(turn).contains(tool_use_id) {
                self.held_plans.insert(tool_use_id.to_owned(), markdown);
            } else {
                self.show_proposed_plan(turn, tool_use_id, markdown);
            }
        }
        self.put_back(turn);
        self.take()
    }

    /// Tells the person something at the start of a turn. `key` names the
    /// notice within the turn. Without a turn nobody is told.
    pub fn tell(&mut self, key: &str, text: &str, now: Timestamp) -> Step {
        self.now = now;
        let mut turn = self.active.take();
        if let Some(turn) = &mut turn {
            let native_item = format!("{key}:{}", turn.id);
            self.notice(turn, &native_item, text);
        }
        self.put_back(turn);
        self.take()
    }

    /// The ordinal of an item of the running turn, new or known
    /// (`resolveItemOrdinal`). `None` without a turn.
    pub fn item_ordinal(&mut self, native_item_id: &str) -> Option<u64> {
        self.active
            .as_mut()
            .map(|turn| turn.ordinal(native_item_id))
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    // ---- Inside ----

    pub(crate) fn take(&mut self) -> Step {
        std::mem::take(&mut self.out)
    }

    pub(crate) fn act(&mut self, action: Action) {
        self.out.actions.push(action);
    }

    pub(crate) fn emit(&mut self, event: AdapterEvent) {
        self.out.events.push(event);
    }

    pub(crate) fn emit_item(&mut self, item: TurnItem) {
        self.emit(AdapterEvent::TurnItemUpdated {
            item: Box::new(item),
            rate_limited: None,
            retry_model: None,
            session_scoped: false,
        });
    }

    /// Sends a thread with what this session knows of it
    /// (`withAdapterNativeMetadata`).
    pub(crate) fn emit_thread(&mut self, mut thread: ProviderThread, background: Option<bool>) {
        let native = native_id(&thread).unwrap_or_default().to_owned();
        if let Some(moved) = self.moved.get(&native) {
            adopt_native_thread(&mut thread, moved);
        }
        self.add_metadata(&mut thread);
        self.emit(AdapterEvent::ThreadUpdated {
            thread: Box::new(thread),
            pending_background_work: background,
            session_scoped: false,
            retained_native_turn_ids: None,
        });
    }

    fn add_metadata(&self, thread: &mut ProviderThread) {
        let native = native_id(thread).unwrap_or_default().to_owned();
        let budget = self.budgets.get(&native);
        let title = self.titles.get(&native);
        let delivered = self.delivered.get(&native);
        let recorded_title = thread
            .native_metadata
            .as_ref()
            .is_some_and(|metadata| metadata.title.is_some());
        if budget.is_none() && title.is_none() && !recorded_title && delivered.is_none() {
            return;
        }
        let mut metadata = thread.native_metadata.take().unwrap_or_else(empty_metadata);
        if let Some(delivered) = delivered {
            metadata.claude_delivered_app_context =
                (!delivered.is_empty()).then(|| Some(delivered.clone()));
        }
        if let Some(budget) = budget {
            metadata.claude_attachment_budget = Some(Some(
                OrchestrationV2ProviderThreadNativeMetadataClaudeAttachmentBudget {
                    bytes_used: budget.used.0,
                    pages_used: budget.used.1,
                },
            ));
        }
        if title.is_some() || recorded_title {
            metadata.title = Some(title.cloned().flatten().and_then(|title| non_blank(&title)));
        }
        thread.native_metadata = Some(metadata).into();
    }

    pub(crate) fn remember_thread(&mut self, mut thread: ProviderThread) {
        if let Some(native) = native_id(&thread).map(str::to_owned) {
            self.add_metadata(&mut thread);
            self.threads.insert(native, thread);
        }
    }

    /// The thread of the live CLI, while a goal keeps Claude going there.
    #[must_use]
    pub fn goal_thread(&self) -> Option<ThreadId> {
        let native = &self.process.as_ref()?.native_thread_id;
        let goal = self.goals.get(native)?.as_ref()?;
        if goal.status != OrchestrationV2ProviderGoalStatus::Active {
            return None;
        }
        self.known_thread(native)?.app_thread_id.clone()
    }

    pub(crate) fn known_thread(&self, native_thread_id: &str) -> Option<&ProviderThread> {
        self.threads.get(native_thread_id)
    }

    /// Repeats a thread because what this session adds to it changed
    /// (`persistAttachmentBudget`).
    fn publish_thread(&mut self, native_thread_id: &str) {
        let active = self
            .active
            .as_ref()
            .is_some_and(|turn| turn.native_thread_id == native_thread_id);
        self.publish_thread_of(native_thread_id, active);
    }

    fn publish_thread_of(&mut self, native_thread_id: &str, active: bool) {
        let Some(mut thread) = self.threads.get(native_thread_id).cloned() else {
            return;
        };
        if active {
            thread.status = talia_contracts::OrchestrationV2ProviderThreadStatus::Active;
        }
        thread.updated_at = self.now;
        self.emit_thread(thread, None);
    }

    /// Takes over what an earlier session recorded in the thread.
    fn recall_metadata(&mut self, native: &str, thread: &ProviderThread) {
        self.goals
            .entry(native.to_owned())
            .or_insert_with(|| (*thread.goal).clone());
        let metadata = (*thread.native_metadata).clone();
        let used = metadata
            .as_ref()
            .and_then(|metadata| metadata.claude_attachment_budget.clone().flatten());
        self.budgets
            .entry(native.to_owned())
            .or_insert_with(|| Budget {
                used: used.map_or((0, 0), |used| (used.bytes_used, used.pages_used)),
                compacting: None,
            });
        let Some(metadata) = metadata else { return };
        if let Some(Some(delivered)) = metadata.claude_delivered_app_context {
            self.delivered.entry(native.to_owned()).or_insert(delivered);
        }
        if let Some(Some(title)) = metadata.title {
            self.titles
                .entry(native.to_owned())
                .or_insert_with(|| Some(title.as_str().to_owned()));
        }
    }

    pub(crate) fn set_title(&mut self, native_thread_id: &str, title: String) {
        self.titles.insert(native_thread_id.to_owned(), Some(title));
    }

    /// A turn completed with these notes in its prompt.
    pub(crate) fn deliver_app_context(&mut self, turn: &TurnState) {
        if let Some(digests) = &turn.app_context {
            self.delivered
                .insert(turn.native_thread_id.clone(), digests.clone());
        }
    }

    /// The conversation no longer holds what was sent before.
    pub(crate) fn forget_app_context(&mut self, turn: &mut TurnState) {
        self.delivered
            .insert(turn.native_thread_id.clone(), IndexMap::new());
        turn.app_context = None;
        let native_thread_id = turn.native_thread_id.clone();
        self.act(Action::Compacted { native_thread_id });
    }

    /// Attachments sent while a compaction runs are outside what it removes.
    pub(crate) fn compaction_started(&mut self, turn: &TurnState) {
        if let Some(budget) = self.budgets.get_mut(&turn.native_thread_id) {
            budget.compacting = Some(budget.used);
        }
    }

    pub(crate) fn compaction_stopped(&mut self, turn: &TurnState) {
        if let Some(budget) = self.budgets.get_mut(&turn.native_thread_id) {
            budget.compacting = None;
        }
    }

    /// `whole`: no part of the conversation was kept as it was.
    pub(crate) fn compaction_done(&mut self, turn: &TurnState, whole: bool) {
        let Some(budget) = self.budgets.get_mut(&turn.native_thread_id) else {
            return;
        };
        let compacted = budget.compacting.take().unwrap_or(budget.used);
        if whole {
            budget.used.0 = budget.used.0.saturating_sub(compacted.0);
            budget.used.1 = budget.used.1.saturating_sub(compacted.1);
        }
        self.publish_thread_of(&turn.native_thread_id, !turn.ended);
    }

    /// `nextTurnLaunches`: between a turn and the next, what the session shows
    /// is the launch, unless a CLI is waiting.
    fn next_turn_launches(&self) -> bool {
        self.active.is_none() && self.process.as_ref().is_none_or(|process| process.stopping)
    }

    pub(crate) fn report_phase(&mut self, requested: Option<&str>) {
        let launch = self.next_turn_launches().then_some("launch");
        self.set_phase(requested.or(launch));
    }

    pub(crate) fn set_phase(&mut self, phase: Option<&str>) {
        if phase == self.startup_phase.as_deref() {
            return;
        }
        self.startup_phase = phase.map(str::to_owned);
        let mut session = self.config.session.clone();
        session.startup_phase = phase.and_then(non_blank);
        session.updated_at = self.now;
        self.emit(AdapterEvent::SessionUpdated(Box::new(session)));
    }

    /// `reportCliGone`: a step that a new CLI's start shows is kept.
    pub(crate) fn report_cli_gone(&mut self) {
        if self.startup_phase.is_none() {
            let launches = self.process.as_ref().is_none_or(|process| process.stopping);
            self.set_phase(launches.then_some("launch"));
        }
    }

    pub(crate) fn old_process(&mut self, process: Process) {
        self.old_processes.push(process);
    }

    /// Puts a turn back after a call: as the running one, or among those that
    /// ended.
    pub(crate) fn take_active(&mut self) -> Option<Box<TurnState>> {
        self.active.take()
    }

    pub(crate) fn put_back(&mut self, turn: Option<Box<TurnState>>) {
        self.active = turn;
        if self.active.as_ref().is_some_and(|turn| turn.ended)
            && let Some(turn) = self.active.take()
        {
            self.keep_ended(turn);
        }
    }

    pub(crate) fn keep_ended(&mut self, turn: Box<TurnState>) {
        let completed = turn.completed;
        self.ended
            .insert(turn.native_thread_id.clone(), (turn, completed));
    }

    /// The last turn of a native thread, when it completed.
    pub(crate) fn take_settled(&mut self, native_thread_id: &str) -> Option<Box<TurnState>> {
        match self.ended.get(native_thread_id) {
            Some((_, true)) => self.ended.remove(native_thread_id).map(|(turn, _)| turn),
            _ => None,
        }
    }

    /// The last message of the thread's last turn, when that completed.
    #[must_use]
    pub fn settled_cursor(&self, native_thread_id: &str) -> Option<&str> {
        let native = self.native_thread_id(native_thread_id);
        self.settled(native)?.cursor.as_deref()
    }

    pub(crate) fn settled(&self, native_thread_id: &str) -> Option<&TurnState> {
        self.ended
            .get(native_thread_id)
            .filter(|(_, completed)| *completed)
            .map(|(turn, _)| &**turn)
    }

    /// The last turn of a native thread, however it ended.
    pub(crate) fn take_ended(&mut self, native_thread_id: &str) -> Option<Box<TurnState>> {
        self.ended.remove(native_thread_id).map(|(turn, _)| turn)
    }

    /// What every line does before it is looked at: the session id, the first
    /// `init`, and the counts of a result. `None` for a process that is not the
    /// live one.
    fn arrived(
        &mut self,
        process: ProcessId,
        message: &Message,
        turn: &mut Option<Box<TurnState>>,
    ) -> Option<Frame> {
        let live = self.process.as_mut().filter(|live| live.id == process)?;
        let raw = &message.raw;
        let mut frame = Frame {
            message: Arc::new(message.clone()),
            growth: None,
            new_window: false,
            buffered_at: None,
            applied: false,
        };
        if frames::is_system(message, "init") {
            let session_id = message.session_id().unwrap_or("");
            let adopts =
                !live.stopping && !session_id.is_empty() && session_id != live.native_thread_id;
            let first = !live.stopping && !live.received_init;
            if first {
                if let Some(mode) = frames::str_of(raw, "permissionMode") {
                    live.opened_permission_mode = mode.to_owned();
                }
                live.received_init = true;
                live.cli_version = frames::str_of(raw, "claude_code_version").map(str::to_owned);
                if live.resumed && !failure::resume_restores_ledger(live.cli_version.as_deref()) {
                    live.ledger = Some(Ledger::new());
                }
            }
            let servers: Vec<(&str, &str)> = raw
                .get("mcp_servers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|server| {
                    frames::str_of(server, "name").zip(frames::str_of(server, "status"))
                })
                .collect();
            live.check_mcp = servers.iter().any(|(name, status)| {
                matches!(*status, "pending" | "needs-auth" | "failed")
                    && !name.starts_with("claude.ai ")
            });
            if adopts {
                self.adopt_session_id(session_id, turn);
            }
            for (name, _) in servers.iter().filter(|(_, status)| *status == "connected") {
                self.act(Action::McpConnected {
                    process,
                    server: (*name).to_owned(),
                });
            }
            if first && let Some(live) = &self.process {
                let native_thread_id = live.native_thread_id.clone();
                self.act(Action::SessionStarted {
                    process,
                    native_thread_id,
                });
            }
        } else if message.kind() == "result" {
            let model_usage = raw.get("modelUsage");
            let ledger = usage::ledger(model_usage);
            frame.growth = usage::ledger_delta(live.ledger.as_ref(), ledger.as_ref());
            // Counts that went backwards cannot anchor the next turn's.
            live.ledger = if frame.growth.is_none() && live.ledger.is_some() {
                None
            } else {
                ledger
            };
            let mut memory = self.config.memory.lock();
            if !live.stopping {
                match &live.ledger {
                    Some(ledger) => memory
                        .ledgers
                        .insert(live.native_thread_id.clone(), ledger.clone()),
                    None => memory.ledgers.remove(&live.native_thread_id),
                };
            }
            for (model, window) in usage::reported_windows(model_usage) {
                if memory.windows.insert(model, window) != Some(window) {
                    frame.new_window = true;
                }
            }
        }
        Some(frame)
    }

    /// `claudeContextWindow`: the catalog's, else the one the CLI reported.
    pub fn context_window(&self, selection: &ModelSelection) -> Option<u64> {
        self.config.models.context_window(selection).or_else(|| {
            let model = self.config.models.api_model_id(selection);
            let memory = self.config.memory.lock();
            memory
                .windows
                .get(&model)
                .or_else(|| memory.windows.get(usage::without_1m_suffix(&model)))
                .copied()
        })
    }

    /// `adoptNativeSessionId`.
    fn adopt_session_id(&mut self, to: &str, turn: &mut Option<Box<TurnState>>) {
        let Some(process) = &mut self.process else {
            return;
        };
        let from = std::mem::replace(&mut process.native_thread_id, to.to_owned());
        if let Some(turn) = turn.as_mut().filter(|turn| turn.native_thread_id == from) {
            turn.adopt_native_thread(to);
        }
        if let Some((mut ended, completed)) = self.ended.remove(&from) {
            ended.adopt_native_thread(to);
            self.ended.insert(to.to_owned(), (ended, completed));
        }
        for current in self.moved.values_mut().filter(|current| **current == from) {
            *current = to.to_owned();
        }
        self.moved.insert(from.clone(), to.to_owned());
        move_key(&mut self.budgets, &from, to);
        move_key(&mut self.delivered, &from, to);
        move_key(&mut self.goals, &from, to);
        move_key(&mut self.titles, &from, to);
        move_key(&mut self.config.memory.lock().ledgers, &from, to);
        move_key(&mut self.task_lists, &from, to);
        self.background.adopt(&from, to);
        self.act(Action::NativeThreadMoved {
            from: from.clone(),
            to: to.to_owned(),
        });
        if let Some(mut thread) = self.threads.remove(&from) {
            adopt_native_thread(&mut thread, to);
            self.threads.insert(to.to_owned(), thread.clone());
            thread.updated_at = self.now;
            self.emit_thread(thread, None);
        }
    }

    /// `announceAutoFallback`: auto mode was asked for and the CLI opened with
    /// another.
    fn announce_auto_fallback(&mut self, turn: &mut TurnState) {
        let Some(process) = &self.process else { return };
        if !process.received_init
            || process.requested_permission_mode != "auto"
            || process.opened_permission_mode == "auto"
            || turn.native_thread_id != process.native_thread_id
            || is_continuation(turn.input())
            || !turn.turn.wants_auto_mode
            || !announce(
                &mut self.config.memory.lock().announced_auto,
                process.native_thread_id.clone(),
            )
        {
            return;
        }
        let disabled_by = self
            .config
            .lookup
            .auto_mode_disabled_by(turn.input().runtime_policy.cwd.as_deref());
        let native_item = format!("auto-mode-unavailable:{}", turn.id);
        let notice = failure::auto_mode_notice(disabled_by.as_deref());
        self.notice(turn, &native_item, &notice);
    }

    /// A finished notice under a made-up native id.
    pub(crate) fn notice(&mut self, turn: &mut TurnState, native_item: &str, text: &str) {
        self.titled_notice(turn, native_item, text, text, false);
    }

    pub(crate) fn titled_notice(
        &mut self,
        turn: &mut TurnState,
        native_item: &str,
        title: &str,
        text: &str,
        strong: bool,
    ) {
        let mut common = Common {
            ordinal: turn.ordinal(native_item),
            title: Some(title.to_owned()),
            ..turn.common(native_item, self.now)
        };
        if !strong {
            common.native = Some(native_ref(native_item, Weak));
        }
        self.emit_item(
            item!(SystemNotice, OrchestrationV2TurnItemSystemNotice, common, {
                message: text.to_owned(),
                level: None,
                mcp_sign_in: None,
            }),
        );
    }
}

pub(crate) fn native_id(thread: &ProviderThread) -> Option<&str> {
    let native = thread.native_thread_ref.as_ref()?.native_id.as_ref()?;
    Some(native.as_str())
}

fn empty_metadata() -> talia_contracts::OrchestrationV2ProviderThreadNativeMetadata {
    talia_contracts::OrchestrationV2ProviderThreadNativeMetadata {
        cursor_store_cwd: None,
        model_selection: None,
        title: None,
        updated_at: None,
        item_identity_version: None,
        fork_head_message_id: None,
        claude_attachment_budget: None,
        claude_delivered_app_context: None,
    }
}

pub(crate) fn steer_event(
    turn: &TurnState,
    message: &MessageId,
    status: SteerStatus,
    at_prompt_start: bool,
) -> AdapterEvent {
    AdapterEvent::SteerUpdated {
        thread: turn.input().thread_id.clone(),
        run: turn.input().run_id.clone(),
        message: message.clone(),
        status,
        at_prompt_start,
    }
}
