//! What a line of the CLI means for the turn.

use serde_json::Value;
use talia_agent_names::stored_call;
use talia_contracts::{
    ContextBreakdownEntry, OrchestrationV2NotificationSource,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as NotificationOutcome,
    OrchestrationV2NotificationSourceSystem, OrchestrationV2ProviderGoalStatus, lit,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::{AdapterEvent, ModelCooldown, SteerStatus};

use crate::api::{Action, ProcessId};
use crate::assistant::Published;
use crate::background::report_outcome;
use crate::failure::{self, Class, NewFailure, regex};
use crate::finish::{Ending, join_texts, new_goal};
use crate::frames::{
    self, ResultFrame, SYNTHETIC, collapse_whitespace, is_system, is_true, str_of,
};
use crate::items::{Common, Status, Strong, Weak, item, item_id, native_ref, node_id, non_blank};
use crate::notification::{Kind, Report};
use crate::output::tool_results;
use crate::present::{mcp_presentation, streamed_field, tool_use_meta};
use crate::session::{ClaudeEvents, EchoMode, Goal, steer_event};
use crate::subagents::{Change, Launch};
use crate::tools::{ToolCall, ToolKind, tool_uses};
use crate::turn::{
    AssistantLimit, Compaction, Frame, Retry, StreamUsage, StreamedTool, TurnState, is_continuation,
};
use crate::usage::{self, ContextUsage, LedgerUsage};
use crate::wakes::{is_conversation_not_found, is_local_command_echo};
use crate::workflow;

type Active = Option<Box<TurnState>>;

const STREAMED_JSON_MAX: usize = 2048;

/// Whether extra usage pays for what the limit would refuse.
fn overage_allowed(info: &Value) -> bool {
    matches!(
        str_of(info, "overageStatus"),
        Some("allowed" | "allowed_warning")
    ) || is_true(info, "isUsingOverage")
        || is_true(info, "overageInUse")
}

/// `Math.trunc` of a count, at least `min`.
fn whole(message: &Value, key: &str, min: i64) -> i64 {
    let number = message.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    (number.trunc() as i64).max(min)
}

/// `claudeTaskOutcome`.
pub(crate) fn task_outcome(message: &Value) -> Status {
    match str_of(message, "status") {
        Some("completed") => Status::Completed,
        Some("stopped") => Status::Cancelled,
        _ => Status::Failed,
    }
}

/// Background shells, which are no subagents (`isClaudeNonSubagentTask`).
pub(crate) fn is_shell_task(message: &Value) -> bool {
    str_of(message, "task_type") == Some("local_bash")
}

/// 1 for a subagent of the main agent.
fn spawn_depth(message: &Value) -> f64 {
    let depth = message.get("spawn_depth").and_then(Value::as_f64);
    depth.unwrap_or(1.0)
}

/// `nextClaudeGoal`: `None` when the line changes nothing.
fn next_goal(current: Option<&Goal>, message: &talia_claude_cli::Message) -> Option<Option<Goal>> {
    regex!(
        ACTIVE,
        r"(?s)^Goal active: (.+?) \((?:not yet evaluated|([0-9]+) turns?)\)"
    );
    let content = str_of(&message.raw, "content").unwrap_or("");
    if is_system(message, "informational")
        && content.starts_with("Goal cleared after an unrecoverable error (")
    {
        return Some(None);
    }
    if message.kind() == "assistant" {
        if !frames::is_root(message) || frames::model(message) != SYNTHETIC {
            return None;
        }
        let text = frames::text_of(frames::content(message));
        let text = js::trim(&text);
        if let Some(objective) = text.strip_prefix("Goal set: ") {
            return non_blank(objective).map(|objective| {
                Some(Goal {
                    checks: Some(Some(0)),
                    ..new_goal(objective)
                })
            });
        }
        if text.starts_with("Goal cleared: ") || text.starts_with("No goal set") {
            return Some(None);
        }
        let active = ACTIVE.captures(text)?;
        let objective = non_blank(&active[1])?;
        let known = current.filter(|goal| goal.objective == objective).cloned();
        return Some(Some(Goal {
            status: OrchestrationV2ProviderGoalStatus::Active,
            checks: Some(Some(
                active
                    .get(2)
                    .and_then(|count| count.as_str().parse().ok())
                    .unwrap_or(0),
            )),
            ..known.unwrap_or_else(|| new_goal(objective))
        }));
    }
    let current = current?;
    let feedback = frames::stop_hook_feedback(message)?;
    let check = feedback.strip_prefix(&format!("[{}]: ", current.objective))?;
    Some(Some(Goal {
        status: OrchestrationV2ProviderGoalStatus::Active,
        checks: Some(Some(current.checks.flatten().unwrap_or(0) + 1)),
        last_check: Some(Some(js::trim(check).to_owned())),
        ..current.clone()
    }))
}

/// `isClaudeGoalAcknowledgement`.
fn acknowledges_goal(message: &talia_claude_cli::Message, text: &str) -> bool {
    let text = js::trim(text);
    frames::is_root(message)
        && frames::model(message) == SYNTHETIC
        && (text.starts_with("Goal set: ") || text.starts_with("Goal cleared: "))
}

/// `isClaudeResultForOtherTurn`.
fn answers_other_turn(
    turn: &TurnState,
    prompt: &str,
    message: &talia_claude_cli::Message,
    echo: EchoMode,
) -> bool {
    let echoed = frames::echoed_prompts(message);
    if !echoed.is_empty() {
        return !echoed
            .iter()
            .any(|uuid| *uuid == prompt || turn.steer_uuids.contains(*uuid));
    }
    echo != EchoMode::Unknown
        && message
            .raw
            .get("origin")
            .is_some_and(|origin| str_of(origin, "kind") != Some("human"))
}

/// `claudeSignedOutMessage` without a folder of its own for the settings.
const SIGNED_OUT: &str = "Claude could not authenticate. Sign in to Claude Code in this provider's \
     settings, or run `claude auth login` on this environment's machine, then start a new thread. \
     For API-key authentication, check this instance's configured credentials.";

impl ClaudeEvents {
    /// The adapter read the app of a call whose result comes next: the result
    /// is stored with its reference.
    pub fn app_captured(&mut self, tool_use_id: String, reference: serde_json::Value) {
        self.apps.insert(tool_use_id, reference);
    }

    // ---- Order of arrival ----

    fn echo_mode(&mut self) -> Option<&mut EchoMode> {
        self.process.as_mut().map(|process| &mut process.echo)
    }

    /// `handleSdkMessage`: decides whether a line is this turn's, and whether
    /// it has to wait for the prompt's echo.
    pub(crate) fn receive(&mut self, active: &mut Active, frame: Frame) {
        let message = frame.message.clone();
        let Some(turn) = active.as_deref_mut() else {
            return self.route_forks(active, frame);
        };
        // The API answers again. Held lines are handled later, so this is
        // looked at on arrival.
        if message.kind() == "stream_event"
            && message
                .raw
                .get("event")
                .and_then(|event| str_of(event, "type"))
                == Some("message_start")
        {
            self.complete_retry(turn);
        }
        if !turn.pending_steers.is_empty() {
            self.accept_steers(turn, &message);
        }
        if turn.turn.prompt_uuid.is_none() && frames::is_root_turn_frame(&message) {
            turn.wake_started = true;
        }
        let Some(prompt) = turn
            .turn
            .prompt_uuid
            .clone()
            .filter(|_| !turn.ended && !turn.echo_confirmed)
        else {
            return self.route_forks(active, frame);
        };
        let echo = self.echo_mode().map_or(EchoMode::Unknown, |echo| *echo);
        if frames::echoed_prompts(&message).contains(&prompt.as_str()) {
            if matches!(echo, EchoMode::Unknown | EchoMode::Acknowledged) {
                let early = message.kind() != "result" && turn.gated_before_echo == 0;
                if let Some(echo) = self.echo_mode() {
                    *echo = if early {
                        EchoMode::Early
                    } else {
                        EchoMode::ResultOnly
                    };
                }
            }
            self.release_held_frames(active);
            return self.route_forks(active, frame);
        }
        if let Some((_, state)) =
            frames::prompt_lifecycle(&message).filter(|(uuid, _)| *uuid == prompt)
        {
            if echo == EchoMode::Unknown
                && let Some(echo) = self.echo_mode()
            {
                *echo = EchoMode::Acknowledged;
            }
            if state == "started" {
                turn.prompt_started = true;
            }
            if state == "completed" && !turn.prompt_started {
                let failure = NewFailure {
                    message: Some(
                        "Claude acknowledged the message but never started a turn for it."
                            .to_owned(),
                    ),
                    ..NewFailure::new(Class::ProviderError)
                };
                return self.finalize(turn, Ending::failed(failure.build()));
            }
        }
        if !frames::is_echo_gated(&message) {
            if !turn.held.is_empty() {
                let held = self.held_tool_uses(turn);
                if frames::frame_tool_uses(&message)
                    .iter()
                    .any(|id| held.contains(*id))
                {
                    turn.held.push(frame);
                    return;
                }
            }
            return self.route_forks(active, frame);
        }
        turn.gated_before_echo += 1;
        let is_result = message.kind() == "result";
        let echo = self.echo_mode().map_or(EchoMode::Unknown, |echo| *echo);
        if is_result && answers_other_turn(turn, &prompt, &message, echo) {
            turn.gated_before_echo = 0;
            // Work Claude did by itself before it read the prompt.
            if frames::num_turns(&message) == Some(0.0) {
                return;
            }
            let held = std::mem::take(&mut turn.held);
            if echo == EchoMode::Early {
                for frame in held.into_iter().chain([frame]) {
                    self.buffer_wake(Some(turn), frame);
                }
            } else if frames::is_task_notification_result(&message) {
                // Its lines were shown as this turn's already.
                let native = turn.native_thread_id.clone();
                self.work(&native).wakes.clear_reports();
            }
            return;
        }
        if echo != EchoMode::Early {
            return self.route_forks(active, frame);
        }
        if !is_result {
            turn.held.push(frame);
            return;
        }
        self.release_held_frames(active);
        self.route_forks(active, frame);
    }

    /// `releaseHeldRootFrames`.
    pub(crate) fn release_held_frames(&mut self, active: &mut Active) {
        let Some(turn) = active else { return };
        turn.echo_confirmed = true;
        for frame in std::mem::take(&mut turn.held) {
            self.route_forks(active, frame);
        }
    }

    /// `markSteersAccepted`.
    fn accept_steers(&mut self, turn: &mut TurnState, message: &talia_claude_cli::Message) {
        let lifecycle = frames::prompt_lifecycle(message);
        let accepted = match lifecycle {
            None => frames::echoed_prompts(message),
            Some((uuid, "started")) => vec![uuid],
            Some(_) => Vec::new(),
        };
        for uuid in accepted {
            if let Some(steer) = turn.pending_steers.shift_remove(uuid) {
                // Claude answers the steer now, and that result ends the turn.
                turn.absorb_held_result();
                // A result comes after the answer, too late to be its start.
                let at_start = message.kind() != "result";
                self.emit(steer_event(
                    turn,
                    &steer.message_id,
                    SteerStatus::Completed,
                    at_start,
                ));
            }
        }
        // Dropped unread: it stays pending and is sent as the next turn.
        if let Some((uuid, "cancelled" | "discarded" | "refused")) = lifecycle
            && let Some(steer) = turn.pending_steers.shift_remove(uuid)
        {
            self.forget_steer(turn, &steer);
            self.act(Action::SteerDropped {
                prompt_uuid: uuid.to_owned(),
            });
            if turn.pending_steers.is_empty() && turn.held_result.is_some() {
                let ending = Ending {
                    result: turn.held_result.clone(),
                    ..Ending::new(Status::Completed)
                };
                self.finalize(turn, ending);
            }
        }
    }

    /// `handleRoutedSdkMessage`: a forked skill's notification comes before its
    /// last lines, and waits for them.
    fn route_forks(&mut self, active: &mut Active, frame: Frame) {
        let message = &frame.message;
        if message.kind() == "result"
            || (message.kind() != "system" && frames::is_root_turn_frame(message))
        {
            for (_, held) in std::mem::take(&mut self.subagents.held_forks) {
                if let Some(task) = str_of(&held.message.raw, "task_id") {
                    // Lines Claude wrote after its notification.
                    self.read_fork(task);
                    self.subagents.follows.end_fork(task);
                }
                self.route(active, held);
            }
        }
        if is_system(message, "task_notification")
            && let Some(task) = str_of(&message.raw, "task_id")
            && let Some(fork) = self.subagents.forks.get(task)
            && !self.subagents.held_forks.contains_key(fork)
        {
            // The report before the fork can end.
            let fork = fork.clone();
            self.read_fork(task);
            self.subagents.held_forks.insert(fork, frame);
            return;
        }
        // A line the transcript showed first.
        if let Some(parent) = str_of(&message.raw, "parent_tool_use_id")
            && let Some(uuid) = str_of(&message.raw, "uuid").map(js::trim)
            && let Some(task) = self.subagents.task_of_tool_use(parent)
            && self.subagents.follows.shows(task, uuid)
        {
            return;
        }
        self.route(active, frame);
    }

    /// `routeSdkMessage`: lines of a subagent that came before its start follow
    /// it.
    fn route(&mut self, active: &mut Active, frame: Frame) {
        let message = frame.message.clone();
        if !is_system(&message, "task_started") {
            for held in self.subagents.release(&message) {
                self.handle(active, &held, true);
            }
        }
        self.handle(active, &frame, false);
        for held in self.subagents.release(&message) {
            self.handle(active, &held, true);
        }
    }

    /// Finds the turn a line belongs to.
    fn handle(&mut self, active: &mut Active, frame: &Frame, replayed: bool) {
        if let Some(turn) = active.take_if(|turn| turn.ended) {
            self.keep_ended(turn);
        }
        let message = &*frame.message;
        // Only the call tells a Monitor from a command, and a wake reports the
        // task before its call is replayed.
        self.track_monitors(message);
        if let Some(native) = self.process.as_ref().filter(|_| !replayed) {
            let (native, idle) = (native.native_thread_id.clone(), active.is_none());
            let now = self.now.epoch_millis();
            let scheduled = &mut self.work(&native).scheduled;
            self.scheduled_start = scheduled.follow(message, now, idle);
        }
        if is_system(message, "task_started")
            && !is_shell_task(&message.raw)
            && spawn_depth(&message.raw) > 1.0
        {
            let task = str_of(&message.raw, "task_id").unwrap_or("");
            self.subagents.nested.insert(task.to_owned());
        }
        if message.kind() == "rate_limit_event" {
            let idle = active.is_none();
            self.rate_limit(active.as_deref_mut(), &message.raw);
            if idle
                && message
                    .raw
                    .get("rate_limit_info")
                    .is_some_and(Value::is_object)
            {
                self.buffer_wake(None, frame.clone());
            }
            return;
        }
        if let Some(turn) = active {
            self.handle_in(turn, frame, replayed);
            return;
        }
        let Some(native) = self
            .process
            .as_ref()
            .map(|process| process.native_thread_id.clone())
        else {
            return;
        };
        if self.is_of_settled_turn(&native, message) {
            if let Some(mut turn) = self.take_settled(&native) {
                self.handle_in(&mut turn, frame, replayed);
                self.keep_ended(turn);
            }
            return;
        }
        if is_local_command_echo(message) || is_conversation_not_found(message) {
            return;
        }
        if is_system(message, "task_progress") {
            self.workflow_progress_between_turns(&message.raw);
        }
        if !is_system(message, "task_notification") {
            self.apply_roster(&native, message, None);
            self.buffer_wake(None, frame.clone());
            return;
        }
        // Buffered while the roster still has the task.
        self.buffer_wake(None, frame.clone());
        self.apply_roster(&native, message, None);
        let task = str_of(&message.raw, "task_id").unwrap_or("");
        // A workflow's end wakes Claude, and the turn that takes it applies it.
        if !self.subagents.knows(task)
            || self.has_buffered_start(&native, task)
            || self.subagents.is_workflow(task)
        {
            return;
        }
        if let Some(mut turn) = self.take_settled(&native) {
            self.work(&native)
                .wakes
                .discard_starts(task, &frame.message);
            let change = Change {
                tool_use: str_of(&message.raw, "tool_use_id"),
                result: self.notification_result(task, &message.raw),
                only_if_running_in: self.subagents.run_of(task),
                native_outcome: true,
                ..Change::new(task, task_outcome(&message.raw))
            };
            self.update_subagent(&mut turn, change);
            self.mark_applied(&native, &frame.message);
            self.keep_ended(turn);
        }
    }

    // ---- One line ----

    /// `handleSdkMessageFrame` for a line that has a turn. An ended turn only
    /// gets lines of its subagents and calls.
    fn handle_in(&mut self, turn: &mut TurnState, frame: &Frame, replayed: bool) {
        let message = &*frame.message;
        let raw = &message.raw;
        let kind = message.kind();
        if !turn.ended {
            if kind == "user" && frames::is_root(message) && !tool_results(message).is_empty() {
                self.deliver_held(turn);
            }
            self.watch_answer(turn, message);
            if let Some(plugin) = frames::focused_pane_plugin(message) {
                return self.refuse_pane(turn, &plugin);
            }
        }
        if kind == "stream_event" {
            if frames::is_root(message) {
                self.stream_event(turn, raw.get("event").unwrap_or(&Value::Null));
            }
            // Streams of subagents are not shown; their messages follow whole.
            return;
        }
        self.stop_hook(turn, message);
        self.track_goal(turn, message);
        if kind == "result" {
            turn.assistant.abandoned.clear();
        }
        let is_root = frames::is_root(message);
        let parent = frames::parent_tool_use(message);
        let mut snapshot = if kind == "assistant" && is_root {
            self.snapshot(turn, message)
        } else {
            Default::default()
        };
        if kind == "assistant" && is_root && !replayed {
            self.note_answer(turn, message);
        }
        if self.compaction(turn, message) || self.notice_line(turn, message, replayed) {
            return;
        }
        if is_system(message, "api_retry") {
            return self.api_retry(turn, raw);
        }
        if kind == "assistant" && !replayed {
            self.note_usage(turn, message);
        }
        if let Some(parent) = parent.filter(|parent| self.subagents.task_of(turn, parent).is_none())
        {
            return self.subagents.hold(parent, frame.clone());
        }
        if is_system(message, "background_tasks_changed") {
            let native = turn.native_thread_id.clone();
            return self.apply_roster(&native, message, Some(turn));
        }
        self.task_line(turn, frame);
        self.session_title(turn, message);
        self.start_tool_calls(turn, message, parent);
        let calls = !tool_uses(message).is_empty();
        if !turn.pending_steers.is_empty() && (calls || is_system(message, "task_started")) {
            self.act(Action::SteerWaits {
                process: turn.process,
            });
        }
        self.settle_tool_calls(turn, message, parent);

        if kind == "assistant" {
            if let Some(parent) = parent {
                return self.subagent_message(turn, parent, message);
            }
            turn.assistant.last_reply = snapshot.streamed.take().inspect(|reply| {
                snapshot.streamed = Some(reply.clone());
            });
            let text = frames::text_of(frames::content(message));
            if acknowledges_goal(message, &text) {
                turn.assistant.notices.insert(collapse_whitespace(&text));
                return;
            }
            // The compaction's item says how it went; its echo is no reply.
            if raw.get("local_command_source").is_some() && turn.is_compaction_command() {
                return;
            }
            self.whole_text(turn, message.uuid().unwrap_or(""), text, snapshot);
            return;
        }
        if let Some(result) = ResultFrame::of(message) {
            self.result(turn, frame, &result);
        }
    }

    /// Notes when a request goes out and when an answer comes.
    fn watch_answer(&mut self, turn: &mut TurnState, message: &talia_claude_cli::Message) {
        let raw = &message.raw;
        let asks = is_system(message, "status") && str_of(raw, "status") == Some("requesting")
            || frames::prompt_lifecycle(message).is_some_and(|(uuid, state)| {
                state == "started" && Some(uuid) == turn.turn.prompt_uuid.as_deref()
            });
        if asks {
            self.set_phase(None);
            turn.unanswered_since = Some(self.now);
            return;
        }
        let is_task = message.kind() == "system"
            && message
                .subtype()
                .is_some_and(|subtype| subtype.starts_with("task_"));
        // Background tasks of earlier turns go on while the request hangs. Only
        // the root starts tasks of depth 1.
        let starts_own = is_system(message, "task_started") && spawn_depth(raw) <= 1.0;
        if frames::is_root(message) && (!is_task || starts_own) {
            turn.unanswered_since = None;
            self.set_phase(None);
        }
    }

    fn refuse_pane(&mut self, turn: &mut TurnState, plugin: &str) {
        let failure = NewFailure {
            code: Some("claude_mod_ui_unsupported".to_owned()),
            message: Some(format!(
                "The Claude Code mod \"{plugin}\" is waiting for input in its terminal pane, which T3 Code cannot show. Disable the mod for sessions run from T3 Code, or run the task in the Claude Code terminal."
            )),
            ..NewFailure::new(Class::ProviderError)
        };
        if let Some(process) = &mut self.process {
            process.stopping = true;
        }
        self.finalize(turn, Ending::failed(failure.build()));
        self.act(Action::CloseProcess(turn.process));
    }

    fn rate_limit(&mut self, turn: Option<&mut TurnState>, raw: &Value) {
        let Some(info) = raw.get("rate_limit_info").filter(|info| info.is_object()) else {
            return;
        };
        self.act(Action::UsageLimits(info.clone()));
        let Some(turn) = turn else { return };
        let status = str_of(info, "status");
        let allowed = overage_allowed(info);
        let limit = str_of(info, "rateLimitType").unwrap_or("unknown");
        if status != Some("rejected") || allowed {
            if allowed || matches!(status, Some("allowed" | "allowed_warning")) {
                turn.rejected_limits.shift_remove(limit);
                turn.limit_resets.shift_remove(limit);
            }
            return;
        }
        turn.rejected_limits.insert(limit.to_owned());
        turn.limit_resets.insert(
            limit.to_owned(),
            failure::limit_reset_at(info.get("resetsAt")),
        );
        let resets_at = match info.get("resetsAt") {
            None | Some(Value::Null) => "unknown".to_owned(),
            Some(value) => crate::output::json_text(value),
        };
        let key = format!("{limit}:{resets_at}");
        if turn.announced_limits.insert(key.clone()) {
            let native_item = format!("usage-limit:{}:{key}", turn.id);
            let notice =
                failure::describe_usage_limit(info, self.now, self.overage_included.as_deref());
            self.notice(turn, &native_item, &notice);
        }
    }

    // ---- Streaming ----

    fn stream_event(&mut self, turn: &mut TurnState, event: &Value) {
        let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
        match str_of(event, "type").unwrap_or("") {
            "message_start" => {
                let started = event.get("message").unwrap_or(&Value::Null);
                let message_id = str_of(started, "id").unwrap_or("").to_owned();
                turn.reasoning.message_id = Some(message_id.clone());
                turn.reasoning.stream_blocks.clear();
                turn.assistant.stream_blocks.clear();
                turn.stream_tools.clear();
                // Calls an abandoned attempt began never run.
                let abandoned: Vec<ToolCall> = turn
                    .tool_calls
                    .values()
                    .filter(|call| call.streamed)
                    .cloned()
                    .collect();
                turn.tool_calls.retain(|_, call| !call.streamed);
                self.end_tool_calls(turn, abandoned, Status::Failed);
                let usage = started
                    .get("usage")
                    .filter(|usage| !usage.is_null())
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                turn.stream_usage = Some(StreamUsage {
                    message_id,
                    requested_at: Some(self.now),
                    usage: Some(usage.clone()),
                });
                self.emit_context_usage(turn, &ContextUsage::Request(usage), None);
            }
            "message_stop" => {
                if let Some(message_id) = turn.reasoning.message_id.clone() {
                    turn.assistant.abandoned.insert(message_id);
                }
            }
            "message_delta" => {
                let delta = event.get("usage").filter(|usage| !usage.is_null());
                if let (Some(stream), Some(delta)) = (&mut turn.stream_usage, delta)
                    && let Some(current) = &stream.usage
                {
                    let merged = usage::merge_stream_usage(current, delta);
                    stream.usage = Some(merged.clone());
                    self.emit_context_usage(turn, &ContextUsage::Request(merged), None);
                }
            }
            "content_block_start" => {
                let block = event.get("content_block").unwrap_or(&Value::Null);
                if !matches!(
                    str_of(block, "type"),
                    Some("tool_use" | "server_tool_use" | "mcp_tool_use")
                ) {
                    return self.stream_text(turn, event);
                }
                let name = stored_call(str_of(block, "name").unwrap_or(""));
                let id = str_of(block, "id").unwrap_or("");
                if matches!(&*name, "Agent" | "TodoWrite") {
                    return;
                }
                let tool = StreamedTool {
                    id: id.to_owned(),
                    name: name.clone().into_owned(),
                    json: String::new(),
                };
                turn.stream_tools.insert(index, tool);
                let input = block.get("input").unwrap_or(&Value::Null);
                self.ensure_tool_call(turn, id, &name, input, None, None, true);
            }
            "content_block_delta" => {
                let delta = event.get("delta").unwrap_or(&Value::Null);
                if str_of(delta, "type") != Some("input_json_delta") {
                    return self.stream_text(turn, event);
                }
                let chunk = str_of(delta, "partial_json").unwrap_or("");
                let Some(tool) = turn.stream_tools.get_mut(&index) else {
                    return;
                };
                tool.json.push_str(chunk);
                let field = chunk
                    .contains('"')
                    .then(|| streamed_field(&tool.json))
                    .flatten();
                if field.is_none() && js::utf16_len(&tool.json) < STREAMED_JSON_MAX {
                    return;
                }
                let tool = turn.stream_tools.remove(&index);
                if let (Some(tool), Some(field)) = (tool, field) {
                    self.ensure_tool_call(turn, &tool.id, &tool.name, &field, None, None, true);
                }
            }
            "content_block_stop" => {
                turn.stream_tools.remove(&index);
                self.stream_text(turn, event);
            }
            _ => {}
        }
    }

    /// `emitContextUsage`: how full the context window is. `breakdown` is
    /// what fills it; empty says that what was said before no longer holds.
    fn emit_context_usage(
        &mut self,
        turn: &mut TurnState,
        usage: &ContextUsage,
        breakdown: Option<Vec<ContextBreakdownEntry>>,
    ) {
        let max_tokens = self.context_window(&turn.input().model_selection);
        let requested_at = turn
            .stream_usage
            .as_ref()
            .and_then(|stream| stream.requested_at);
        let Some(mut token_usage) = usage::context_usage(
            usage,
            max_tokens,
            &turn.turn.auto_compact_window,
            requested_at,
            self.now,
        ) else {
            return;
        };
        if matches!(usage, ContextUsage::Request(_)) {
            turn.compaction_tokens = None;
        }
        token_usage.breakdown = breakdown.map(Some);
        let mut record = turn.record(Status::Running, None);
        record.native_turn_ref = Some(native_ref(&turn.native_turn_id, Strong));
        record.token_usage = Some(Some(token_usage));
        self.emit(AdapterEvent::TurnUpdated {
            thread: Some(turn.input().thread_id.clone()),
            turn: Box::new(record),
            retained_requests: None,
        });
    }

    // ---- Whole messages ----

    /// A blocking Stop hook continued a turn Claude had ended.
    fn stop_hook(&mut self, turn: &mut TurnState, message: &talia_claude_cli::Message) {
        let Some(feedback) = frames::stop_hook_feedback(message) else {
            return;
        };
        if next_goal(self.goal_of(turn).as_ref(), message).is_some() {
            return;
        }
        self.publish_answer(turn);
        let native_item = match message.uuid() {
            Some(uuid) => uuid.to_owned(),
            None => format!("stop-hook:{}:{}", turn.id, turn.item_count()),
        };
        const TITLE: &str = "Stop hook asked Claude to continue";
        let strength = if message.uuid().is_some() {
            Strong
        } else {
            Weak
        };
        let common = Common {
            ordinal: turn.ordinal(&native_item),
            title: Some(TITLE.to_owned()),
            native: Some(native_ref(&native_item, strength)),
            ..turn.common(&native_item, self.now)
        };
        let Some(summary) = non_blank(TITLE) else {
            return;
        };
        self.emit_item(item!(Notification, OrchestrationV2TurnItemNotification, common, {
            source: OrchestrationV2NotificationSource::System(
                OrchestrationV2NotificationSourceSystem { kind: lit::System, launched_thread_id: None },
            ),
            source_run_id: None,
            outcome: NotificationOutcome::Updated,
            summary: summary,
            detail: Some(Some(js::trim(&feedback).to_owned())),
            detail_truncated: None,
        }));
    }

    fn goal_of(&self, turn: &TurnState) -> Option<Goal> {
        self.goals.get(&turn.native_thread_id).cloned().flatten()
    }

    /// `trackClaudeGoal`.
    fn track_goal(&mut self, turn: &mut TurnState, message: &talia_claude_cli::Message) {
        let current = self.goal_of(turn);
        let is_active = current
            .as_ref()
            .is_some_and(|goal| goal.status == OrchestrationV2ProviderGoalStatus::Active);
        if is_active
            && message.kind() == "assistant"
            && frames::is_root(message)
            && frames::model(message) != SYNTHETIC
        {
            turn.goal_checked = true;
        }
        if is_system(message, "notification")
            && str_of(&message.raw, "key") == Some("stop-hook-block-cap")
        {
            turn.goal_checked = false;
        }
        let Some(next) = next_goal(current.as_ref(), message).filter(|next| *next != current)
        else {
            return;
        };
        let native = turn.native_thread_id.clone();
        self.goals.insert(native.clone(), next.clone());
        if let Some(mut thread) = self.known_thread(&native).cloned() {
            thread.goal = next.into();
            thread.updated_at = self.now;
            self.remember_thread(thread.clone());
            self.emit_thread(thread, None);
        }
    }

    /// Model, position and refusals of a whole message of the main agent.
    fn note_answer(&mut self, turn: &mut TurnState, message: &talia_claude_cli::Message) {
        let raw = &message.raw;
        let model = frames::model(message);
        if !model.is_empty() && model != SYNTHETIC {
            turn.root_models.insert(model.to_owned());
            turn.executed_model = Some(self.config.models.reported_slug(model));
        }
        turn.cursor = message.uuid().map(str::to_owned);
        let error = str_of(raw, "error");
        turn.assistant_limit = (error == Some("rate_limit")).then(|| {
            let info = raw
                .get("api_error_params")
                .and_then(|params| params.get("rate_limit_info"))
                .filter(|info| str_of(info, "status") == Some("rejected"))
                .filter(|info| !overage_allowed(info));
            AssistantLimit {
                kind: info.map(|info| {
                    str_of(info, "rateLimitType")
                        .unwrap_or("unknown")
                        .to_owned()
                }),
                reset_at: info.and_then(|info| failure::limit_reset_at(info.get("resetsAt"))),
            }
        });
        if error == Some("authentication_failed") {
            turn.authentication_failure = Some(
                self.config
                    .lookup
                    .signed_out_message()
                    .unwrap_or_else(|| SIGNED_OUT.to_owned()),
            );
        }
    }

    /// Usage of a whole message, and the model of a subagent.
    fn note_usage(&mut self, turn: &mut TurnState, message: &talia_claude_cli::Message) {
        let model = frames::model(message);
        if model != SYNTHETIC {
            self.complete_retry(turn);
        }
        let snapshot = frames::api_message(message, "usage")
            .filter(|usage| !usage.is_null() && frames::is_root(message) && model != SYNTHETIC);
        if let Some(snapshot) = snapshot {
            let message_id = frames::message_id(message);
            let known = turn
                .stream_usage
                .as_mut()
                .filter(|stream| stream.message_id == message_id);
            let update = match known {
                None => {
                    turn.stream_usage = Some(StreamUsage {
                        message_id: message_id.to_owned(),
                        requested_at: None,
                        usage: Some(snapshot.clone()),
                    });
                    Some(snapshot.clone())
                }
                Some(stream) => {
                    let update = stream
                        .usage
                        .as_ref()
                        .filter(|usage| {
                            usage::input_tokens(usage) == 0 && usage::input_tokens(snapshot) > 0
                        })
                        .map(|streamed| {
                            let output = |usage: &Value| usage::count(usage.get("output_tokens"));
                            let most = output(snapshot).max(output(streamed)).unwrap_or(0);
                            let mut usage = snapshot.clone();
                            usage["output_tokens"] = most.into();
                            usage
                        });
                    if let Some(update) = &update {
                        stream.usage = Some(update.clone());
                    }
                    update
                }
            };
            if let Some(usage) = update {
                self.emit_context_usage(turn, &ContextUsage::Request(usage), None);
            }
        }
        let model = js::trim(model);
        let Some(parent) = message
            .parent_tool_use_id()
            .filter(|_| !model.is_empty() && model != SYNTHETIC)
        else {
            return;
        };
        let model = self.config.models.slug(model);
        match self.subagents.task_of(turn, parent) {
            None => {
                let launch = Launch {
                    model: Some(model),
                    ..Launch::default()
                };
                self.subagents.remember(parent, launch);
            }
            Some(task) => {
                if self.subagents.is_running(&task) && self.subagents.model(&task) != Some(&model) {
                    let change = Change {
                        tool_use: Some(parent),
                        model: Some(model),
                        ..Change::new(&task, Status::Running)
                    };
                    self.update_subagent(turn, change);
                }
            }
        }
    }

    /// Compaction and `/clear`. Whether the line was only about that.
    fn compaction(&mut self, turn: &mut TurnState, message: &talia_claude_cli::Message) -> bool {
        let raw = &message.raw;
        let now = self.now;
        let is_status = is_system(message, "status");
        let status = str_of(raw, "status");
        let result = str_of(raw, "compact_result");
        if is_status
            && (result.is_some()
                || (raw.get("status") == Some(&Value::Null) && raw.get("permissionMode").is_none()))
        {
            // One the CLI gave up for our interrupt is reported as failed too.
            let failed = result == Some("failed") && !turn.interrupted;
            let error = str_of(raw, "compact_error").map(str::to_owned);
            if result.is_some() {
                turn.compaction_failure = failed.then(|| error.clone());
            }
            if let Some(mut compaction) = turn
                .compaction
                .take_if(|compaction| compaction.status == Status::Running)
            {
                (compaction.status, compaction.title) = match result {
                    Some("success") => (Status::Completed, "Context compacted"),
                    _ if failed => (Status::Failed, "Context compaction failed"),
                    _ => (Status::Interrupted, "Context compaction stopped"),
                };
                if let Some(error) = error.filter(|error| failed && !error.is_empty()) {
                    compaction.summary = Some(error);
                }
                compaction.completed_at = Some(now);
                compaction.updated_at = now;
                self.emit_compaction(turn, &compaction, (None, None));
                if result == Some("success") {
                    turn.compaction = Some(compaction);
                } else {
                    self.compaction_stopped(turn);
                }
            }
        }
        if message.kind() == "conversation_reset" {
            self.forget_app_context(turn);
            if let Some(stream) = &mut turn.stream_usage {
                stream.usage = None;
            }
            turn.compaction_tokens = Some(0);
            self.emit_context_usage(turn, &ContextUsage::Tokens(0), None);
            return true;
        }
        let begins = is_status && status == Some("compacting");
        let boundary = is_system(message, "compact_boundary");
        if !begins && !boundary {
            return false;
        }
        if begins
            && turn
                .compaction
                .as_ref()
                .is_some_and(|compaction| compaction.status == Status::Running)
        {
            return true;
        }
        let known = turn.compaction.take().filter(|_| boundary);
        let mut compaction = known.unwrap_or_else(|| {
            let native_id = message.uuid().unwrap_or("").to_owned();
            Compaction {
                ordinal: turn.ordinal(&native_id),
                native_id,
                status: Status::Running,
                title: "Compacting context",
                started_at: now,
                completed_at: None,
                updated_at: now,
                summary: None,
            }
        });
        if begins {
            self.compaction_started(turn);
            self.emit_compaction(turn, &compaction, (None, None));
            turn.compaction = Some(compaction);
            return true;
        }
        let metadata = raw.get("compact_metadata").unwrap_or(&Value::Null);
        let whole = metadata.get("preserved_segment").is_none()
            && metadata.get("preserved_messages").is_none();
        self.compaction_done(turn, whole);
        self.forget_app_context(turn);
        let previous = turn
            .stream_usage
            .as_mut()
            .and_then(|stream| stream.usage.take());
        let tokens = |key: &str| {
            metadata
                .get(key)
                .and_then(Value::as_f64)
                .map(|tokens| (tokens + 0.5).floor() as u64)
        };
        let after = tokens("post_tokens").filter(|tokens| *tokens > 0);
        turn.compaction_tokens = after;
        let compacted = after
            .map(ContextUsage::Tokens)
            .or_else(|| previous.map(ContextUsage::Request))
            .or_else(|| tokens("pre_tokens").map(ContextUsage::Tokens));
        // The categories measured before are of a conversation that is gone.
        if let Some(compacted) = compacted {
            self.emit_context_usage(turn, &compacted, Some(Vec::new()));
        }
        compaction.status = Status::Completed;
        compaction.title = "Context compacted";
        compaction.completed_at = compaction.completed_at.or(Some(now));
        compaction.updated_at = now;
        let before = metadata.get("pre_tokens").and_then(Value::as_u64);
        self.emit_compaction(turn, &compaction, (before, after));
        true
    }

    /// Notices of the CLI and of a model that refused.
    fn notice_line(
        &mut self,
        turn: &mut TurnState,
        message: &talia_claude_cli::Message,
        replayed: bool,
    ) -> bool {
        let raw = &message.raw;
        let refusal = is_system(message, "model_refusal_fallback");
        let level = str_of(raw, "level");
        if !refusal && !(is_system(message, "informational") && level != Some("info")) {
            return false;
        }
        let restriction = raw.get("model_restriction");
        let switched = if refusal {
            str_of(raw, "original_model")
                .zip(str_of(raw, "fallback_model"))
                .filter(|_| str_of(raw, "scope") != Some("local"))
        } else {
            restriction.and_then(|restriction| {
                str_of(restriction, "requested_model").zip(str_of(restriction, "effective_model"))
            })
        };
        if let Some((from, to)) = switched.filter(|_| !replayed) {
            self.model_switched(turn, from, to);
        }
        let content = str_of(raw, "content").unwrap_or("");
        turn.assistant.notices.insert(content.to_owned());
        // A Stop hook's message comes after every turn and says nothing new.
        let passive = !refusal
            && level == Some("notice")
            && content.starts_with("Stop says: ")
            && !is_true(raw, "prevent_continuation");
        if !passive {
            let uuid = message.uuid().unwrap_or("");
            self.titled_notice(turn, uuid, content, content, true);
        }
        true
    }

    /// The CLI goes on with another model than the thread's.
    fn model_switched(&mut self, turn: &mut TurnState, from: &str, to: &str) {
        let models = &self.config.models;
        let slug = |id: &str| models.reported_slug(usage::without_1m_suffix(js::trim(id)));
        let selection = &turn.input().model_selection;
        let (from, to) = (slug(from), slug(to));
        let running = turn
            .switched_model
            .clone()
            .unwrap_or_else(|| slug(&models.api_model_id(selection)));
        if from.is_empty() || from == to || from != running {
            return;
        }
        let Some(model) = non_blank(&to) else {
            return;
        };
        let event = AdapterEvent::ModelSelectionUpdated {
            thread: turn.input().thread_id.clone(),
            instance: selection.instance_id.clone(),
            model: Some((from, to.clone())),
            changes: Vec::new(),
        };
        let switched = ModelSelection {
            model,
            ..selection.clone()
        };
        turn.switched_model = Some(to);
        self.emit(event);
        self.act(Action::ModelSwitched {
            process: turn.process,
            selection: Box::new(switched),
        });
    }

    fn api_retry(&mut self, turn: &mut TurnState, raw: &Value) {
        let retry = ProviderRetry {
            attempt: whole(raw, "attempt", 1).unsigned_abs(),
            max_attempts: Some(whole(raw, "max_retries", 1).unsigned_abs()),
            retry_delay_ms: Some(whole(raw, "retry_delay_ms", 0).unsigned_abs()),
        };
        let failure = failure::from_api_retry(raw);
        let previous = turn.retry.take();
        let ordinal = match &previous {
            Some(previous) => previous.ordinal,
            None => turn.ordinal(&format!("terminal-failure:{}", turn.id)),
        };
        let started_at = previous.map_or(self.now, |previous| previous.started_at);
        let item = failure::retry_item(
            turn,
            ordinal,
            &failure,
            &retry,
            Status::Running,
            started_at,
            self.now,
        );
        turn.retry = Some(Retry {
            retry,
            failure,
            started_at,
            last_attempt_at: self.now,
            ordinal,
        });
        self.emit_item(item);
    }

    // ---- Tasks ----

    /// `claudeNotificationResult`: a summary that only repeats the title is no
    /// result.
    pub(crate) fn notification_result(&self, task: &str, raw: &Value) -> Option<String> {
        str_of(raw, "summary")
            .filter(|summary| self.subagents.title(task) != Some(*summary))
            .map(str::to_owned)
    }

    fn task_line(&mut self, turn: &mut TurnState, frame: &Frame) {
        let message = &*frame.message;
        let raw = &message.raw;
        if message.kind() != "system" {
            return;
        }
        let native = turn.native_thread_id.clone();
        let task = str_of(raw, "task_id").unwrap_or("");
        let tool_use = str_of(raw, "tool_use_id");
        let description = str_of(raw, "description").unwrap_or("");
        let in_background = raw.get("is_backgrounded") == Some(&Value::Bool(true));
        match message.subtype().unwrap_or("") {
            "task_started" if is_shell_task(raw) => {
                turn.ignored_tasks.insert(task.to_owned());
                let call = tool_use.and_then(|id| self.find_tool_call(turn, id));
                match call {
                    Some(call) if in_background => {
                        let call = ToolCall {
                            backgrounded: true,
                            ..call
                        };
                        self.keep_tool_call(turn, call);
                    }
                    Some(call) if call.kind() == ToolKind::Command => {
                        if let Some(process) = self.live_process() {
                            self.act(Action::TailOutput {
                                process,
                                node: node_id(&call.id),
                                item: item_id(&call.id),
                                thread: call.thread_id,
                                session_id: message.session_id().unwrap_or("").to_owned(),
                                task_id: task.to_owned(),
                            });
                        }
                    }
                    _ => {}
                }
                self.apply_roster(&native, message, Some(turn));
            }
            "task_started" => {
                if in_background && !self.subagents.nested.contains(task) {
                    self.subagents.backgrounded.insert(task.to_owned());
                }
                let launch = tool_use
                    .map(|tool_use| self.subagents.take_launch(tool_use))
                    .unwrap_or_default();
                let owner = launch
                    .owner_tool_use
                    .and_then(|owner| self.subagents.task_of(turn, &owner));
                // Without a model of its own it runs on its owner's.
                let owners = owner
                    .as_deref()
                    .and_then(|owner| self.subagents.model(owner));
                let model = launch.model.or_else(|| owners.map(str::to_owned));
                let is_workflow = str_of(raw, "task_type") == Some(workflow::TASK_TYPE);
                if let Some(call) = tool_use {
                    self.recover_resumed(turn, task, call, description);
                }
                let change = Change {
                    tool_use,
                    workflow_frame: is_workflow.then_some(raw),
                    workflow_name: str_of(raw, "workflow_name")
                        .map(js::trim)
                        .filter(|name| is_workflow && !name.is_empty())
                        .map(str::to_owned),
                    prompt: str_of(raw, "prompt").map(str::to_owned),
                    title: Some(description.to_owned()),
                    model,
                    effort: launch.effort,
                    owner,
                    reopen: true,
                    native_run: str_of(raw, "run_id").map(str::to_owned),
                    ..Change::new(task, Status::Running)
                };
                self.update_subagent(turn, change);
                // A `context: fork` skill names no call; its lines use this id.
                if let Some(skill) = js::trim(description).strip_prefix('/').filter(|skill| {
                    !skill.is_empty()
                        && tool_use.is_none()
                        && str_of(raw, "task_type") == Some("local_agent")
                        && spawn_depth(raw) <= 1.0
                }) {
                    let fork = format!("forked-command-{skill}");
                    self.subagents.set_tool_use(&fork, task);
                    self.subagents.forks.insert(task.to_owned(), fork);
                    self.follow_fork(turn, task);
                }
                self.work(&native)
                    .wakes
                    .started_in_turn(task, &frame.message);
                self.follow_effort(turn, task);
            }
            "task_progress" => {
                let progress = js::trim(description);
                // A workflow's description says little without its snapshot.
                let telling = workflow::has_snapshot(raw)
                    || !progress.is_empty() && !self.subagents.is_workflow(task);
                if telling && !turn.ignored_tasks.contains(task) && !self.work(&native).runs(task) {
                    let change = Change {
                        tool_use,
                        progress: (!progress.is_empty()).then(|| progress.to_owned()),
                        workflow_frame: Some(raw),
                        ..Change::new(task, Status::Running)
                    };
                    self.update_subagent(turn, change);
                }
            }
            "task_notification" => {
                let shell = self.end_of_task(turn, frame, task);
                if shell || turn.ignored_tasks.contains(task) || frame.applied {
                    return;
                }
                // A forked skill's summary is only its name; its last reply is
                // the report.
                let result = if self.subagents.forks.remove(task).is_some() {
                    self.subagents.last_text(task).map(str::to_owned)
                } else {
                    self.notification_result(task, raw)
                };
                let change = Change {
                    tool_use,
                    result,
                    workflow_frame: Some(raw),
                    native_outcome: true,
                    ..Change::new(task, task_outcome(raw))
                };
                self.update_subagent(turn, change);
            }
            _ => {}
        }
    }

    /// What the end of a task means for the background work. Whether it was a
    /// command or a Monitor.
    fn end_of_task(&mut self, turn: &TurnState, frame: &Frame, task: &str) -> bool {
        let message = &*frame.message;
        let native = turn.native_thread_id.clone();
        let process = self.live_process();
        let registered = self.subagents.knows(task);
        let work = self.work(&native);
        if !registered {
            work.wakes.follow_start(task, frame, process);
        } else if !frame.applied {
            work.wakes.discard_starts(task, &frame.message);
        }
        let shell = work.knows(task);
        if is_continuation(turn.input()) {
            // This run is the one that tells about it.
        } else if shell {
            self.report_task(&native, &message.raw);
        } else if self.subagents.backgrounded.contains(task) {
            let report = Report {
                kind: Kind::Subagent,
                label: self.subagents.title(task).map(str::to_owned),
                outcome: report_outcome(&message.raw),
                thread: self.subagents.thread_of(task),
                exit_code: None,
            };
            self.work(&native).wakes.report(task, report);
        }
        self.subagents.backgrounded.remove(task);
        self.apply_roster(&native, message, Some(turn));
        if shell {
            self.work(&native).forget_buffered(task);
        }
        shell
    }

    /// `/rename` typed as a prompt names the thread too.
    fn session_title(&mut self, turn: &mut TurnState, message: &talia_claude_cli::Message) {
        let raw = &message.raw;
        if is_system(message, "session_title_changed")
            && let Some(title) = str_of(raw, "title")
        {
            turn.native_title = Some(js::trim(title))
                .filter(|title| !title.is_empty())
                .map(str::to_owned);
        }
        let renamed = ResultFrame::of(message).is_some_and(|result| {
            result.success() && !result.is_error() && result.local_command() == Some("rename")
        });
        let Some(title) = turn.native_title.take_if(|_| renamed) else {
            return;
        };
        self.set_title(&turn.native_thread_id, title.clone());
        if let Some(title) = non_blank(&title).filter(|t| *t != turn.input().app_thread.title) {
            let mut thread = turn.input().app_thread.clone();
            thread.title = title;
            self.emit(AdapterEvent::AppThreadCreated {
                thread: Box::new(thread),
                create_only: false,
            });
        }
    }

    // ---- Tools ----

    fn start_tool_calls(
        &mut self,
        turn: &mut TurnState,
        message: &talia_claude_cli::Message,
        parent: Option<&str>,
    ) {
        for (id, name, input) in tool_uses(message) {
            if parent.is_none() {
                let batch = frames::message_id(message).to_owned();
                turn.unresolved_calls.insert(id.to_owned(), batch);
            }
            if name == "Agent" {
                self.remember_launch(turn, id, input, parent);
                continue;
            }
            if name == "TodoWrite" && parent.is_none() {
                self.show_todo_list(turn, id, input);
            }
            let meta = tool_use_meta(&message.raw, id);
            let presentation = mcp_presentation(Some(&name), meta);
            self.ensure_tool_call(turn, id, &name, input, parent, Some(presentation), false);
            if let Some(markdown) = self.held_plans.remove(id) {
                self.show_proposed_plan(turn, id, markdown);
            }
        }
    }

    fn settle_tool_calls(
        &mut self,
        turn: &mut TurnState,
        message: &talia_claude_cli::Message,
        parent: Option<&str>,
    ) {
        for result in tool_results(message) {
            let id = result.tool_use_id;
            // The lines of a fork begin with a stand-in result of its own call.
            if parent == Some(id) {
                continue;
            }
            turn.unresolved_calls.shift_remove(id);
            let task = self.subagents.task_of(turn, id);
            let known = self.find_tool_call(turn, id);
            // The launch of a workflow says where the run keeps its files.
            let value = result.output.value();
            if let Some(task) = &task
                && let Some(handles) = value.as_ref().and_then(workflow::run_handles)
            {
                let change = Change {
                    tool_use: Some(id),
                    run_handles: Some(handles),
                    ..Change::new(task, Status::Running)
                };
                self.update_subagent(turn, change);
            }
            if let (Some(task), None) = (&task, &known) {
                // An `Agent` call is shown as its subagent only.
                if result.output.settles_subagent(result.is_error()) {
                    let status = if result.is_error() {
                        Status::Failed
                    } else {
                        Status::Completed
                    };
                    let change = Change {
                        tool_use: Some(id),
                        result: Some(result.output.report()).filter(|text| !text.is_empty()),
                        ..Change::new(task, status)
                    };
                    self.update_subagent(turn, change);
                }
                continue;
            }
            if let (Some(task), Some(report)) = (&task, fork_report(&message.raw, task.as_deref()))
            {
                let ended = self.subagents.status(task).map(crate::subagents::status_of);
                let status = match ended {
                    Some(status @ (Status::Failed | Status::Cancelled)) => status,
                    _ => Status::Completed,
                };
                let change = Change {
                    tool_use: Some(id),
                    result: Some(report.to_owned()),
                    ..Change::new(task, status)
                };
                self.update_subagent(turn, change);
            }
            let call = known.unwrap_or_else(|| {
                let empty = serde_json::json!({});
                self.ensure_tool_call(turn, id, result.tool_name(), &empty, parent, None, false)
            });
            let captured = match parent {
                None => self.apps.remove(id),
                Some(_) => None,
            };
            let output = match captured {
                Some(app) => result.output.clone().with_app(app),
                None if call.name.starts_with("mcp__") => {
                    result.output.clone().without_forged_app()
                }
                None => result.output.clone(),
            };
            self.settle_tool_call(turn, &call, &message.raw, &result, &output);
            if !result.is_error() && crate::output::non_execution_kind(&message.raw, id).is_none() {
                self.update_task_list(turn, &call, &result.output);
            }
        }
    }

    // ---- The result ----

    /// Called before a `result` is handled: whether to ask the CLI what fills
    /// its window (`getContextUsage`), for [`Self::context_breakdown`]. No
    /// steer joins the turn while it is asked, unless the turn goes on.
    pub fn before_result(
        &mut self,
        process: ProcessId,
        message: &talia_claude_cli::Message,
    ) -> bool {
        let echo = self
            .process
            .as_ref()
            .filter(|live| live.id == process)
            .map(|live| live.echo);
        let (Some(echo), Some(result)) = (echo, ResultFrame::of(message)) else {
            return false;
        };
        let Some(turn) = self.active.as_mut().filter(|turn| !turn.ended) else {
            return false;
        };
        let of_task =
            frames::is_task_notification_result(message) && !is_continuation(turn.input());
        if of_task && frames::num_turns(message) == Some(0.0) {
            return false;
        }
        let prompt = turn
            .turn
            .prompt_uuid
            .as_deref()
            .filter(|_| !turn.echo_confirmed);
        if let Some(prompt) = prompt {
            let echoed = frames::echoed_prompts(message);
            if !echoed.contains(&prompt) && answers_other_turn(turn, prompt, message, echo) {
                return false;
            }
        }
        // Lines held for the prompt's echo are read with this result.
        if turn.measured_context().is_none() && turn.held.is_empty() {
            return false;
        }
        let echoed = frames::echoed_prompts(message);
        let continues = (!turn.interrupted && turn.steered && result.aborted())
            || (!echoed.is_empty()
                && turn
                    .pending_steers
                    .keys()
                    .any(|uuid| !echoed.contains(&uuid.as_str())));
        if !continues {
            turn.steers_closed = true;
        }
        true
    }

    /// The CLI's `get_context_usage` reply, `None` when it did not answer.
    pub fn context_breakdown(&mut self, process: ProcessId, reply: Option<&Value>) {
        if self.process.as_ref().is_some_and(|live| live.id == process)
            && let Some(turn) = &mut self.active
        {
            turn.breakdown = reply.and_then(usage::breakdown);
        }
    }

    fn result(&mut self, turn: &mut TurnState, frame: &Frame, result: &ResultFrame<'_>) {
        let message = &*frame.message;
        let of_task =
            frames::is_task_notification_result(message) && !is_continuation(turn.input());
        // The end of a background task, not of a turn.
        if of_task && frames::num_turns(message) == Some(0.0) {
            return;
        }
        if of_task {
            let native = turn.native_thread_id.clone();
            self.work(&native).wakes.clear_reports();
        }
        let text = result.text();
        if result.success()
            && !result.is_error()
            && result.status(None) != Status::Failed
            && result.local_command() != Some("compact")
            && turn.assistant.emitted.is_empty()
            && turn.assistant.fallback_text.is_empty()
            && !text.is_empty()
            && !turn.assistant.notices.contains(text)
            && !turn.assistant.notices.contains(&collapse_whitespace(text))
        {
            turn.assistant.fallback_text = text.to_owned();
            turn.assistant.fallback_item = message.uuid().unwrap_or("").to_owned();
        }
        if !turn.ended
            && let Some(process) = self.process.as_mut().filter(|process| process.check_mcp)
        {
            process.check_mcp = false;
            let process = process.id;
            self.act(Action::CheckMcpStartup {
                process,
                thread: turn.input().thread_id.clone(),
                provider_thread: turn.input().provider_thread.id.clone(),
            });
        }
        let breakdown = turn.breakdown.take();
        let repeats = frame.new_window || breakdown.is_some();
        if let Some(usage) = turn.measured_context().filter(|_| repeats) {
            self.emit_context_usage(turn, &usage, breakdown);
        }
        let was_steered = turn.steered;
        turn.absorb_held_result();
        if !turn.interrupted && was_steered && result.aborted() {
            return self.end_segment(turn, frame, result);
        }
        turn.steered = false;
        self.end_by_result(turn, frame, result);
    }

    /// A steer cut the answer off; the turn goes on with the next one.
    fn end_segment(&mut self, turn: &mut TurnState, frame: &Frame, result: &ResultFrame<'_>) {
        let cut_off = turn.assistant.last_reply.take();
        if result.terminal_reason() == Some("aborted_streaming") {
            self.cut_off_streams(turn);
            if let Some(reply) = cut_off {
                let reply = Published {
                    item: &reply.item,
                    text: &reply.text,
                    status: Status::Interrupted,
                    started_at: reply.started_at,
                    created_at: None,
                    at: self.now,
                    final_answer: false,
                };
                self.publish(turn, reply);
            }
        }
        turn.add_segment(frame);
    }

    fn end_by_result(&mut self, turn: &mut TurnState, frame: &Frame, result: &ResultFrame<'_>) {
        let message = &*frame.message;
        self.name_models(turn);
        if !is_continuation(turn.input()) {
            let native = turn.native_thread_id.clone();
            self.absorb_wake(&native);
        }
        let api_status = result.api_error_status();
        let usage_limited = turn.authentication_failure.is_none()
            && (!turn.rejected_limits.is_empty() || turn.assistant_limit.is_some())
            && (!result.success() || api_status.is_none_or(|status| status == 429.0))
            && matches!(
                result.terminal_reason(),
                None | Some("api_error" | "blocking_limit")
            );
        let hint = if result.success() && api_status == Some(403.0) {
            // A login cannot grant what is not allowed: show Claude's text.
            Some(result.text().to_owned())
        } else if turn.authentication_failure.is_some() {
            turn.authentication_failure.clone()
        } else if usage_limited {
            Some(
                "Claude usage limit reached. Send the message again once the limit resets."
                    .to_owned(),
            )
        } else {
            self.rewritten_version_hint(turn, result)
        };
        // A `/compact` that met the limit reports success.
        let limited_compaction = turn.compaction_failure.clone().filter(|_| {
            usage_limited && result.success() && result.local_command() == Some("compact")
        });
        let mut failure = if turn.interrupted {
            None
        } else if let Some(error) = &limited_compaction {
            let failure = NewFailure {
                message: error.clone().or_else(|| hint.clone()),
                code: Some("compaction_failed".to_owned()),
                ..NewFailure::new(Class::UsageLimit)
            };
            Some(failure.build())
        } else {
            failure::from_result(
                result,
                frame.buffered_at.unwrap_or(self.now),
                hint.as_deref(),
                usage_limited,
            )
        };
        let limits = Limits::of(turn, result, failure.as_ref());
        if let Some(failure) = failure
            .as_mut()
            .filter(|failure| failure::is_usage_limit(failure))
        {
            failure.reset_at = Some(limits.reset_at.clone());
        }
        let status = if turn.interrupted {
            Status::Interrupted
        } else if limited_compaction.is_some() {
            Status::Failed
        } else {
            result.status(hint.as_deref())
        };
        // Claude answers a steer it has not read as its next turn, which names
        // the steer. Without such names nothing says that turn will come.
        if status == Status::Completed
            && failure.is_none()
            && !turn.pending_steers.is_empty()
            && !frames::echoed_prompts(message).is_empty()
        {
            turn.held_result = Some(frame.clone());
            self.publish_answer(turn);
            return;
        }
        let no_session = self
            .process
            .as_ref()
            .is_some_and(|process| process.left_no_session());
        let prompt_dropped =
            status == Status::Failed && frames::num_turns(message) == Some(0.0) && no_session;
        if prompt_dropped && let Some(mut process) = self.process.take() {
            process.stopping = true;
            self.act(Action::CloseProcess(process.id));
            self.old_process(process);
        }
        let ending = Ending {
            status,
            failure,
            result: Some(frame.clone()),
            cooldown: limits.cooldown(),
            prompt_dropped,
        };
        self.finalize(turn, ending);
    }

    /// A custom endpoint that changed the version the CLI reports.
    fn rewritten_version_hint(&self, turn: &TurnState, result: &ResultFrame<'_>) -> Option<String> {
        let own = self.cli_version();
        let reported = failure::rewritten_version(result, own)?;
        let cwd = turn.input().runtime_policy.cwd.as_deref();
        let host = self.config.lookup.custom_api_host(cwd)?;
        let own = own.unwrap_or("undefined");
        Some(format!(
            "The custom API endpoint {host} reported Claude Code {reported}, but this session runs Claude Code {own}. Running claude update will not fix this; the endpoint or a proxy behind it rewrote the version."
        ))
    }
}

/// The report in a foreground fork's result for this task.
fn fork_report<'a>(message: &'a Value, task: Option<&str>) -> Option<&'a str> {
    let value = message.get("tool_use_result")?;
    let ours = str_of(value, "status") == Some("forked")
        && matches!(value.get("background"), None | Some(Value::Bool(false)))
        && task.is_some_and(|task| str_of(value, "agentId") == Some(task));
    str_of(value, "result").filter(|_| ours)
}

