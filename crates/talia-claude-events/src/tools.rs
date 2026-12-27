//! Tool calls: the rows shown for them, from the first streamed name to the
//! result.

use std::borrow::Cow;
use std::collections::HashSet;

use serde_json::{Value, json};
use talia_agent_names::stored_call;
use talia_contracts::{OrchestrationV2ExecutionNodeKind, OrchestrationV2WebSearchResult};
use talia_model::*;
use talia_prims::js;
use talia_provider::AdapterEvent;

use crate::frames::{self, str_of};
use crate::items::{Common, NodeOf, Status, Strong, item, item_id, native_ref, node, non_blank};
use crate::output::{Output, ToolResult, exit_code, json_text, non_execution_kind};
use crate::present::{Presentation, dynamic_title, first_text, search_title, viewed_image};
use crate::session::ClaudeEvents;
use crate::turn::TurnState;

const SNIPPET_MAX: usize = 8_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolKind {
    Command,
    FileChange,
    WebSearch,
    Dynamic,
}

/// `normalizedClaudeToolName`.
fn normalized(name: &str) -> String {
    js::to_lower_case(name)
        .chars()
        .filter(|ch| !js::is_js_whitespace(*ch) && !matches!(ch, '_' | '-'))
        .collect()
}

fn kind_of(normalized: &str) -> ToolKind {
    match normalized {
        "bash" | "powershell" => ToolKind::Command,
        "edit" | "multiedit" | "notebookedit" | "write" => ToolKind::FileChange,
        "webfetch" | "websearch" => ToolKind::WebSearch,
        _ => ToolKind::Dynamic,
    }
}

/// A call that runs (`ActiveClaudeToolCall`).
#[derive(Clone, Debug)]
pub(crate) struct ToolCall {
    pub id: String,
    pub name: String,
    pub input: Value,
    /// The turn's thread, or the subagent's.
    pub thread_id: ThreadId,
    pub root_node: NodeId,
    /// Not a subagent's.
    pub root: bool,
    pub ordinal: u64,
    pub started_at: Timestamp,
    pub presentation: Option<Presentation>,
    /// Its input is still being written.
    pub streamed: bool,
    /// Claude goes on without its result.
    pub backgrounded: bool,
}

impl ToolCall {
    pub fn kind(&self) -> ToolKind {
        kind_of(&normalized(&self.name))
    }

    /// `fileNameFromClaudeTool`.
    fn file_name(&self, running: bool) -> String {
        first_text(
            &self.input,
            &["file_path", "notebook_path", "path", "filename", "fileName"],
        )
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if running && self.input == json!({}) {
                "file".to_owned()
            } else {
                format!("{} result", self.name)
            }
        })
    }

    /// `commandInputFromClaudeTool`.
    fn command(&self, running: bool) -> String {
        match first_text(&self.input, &["command", "cmd", "script"]) {
            Some(command) => command.to_owned(),
            None if running && self.input == json!({}) => String::new(),
            None => format!("{}: {}", self.name, json_text(&self.input)),
        }
    }

    fn title(&self, tool: &str) -> Option<String> {
        let read = (tool == "read")
            .then(|| first_text(&self.input, &["file_path", "path"]))
            .flatten();
        if let Some(path) = read {
            return Some(format!("Read {path}"));
        }
        matches!(tool, "grep" | "glob" | "ls")
            .then(|| search_title(&self.input))
            .flatten()
            .or_else(|| dynamic_title(&self.name, &self.input))
            .or_else(|| self.presentation.as_ref()?.title.clone())
    }
}

/// `webSearchResultsFromClaudeOutput`, when the output is one of a search.
fn search_output(value: Option<&Value>) -> Option<(&str, Vec<OrchestrationV2WebSearchResult>)> {
    let value = value?;
    let query = str_of(value, "query")?;
    let results = value.get("results")?.as_array()?;
    value.get("durationSeconds").filter(|v| v.is_number())?;
    let hits = results
        .iter()
        .filter_map(|result| result.get("content")?.as_array())
        .flatten()
        .map(|hit| OrchestrationV2WebSearchResult {
            title: str_of(hit, "title").map(|title| Some(title.to_owned())),
            url: str_of(hit, "url").and_then(non_blank).map(Some),
            snippet: None,
        })
        .collect();
    Some((query, hits))
}

/// The tool calls in a whole message: id, name as it is stored, and input.
pub(crate) fn tool_uses(message: &talia_claude_cli::Message) -> Vec<(&str, Cow<'_, str>, &Value)> {
    if message.kind() != "assistant" {
        return Vec::new();
    }
    frames::blocks(message)
        .iter()
        .filter_map(|block| {
            Some((
                str_of(block, "id")?,
                stored_call(str_of(block, "name")?),
                block.get("input")?,
            ))
        })
        .collect()
}

