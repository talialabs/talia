//! Turns Claude starts by itself: when a task it left in the background ends,
//! the CLI answers without a prompt. The lines wait in a buffer, a run is asked
//! for ([`Action::OfferWake`]), and the turn of that run gets them.

use std::collections::HashSet;
use std::sync::Arc;

use indexmap::IndexMap;
use talia_claude_cli::Message;
use talia_contracts::OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome;
use talia_model::*;

use crate::api::{Action, ProcessId, Step};
use crate::background::{answered_run, report_outcome};
use crate::finish::Ending;
use crate::frames::{self, ResultFrame, is_system, str_of};
use crate::handle::is_shell_task;
use crate::items::Status;
use crate::notification::{self, Kind, Report};
use crate::output::tool_results;
use crate::session::ClaudeEvents;
use crate::subagents::Change;
use crate::turn::{Frame, TurnState};

/// `CLAUDE_WAKE_TURN_START_DEADLINE`.
const DEADLINE_MS: i64 = 120_000;

#[derive(Clone)]
struct Entry {
    frame: Frame,
    process: Option<ProcessId>,
    /// An `init` that only a running Monitor explains.
    monitor_event: bool,
}

impl Entry {
    fn message(&self) -> &Message {
        &self.frame.message
    }

    fn is(&self, message: &Arc<Message>) -> bool {
        Arc::ptr_eq(&self.frame.message, message)
    }

    /// The task of a line of this kind.
    fn task(&self, subtype: &str) -> Option<&str> {
        is_system(self.message(), subtype)
            .then(|| str_of(&self.message().raw, "task_id"))
            .flatten()
    }
}

/// Whether the wake of a stopped continuation began.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Retired {
    /// Claude may never open it, so the next task's notice releases it.
    Unopened,
    /// Its lines are dropped until its result.
    Opened,
}

/// A run was asked for and has not started.
#[derive(Clone)]
struct Latch {
    token: u64,
    /// The last line of the wake, once known.
    end: Option<Arc<Message>>,
    retired: Option<Retired>,
    monitor_event: bool,
}

#[derive(Default)]
pub(crate) struct Wakes {
    buffer: Vec<Entry>,
    detail: Option<String>,
    user_turns: u64,
    /// What ended, with the user turn it ended in.
    reports: IndexMap<String, (Report, u64)>,
    latch: Option<Latch>,
    /// A turn of the user ended the buffered wake with it.
    absorbed: bool,
    route: Option<(ThreadId, ProviderThreadId)>,
}

/// `isClaudeEmptyTaskNotificationSuccess`: such a result can come before the
/// wake's own turn, and ends none.
fn is_lifecycle_result(message: &Message) -> bool {
    frames::is_task_notification_result(message)
        && frames::num_turns(message) == Some(0.0)
        && ResultFrame::of(message).is_some_and(|result| {
            result.success()
                && !result.is_error()
                && result.text().is_empty()
                && result.status(None) == Status::Completed
        })
}

fn is_wake_result(message: &Message) -> bool {
    message.kind() == "result" && !is_lifecycle_result(message)
}

/// The lines after the last lifecycle result, which closes those before it.
fn open_part(entries: &[Entry]) -> &[Entry] {
    let closed = entries
        .iter()
        .rposition(|entry| is_lifecycle_result(entry.message()));
    &entries[closed.map_or(0, |at| at + 1)..]
}

fn opens_turn(entries: &[Entry]) -> bool {
    let mut open = open_part(entries).iter();
    open.any(|entry| frames::is_root_turn_frame(entry.message()))
}

/// `claudeSettledSubagentToolUseIds`.
fn settled_calls<'a>(messages: impl Iterator<Item = &'a Message>) -> HashSet<String> {
    messages
        .filter(|message| message.kind() == "user" && frames::is_root(message))
        .flat_map(tool_results)
        .filter(|result| result.output.settles_subagent(result.is_error()))
        .map(|result| result.tool_use_id.to_owned())
        .collect()
}

