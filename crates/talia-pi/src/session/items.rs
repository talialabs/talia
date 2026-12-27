//! The records of a turn's items: what the adapter emits for Pi's text,
//! reasoning, tool calls, compactions, retries and notices.

use serde_json::{Map, Value, json};
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_model::*;
use talia_provider::AdapterEvent;
use talia_provider::failure::{FailurePlace, retry_item};

use super::{Compaction, Retrying, State, StreamItem, Turn};
use crate::tool_items::{Call, content_text, describe};

/// Which of a call's events this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    /// The model is still writing the call.
    Stream,
    Start,
    Update,
    End,
}

/// What a node or an item of a turn differs in from the next.
pub(super) struct Of<'a> {
    pub native: &'a str,
    pub kind: &'a str,
    pub status: &'a str,
    pub started: Timestamp,
    pub completed: Option<Timestamp>,
    pub parent: Option<&'a str>,
}

impl State {
    fn node_id(&self, native: &str) -> NodeId {
        derive::node_from_provider_item(&self.driver, native)
    }

    fn item_id(&self, native: &str) -> TurnItemId {
        derive::turn_item_from_provider_item(&self.driver, native)
    }

    pub(super) fn item_node(&self, turn: &Turn, of: &Of<'_>) {
        let parent = of
            .parent
            .map_or_else(|| turn.root_node.clone(), |native| self.node_id(native));
        self.node(json!({
            "id": self.node_id(of.native),
            "threadId": turn.thread,
            "runId": turn.run,
            "parentNodeId": parent,
            "rootNodeId": turn.root_node,
            "kind": of.kind,
            "status": of.status,
            "countsForRun": false,
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": self.native_ref(of.native, "strong"),
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": of.started,
            "completedAt": of.completed,
        }));
    }

    /// The fields every item of a turn has (`baseItemFields`).
    pub(super) fn base(&self, turn: &mut Turn, of: &Of<'_>) -> Map<String, Value> {
        let ordinal = turn.ordinal(of.native);
        let value = json!({
            "id": self.item_id(of.native),
            "threadId": turn.thread,
            "runId": turn.run,
            "nodeId": self.node_id(of.native),
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": self.native_ref(of.native, "strong"),
            "parentItemId": of.parent.map(|native| self.item_id(native)),
            "ordinal": ordinal,
            "status": of.status,
            "title": null,
            "startedAt": of.started,
            "completedAt": of.completed,
            "updatedAt": self.now(),
        });
        match value {
            Value::Object(fields) => fields,
            _ => Map::new(),
        }
    }

    /// The block of the current message at `index`, made when first named.
    pub(super) fn stream(&self, turn: &mut Turn, reasoning: bool, index: u64) -> String {
        let native = stream_id(turn, index);
        if !turn.streams.contains_key(&native) {
            let item = StreamItem {
                reasoning,
                text: String::new(),
                completed: false,
                flush_scheduled: false,
                published: false,
                started: self.now(),
            };
            turn.streams.insert(native.clone(), item);
            turn.ordinal(&native);
        }
        native
    }

