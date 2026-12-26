//! The commands and Monitors Claude left running (`background_tasks_changed`
//! and what the task lines add to it), as the thread shows them.

use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value};
use talia_claude_cli::Message;
use talia_contracts::OrchestrationV2ProviderThreadStatus as ThreadStatus;
use talia_model::*;
use talia_provider::AdapterEvent;

use crate::frames::{is_system, str_of};
use crate::handle::{is_shell_task, task_outcome};
use crate::items::{Status, item_id};
use crate::notification::{Kind, Report};
use crate::output::tool_results;
use crate::present::first_text;
use crate::session::ClaudeEvents;
use crate::timer::is_sleep_timer;
use crate::tools::{ToolKind, tool_uses};
use crate::turn::TurnState;
use crate::wakes::Wakes;
use crate::wakeups::Scheduled;

/// A task as upstream has it, before it takes the contract's type: later lines
/// add fields to it.
pub(crate) type Task = Map<String, Value>;

const REMEMBERED: usize = 64;
/// `LISTED_BACKGROUND_TASK_IDS_MAX`.
const LISTED: usize = 256;

/// The end of a task that came inside a turn: Claude has it, and it needs no
/// wake once the next request carries it.
struct Held {
    turn: ProviderTurnId,
    task: Task,
    run: Option<String>,
}

/// The background work of one native thread.
#[derive(Default)]
pub(crate) struct Work {
    roster: IndexMap<String, Task>,
    /// Tasks the agent waits for, and those only the user can end, with what
    /// the agent says is to be done.
    awaited: HashSet<String>,
    user_action: HashMap<String, Option<Value>>,
    /// Tasks whose end wakes Claude (`wakeEligibleBackgroundTasksByNativeThread`).
    eligible: HashSet<String>,
    /// Tasks whose end waits in the wake buffer.
    tombstones: HashSet<String>,
    held: IndexMap<String, Held>,
    pub wakes: Wakes,
    /// Claude's own wakeup and scheduled jobs.
    pub scheduled: Scheduled,
}

impl Work {
    /// `isKnownOpaqueBackgroundTaskOnNativeThread`.
    pub fn knows(&self, task: &str) -> bool {
        self.roster.contains_key(task)
            || self.eligible.contains(task)
            || self.tombstones.contains(task)
    }

    pub fn runs(&self, task: &str) -> bool {
        self.roster.contains_key(task)
    }

    pub fn is_eligible(&self, task: &str) -> bool {
        self.eligible.contains(task)
    }

    pub fn is_buffered(&self, task: &str) -> bool {
        self.tombstones.contains(task)
    }

    /// Its end was buffered, and wakes Claude once.
    pub fn consume(&mut self, task: &str) {
        self.eligible.remove(task);
        self.tombstones.insert(task.to_owned());
    }

    pub fn forget_buffered(&mut self, task: &str) {
        self.tombstones.remove(task);
    }

    fn remove(&mut self, task: &str) -> bool {
        self.awaited.remove(task);
        self.user_action.remove(task);
        self.roster.shift_remove(task).is_some()
    }

    /// Everything about one task (`retireOfferedWake`).
    pub fn forget(&mut self, task: &str) {
        self.remove(task);
        self.eligible.remove(task);
        self.tombstones.remove(task);
    }

    /// `releaseHeldTurnNotifications`. `answered`: the run of a task
    /// notification's result, which answers only the notice of its run.
    pub fn release_held(
        &mut self,
        answered: Option<Option<&str>>,
        except: Option<&ProviderTurnId>,
    ) {
        let eligible = &mut self.eligible;
        self.held.retain(|task, held| {
            let released =
                Some(&held.turn) != except && answered.is_none_or(|run| held.run.as_deref() == run);
            if released {
                eligible.remove(task);
            }
            !released
        });
    }

    fn published(&self) -> impl Iterator<Item = Task> {
        self.roster.iter().map(|(id, task)| {
            let mut task = task.clone();
            if self.awaited.contains(id) {
                task.insert("awaited".to_owned(), true.into());
                if let Some(action) = self.user_action.get(id) {
                    task.insert("needsUserAction".to_owned(), true.into());
                    if let Some(action) = action {
                        task.insert("userAction".to_owned(), action.clone());
                    }
                }
            }
            task
        })
    }
}