/// `isClaudeMonitorEventWake`: the first wake of the buffer reports what a
/// Monitor printed.
fn is_monitor_event(entries: &[Entry]) -> bool {
    let start = entries
        .iter()
        .position(|entry| is_system(entry.message(), "init"));
    let Some(start) = start.filter(|start| entries[*start].monitor_event) else {
        return false;
    };
    entries[start + 1..]
        .iter()
        .find(|entry| is_wake_result(entry.message()))
        .is_none_or(|end| frames::is_task_notification_result(end.message()))
}

impl Wakes {
    /// `recordWakeReport`.
    pub fn report(&mut self, task: &str, report: Report) {
        self.reports
            .insert(task.to_owned(), (report, self.user_turns));
    }

    pub fn clear_reports(&mut self) {
        self.reports.clear();
    }

    /// `startUserTurnForWakeReports`: a report outlives one turn of the user.
    pub fn start_user_turn(&mut self) {
        self.user_turns += 1;
        let oldest = self.user_turns - 1;
        self.reports.retain(|_, (_, turn)| *turn >= oldest);
    }

    pub fn set_route(&mut self, thread: ThreadId, provider_thread: ProviderThreadId) {
        self.route = Some((thread, provider_thread));
    }

    pub fn is_requested(&self) -> bool {
        self.latch.is_some()
    }

    pub fn is_offered(&self) -> bool {
        self.latch.as_ref().is_some_and(|l| l.retired.is_none())
    }

    /// Tasks whose end is in the buffer.
    pub fn notified(&self) -> impl Iterator<Item = &str> {
        self.buffer
            .iter()
            .filter_map(|entry| entry.task("task_notification"))
    }

    fn has_start(&self, task: &str) -> bool {
        let mut starts = self.buffer.iter();
        starts.any(|entry| entry.task("task_started") == Some(task))
    }

    pub fn holds_nothing(&self) -> bool {
        self.buffer.is_empty()
    }

    /// Words, a tool result or a result wait for a turn.
    pub fn holds_answer(&self) -> bool {
        self.buffer
            .iter()
            .any(|entry| matches!(entry.message().kind(), "user" | "assistant" | "result"))
    }

    pub fn holds_wake(&self) -> bool {
        self.is_wake(&self.buffer)
    }

    /// `holdsBufferedWake`.
    fn is_wake(&self, entries: &[Entry]) -> bool {
        opens_turn(entries)
            || entries.iter().any(|entry| {
                is_wake_result(entry.message())
                    || entry
                        .task("task_notification")
                        .and_then(|task| self.reports.get(task))
                        .is_some_and(|(report, _)| report.kind == Kind::Subagent)
            })
    }

    /// The end of a subagent in the buffer, unless it started again after it.
    pub fn outcome_of(&self, task: &str) -> Option<Arc<Message>> {
        let last = self.buffer.iter().rfind(|entry| {
            entry.task("task_started") == Some(task)
                || entry.task("task_notification") == Some(task)
        })?;
        last.task("task_notification")?;
        Some(last.frame.message.clone())
    }

    /// `replaceWakeBuffer`.
    fn replace(&mut self, buffer: Vec<Entry>, dropped: &HashSet<String>) {
        self.detail = buffer
            .iter()
            .rev()
            .filter(|entry| entry.task("task_notification").is_some())
            .filter_map(|entry| str_of(&entry.message().raw, "summary"))
            .find(|summary| !summary.is_empty())
            .map(str::to_owned);
        self.buffer = buffer;
        self.reports.retain(|task, _| !dropped.contains(task));
    }

    /// `dropSettledSubagents`.
    fn drop_settled(&mut self, calls: &HashSet<String>) {
        if calls.is_empty() {
            return;
        }
        let tasks: HashSet<String> = self
            .buffer
            .iter()
            .filter(|entry| {
                str_of(&entry.message().raw, "tool_use_id").is_some_and(|id| calls.contains(id))
            })
            .filter_map(|entry| entry.task("task_started"))
            .map(str::to_owned)
            .collect();
        let kept: Vec<Entry> = self
            .buffer
            .iter()
            .filter(|entry| {
                let message = entry.message();
                let of_task = message.kind() == "system"
                    && str_of(&message.raw, "task_id").is_some_and(|task| tasks.contains(task));
                let of_call = frames::parent_tool_use(message).is_some_and(|id| calls.contains(id));
                !of_task && !of_call
            })
            .cloned()
            .collect();
        if kept.len() != self.buffer.len() {
            self.replace(kept, &tasks);
        }
    }