/// When the limits a turn met end.
struct Limits {
    reset_at: Option<String>,
    model: Option<String>,
    window: Option<String>,
    /// `None` without a limit on the account, `Some(None)` without a known end.
    account: Option<Option<String>>,
}

impl Limits {
    fn of(turn: &TurnState, result: &ResultFrame<'_>, failure: Option<&ProviderFailure>) -> Self {
        let result_reset = failure
            .filter(|failure| failure::is_usage_limit(failure))
            .and_then(|failure| failure.reset_at.clone().flatten());
        // A refusal without type and end is the gateway's own; its text names
        // the end.
        let mut limits: Vec<(&str, Option<String>)> = turn
            .limit_resets
            .iter()
            .map(|(kind, reset)| (kind.as_str(), reset.map(|at| at.to_string())))
            .filter(|(kind, reset)| {
                !(*kind == "unknown" && reset.is_none() && result_reset.is_some())
            })
            .collect();
        if let Some(limit) = &turn.assistant_limit
            && let Some(kind) = &limit.kind
            && !turn.limit_resets.contains_key(kind)
        {
            limits.push((kind, limit.reset_at.map(|at| at.to_string())));
        }
        if result_reset.is_some() {
            let scoped =
                result.success() && result.text().starts_with(failure::PROXY_MODEL_COOLDOWN);
            limits.push((
                if scoped { "model" } else { "unknown" },
                result_reset.clone(),
            ));
        }
        let mut found = Self {
            reset_at: None,
            model: None,
            window: None,
            account: None,
        };
        for (kind, reset) in &limits {
            if *kind == "model" || kind.starts_with("seven_day_") {
                if reset.is_some() && *reset > found.model {
                    found.model.clone_from(reset);
                    found.window = matches!(*kind, "seven_day_opus" | "seven_day_sonnet")
                        .then(|| (*kind).to_owned());
                }
            } else if found.account.clone().flatten().is_none()
                || reset.is_some() && *reset > found.account.clone().flatten()
            {
                found.account = Some(reset.clone());
            }
        }
        // The turn can go on when the last one ends.
        if limits.iter().all(|(_, reset)| reset.is_some()) {
            found.reset_at = found.model.clone().max(found.account.clone().flatten());
        }
        found
    }

