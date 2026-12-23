//! `item/started` and `item/completed`: tool calls, and which text or notice
//! an item is.

use serde_json::{Value, json};
use talia_claude_events::shared::{Kind, Report, notification};
use talia_contracts::OrchestrationV2Notification;
use talia_contracts::OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome;
use talia_contracts::OrchestrationV2TurnItemStatus as TurnItemStatus;
use talia_model::*;
use talia_prims::js;

use super::failure::{retry_row, text_of};
use super::records::{self, Stage};
use super::turn::{Command, Phase, Position, Turn, is_persistent};
use super::{Action, Events, Step, apps, compaction, messages, steers, time_of_millis, tools};

fn has_text(parts: &Value) -> bool {
    let mut parts = parts.as_array().into_iter().flatten();
    parts.any(|part| part.as_str().is_some_and(|part| !part.is_empty()))
}

fn is_unfinished(item: &Value) -> bool {
    !matches!(
        item["status"].as_str(),
        Some("completed" | "failed" | "declined")
    )
}

/// The node and the row of a tool call.
fn show_tool(
    turn: &Turn,
    id: &str,
    kind: &str,
    at: Position,
    stage: Stage,
    fields: Value,
) -> (Value, Value) {
    (
        records::node(turn, id, "tool_call", at, stage),
        records::item(turn, id, kind, at, stage, fields),
    )
}

/// `buildCommandExecutionArtifacts`.
fn show_command(turn: &mut Turn, item: &Value, now: Timestamp) -> (Value, Value) {
    let id = item["id"].as_str().unwrap_or_default();
    let stage = records::stage_of(item["status"].as_str(), now);
    let at = turn.position(id, now);
    let declined = item["status"] == "declined";
    let denial = declined.then(|| turn.denials.remove(id)).flatten();
    let printed = item["aggregatedOutput"].as_str();
    let output = match (denial, printed) {
        (Some(denial), None | Some("")) => Some(denial),
        (_, printed) => printed.map(str::to_owned),
    };
    // It asks for a turn of its own when it ends after this one.
    let mut fields = json!({ "input": item["command"] });
    if turn.subagent.is_none() {
        fields["completionWake"] = json!("always");
    }
    if declined {
        fields["toolNonExecutionKind"] = json!("declined");
    }
    if let Some(output) = output {
        fields["output"] = json!(output);
    }
    if !item["exitCode"].is_null() {
        fields["exitCode"] = item["exitCode"].clone();
    }
    show_tool(turn, id, "command_execution", at, stage, fields)
}

/// `buildDynamicToolArtifacts`.
pub(super) fn show_dynamic(turn: &mut Turn, item: &Value, stage: Stage) -> (Value, Value) {
    let id = item["id"].as_str().unwrap_or_default();
    let at = turn.position(id, stage.updated);
    show_tool(turn, id, "dynamic_tool", at, stage, tools::dynamic(item))
}

fn show_image(turn: &mut Turn, item: &Value, completed: bool, now: Timestamp, step: &mut Step) {
    let failed = item["status"] == "failed" || !item["failure"].is_null();
    let stage = match (completed, item["status"].as_str()) {
        (false, _) => Stage::running(now),
        (true, Some("cancelled")) => Stage::ended("cancelled", now),
        (true, _) if failed => Stage::ended("failed", now),
        (true, _) => Stage::ended("completed", now),
    };
    let arguments = records::present([
        ("prompt", some(&item["revisedPrompt"])),
        (
            "transparent_background",
            some(&item["transparentBackground"]),
        ),
    ]);
    let call = json!({
        "type": "dynamicToolCall",
        "id": item["id"],
        "namespace": "image_gen",
        "tool": "imagegen",
        "arguments": arguments,
    });
    let (node, mut row) = show_dynamic(turn, &call, stage);
    row["title"] = json!("Generate image");
    if completed {
        let mut output = json!({ "status": item["status"] });
        let more = records::present([
            ("savedPath", some(&item["savedPath"])),
            ("failure", some(&item["failure"])),
        ]);
        records::merge(&mut output, Value::Object(more));
        row["output"] = output;
    }
    step.node(node);
    step.item(row);
}