    /// Lines of a task that its end, or its replayed start, makes needless.
    fn discard(&mut self, task: &str, before: &Arc<Message>, subtypes: [&str; 2]) {
        let end = self.buffer.iter().position(|entry| entry.is(before));
        let mut index = 0;
        self.buffer.retain(|entry| {
            let earlier = end.is_none_or(|end| index < end);
            index += 1;
            !(earlier && subtypes.iter().any(|kind| entry.task(kind) == Some(task)))
        });
    }

    /// `discardBufferedSubagentStarts`.
    pub fn discard_starts(&mut self, task: &str, outcome: &Arc<Message>) {
        self.discard(task, outcome, ["task_started", "task_progress"]);
    }

    /// The task started in a turn: what the buffer has of it is older.
    pub fn started_in_turn(&mut self, task: &str, start: &Arc<Message>) {
        self.discard(task, start, ["task_started", "task_notification"]);
    }

    /// The end of a task whose start still waits: it waits behind it.
    pub fn follow_start(&mut self, task: &str, frame: &Frame, process: Option<ProcessId>) {
        if self.has_start(task) && !self.buffer.iter().any(|entry| entry.is(&frame.message)) {
            self.buffer.push(Entry {
                frame: frame.clone(),
                process,
                monitor_event: false,
            });
        }
    }
}

impl ClaudeEvents {
    fn live_native(&self) -> Option<String> {
        let process = self.process.as_ref()?;
        Some(process.native_thread_id.clone())
    }