struct Monitor {
    tool_use: String,
    native: String,
}

/// The background work of a session.
#[derive(Default)]
pub(crate) struct Background {
    work: HashMap<String, Work>,
    /// The call that started a task. Only the last ones are kept.
    tool_uses: IndexMap<String, String>,
    /// Tasks whose end may still come after an empty roster.
    known: IndexMap<String, Task>,
    /// Outlives the roster, so that a wait can tell a late call from an id that
    /// never was.
    listed: IndexSet<String>,
    monitor_calls: HashSet<String>,
    monitors: IndexMap<String, Monitor>,
}

/// Why no task matched a wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unmatched {
    Finished,
    NeverListed,
}

/// The run a task notification's result names: `None` when `message` is not one.
pub(crate) fn answered_run(message: &Message) -> Option<Option<&str>> {
    crate::frames::is_task_notification_result(message)
        .then(|| message.raw.get("origin").and_then(|o| str_of(o, "runId")))
}

/// Nobody has to act any more.
fn without_action(mut task: Task) -> Task {
    task.shift_remove("needsUserAction");
    task.shift_remove("userAction");
    task
}

fn id_of(task: &Task) -> &str {
    task.get("taskId").and_then(Value::as_str).unwrap_or("")
}

fn text_field(task: &Task, key: &str) -> Option<String> {
    task.get(key).and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn typed(tasks: Vec<Task>) -> Vec<PendingBackgroundTask> {
    tasks
        .into_iter()
        .filter_map(|task| serde_json::from_value(Value::Object(task)).ok())
        .collect()
}

/// `claudePendingBackgroundTask`.
fn pending(id: &str, monitor: bool, raw: &Value, tool_use: Option<&str>) -> Task {
    let mut task = Task::new();
    let mut set = |key: &str, value: &str| task.insert(key.to_owned(), value.into());
    set("taskId", id);
    set("kind", if monitor { "monitor" } else { "command" });
    let filled = |key| str_of(raw, key).filter(|text| !talia_prims::js::trim(text).is_empty());
    if let Some(description) = filled("description") {
        set("description", description);
    }
    if let Some(parent) = filled("parent_task_id") {
        set("parentTaskId", parent);
    }
    if let Some(tool_use) = tool_use {
        set("nativeItemId", tool_use);
    }
    task
}

impl Background {
    fn end_monitors(&mut self, ended: impl Fn(&str, &Monitor) -> bool) {
        self.monitors.retain(|task, monitor| !ended(task, monitor));
    }

    fn is_monitor(&mut self, native: &str, task: &str, tool_use: Option<&str>) -> bool {
        if self.monitors.contains_key(task) {
            return true;
        }
        let Some(tool_use) = tool_use.filter(|id| self.monitor_calls.remove(*id)) else {
            return false;
        };
        let monitor = Monitor {
            tool_use: tool_use.to_owned(),
            native: native.to_owned(),
        };
        self.monitors.insert(task.to_owned(), monitor);
        true
    }

    /// `rememberOpaqueTasks`.
    fn remember(&mut self, tasks: &[Task]) {
        for task in tasks {
            let id = id_of(task).to_owned();
            self.known.insert(id.clone(), task.clone());
            self.listed.insert(id);
        }
        while self.known.len() > REMEMBERED {
            self.known.shift_remove_index(0);
        }
        while self.listed.len() > LISTED {
            self.listed.shift_remove_index(0);
        }
    }

    pub fn adopt(&mut self, from: &str, to: &str) {
        if let Some(work) = self.work.remove(from) {
            self.work.insert(to.to_owned(), work);
        }
        for monitor in self.monitors.values_mut().filter(|m| m.native == from) {
            monitor.native = to.to_owned();
        }
    }
}

impl ClaudeEvents {
    pub(crate) fn work(&mut self, native: &str) -> &mut Work {
        self.background.work.entry(native.to_owned()).or_default()
    }

    pub(crate) fn work_of(&self, native: &str) -> Option<&Work> {
        self.background.work.get(native)
    }

    pub(crate) fn runs_monitor(&self, native: &str) -> bool {
        let mut monitors = self.background.monitors.values();
        monitors.any(|monitor| monitor.native == native)
    }

    pub(crate) fn end_monitors_of(&mut self, tasks: &HashSet<String>) {
        self.background.end_monitors(|task, _| tasks.contains(task));
    }

    /// `trackClaudeMonitorCalls`: only the call tells a Monitor from a command.
    pub(crate) fn track_monitors(&mut self, message: &Message) {
        let background = &mut self.background;
        for (id, name, _) in tool_uses(message) {
            let linked = background.monitors.values().any(|m| m.tool_use == id);
            if name == "Monitor" && !linked {
                background.monitor_calls.insert(id.to_owned());
            }
        }
        if !background.monitor_calls.is_empty() {
            for result in tool_results(message) {
                background.monitor_calls.remove(result.tool_use_id);
            }
        }
    }

    /// `backgroundTaskLaunch`: the command, and the item that shows it.
    fn launch_of(&self, turn: Option<&TurnState>, tool_use: Option<&str>) -> Task {
        let mut launch = Task::new();
        let call = tool_use.and_then(|id| {
            let own = turn.and_then(|turn| turn.tool_calls.get(id));
            own.or_else(|| self.subagent_calls.get(id))
        });
        if let Some(call) =
            call.filter(|call| call.kind() == ToolKind::Command || call.name == "Monitor")
            && let Some(command) = first_text(&call.input, &["command"])
        {
            launch.insert("command".to_owned(), command.into());
            launch.insert("itemId".to_owned(), item_id(&call.id).as_str().into());
            launch.insert("sourceThreadId".to_owned(), call.thread_id.as_str().into());
        }
        launch
    }

    /// `applyBackgroundTaskRosterMessage`. `turn` is the turn the line belongs
    /// to, running or ended.
    pub(crate) fn apply_roster(
        &mut self,
        native: &str,
        message: &Message,
        turn: Option<&TurnState>,
    ) {
        let raw = &message.raw;
        let changed = if is_system(message, "background_tasks_changed") {
            let Some(listed) = raw.get("tasks").and_then(Value::as_array) else {
                return;
            };
            self.replace_roster(native, listed, turn);
            true
        } else if is_system(message, "task_started") {
            is_shell_task(raw) && self.add_to_roster(native, raw, turn)
        } else if is_system(message, "task_notification") {
            self.end_in_roster(native, raw, turn)
        } else {
            false
        };
        if changed {
            self.emit_roster(native, turn);
        }
    }

    fn replace_roster(&mut self, native: &str, listed: &[Value], turn: Option<&TurnState>) {
        let ids: HashSet<&str> = listed.iter().filter_map(|e| str_of(e, "task_id")).collect();
        self.background
            .end_monitors(|task, monitor| monitor.native == native && !ids.contains(task));
        let mut tasks = Vec::new();
        for entry in listed.iter().filter(|entry| is_shell_task(entry)) {
            let Some(id) = str_of(entry, "task_id").filter(|id| !id.is_empty()) else {
                continue;
            };
            let known = self.background.tool_uses.get(id).cloned();
            let tool_use = known.or_else(|| {
                let task = self.work_of(native)?.roster.get(id)?;
                text_field(task, "nativeItemId")
            });
            // A foreground command Claude moved to the background first appears here.
            let mut task = self.launch_of(turn, tool_use.as_deref());
            let monitor = self.background.monitors.contains_key(id);
            task.extend(pending(id, monitor, entry, tool_use.as_deref()));
            tasks.push(task);
        }
        let work = self.work(native);
        let mut before = std::mem::take(&mut work.roster);
        for task in &tasks {
            let id = id_of(task).to_owned();
            let mut merged = before.shift_remove(&id).unwrap_or_default();
            merged.extend(task.clone());
            work.eligible.insert(id.clone());
            work.roster.insert(id, merged);
        }
        let roster = &work.roster;
        work.awaited.retain(|id| roster.contains_key(id));
        work.user_action.retain(|id, _| roster.contains_key(id));
        self.background.remember(&tasks);
    }

    fn add_to_roster(&mut self, native: &str, raw: &Value, turn: Option<&TurnState>) -> bool {
        let id = str_of(raw, "task_id").unwrap_or("");
        let named = str_of(raw, "tool_use_id");
        let tool_use = named
            .map(talia_prims::js::trim)
            .filter(|tool_use| !tool_use.is_empty());
        if let Some(tool_use) = tool_use {
            // A foreground command can move to the background later.
            let tool_uses = &mut self.background.tool_uses;
            tool_uses.insert(id.to_owned(), tool_use.to_owned());
            if tool_uses.len() > REMEMBERED {
                tool_uses.shift_remove_index(0);
            }
        }
        if raw.get("is_backgrounded") == Some(&Value::Bool(false)) {
            return false;
        }
        let mut task = self.launch_of(turn, named);
        let monitor = self.background.is_monitor(native, id, named);
        task.extend(pending(id, monitor, raw, tool_use));
        let is = |task: &Task, kind: &str| task.get("kind").and_then(Value::as_str) == Some(kind);
        let work = self.work(native);
        let before = work.roster.get(id);
        // A Monitor and a timer are there to be waited for.
        let waits = if monitor {
            !before.is_some_and(|before| is(before, "monitor"))
        } else {
            !before.is_some_and(|before| before.contains_key("command"))
                && text_field(&task, "command").is_some_and(|command| is_sleep_timer(&command))
        };
        if waits {
            work.awaited.insert(id.to_owned());
        }
        work.roster.insert(id.to_owned(), task.clone());
        work.eligible.insert(id.to_owned());
        self.background.remember(&[task]);
        true
    }

    fn end_in_roster(&mut self, native: &str, raw: &Value, turn: Option<&TurnState>) -> bool {
        let id = str_of(raw, "task_id").unwrap_or("");
        self.background.end_monitors(|task, _| task == id);
        self.background.tool_uses.shift_remove(id);
        let published = self
            .known_thread(native)
            .and_then(|thread| published_task(thread, id));
        let work = self.work(native);
        if let Some(turn) = turn.filter(|turn| !turn.ended && work.eligible.contains(id))
            && let Some(task) = work.roster.get(id).cloned().or(published)
        {
            let held = Held {
                turn: turn.id.clone(),
                task,
                run: str_of(raw, "run_id").map(str::to_owned),
            };
            work.held.insert(id.to_owned(), held);
        }
        work.eligible.remove(id);
        work.remove(id)
    }

    /// The next round of calls carries every notice held so far.
    pub(crate) fn deliver_held(&mut self, turn: &TurnState) {
        if let Some(work) = self.background.work.get_mut(&turn.native_thread_id) {
            work.held.retain(|_, held| held.turn != turn.id);
        }
    }

    /// `opaqueTaskWakeReport`. Call it before the task leaves the roster.
    pub(crate) fn report_task(&mut self, native: &str, raw: &Value) {
        let id = str_of(raw, "task_id").unwrap_or("");
        let known = self.background.known.shift_remove(id);
        let work = self.work(native);
        let task = work.roster.get(id).cloned().or(known);
        let kind = match task.as_ref().and_then(|t| t.get("kind")?.as_str()) {
            Some("monitor") => Kind::Monitor,
            _ => Kind::Command,
        };
        let report = Report {
            kind,
            label: task.and_then(|task| text_field(&task, "description")),
            outcome: report_outcome(raw),
            thread: None,
            exit_code: None,
        };
        work.wakes.report(id, report);
    }

    /// `owedWakeTasksForNativeThread`: work that ended and that Claude was not
    /// told about yet.
    pub(crate) fn owed(&self, native: &str) -> Vec<Task> {
        let Some(work) = self.work_of(native) else {
            return Vec::new();
        };
        let mut owed: IndexMap<String, Task> = IndexMap::new();
        let previous = self.known_thread(native).into_iter().flat_map(tasks_of);
        for task in previous.chain(work.held.values().map(|held| held.task.clone())) {
            let id = id_of(&task).to_owned();
            if !work.roster.contains_key(&id) && work.knows(&id) {
                owed.entry(id).or_insert_with(|| without_action(task));
            }
        }
        // The notice of a subagent reaches Claude only through the turn that was
        // asked for. It has ended, so it does not count as a running one.
        if work.wakes.is_offered() {
            for id in work.wakes.notified() {
                if self.subagents.knows(id) && !owed.contains_key(id) {
                    let mut task = Task::new();
                    task.insert("taskId".to_owned(), id.into());
                    task.insert("kind".to_owned(), "background_task".into());
                    if let Some(title) = self.subagents.title(id) {
                        task.insert("description".to_owned(), title.into());
                    }
                    owed.insert(id.to_owned(), task);
                }
            }
        }
        owed.into_values().collect()
    }

    /// `emitRosterUpdate`.
    pub(crate) fn emit_roster(&mut self, native: &str, turn: Option<&TurnState>) {
        let thread = turn
            .map(|turn| &turn.input().provider_thread)
            .or_else(|| self.known_thread(native))
            .cloned();
        let Some(thread) = thread else { return };
        let status = match turn {
            None => ThreadStatus::Idle,
            Some(_) if thread.status == ThreadStatus::Idle => ThreadStatus::Active,
            Some(_) => thread.status,
        };
        self.emit_roster_of(native, thread, Some(status));
    }

    /// `emitProviderThreadRoster`.
    pub(crate) fn emit_roster_of(
        &mut self,
        native: &str,
        mut thread: ProviderThread,
        status: Option<ThreadStatus>,
    ) {
        thread.provider_session_id = Some(self.config.session.id.clone());
        thread.status = status.unwrap_or(thread.status);
        let owes = self.show_tasks(native, &mut thread);
        if let Some(goal) = self.goals.get(native) {
            (*thread.goal).clone_from(goal);
        }
        thread.updated_at = self.now;
        self.remember_thread(thread.clone());
        self.emit_thread(thread, Some(owes));
    }

    /// Gives a thread that was read from the store the marks of what waits for
    /// the user as they are now: the message that takes one off starts the turn
    /// that read it. Whether that changed any.
    pub fn renew_marks(&self, native_thread_id: &str, thread: &mut ProviderThread) -> bool {
        let native = self.native_thread_id(native_thread_id);
        let mut tasks: Vec<Task> = tasks_of(thread).collect();
        let mut changed = false;
        for now in self.work_of(native).into_iter().flat_map(Work::published) {
            let mut listed = tasks.iter_mut();
            if let Some(task) = listed.find(|task| id_of(task) == id_of(&now))
                && ["needsUserAction", "userAction"].map(|key| task.get(key))
                    != ["needsUserAction", "userAction"].map(|key| now.get(key))
            {
                *task = now;
                changed = true;
            }
        }
        if changed {
            thread.pending_background_tasks = typed(tasks).into();
        }
        changed
    }

    /// Writes the running and the owed tasks into a thread. Whether any is owed.
    fn show_tasks(&self, native: &str, thread: &mut ProviderThread) -> bool {
        let owed = self.owed(native);
        let owes = !owed.is_empty();
        let work = self.work_of(native);
        let running = work.into_iter().flat_map(Work::published);
        let scheduled = work.into_iter().flat_map(|work| work.scheduled.published());
        let tasks = running.chain(scheduled).chain(owed).collect();
        thread.pending_background_tasks = typed(tasks).into();
        owes
    }

    /// What the end of a turn means for the work it leaves, written into its
    /// thread. Whether the thread is owed a wake.
    pub(crate) fn settle_background(
        &mut self,
        turn: &TurnState,
        status: Status,
        result: Option<&Message>,
        thread: &mut ProviderThread,
    ) -> bool {
        // Tasks outlive a failed turn while the process that ran it is open.
        let keeps = status == Status::Failed
            && self.process.as_ref().is_some_and(|process| {
                !process.stopping && process.last_turn.as_ref() == Some(&turn.id)
            });
        let native = turn.native_thread_id.clone();
        let work = self.work(&native);
        let of_turn: Vec<String> = work
            .held
            .iter()
            .filter(|(_, held)| held.turn == turn.id)
            .map(|(id, _)| id.clone())
            .collect();
        work.release_held(result.and_then(answered_run), Some(&turn.id));
        work.eligible.extend(of_turn);
        if status != Status::Completed && !keeps {
            // A failed turn leaves the wakeup with a CLI that still runs.
            let live = self.process.as_ref().is_some_and(|p| !p.stopping);
            let kept = (status == Status::Failed && live)
                .then(|| std::mem::take(&mut self.work(&native).scheduled));
            self.clear_roster(&native);
            if let Some(scheduled) = kept {
                self.work(&native).scheduled = scheduled;
            }
        }
        self.show_tasks(&native, thread)
    }

    fn clear_roster(&mut self, native: &str) {
        let work = self.work(native);
        let wakes = std::mem::take(&mut work.wakes);
        *work = Work {
            wakes,
            ..Work::default()
        };
        self.background
            .end_monitors(|_, monitor| monitor.native == native);
    }

    pub(crate) fn has_roster(&self, native: &str) -> bool {
        self.work_of(native).is_some_and(|w| !w.roster.is_empty())
    }

    /// `resetBackgroundTaskStateForNativeThreadProcess`: the process that ran the
    /// work is gone or another takes its place. `lost`: it exited by itself.
    pub(crate) fn reset_background(
        &mut self,
        native: &str,
        status: Option<ThreadStatus>,
        lost: bool,
    ) {
        let had_roster = self.has_roster(native);
        let remembered = self.known_thread(native).cloned();
        let mut lost_tasks = Vec::new();
        let mut tombstones = HashSet::new();
        if let Some(work) = self.work_of(native) {
            let notified: HashSet<&str> = work.wakes.notified().collect();
            if lost {
                // A wake that was asked for still delivers its buffer.
                let delivered =
                    |task: &Task| work.wakes.is_requested() && notified.contains(id_of(task));
                let running = work.published().map(without_action);
                lost_tasks = running.chain(self.owed(native)).collect();
                lost_tasks.retain(|task| !delivered(task));
            }
            tombstones = work.tombstones.clone();
            tombstones.retain(|task| notified.contains(task.as_str()));
        }
        self.clear_roster(native);
        self.work(native).tombstones = tombstones;
        let Some(thread) = remembered else { return };
        if let Some(app_thread) = thread.app_thread_id.clone()
            && !lost_tasks.is_empty()
        {
            self.emit(AdapterEvent::BackgroundWorkLost {
                thread: app_thread,
                provider_thread: thread.id.clone(),
                tasks: typed(lost_tasks),
            });
        }
        if !had_roster && thread.pending_background_tasks.is_empty() {
            return;
        }
        let status = status.unwrap_or(match thread.status {
            _ if self.active.is_none() => ThreadStatus::Idle,
            ThreadStatus::Idle => ThreadStatus::Active,
            status => status,
        });
        self.emit_roster_of(native, thread, Some(status));
    }

    /// The process of this native thread is gone for good, and what waited for
    /// it: a Stop between turns, or a new process that could not be started.
    pub fn abandon_background(&mut self, native_thread_id: &str, now: Timestamp) -> crate::Step {
        self.now = now;
        let native = self.native_thread_id(native_thread_id).to_owned();
        self.clear_wake(&native);
        self.reset_background(&native, Some(ThreadStatus::Idle), false);
        self.take()
    }

    /// `liveProcessRunsBackgroundWork`: whether the live process still works on
    /// something it started in the background.
    pub fn live_process_works(&self) -> bool {
        let Some(process) = &self.process else {
            return false;
        };
        let native = &process.native_thread_id;
        self.has_roster(native)
            || self.subagents.running().any(|task| {
                !process.earlier_subagents.contains(task)
                    && !self
                        .work_of(native)
                        .is_some_and(|work| work.wakes.notified().any(|id| id == task))
            })
    }

    /// Whether replacing the live process would lose something
    /// (`getOrOpenQuery`'s `keepsWork`).
    pub fn live_process_keeps_work(&self) -> bool {
        self.live_process_works()
            || self.has_scheduled()
            || self.process.as_ref().is_some_and(|process| {
                self.work_of(&process.native_thread_id)
                    .is_some_and(|work| work.wakes.holds_wake())
            })
    }

    /// Whether an ended task of this thread still has to be told to Claude.
    pub fn owes_wake(&self, native_thread_id: &str) -> bool {
        !self
            .owed(self.native_thread_id(native_thread_id))
            .is_empty()
    }

    /// `hasPendingBackgroundWork`: whether closing the session loses something.
    pub fn has_background_work(&self) -> bool {
        self.subagents.running().next().is_some()
            || self.background.work.values().any(|work| {
                !work.held.is_empty()
                    || !work.roster.is_empty()
                    || !work.scheduled.is_empty()
                    || work.wakes.holds_answer()
            })
    }

    /// Whether closing the thread's process would lose what it still owes the
    /// agent (`sourceBusy` of `applyPreparedCompaction`).
    pub fn owes_anything(&self, native_thread_id: &str) -> bool {
        let native = self.native_thread_id(native_thread_id);
        self.thread_has_background_work(native, true)
            || !self.owed(native).is_empty()
            || self
                .work_of(native)
                .is_some_and(|work| !work.scheduled.is_empty() || !work.wakes.holds_nothing())
    }

    /// `hasPendingBackgroundWorkForThread`.
    pub fn thread_has_background_work(&self, native_thread_id: &str, subagents: bool) -> bool {
        let native = self.native_thread_id(native_thread_id);
        let live = self
            .process
            .as_ref()
            .is_some_and(|process| process.native_thread_id == native && !process.stopping);
        subagents && live && self.live_process_works()
            || self
                .work_of(native)
                .is_some_and(|work| !work.held.is_empty() || !work.roster.is_empty())
    }

    /// The agent says that it waits for these tasks, or no longer does
    /// (`awaitBackgroundTasks`). Gives the ones that run.
    pub fn await_background_tasks(
        &mut self,
        native_thread_id: &str,
        tasks: &[String],
        awaited: bool,
        // Whether only a person can end them, and what the agent says to do.
        person: Option<Option<&Value>>,
        now: Timestamp,
    ) -> (crate::Step, Result<Vec<String>, Option<Unmatched>>) {
        self.now = now;
        let native = self.native_thread_id(native_thread_id).to_owned();
        let work = self.work(&native);
        let matched: IndexSet<String> = tasks
            .iter()
            .filter(|task| work.roster.contains_key(*task))
            .cloned()
            .collect();
        if matched.is_empty() {
            let listed = &self.background.listed;
            let why = if tasks.iter().any(|task| listed.contains(task)) {
                Some(Unmatched::Finished)
            } else {
                // A full history has dropped ids that were listed.
                (listed.len() < LISTED).then_some(Unmatched::NeverListed)
            };
            return (self.take(), Err(why));
        }
        for task in &matched {
            if awaited {
                work.awaited.insert(task.clone());
            } else {
                work.awaited.remove(task);
            }
            if let Some(action) = person.filter(|_| awaited) {
                work.user_action.insert(task.clone(), action.cloned());
            } else {
                work.user_action.remove(task);
            }
        }
        let turn = self.active.take();
        let own = turn.as_deref().filter(|t| t.native_thread_id == native);
        self.emit_roster(&native, own);
        self.put_back(turn);
        (self.take(), Ok(matched.into_iter().collect()))
    }
}

pub(crate) fn task_id(task: &PendingBackgroundTask) -> &str {
    use talia_contracts::OrchestrationV2PendingBackgroundTask as Pending;
    match task {
        Pending::Subagent(task) => task.task_id.as_str(),
        Pending::Command(task) => task.task_id.as_str(),
        Pending::Monitor(task) => task.task_id.as_str(),
        Pending::BackgroundTask(task) => task.task_id.as_str(),
    }
}

/// The outcome of a task in the words of a notification.
pub(crate) fn report_outcome(
    raw: &Value,
) -> talia_contracts::OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome {
    use talia_contracts::OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome;
    match task_outcome(raw) {
        Status::Completed => Outcome::Completed,
        Status::Cancelled => Outcome::Cancelled,
        _ => Outcome::Failed,
    }
}

fn tasks_of(thread: &ProviderThread) -> impl Iterator<Item = Task> {
    thread
        .pending_background_tasks
        .iter()
        .filter_map(|task| match serde_json::to_value(task) {
            Ok(Value::Object(task)) => Some(task),
            _ => None,
        })
}

fn published_task(thread: &ProviderThread, id: &str) -> Option<Task> {
    tasks_of(thread).find(|task| id_of(task) == id)
}