    /// The model's own end, so that other models are not held up by it.
    fn cooldown(self) -> Option<ModelCooldown> {
        let account = self.account.clone().flatten();
        (self.model.is_some() || account.is_some() && self.reset_at.is_none()).then_some(
            ModelCooldown {
                reset_at: self.model,
                window_id: self.window,
                account_reset_at: self.account,
            },
        )
    }
}

impl TurnState {
    fn add_segment(&mut self, frame: &Frame) {
        let usage = frame
            .message
            .raw
            .get("usage")
            .cloned()
            .unwrap_or(Value::Null);
        self.segment_usage.push(usage);
        self.segment_ledger = LedgerUsage::add(self.segment_ledger, frame.growth);
    }

    /// `absorbHeldResult`: another result will end the turn.
    fn absorb_held_result(&mut self) {
        let Some(held) = self.held_result.take() else {
            return;
        };
        let current = std::mem::take(&mut self.assistant.fallback_text);
        if !current.is_empty() {
            let earlier = &self.assistant.earlier_fallback_text;
            self.assistant.earlier_fallback_text = join_texts(earlier, &current);
        }
        self.add_segment(&held);
    }

    /// Whether the prompt is `/compact` (`isCompactionCommandMessage`).
    fn is_compaction_command(&self) -> bool {
        let message = &self.input().message;
        js::to_lower_case(js::trim(&message.text)) == "/compact" && message.attachments.is_empty()
    }
}