    /// `bufferWakeMessage`: keeps a line that no turn takes, and asks for a run
    /// once it is clear that Claude started one.
    pub(crate) fn buffer_wake(&mut self, turn: Option<&TurnState>, mut frame: Frame) {
        let Some(native) = self.live_native() else {
            return;
        };
        let now = self.now;
        let message = frame.message.clone();
        let raw = &message.raw;
        let kind = message.kind();
        let task = str_of(raw, "task_id").unwrap_or("");
        let lifecycle_result = is_lifecycle_result(&message);
        if lifecycle_result {
            // The notice that this result answers gets no turn of its own.
            let answered = answered_run(&message);
            self.work(&native)
                .release_held(answered, turn.map(|turn| &turn.id));
        }
        let ends = is_system(&message, "task_notification");
        let work = self.work(&native);
        // Claude tells a subagent, not the main agent, about the subagent's task.
        let ends_task =
            ends && !frames::is_true(raw, "owned_by_subagent") && work.is_eligible(task);
        let starts_buffered = work.wakes.has_start(task);
        let ends_nested = ends && !ends_task && self.subagents.nested.contains(task);
        let ends_subagent = ends
            && !ends_task
            && !ends_nested
            && (self.subagents.is_running(task) || starts_buffered);
        let starts = is_system(&message, "task_started");
        let starts_known = starts && self.subagents.knows(task);
        // Claude went on with a subagent that had ended, under the same call.
        let resumes = starts_known
            && self
                .subagents
                .reopen(task, str_of(raw, "run_id"), now)
                .is_some_and(|call| call.as_deref() == str_of(raw, "tool_use_id"));
        let opens = is_system(&message, "init");
        let root = frames::is_root_turn_frame(&message);
        let is_result = kind == "result";
        if !(ends_task
            || ends_subagent
            || ends_nested
            || starts_known
            || starts && !is_shell_task(raw)
            || opens
            || matches!(kind, "assistant" | "user" | "result" | "rate_limit_event"))
        {
            return;
        }

        let wakes = &mut self.work(&native).wakes;
        let retired = wakes.latch.as_ref().and_then(|latch| latch.retired);
        if retired == Some(Retired::Unopened) && (ends_task || ends_subagent) {
            wakes.latch = None;
        } else if retired.is_some() && (root || is_result || kind == "rate_limit_event") {
            // The rest of a wake nobody wants any more.
            if lifecycle_result {
                self.set_retired(&native, Retired::Unopened);
            } else if is_result {
                wakes.latch = None;
                self.offer_buffered(&native);
            } else if root {
                wakes.drop_settled(&settled_calls([&*message].into_iter()));
                self.set_retired(&native, Retired::Opened);
            }
            return;
        }

        if ends_task {
            self.report_task(&native, raw);
        } else if ends_subagent {
            let started = |entry: &&Entry| entry.task("task_started") == Some(task);
            let title = if self.subagents.knows(task) {
                self.subagents.title(task).map(str::to_owned)
            } else {
                None
            };
            let thread = self.subagents.thread_of(task);
            let wakes = &mut self.work(&native).wakes;
            let start = wakes.buffer.iter().find(started);
            let title =
                title.or_else(|| str_of(&start?.message().raw, "description").map(str::to_owned));
            wakes.report(
                task,
                Report {
                    kind: Kind::Subagent,
                    label: title,
                    outcome: report_outcome(raw),
                    thread,
                    exit_code: None,
                },
            );
        }
        if is_result {
            frame.buffered_at = Some(now);
        }
        let monitor_event = opens && !self.scheduled_start && self.runs_monitor(&native);
        let process = self.live_process();
        let work = self.work(&native);
        let wakes = &mut work.wakes;
        if root {
            wakes.absorbed = false;
        }
        if wakes.buffer.is_empty() {
            wakes.detail = None;
        }
        if let Some(summary) = str_of(raw, "summary").filter(|s| ends && !s.is_empty()) {
            wakes.detail = Some(summary.to_owned());
        }
        wakes.buffer.push(Entry {
            frame,
            process,
            monitor_event,
        });
        if is_result
            && !lifecycle_result
            && let Some(latch) = wakes.latch.as_mut().filter(|latch| latch.end.is_none())
        {
            latch.end = Some(message.clone());
        }
        // Lines of a background subagent can come while the main agent is idle:
        // only a turn of its own, or the end of a subagent, asks for a run.
        let answers_task =
            matches!(kind, "assistant" | "user") && root && wakes.notified().next().is_some();
        if ends_task {
            work.consume(task);
        }
        if !(ends_subagent || resumes || answers_task || opens || is_result) {
            return;
        }
        self.offer_wake(&native);
        // Before the outcome of the subagent, so that a delegated task waits for
        // the run of the wake.
        if ends_subagent && turn.is_none() {
            self.emit_roster(&native, None);
        }
    }

    /// `offerWakeContinuation`.
    fn offer_wake(&mut self, native: &str) {
        let token = self.next_wake;
        let wakes = &mut self.work(native).wakes;
        let Some((thread, provider_thread)) = wakes.route.clone() else {
            return;
        };
        if wakes.latch.is_some() {
            return;
        }
        // Finished work outranks what a Monitor printed.
        let monitor_event = wakes.reports.is_empty() && is_monitor_event(&wakes.buffer);
        let end = wakes
            .buffer
            .iter()
            .find(|entry| is_wake_result(entry.message()));
        wakes.latch = Some(Latch {
            token,
            end: end.map(|entry| entry.frame.message.clone()),
            retired: None,
            monitor_event,
        });
        let reports: Vec<Report> = std::mem::take(&mut wakes.reports)
            .into_values()
            .map(|(report, _)| report)
            .collect();
        let detail = wakes.detail.clone();
        let notification = if monitor_event {
            notification::notification(&[Report {
                kind: Kind::Monitor,
                label: None,
                outcome: Outcome::Updated,
                thread: None,
                exit_code: None,
            }])
        } else {
            notification::notification(&reports)
        };
        self.next_wake += 1;
        self.act(Action::OfferWake {
            native_thread_id: native.to_owned(),
            token,
            thread,
            provider_thread,
            detail,
            notification: notification.map(Box::new),
        });
    }