fn some(value: &Value) -> Option<Value> {
    Some(value).filter(|value| !value.is_null()).cloned()
}

/// `emitImageWorkState`.
fn image_work(turn: &mut Turn, pending: bool, step: &mut Step) {
    if turn.images.pending != pending {
        turn.images.pending = pending;
        step.events
            .push(talia_provider::AdapterEvent::BackgroundWorkUpdated {
                turn: turn.id.clone(),
                pending,
            });
    }
}

/// `clearImageWork`: calls that will not end.
pub(super) fn cancel_images(turn: &mut Turn, now: Timestamp, step: &mut Step) {
    for (id, input) in std::mem::take(&mut turn.images.running) {
        let mut item = json!({ "id": id, "status": "cancelled" });
        records::merge(&mut item, input);
        show_image(turn, &item, true, now, step);
    }
    image_work(turn, false, step);
    turn.images = Default::default();
}

pub(super) fn image_state(turn: &mut Turn, step: &mut Step) {
    let pending = !turn.images.running.is_empty();
    image_work(turn, pending, step);
}

/// `imageEmbed`.
fn embed(path: &str) -> String {
    let mut target = String::new();
    for ch in path.chars() {
        match ch {
            '%' => target.push_str("%25"),
            '?' => target.push_str("%3F"),
            '#' => target.push_str("%23"),
            '&' => target.push_str("%26"),
            '\\' => target.push_str("%5C"),
            '\r' => target.push_str("%0D"),
            '\n' => target.push_str("%0A"),
            '<' | '>' => target.extend(['\\', ch]),
            ch => target.push(ch),
        }
    }
    format!("![](<{target}>)")
}

/// `projectGeneratedImages`: puts new pictures into the final answer, or into
/// a message of their own.
pub(super) fn project_images(turn: &mut Turn, now: Timestamp, step: &mut Step) {
    let Some(first) = turn.images.saved.keys().next().cloned() else {
        return;
    };
    let answer = turn.images.answer.clone();
    let mut text = answer
        .as_ref()
        .map(|it| it.text.clone())
        .unwrap_or_default();
    let before = text.clone();
    let saved = std::mem::take(&mut turn.images.saved);
    let mut shown: Vec<String> = Vec::new();
    for path in saved.into_values() {
        let is_shown =
            before.contains(&format!("]({path}")) || before.contains(&format!("](<{path}"));
        if is_shown || shown.contains(&path) {
            continue;
        }
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&embed(&path));
        shown.push(path);
    }
    if text == before {
        return;
    }
    let answer = super::turn::Answer {
        id: answer.as_ref().map_or_else(
            || format!("generated-image-message:{first}"),
            |answer| answer.id.clone(),
        ),
        text,
        interrupted: answer.is_some_and(|answer| answer.interrupted),
    };
    let status = if answer.interrupted {
        "interrupted"
    } else {
        "completed"
    };
    let records = messages::artifacts(turn, &answer.id, &answer.text, Stage::ended(status, now));
    step.node(records.node);
    step.message(records.message);
    step.item(records.item);
    turn.images.answer = Some(answer);
}

/// `terminalizeRunningCommandItems`, for all or some of a turn's commands.
pub(super) fn end_commands(
    turn: &mut Turn,
    status: &'static str,
    now: Timestamp,
    only: impl Fn(&str) -> bool,
    step: &mut Step,
) {
    let ids: Vec<String> = turn
        .commands
        .keys()
        .filter(|id| only(id))
        .cloned()
        .collect();
    for id in ids {
        let Some(command) = turn.commands.get(&id).cloned() else {
            continue;
        };
        let at = turn.position(&id, now);
        let mut fields = json!({ "input": command.command });
        if let Some(output) = command.output {
            fields["output"] = json!(output);
        }
        let stage = Stage::ended(status, now);
        let (node, row) = show_tool(turn, &id, "command_execution", at, stage, fields);
        step.node(node);
        step.item(row);
    }
}

pub(super) fn end_searches(turn: &mut Turn, status: &'static str, now: Timestamp, step: &mut Step) {
    for item in std::mem::take(&mut turn.searches).into_values() {
        show_search(turn, &item, Stage::ended(status, now), step);
    }
}