impl ClaudeEvents {
    /// `buildToolCallArtifacts` and `emitToolCallArtifacts`.
    pub(crate) fn emit_tool_call(
        &mut self,
        turn: Option<&TurnState>,
        call: &ToolCall,
        output: &Output,
        status: Status,
        non_execution: Option<String>,
    ) {
        let now = self.now;
        let running = status == Status::Running;
        let completed_at = (!running).then_some(now);
        // Only the turn's own calls belong to a run.
        let (run_id, provider_thread_id, provider_turn_id) = match turn.filter(|_| call.root) {
            Some(turn) => (
                Some(turn.input().run_id.clone()),
                Some(turn.input().provider_thread.id.clone()),
                Some(turn.id.clone()),
            ),
            None => (None, None, None),
        };
        let record = node(NodeOf {
            native_item_id: &call.id,
            thread_id: call.thread_id.clone(),
            run_id: run_id.clone(),
            parent: Some(call.root_node.clone()),
            root: call.root_node.clone(),
            kind: OrchestrationV2ExecutionNodeKind::ToolCall,
            status,
            provider_thread_id: provider_thread_id.clone(),
            provider_turn_id: provider_turn_id.clone(),
            started_at: call.started_at,
            completed_at,
        });
        let tool = normalized(&call.name);
        let kind = kind_of(&tool);
        let presentation = call.presentation.clone().unwrap_or_default();
        let common = Common {
            id: item_id(&call.id),
            thread_id: call.thread_id.clone(),
            run_id,
            node_id: Some(record.id.clone()),
            provider_thread_id,
            provider_turn_id,
            native: Some(native_ref(&call.id, Strong)),
            ordinal: call.ordinal,
            status,
            title: call.title(&tool),
            started_at: Some(call.started_at),
            completed_at,
            updated_at: now,
            non_execution,
            icon: presentation.icon.filter(|_| kind == ToolKind::Dynamic),
            source: presentation.source.filter(|_| kind == ToolKind::Dynamic),
        };
        let shown = |text: &String| !text.is_empty();
        let item = match kind {
            ToolKind::Command => {
                let text = output.command_text();
                let code = (status == Status::Failed)
                    .then(|| exit_code(&text))
                    .flatten();
                item!(CommandExecution, OrchestrationV2TurnItemCommandExecution, common, {
                    input: call.command(running),
                    description: str_of(&call.input, "description")
                        .filter(|text| !js::trim(text).is_empty())
                        .map(|text| Some(text.to_owned())),
                    output: Some(text).filter(shown).map(Some),
                    output_omitted: None,
                    output_indicates_failure: None,
                    exit_code: code.map(Some),
                    monitor: None,
                    completion_wake: None,
                    failed_test_count: None,
                })
            }
            ToolKind::FileChange => {
                let Some(file_name) = non_blank(&call.file_name(running)) else {
                    return;
                };
                item!(FileChange, OrchestrationV2TurnItemFileChange, common, {
                    file_name: file_name,
                    additions: None,
                    deletions: None,
                    diff_str: Some(output.patch_text()).filter(shown).map(Some),
                    old_str: None,
                    new_str: None,
                    operation: Some(output.file_operation(&tool)),
                    changes: None,
                })
            }
            ToolKind::WebSearch => {
                let value = output.value();
                let found = search_output(value.as_ref());
                let pattern = first_text(&call.input, &["query", "url", "pattern"])
                    .or(found.as_ref().map(|(query, _)| *query))
                    .filter(|pattern| !js::trim(pattern).is_empty())
                    .map(str::to_owned);
                let fetch = tool == "webfetch";
                let text = if fetch {
                    output.fetched_text()
                } else {
                    output.text()
                };
                let hits = found.map(|(_, hits)| hits).filter(|hits| !hits.is_empty());
                let results = hits.or_else(|| {
                    ((fetch || status == Status::Failed) && !js::trim(&text).is_empty()).then(
                        || {
                            vec![OrchestrationV2WebSearchResult {
                                title: None,
                                url: first_text(&call.input, &["url"])
                                    .and_then(non_blank)
                                    .map(Some),
                                snippet: Some(Some(cut_whole(&text, SNIPPET_MAX))),
                            }]
                        },
                    )
                });
                item!(WebSearch, OrchestrationV2TurnItemWebSearch, common, {
                    patterns: pattern.map(|pattern| Some(vec![pattern])),
                    results: results.map(Some),
                })
            }
            ToolKind::Dynamic => {
                let read = (tool == "read")
                    .then(|| first_text(&call.input, &["file_path", "path"]))
                    .flatten();
                item!(DynamicTool, OrchestrationV2TurnItemDynamicTool, common, {
                    tool_name: non_blank(&call.name),
                    viewed_image_path: read.and_then(viewed_image).and_then(non_blank).map(Some),
                    input: call.input.clone(),
                    output: output.value().map(Some),
                    output_omitted: None,
                    output_expired: None,
                })
            }
        };
        self.emit(AdapterEvent::NodeUpdated(Box::new(record)));
        self.emit_item(item);
    }