    /// `offerBufferedWake`: a wake that waited behind one nobody wanted.
    fn offer_buffered(&mut self, native: &str) {
        if self.work(native).wakes.holds_wake() {
            self.offer_wake(native);
        }
    }

    fn set_retired(&mut self, native: &str, retired: Retired) {
        if let Some(latch) = &mut self.work(native).wakes.latch {
            latch.retired = Some(retired);
        }
    }

    /// The run of an [`Action::OfferWake`] was refused, or ended without
    /// starting: drops what it would have shown (`retireOfferedWake`).
    pub fn retire_wake(&mut self, native_thread_id: &str, token: u64, now: Timestamp) -> Step {
        self.now = now;
        let native = self.native_thread_id(native_thread_id).to_owned();
        let running = self.active.as_ref().map(|turn| turn.id.clone());
        let work = self.work(&native);
        let wakes = &mut work.wakes;
        let Some(latch) = wakes.latch.clone().filter(|latch| latch.token == token) else {
            return self.take();
        };
        let end = match &latch.end {
            None => wakes.buffer.len(),
            Some(end) => {
                let at = wakes.buffer.iter().position(|entry| entry.is(end));
                at.map_or(0, |at| at + 1)
            }
        };
        let later = wakes.buffer.split_off(end);
        let retired = std::mem::take(&mut wakes.buffer);
        let tasks: HashSet<String> = retired
            .iter()
            .filter_map(|entry| entry.task("task_notification"))
            .map(str::to_owned)
            .collect();
        let settled = settled_calls(retired.iter().map(Entry::message));
        // Later lines find their subagent through its start.
        let kept: Vec<Entry> = retired
            .iter()
            .filter(|entry| {
                let start = entry.task("task_started");
                let call = str_of(&entry.message().raw, "tool_use_id");
                start.is_some_and(|task| !tasks.contains(task))
                    && !call.is_some_and(|call| settled.contains(call))
            })
            .cloned()
            .chain(later)
            .collect();
        wakes.replace(kept, &tasks);
        for task in &tasks {
            work.forget(task);
        }
        work.release_held(None, running.as_ref());
        self.end_monitors_of(&tasks);
        if let Some(thread) = self.known_thread(&native).cloned() {
            self.emit_roster_of(&native, thread, None);
        }
        if latch.end.is_none() {
            let opened = if opens_turn(&retired) {
                Retired::Opened
            } else {
                Retired::Unopened
            };
            self.set_retired(&native, opened);
        } else {
            let wakes = &mut self.work(&native).wakes;
            wakes.latch = None;
            wakes.absorbed = false;
            self.offer_buffered(&native);
        }
        self.take()
    }

    /// `clearWakeStateForNativeThread`.
    pub(crate) fn clear_wake(&mut self, native: &str) {
        let wakes = &mut self.work(native).wakes;
        *wakes = Wakes {
            user_turns: wakes.user_turns,
            route: wakes.route.take(),
            ..Wakes::default()
        };
    }

    /// `markAbsorbedWake`: Claude runs one turn of the main agent at a time, so
    /// the result of a user's turn also ends a wake it took in.
    pub(crate) fn absorb_wake(&mut self, native: &str) {
        let wakes = &mut self.work(native).wakes;
        if wakes.latch.as_ref().is_some_and(|l| l.retired.is_some()) {
            wakes.latch = None;
            return;
        }
        let last_result = wakes
            .buffer
            .iter()
            .rposition(|entry| entry.message().kind() == "result");
        let open = &wakes.buffer[last_result.map_or(0, |at| at + 1)..];
        let last = open
            .iter()
            .rfind(|entry| frames::is_root_turn_frame(entry.message()));
        let Some(last) = last.map(|entry| entry.frame.message.clone()) else {
            return;
        };
        wakes.absorbed = true;
        if let Some(latch) = wakes.latch.as_mut().filter(|latch| latch.end.is_none()) {
            latch.end = Some(last);
        }
    }