pub(super) fn end_file_changes(
    turn: &mut Turn,
    status: &'static str,
    now: Timestamp,
    step: &mut Step,
) {
    for item in std::mem::take(&mut turn.file_changes).into_values() {
        show_file_change(turn, &item, Stage::ended(status, now), step);
    }
}

/// `terminalizeRunningDynamicTools`.
pub(super) fn end_tools(
    turn: &mut Turn,
    status: &'static str,
    now: Timestamp,
    persistent_too: bool,
    step: &mut Step,
) {
    for (id, item) in std::mem::take(&mut turn.tools) {
        if !persistent_too && is_persistent(&item) {
            turn.tools.insert(id, item);
            continue;
        }
        let (node, row) = show_dynamic(turn, &item, Stage::ended(status, now));
        step.node(node);
        step.item(row);
    }
}

/// `terminalizeMcpAppCaptures`: the turn was stopped or failed, so the rows are
/// plain ones and what is still read is dropped.
pub(super) fn end_captures(turn: &mut Turn, now: Timestamp, step: &mut Step) {
    for item in std::mem::take(&mut turn.captures).into_values() {
        let stage = records::stage_of(item["status"].as_str(), now);
        let (node, row) = show_dynamic(turn, &item, stage);
        step.node(node);
        step.item(row);
    }
}

fn show_search(turn: &mut Turn, item: &Value, stage: Stage, step: &mut Step) {
    let id = item["id"].as_str().unwrap_or_default();
    let at = turn.position(id, stage.updated);
    let fields = tools::web_search(item);
    let (node, row) = show_tool(turn, id, "web_search", at, stage, fields);
    step.node(node);
    step.item(row);
}

fn show_file_change(turn: &mut Turn, item: &Value, stage: Stage, step: &mut Step) {
    let id = item["id"].as_str().unwrap_or_default();
    let Some(fields) = tools::file_change(item) else {
        return;
    };
    let at = turn.position(id, stage.updated);
    let (node, row) = show_tool(turn, id, "file_change", at, stage, fields);
    step.node(node);
    step.item(row);
}

/// `codexBackgroundCommandDetail`: the message that says a command ended.
fn command_detail(item: &Value) -> String {
    let command = item["command"].as_str().unwrap_or_default();
    let command = if js::utf16_len(command) > 200 {
        format!("{}...", units(command, 200))
    } else {
        command.to_owned()
    };
    let exit = match item["exitCode"].as_i64() {
        Some(code) => format!(" (exit {code})"),
        None => String::new(),
    };
    let header = format!("Background command completed{exit}: {command}");
    let output = js::trim_end(item["aggregatedOutput"].as_str().unwrap_or_default());
    if output.is_empty() {
        return header;
    }
    let mut left = js::utf16_len(output);
    let tail = output.char_indices().find_map(|(index, ch)| {
        let fits = left <= 1000;
        left -= ch.len_utf16();
        fits.then_some(&output[index..])
    });
    match tail {
        Some(tail) if tail.len() < output.len() => {
            format!("{header}\n\nOutput tail:\n...{tail}")
        }
        _ => format!("{header}\n\nOutput tail:\n{output}"),
    }
}

/// The first characters that fit into so many UTF-16 units.
fn units(text: &str, max: usize) -> &str {
    let mut length = 0;
    let end = text.char_indices().find(|(_, ch)| {
        length += ch.len_utf16();
        length > max
    });
    &text[..end.map_or(text.len(), |(index, _)| index)]
}

impl Events {
    /// `completeProviderRetry`: only new output of the model proves that Codex
    /// got over an error.
    pub(super) fn recovered(&mut self, turn: &str, now: Timestamp, step: &mut Step) {
        let Some(turn) = self.active(turn) else {
            return;
        };
        turn.model_output = true;
        if let Some(retry) = turn.retry.take() {
            turn.recovered += 1;
            step.row(
                retry_row(turn, &retry, TurnItemStatus::Completed, now),
                None,
            );
        }
    }