    pub(crate) fn find_tool_call(&self, turn: &TurnState, id: &str) -> Option<ToolCall> {
        turn.tool_calls
            .get(id)
            .or_else(|| self.subagent_calls.get(id))
            .cloned()
    }

    pub(crate) fn keep_tool_call(&mut self, turn: &mut TurnState, call: ToolCall) {
        let calls = if call.root {
            &mut turn.tool_calls
        } else {
            &mut self.subagent_calls
        };
        calls.insert(call.id.clone(), call);
    }

    /// `ensureToolCallStarted`: shows a call, or what became known of it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure_tool_call(
        &mut self,
        turn: &mut TurnState,
        id: &str,
        name: &str,
        input: &Value,
        parent: Option<&str>,
        presentation: Option<Presentation>,
        streamed: bool,
    ) -> ToolCall {
        if let Some(existing) = self.find_tool_call(turn, id) {
            let incoming = presentation.filter(|presentation| !presentation.is_empty());
            let adds = incoming.is_some() && existing.presentation.is_none();
            if !existing.streamed && !adds {
                return existing;
            }
            let call = ToolCall {
                input: input.clone(),
                presentation: existing.presentation.clone().or(incoming),
                streamed: streamed && existing.streamed,
                ..existing.clone()
            };
            self.keep_tool_call(turn, call.clone());
            let same_file = call.kind() == ToolKind::FileChange
                && existing.file_name(true) == call.file_name(true);
            if adds || !same_file {
                self.emit_tool_call(Some(turn), &call, &Output::None, Status::Running, None);
            }
            return call;
        }
        let child = parent
            .and_then(|parent| self.subagents.task_of(turn, parent))
            .and_then(|task| self.subagents.child_of(&task));
        let root = child.is_none();
        let (thread_id, root_node, ordinal) = child.unwrap_or_else(|| {
            let ordinal = turn.ordinal(id);
            let input = turn.input();
            (input.thread_id.clone(), input.root_node_id.clone(), ordinal)
        });
        let call = ToolCall {
            id: id.to_owned(),
            name: name.to_owned(),
            input: input.clone(),
            thread_id,
            root_node,
            root,
            ordinal,
            started_at: self.now,
            presentation,
            streamed: streamed && root,
            backgrounded: false,
        };
        self.keep_tool_call(turn, call.clone());
        self.emit_tool_call(Some(turn), &call, &Output::None, Status::Running, None);
        call
    }

    /// `settleToolCall`.
    pub(crate) fn settle_tool_call(
        &mut self,
        turn: &mut TurnState,
        call: &ToolCall,
        message: &Value,
        result: &ToolResult<'_>,
        output: &Output,
    ) {
        let kind = non_execution_kind(message, result.tool_use_id);
        let stopped = kind.as_deref() == Some("user-rejected") && turn.interrupted;
        let status = match kind.as_deref() {
            Some("cancelled") => Status::Cancelled,
            Some("interrupted") => Status::Interrupted,
            _ if !result.is_error() => Status::Completed,
            _ if stopped => Status::Interrupted,
            _ => Status::Failed,
        };
        self.emit_tool_call(Some(turn), call, output, status, kind);
        if call.root {
            turn.tool_calls.shift_remove(&call.id);
        } else {
            self.subagent_calls.shift_remove(&call.id);
        }
    }

    /// `endToolCalls`: calls that never got a result.
    pub(crate) fn end_tool_calls(
        &mut self,
        turn: &TurnState,
        calls: Vec<ToolCall>,
        status: Status,
    ) {
        for call in calls {
            self.emit_tool_call(Some(turn), &call, &Output::None, status, None);
        }
    }

    /// Calls whose lines wait for the prompt's echo (`heldToolUseIds`).
    pub(crate) fn held_tool_uses(&self, turn: &TurnState) -> HashSet<String> {
        turn.held
            .iter()
            .filter(|frame| frames::parent_tool_use(&frame.message).is_none())
            .flat_map(|frame| tool_uses(&frame.message))
            .map(|(id, _, _)| id.to_owned())
            .collect()
    }
}

/// The first `max` UTF-16 units, without half a character at the end.
fn cut_whole(text: &str, max: usize) -> String {
    let splits = text
        .encode_utf16()
        .nth(max - 1)
        .is_some_and(|unit| (0xD800..=0xDBFF).contains(&unit));
    let end = if splits { max - 1 } else { max };
    js::slice(text, 0, i64::try_from(end).ok()).into_owned()
}