    /// Gives a continuation the lines that waited for it.
    pub(crate) fn drain_wake(&mut self, active: &mut Option<Box<TurnState>>) {
        let Some(turn) = active.as_deref() else {
            return;
        };
        let native = turn.native_thread_id.clone();
        let resume = turn.input().resume;
        let run = turn.input().run_id.clone();
        let wakes = &mut self.work(&native).wakes;
        let latch = wakes.latch.take();
        // A run that was announced as a Monitor's output leaves a wake behind it
        // to a run of its own.
        let own_end = latch
            .as_ref()
            .filter(|latch| latch.monitor_event)
            .and_then(|latch| latch.end.as_ref())
            .and_then(|end| wakes.buffer.iter().position(|entry| entry.is(end)))
            .filter(|end| wakes.is_wake(&wakes.buffer[end + 1..]));
        let leaves_wake = own_end.is_some();
        let count = own_end.map_or(wakes.buffer.len(), |end| end + 1);
        let drained: Vec<Entry> = wakes.buffer[..count].to_vec();
        let absorbed = if leaves_wake {
            latch
                .and_then(|latch| latch.end)
                .is_none_or(|end| end.kind() != "result")
        } else {
            std::mem::take(&mut wakes.absorbed)
        };
        // The wakes of subagents that were owed are this run's work now.
        let owed_subagent = self.known_thread(&native).is_some_and(|thread| {
            thread
                .pending_background_tasks
                .iter()
                .any(|task| self.subagents.knows(crate::background::task_id(task)))
        });
        if owed_subagent {
            self.emit_roster(&native, active.as_deref());
        }
        if drained.is_empty() {
            if !resume {
                self.end_wake(active, Status::Completed);
            }
            return;
        }

        // The result comes last: lines after it belong to this turn too. The one
        // of a turn that did nothing must not end the turn that follows it.
        let last_result = drained
            .iter()
            .rposition(|entry| entry.message().kind() == "result");
        let next_turn_opens = last_result.is_some_and(|at| {
            let message = drained[at].message();
            frames::num_turns(message) == Some(0.0)
                && ResultFrame::of(message).is_some_and(|result| {
                    !result.is_error() && result.status(None) == Status::Completed
                })
                && drained[at + 1..]
                    .iter()
                    .any(|entry| is_system(entry.message(), "init"))
        });
        let result = drained
            .iter()
            .rposition(|entry| is_wake_result(entry.message()))
            .or(last_result)
            .filter(|_| !next_turn_opens)
            .map(|at| drained[at].frame.clone());
        let work = self.work(&native);
        let ends_task = drained
            .iter()
            .filter_map(|entry| entry.task("task_notification"))
            .any(|task| work.is_buffered(task));
        for entry in &drained {
            // A line before it can have made it needless.
            let buffer = &self.work(&native).wakes.buffer;
            let Some(waiting) = buffer.iter().find(|e| e.is(&entry.frame.message)) else {
                continue;
            };
            if waiting.message().kind() != "result" {
                let frame = waiting.frame.clone();
                self.receive(active, frame);
            }
            let buffer = &mut self.work(&native).wakes.buffer;
            buffer.retain(|e| !e.is(&entry.frame.message));
        }

        let started = active.as_ref().is_some_and(|turn| turn.wake_started);
        let source = drained
            .iter()
            .rfind(|entry| frames::is_root_turn_frame(entry.message()))
            .map(|entry| entry.process);
        if let Some(result) = result {
            self.receive(active, result);
        } else if absorbed || ends_task && !started {
            self.end_wake(active, Status::Completed);
        } else if started && !resume && source.is_some_and(|from| from != self.live_process()) {
            // The process that wrote this half answer is gone.
            let tasks: Vec<String> = self.subagents.running().map(str::to_owned).collect();
            for task in tasks {
                let change = Change {
                    only_if_running_in: Some(Some(run.clone())),
                    ..Change::new(&task, Status::Cancelled)
                };
                if let Some(turn) = active.as_deref_mut() {
                    self.update_subagent(turn, change);
                }
            }
            self.end_wake(active, Status::Interrupted);
        } else {
            if !started
                && !resume
                && let Some(turn) = active.as_deref_mut()
            {
                turn.wake_deadline =
                    Timestamp::from_epoch_millis(self.now.epoch_millis() + DEADLINE_MS);
            }
            return;
        }
        if leaves_wake {
            self.offer_buffered(&native);
        }
    }