    pub(super) fn item_started(
        &mut self,
        turn_id: &str,
        params: &Value,
        before: i64,
        now: Timestamp,
        step: &mut Step,
    ) {
        let item = &params["item"];
        let id = item["id"].as_str().unwrap_or_default();
        let kind = item["type"].as_str().unwrap_or_default();
        let started = time_of_millis(&params["startedAtMs"], now);
        let Some(turn) = self.active(turn_id) else {
            return;
        };
        match kind {
            "contextCompaction" => {
                compaction::show(turn, id, "running", started, step);
                return;
            }
            "userMessage" => {
                turn.prompt = Some(false);
                steers::recorded(turn, item["clientId"].as_str(), step);
                self.child_told(turn_id, item, started, step);
                return;
            }
            "subAgentActivity" => {
                self.has_subagents(turn_id);
                self.activity(turn_id, item, before, now, step);
                return;
            }
            // Codex opens a text with an empty item, which proves nothing.
            "agentMessage" | "plan" if item["text"] == "" => {}
            "reasoning" if !has_text(&item["summary"]) && !has_text(&item["content"]) => {}
            "commandExecution"
            | "fileChange"
            | "mcpToolCall"
            | "dynamicToolCall"
            | "collabAgentToolCall"
            | "webSearch"
            | "imageView"
            | "imageGeneration"
            | "sleep"
            | "agentMessage"
            | "plan"
            | "reasoning" => self.recovered(turn_id, now, step),
            _ => {}
        }
        let Some(turn) = self.active(turn_id) else {
            return;
        };
        if kind != "reasoning" {
            turn.position(id, started);
        }
        match kind {
            "fileChange" => {
                let changes = item["changes"].as_array().into_iter().flatten();
                let kinds: serde_json::Map<String, Value> = changes
                    .filter_map(|it| Some((it["path"].as_str()?.to_owned(), it["kind"].clone())))
                    .collect();
                turn.change_kinds
                    .insert(id.to_owned(), Value::Object(kinds));
                if is_unfinished(item) {
                    turn.file_changes.insert(id.to_owned(), item.clone());
                }
                let stage = records::stage_of(item["status"].as_str(), now);
                show_file_change(turn, item, stage, step);
            }
            "agentMessage" => {
                let phase = item["phase"].as_str();
                if let Some(phase) = phase {
                    turn.phases.insert(id.to_owned(), phase.to_owned());
                }
                if item["delivery"] == "async" {
                    turn.async_messages.insert(id.to_owned());
                }
                if phase.is_none_or(|phase| phase == "final_answer") {
                    turn.final_answers.insert(id.to_owned());
                }
            }
            "imageGeneration" if !turn.interrupting => {
                let input = json!({
                    "revisedPrompt": item["revisedPrompt"],
                    "transparentBackground": item["transparentBackground"],
                });
                turn.images.running.insert(id.to_owned(), input);
                show_image(turn, item, false, now, step);
                image_work(turn, true, step);
            }
            "commandExecution" => {
                if is_unfinished(item) {
                    let command = Command {
                        command: item["command"].as_str().unwrap_or_default().to_owned(),
                        output: item["aggregatedOutput"].as_str().map(str::to_owned),
                        process: item["processId"].as_str().map(str::to_owned),
                    };
                    turn.commands.insert(id.to_owned(), command);
                }
                let (node, row) = show_command(turn, item, now);
                step.node(node);
                step.item(row);
                let command = item["command"].as_str().unwrap_or_default();
                self.progress(turn_id, command, now, step);
            }
            "mcpToolCall" | "dynamicToolCall" => {
                if is_unfinished(item) {
                    turn.tools.insert(id.to_owned(), item.clone());
                }
                let stage = records::stage_of(item["status"].as_str(), now);
                let (node, row) = show_dynamic(turn, item, stage);
                step.node(node);
                let title = row["title"].as_str().or(row["toolName"].as_str());
                let title = title.unwrap_or_default().to_owned();
                step.item(row);
                self.progress(turn_id, &title, now, step);
            }
            "webSearch" => {
                turn.searches.insert(id.to_owned(), item.clone());
                show_search(turn, item, Stage::running(now), step);
            }
            _ => {}
        }
    }