    /// `emitStreamItem`.
    pub(super) fn stream_item(&self, turn: &mut Turn, native: &str, streaming: bool) {
        let Some(item) = turn.streams.get_mut(native) else {
            return;
        };
        item.published = true;
        let (reasoning, text, started) = (item.reasoning, item.text.clone(), item.started);
        let now = self.now();
        let status = if streaming { "running" } else { "completed" };
        let of = Of {
            native,
            kind: if reasoning {
                "reasoning"
            } else {
                "assistant_message"
            },
            status,
            started,
            completed: (!streaming).then_some(now),
            parent: None,
        };
        self.item_node(turn, &of);
        let mut fields = self.base(turn, &of);
        fields.insert("text".to_owned(), text.clone().into());
        fields.insert("streaming".to_owned(), streaming.into());
        if reasoning {
            fields.insert("type".to_owned(), "reasoning".into());
            self.item(Value::Object(fields));
            return;
        }
        let message = derive::message_from_provider_item(&self.driver, native);
        fields.insert("type".to_owned(), "assistant_message".into());
        fields.insert("messageId".to_owned(), json!(message));
        self.item(Value::Object(fields));
        self.message(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": message,
            "threadId": turn.thread,
            "runId": turn.run,
            "nodeId": self.node_id(native),
            "role": "assistant",
            "text": text,
            "attachments": [],
            "streaming": streaming,
            "createdAt": started,
            "updatedAt": now,
        }));
    }

    /// `completeStreamItem`; `text` is the whole block when Pi says it.
    pub(super) fn complete_stream(&self, turn: &mut Turn, native: &str, text: Option<&str>) {
        let Some(item) = turn.streams.get_mut(native) else {
            return;
        };
        if item.completed {
            return;
        }
        item.completed = true;
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            text.clone_into(&mut item.text);
        }
        // A block that was shown and then started again empty still replaces
        // what it showed.
        if !talia_prims::js::trim(&item.text).is_empty() || item.published {
            self.stream_item(turn, native, false);
        }
    }

    pub(super) fn complete_streams(&self, turn: &mut Turn) {
        let open: Vec<String> = turn
            .streams
            .iter()
            .filter(|(_, item)| !item.completed)
            .map(|(native, _)| native.clone())
            .collect();
        for native in open {
            self.complete_stream(turn, &native, None);
        }
    }

    /// Pi sends the whole tail of a running command each time; only what is new
    /// goes on.
    fn command_output(&self, turn: &mut Turn, call: &str, result: &Value) {
        let text = content_text(&result["content"]);
        let tail = text.as_bytes();
        let total = result["details"]["truncation"]["totalBytes"]
            .as_u64()
            .unwrap_or(tail.len() as u64);
        let before = turn
            .command_bytes
            .insert(call.to_owned(), total)
            .unwrap_or(0);
        if total <= before {
            return;
        }
        let new = usize::try_from(total - before).unwrap_or(usize::MAX);
        let mut start = tail.len().saturating_sub(new);
        while start < tail.len() && !text.is_char_boundary(start) {
            start += 1;
        }
        if start >= tail.len() {
            return;
        }
        self.emit(AdapterEvent::CommandOutput {
            thread: turn.thread.clone(),
            item: self.item_id(call),
            chunk: text[start..].to_owned(),
            replace: false,
        });
    }

    /// `emitToolItem`.
    pub(super) fn tool_item(&mut self, turn: &mut Turn, event: &Value, phase: Phase) {
        let Some(call) = event["toolCallId"].as_str() else {
            return;
        };
        // As it is stored, whatever Pi's model called.
        let name = talia_agent_names::stored_call(event["toolName"].as_str().unwrap_or("tool"));
        let name = &*name;
        // Pi tags every phase of a call made through another call.
        let parent = event["parentToolCallId"].as_str();
        if phase != Phase::Stream {
            turn.streamed_tools.shift_remove(call);
        }
        // A call that runs keeps its turn, also past the turn's end.
        if phase == Phase::End {
            self.open_tools.remove(call);
        } else if phase != Phase::Stream {
            self.open_tools
                .entry(call.to_owned())
                .or_insert_with(|| turn.id.clone());
        }
        if phase == Phase::Update && (name == "bash" || name == "powershell") {
            self.command_output(turn, call, &event["partialResult"]);
            return;
        }
        if matches!(phase, Phase::Start | Phase::Stream) {
            turn.tool_args
                .insert(call.to_owned(), event["args"].clone());
        }
        let args = match event.get("args") {
            Some(args) if !args.is_null() => args.clone(),
            _ => turn.tool_args.get(call).cloned().unwrap_or(Value::Null),
        };
        let now = self.now();
        let started = *turn.tool_started.entry(call.to_owned()).or_insert(now);
        let ended = phase == Phase::End;
        let failed = event["isError"] == true;
        let result = &event[if ended { "result" } else { "partialResult" }];
        let status = if !ended {
            "running"
        } else if !failed {
            "completed"
        } else if turn.interrupted || turn.native_aborted || event["aborted"] == true {
            "interrupted"
        } else {
            "failed"
        };
        let of = Of {
            native: call,
            kind: "tool_call",
            status,
            started,
            completed: ended.then_some(now),
            parent,
        };
        let mut item = self.base(turn, &of);
        self.item_node(turn, &of);
        describe(
            &mut item,
            &Call {
                name,
                args: &args,
                result,
                failed,
                streamed: phase == Phase::Stream,
            },
        );
        self.item(Value::Object(item));
        if name == "subagent" {
            turn.used_subagents = true;
            self.subagent_tasks(turn, call, result, ended);
            if ended {
                let error = if failed {
                    content_text(&result["content"])
                } else {
                    String::new()
                };
                self.close_subagent_tasks(turn, call, status, &error);
            }
        }
    }

    /// `emitCompaction`.
    pub(super) fn compaction_row(
        &self,
        turn: &mut Turn,
        compaction: &Compaction,
        status: &str,
        details: Map<String, Value>,
    ) {
        let now = self.now();
        let of = Of {
            native: &compaction.native,
            kind: "system",
            status,
            started: compaction.started,
            completed: (status != "running").then_some(now),
            parent: None,
        };
        self.item_node(turn, &of);
        let mut item = self.base(turn, &of);
        let title = match status {
            "running" => "Compacting context",
            "completed" => "Context compacted",
            "failed" => "Context compaction failed",
            _ => "Context compaction cancelled",
        };
        item.insert("title".to_owned(), title.into());
        item.insert("type".to_owned(), "compaction".into());
        item.insert("driver".to_owned(), json!(self.driver));
        item.extend(details);
        self.item(Value::Object(item));
    }

    /// `emitProviderRetry`.
    pub(super) fn retry_row(&self, turn: &Turn, retrying: &Retrying, status: ItemStatus) {
        let place = FailurePlace {
            id: None,
            driver: self.driver.clone(),
            thread: turn.thread.clone(),
            run: Some(turn.run.clone()),
            node: Some(turn.root_node.clone()),
            provider_thread: turn.provider_thread.clone(),
            provider_turn: turn.id.clone(),
            ordinal: retrying.ordinal,
        };
        let item = retry_item(
            place,
            retrying.failure.clone(),
            retrying.retry.clone(),
            status,
            retrying.started,
            self.now(),
        );
        self.emit(AdapterEvent::TurnItemUpdated {
            item: Box::new(item),
            rate_limited: None,
            retry_model: None,
            session_scoped: false,
        });
    }

    /// Something Pi or an extension says beside the answer. `settled`: the run
    /// takes no more, so the session keeps it itself.
    pub(super) fn notice(
        &self,
        turn: &mut Turn,
        native: &str,
        message: &str,
        level: &str,
        settled: bool,
    ) {
        let now = self.now();
        let of = Of {
            native,
            kind: "system",
            status: "completed",
            started: now,
            completed: Some(now),
            parent: None,
        };
        if !settled {
            self.item_node(turn, &of);
        }
        let mut item = self.base(turn, &of);
        if settled {
            item.insert("nodeId".to_owned(), Value::Null);
        }
        item.insert("title".to_owned(), message.into());
        item.insert("type".to_owned(), "system_notice".into());
        item.insert("message".to_owned(), message.into());
        item.insert("level".to_owned(), level.into());
        self.item_of(Value::Object(item), settled);
    }

    /// A row for an error inside the turn.
    pub(super) fn error_row(
        &self,
        turn: &mut Turn,
        native: &str,
        title: Option<&str>,
        failure: &ProviderFailure,
    ) {
        let now = self.now();
        let of = Of {
            native,
            kind: "system",
            status: "failed",
            started: now,
            completed: Some(now),
            parent: None,
        };
        let mut item = self.base(turn, &of);
        item.insert("title".to_owned(), json!(title));
        item.insert("type".to_owned(), "error".into());
        item.insert("failure".to_owned(), json!(failure));
        self.item(Value::Object(item));
    }
}

/// `streamItemId`.
pub(super) fn stream_id(turn: &Turn, index: u64) -> String {
    format!("{}:m{}:c{index}", turn.id, turn.message)
}