    fn end_wake(&mut self, active: &mut Option<Box<TurnState>>, status: Status) {
        if let Some(turn) = active.as_deref_mut().filter(|turn| !turn.ended) {
            self.finalize(turn, Ending::new(status));
        }
    }

    /// A continuation whose wake never opened its turn ends.
    pub(crate) fn end_if_never_opened(&mut self, turn: &mut TurnState) {
        let due = turn
            .wake_deadline
            .is_some_and(|due| due.epoch_millis() <= self.now.epoch_millis());
        if !due {
            return;
        }
        turn.wake_deadline = None;
        let live = self
            .process
            .as_ref()
            .is_some_and(|process| process.id == turn.process && !process.stopping);
        if live && !turn.wake_started && !turn.interrupted && !turn.ended {
            self.finalize(turn, Ending::new(Status::Completed));
        }
    }

    /// The outcome of a subagent was applied while its line waits: replaying the
    /// line must not apply it again.
    pub(crate) fn mark_applied(&mut self, native: &str, message: &Arc<Message>) {
        let mut buffer = self.work(native).wakes.buffer.iter_mut();
        if let Some(entry) = buffer.find(|entry| entry.is(message)) {
            entry.frame.applied = true;
        }
    }

    pub(crate) fn has_buffered_start(&self, native: &str, task: &str) -> bool {
        self.work_of(native)
            .is_some_and(|work| work.wakes.has_start(task))
    }

    /// `settledTurnForSubagentFrame`: whether a line that came after the turn
    /// is of a subagent, or a call, it left running.
    pub(crate) fn is_of_settled_turn(&self, native: &str, message: &Message) -> bool {
        let Some(settled) = self.settled(native) else {
            return false;
        };
        let results = tool_results(message);
        if message.kind() == "user"
            && !results.is_empty()
            && results.len() == frames::blocks(message).len()
            && results
                .iter()
                .all(|result| self.find_tool_call(settled, result.tool_use_id).is_some())
        {
            return true;
        }
        let parent = frames::parent_tool_use(message);
        let task = if is_system(message, "task_progress") {
            str_of(&message.raw, "task_id")
        } else {
            parent.and_then(|parent| self.subagents.task_of_tool_use(parent))
        };
        let returned = |id: &str| results.iter().any(|result| result.tool_use_id == id);
        let buffer = self.work_of(native).map(|work| &work.wakes.buffer);
        let starts = || {
            let entries = buffer.into_iter().flatten();
            entries.filter_map(|entry| {
                let raw = &entry.message().raw;
                entry
                    .task("task_started")
                    .filter(|_| !is_shell_task(raw))
                    .map(|task| (task, str_of(raw, "tool_use_id")))
            })
        };
        if starts().any(|(started, call)| {
            Some(started) == task || call.is_some_and(|call| Some(call) == parent || returned(call))
        }) {
            return false;
        }
        let Some(task) = task else {
            return parent.is_some();
        };
        if !results.is_empty() && starts().any(|(_, call)| call.is_none()) {
            return false;
        }
        self.subagents.is_running(task)
    }
}

/// `isClaudeLocalCommandEcho`: what the CLI answers to a request such as a new
/// model. It is no part of a wake.
pub(crate) fn is_local_command_echo(message: &Message) -> bool {
    message.kind() == "user"
        && frames::is_true(&message.raw, "isReplay")
        && frames::content(message)
            .as_str()
            .is_some_and(|text| text.starts_with("<local-command-stdout>"))
}

/// `isClaudeConversationNotFoundResult`: `--resume` failed, and the CLI exits.
pub(crate) fn is_conversation_not_found(message: &Message) -> bool {
    ResultFrame::of(message).is_some_and(|result| {
        !result.success()
            && result
                .errors()
                .iter()
                .any(|error| error.starts_with("No conversation found with session ID:"))
    })
}