    pub(super) fn item_completed(
        &mut self,
        turn_id: &str,
        params: &Value,
        before: i64,
        now: Timestamp,
        step: &mut Step,
    ) {
        let item = &params["item"];
        let id = item["id"].as_str().unwrap_or_default();
        let kind = item["type"].as_str().unwrap_or_default();
        // What a subagent does outlives the turn that started it.
        match kind {
            "subAgentActivity" | "collabAgentToolCall" if self.terminalized.contains(turn_id) => {
                return;
            }
            "collabAgentToolCall" if item["tool"] != "spawnAgent" => {
                self.agents_are(item, now, step);
                return;
            }
            "subAgentActivity" | "collabAgentToolCall" => {
                self.has_subagents(turn_id);
                if kind == "subAgentActivity" {
                    self.activity(turn_id, item, before, now, step);
                } else if self.live(turn_id).is_some() {
                    self.spawned(turn_id, item, now, step);
                }
                return;
            }
            _ => {}
        }
        // A reply that is not streamed has its first text only here.
        let has_text = match kind {
            "agentMessage" | "plan" => item["text"].as_str().is_some_and(|text| !text.is_empty()),
            "reasoning" => has_text(&item["summary"]) || has_text(&item["content"]),
            _ => false,
        };
        if has_text {
            self.recovered(turn_id, now, step);
        }
        let Some(turn) = self.live(turn_id) else {
            return;
        };
        match kind {
            "reasoning" => self.reasoning_completed(turn_id, item, now, step),
            "plan" => self.plan_completed(turn_id, item, now, step),
            "agentMessage" => self.message_completed(turn_id, item, now, step),
            "contextCompaction" => {
                let ended = time_of_millis(&params["completedAtMs"], now);
                compaction::show(turn, id, "completed", ended, step);
            }
            "userMessage" => {
                turn.prompt = Some(false);
                steers::recorded(turn, item["clientId"].as_str(), step);
                self.child_told(turn_id, item, now, step);
            }
            "commandExecution" => self.command_completed(turn_id, item, now, step),
            "mcpToolCall" | "dynamicToolCall" => {
                turn.tools.shift_remove(id);
                // The row is shown once the app has been read.
                if let Some(uri) = apps::resource_uri(item)
                    && item["error"].is_null()
                    && !item["result"].is_null()
                {
                    turn.captures.insert(id.to_owned(), item.clone());
                    step.actions.push(Action::CaptureApp {
                        turn: turn_id.to_owned(),
                        item: id.to_owned(),
                        thread: turn.thread.clone(),
                        native_thread: crate::session::native_id(&turn.provider_thread)
                            .map(str::to_owned),
                        server: item["server"].as_str().unwrap_or_default().to_owned(),
                        tool: item["tool"].as_str().unwrap_or_default().to_owned(),
                        uri: uri.to_owned(),
                    });
                    return;
                }
                let stage = records::stage_of(item["status"].as_str(), now);
                let (node, row) = show_dynamic(turn, item, stage);
                step.node(node);
                step.item(row);
                self.release(turn_id);
            }
            "fileChange" => {
                turn.change_kinds.remove(id);
                turn.file_changes.shift_remove(id);
                let stage = records::stage_of(item["status"].as_str(), now);
                show_file_change(turn, item, stage, step);
            }
            "webSearch" => {
                turn.searches.shift_remove(id);
                show_search(turn, item, Stage::ended("completed", now), step);
            }
            "imageGeneration" if !turn.interrupting => {
                show_image(turn, item, true, now, step);
                if let Some(path) = text_of(&item["savedPath"])
                    && item["status"] == "completed"
                    && item["failure"].is_null()
                {
                    // The path as Codex wrote it, blanks and all.
                    let path = item["savedPath"].as_str().unwrap_or(path);
                    turn.images.saved.insert(id.to_owned(), path.to_owned());
                }
                if turn.phase == Phase::Settled {
                    project_images(turn, now, step);
                }
                turn.images.running.shift_remove(id);
                let pending = !turn.images.running.is_empty() || !turn.images.saved.is_empty();
                image_work(turn, pending, step);
                self.release(turn_id);
            }
            "imageView" => {
                let call = json!({
                    "type": "dynamicToolCall",
                    "id": id,
                    "tool": "view_image",
                    "arguments": { "path": item["path"] },
                });
                let (node, mut row) = show_dynamic(turn, &call, Stage::ended("completed", now));
                row["viewedImagePath"] = item["path"].clone();
                step.node(node);
                step.item(row);
            }
            _ => {}
        }
    }

    fn command_completed(&mut self, turn_id: &str, item: &Value, now: Timestamp, step: &mut Step) {
        let id = item["id"].as_str().unwrap_or_default();
        let stopped = self.stopped_commands.take(id);
        let Some(turn) = self.live(turn_id) else {
            return;
        };
        // Its run no longer listens to a command that was already settled.
        let was_unknown = turn.unknown.remove(id);
        let (node, row) = show_command(turn, item, now);
        turn.commands.shift_remove(id);
        step.node(node);
        step.scoped_item(row, was_unknown);
        let wakes = turn.phase == Phase::Settled
            && turn.subagent.is_none()
            && !stopped
            && !turn.interrupting;
        if wakes && turn.offered.insert(id.to_owned()) {
            let command = item["command"].as_str().unwrap_or_default();
            let exit = item["exitCode"].as_i64();
            let told = notification(&[Report {
                kind: Kind::Command,
                label: Some(command.to_owned()),
                outcome: match exit {
                    Some(0) => Outcome::Completed,
                    Some(_) => Outcome::Failed,
                    None => Outcome::Unknown,
                },
                thread: None,
                exit_code: exit,
            }]);
            let told = told.map(|told| OrchestrationV2Notification {
                detail: Some(Some(command.to_owned())),
                ..told
            });
            step.actions.push(Action::Wake {
                thread: turn.thread.clone(),
                provider_thread: turn.provider_thread.id.clone(),
                detail: command_detail(item),
                notification: told.map(Box::new),
            });
        }
        self.release(turn_id);
    }

    /// `releaseSettledTurnIfIdle`.
    pub(super) fn release(&mut self, turn: &str) {
        let done = { self.turns.get(turn) }
            .is_some_and(|turn| turn.phase == Phase::Settled && turn.is_idle());
        if done {
            self.forget(turn);
        }
    }

    /// The processes of commands that are running, by turn.
    pub fn processes(&self, turns: &[String]) -> Vec<(String, String)> {
        let turns = turns.iter().filter_map(|turn| self.turns.get(turn));
        turns
            .flat_map(|turn| {
                let commands = turn.commands.values();
                let processes = commands.filter_map(|command| command.process.clone());
                processes.map(|process| (turn.native_thread.clone(), process))
            })
            .collect()
    }

    /// `settleExitedCommandItems`: Codex can end a turn without saying that a
    /// command did. `live` are the processes that still run.
    pub fn settle_commands(&mut self, turn: &str, live: &[String], now: Timestamp) -> Step {
        let mut step = Step::default();
        let claimed: Vec<String> = self
            .turns
            .values()
            .flat_map(|turn| turn.commands.values())
            .filter_map(|command| command.process.clone())
            .collect();
        // A command without a known process may be any that nobody claims.
        let unclaimed = live.iter().any(|process| !claimed.contains(process));
        let Some(turn) = self
            .turns
            .get_mut(turn)
            .filter(|turn| turn.phase == Phase::Settled && !turn.interrupting)
        else {
            return step;
        };
        let exited: Vec<String> = turn
            .commands
            .iter()
            .filter(|(_, command)| match &command.process {
                Some(process) => !live.contains(process),
                None => !unclaimed,
            })
            .map(|(id, _)| id.clone())
            .collect();
        end_commands(
            turn,
            "cancelled",
            now,
            |id| exited.iter().any(|it| it == id),
            &mut step,
        );
        for id in exited {
            turn.commands.shift_remove(&id);
            turn.unknown.insert(id);
        }
        step
    }

    /// Unloading a thread kills its commands without a word.
    pub(super) fn thread_closed(&mut self, thread: &str, now: Timestamp, step: &mut Step) {
        self.orphans.remove(thread);
        let turns: Vec<String> = self
            .turns
            .iter()
            .filter(|(_, turn)| turn.phase == Phase::Settled && turn.native_thread == thread)
            .map(|(id, _)| id.clone())
            .collect();
        for id in turns {
            if let Some(turn) = self.turns.get_mut(&id) {
                end_commands(turn, "interrupted", now, |_| true, step);
                turn.commands.clear();
            }
            self.release(&id);
        }
    }
}
