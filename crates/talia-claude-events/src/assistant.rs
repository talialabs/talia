//! Claude's text and thinking, streamed and whole.

use serde_json::Value;
use talia_contracts::{
    OrchestrationV2Actor, OrchestrationV2ConversationMessageRole, OrchestrationV2CreationSource,
    OrchestrationV2ExecutionNodeKind, OrchestrationV2TurnItemAssistantMessagePhase,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::AdapterEvent;

use crate::frames::{self, SYNTHETIC, str_of};
use crate::items::{Common, Status, driver, item, node};
use crate::session::ClaudeEvents;
use crate::text::Update;
use crate::turn::{LastThinking, ReasoningBlock, Reply, StreamedText, TurnState};

/// A reply as it is now.
pub(crate) struct Published<'a> {
    pub item: &'a str,
    pub text: &'a str,
    pub status: Status,
    pub started_at: Timestamp,
    /// When the message was first shown; the update's time if not known.
    pub created_at: Option<Timestamp>,
    pub at: Timestamp,
    pub final_answer: bool,
}

/// What a whole message added to what was streamed.
#[derive(Default)]
pub(crate) struct Snapshot {
    /// Text the stream did not carry.
    pub unstreamed: String,
    pub streamed: Option<Reply>,
}

fn block_index(event: &Value) -> u64 {
    event.get("index").and_then(Value::as_u64).unwrap_or(0)
}

fn next(counts: &mut std::collections::HashMap<String, usize>, message_id: &str) -> usize {
    let count = counts.entry(message_id.to_owned()).or_default();
    *count += 1;
    *count - 1
}

impl ClaudeEvents {
    /// `publishAssistantArtifacts`: node, message and item of a reply.
    pub(crate) fn publish(&mut self, turn: &mut TurnState, reply: Published<'_>) {
        let ordinal = turn.ordinal(reply.item);
        let input = turn.input();
        let streaming = reply.status == Status::Running;
        let completed_at = (!streaming).then_some(reply.at);
        let record = node(turn.node_of(
            reply.item,
            OrchestrationV2ExecutionNodeKind::AssistantMessage,
            reply.status,
            reply.started_at,
            completed_at,
        ));
        let message_id = derive::message_from_provider_item(&driver(), reply.item);
        let message = Message {
            notification: None,
            created_by: OrchestrationV2Actor::Agent,
            creation_source: OrchestrationV2CreationSource::Provider,
            scheduled_task_id: None,
            follows_thread_selection: None,
            sender_thread_id: None,
            linked_sender: None,
            idle_compaction: None,
            retry_of_run_id: None,
            workflow_script: None,
            id: message_id.clone(),
            thread_id: input.thread_id.clone(),
            run_id: Some(input.run_id.clone()),
            node_id: Some(record.id.clone()),
            role: OrchestrationV2ConversationMessageRole::Assistant,
            text: reply.text.to_owned(),
            context: None,
            attachments: Vec::new(),
            media_sizes: None,
            streaming,
            created_at: reply.created_at.unwrap_or(reply.at),
            updated_at: reply.at,
            delegated_completion: None,
        };
        let common = Common {
            node_id: Some(record.id.clone()),
            ordinal,
            status: reply.status,
            started_at: Some(reply.started_at),
            completed_at,
            ..turn.common(reply.item, reply.at)
        };
        self.emit(AdapterEvent::NodeUpdated(Box::new(record)));
        self.emit(AdapterEvent::MessageUpdated(Box::new(message)));
        self.emit_item(
            item!(AssistantMessage, OrchestrationV2TurnItemAssistantMessage, common, {
                phase: reply
                    .final_answer
                    .then_some(Some(OrchestrationV2TurnItemAssistantMessagePhase::FinalAnswer)),
                delivery: None,
                message_id: message_id,
                text: reply.text.to_owned(),
                text_omitted: None,
                attachments: None,
                media_sizes: None,
                streaming: streaming,
            }),
        );
    }

    /// A finished reply shown again as the answer the turn ended on.
    pub(crate) fn publish_answer(&mut self, turn: &mut TurnState) {
        if let Some(answer) = turn.assistant.last_reply.clone() {
            let reply = Published {
                item: &answer.item,
                text: &answer.text,
                status: Status::Completed,
                started_at: answer.started_at,
                created_at: Some(answer.started_at),
                at: self.now,
                final_answer: true,
            };
            self.publish(turn, reply);
        }
    }

    /// `emitAssistantTextArtifacts`: a whole reply, once.
    fn publish_whole(&mut self, turn: &mut TurnState, item: &str, text: &str) -> bool {
        if !turn.assistant.emitted.insert(item.to_owned()) {
            return false;
        }
        let reply = Published {
            item,
            text,
            status: Status::Completed,
            started_at: self.now,
            created_at: None,
            at: self.now,
            final_answer: false,
        };
        self.publish(turn, reply);
        true
    }

    pub(crate) fn send_text(
        &mut self,
        turn: &mut TurnState,
        updates: impl IntoIterator<Item = Update>,
    ) {
        for update in updates {
            let Some(item) = turn.assistant.items.get(&update.item) else {
                continue;
            };
            if update.text.is_empty() {
                continue;
            }
            let (started_at, interrupted) = (item.started_at, item.interrupted);
            turn.assistant.emitted.insert(update.item.clone());
            let status = match (update.completed, interrupted) {
                (false, _) => Status::Running,
                (true, false) => Status::Completed,
                (true, true) => Status::Interrupted,
            };
            let reply = Published {
                item: &update.item,
                text: &update.text,
                status,
                started_at,
                created_at: Some(started_at),
                at: self.now,
                final_answer: false,
            };
            self.publish(turn, reply);
        }
    }

    pub(crate) fn send_reasoning(
        &mut self,
        turn: &mut TurnState,
        updates: impl IntoIterator<Item = Update>,
    ) {
        for update in updates {
            let Some(block) = turn.reasoning.blocks.get_mut(&update.item) else {
                continue;
            };
            if update.text.is_empty() {
                continue;
            }
            block.text.clone_from(&update.text);
            let (ordinal, started_at) = (block.ordinal, block.started_at);
            let common = Common {
                ordinal,
                status: match (update.completed, turn.reasoning.cut_off) {
                    (false, _) => Status::Running,
                    (true, false) => Status::Completed,
                    (true, true) => Status::Interrupted,
                },
                title: Some("Thinking".to_owned()),
                started_at: Some(started_at),
                completed_at: update.completed.then_some(self.now),
                ..turn.common(&update.item, self.now)
            };
            self.emit_item(item!(Reasoning, OrchestrationV2TurnItemReasoning, common, {
                text: update.text,
                text_omitted: None,
                streaming: !update.completed,
            }));
        }
    }

    fn ensure_reasoning_block(&mut self, turn: &mut TurnState, item: &str) {
        if !turn.reasoning.blocks.contains_key(item) {
            let block = ReasoningBlock {
                started_at: self.now,
                ordinal: turn.ordinal(item),
                text: String::new(),
            };
            turn.reasoning.blocks.insert(item.to_owned(), block);
        }
    }

    /// Sends what is buffered and ends it.
    pub(crate) fn finish_streams(&mut self, turn: &mut TurnState) {
        let updates = self.reasoning.finish();
        self.send_reasoning(turn, updates);
        let updates = self.text.finish();
        self.send_text(turn, updates);
    }

    /// `cutOffStreamedText`: it ends where the stream stopped.
    pub(crate) fn cut_off_streams(&mut self, turn: &mut TurnState) {
        turn.reasoning.cut_off = true;
        let updates = self.reasoning.finish();
        self.send_reasoning(turn, updates);
        turn.reasoning.cut_off = false;
        for item in turn.assistant.items.values_mut() {
            item.interrupted = true;
        }
        let updates = self.text.finish();
        self.send_text(turn, updates);
    }

    /// `withdrawAbandonedText`: an attempt that was given up leaves text no
    /// whole message will complete. Clients hide an empty cancelled reply.
    fn withdraw_abandoned(&mut self, turn: &mut TurnState, next_message: &str) {
        if !turn.assistant.abandoned.iter().any(|id| id != next_message) {
            return;
        }
        for message_id in std::mem::take(&mut turn.assistant.abandoned) {
            if message_id == next_message {
                continue;
            }
            let prefix = format!("{message_id}:text:");
            let whole = turn.assistant.snapshot_block.get(&message_id).copied();
            let left: Vec<String> = turn
                .assistant
                .items
                .keys()
                .filter(|item| {
                    item.strip_prefix(&prefix)
                        .and_then(|index| index.parse::<usize>().ok())
                        .is_some_and(|index| index >= whole.unwrap_or(0))
                })
                .cloned()
                .collect();
            for item in left {
                let streamed = turn.assistant.items.shift_remove(&item);
                self.text.complete(&item, None);
                let (Some(streamed), true) = (streamed, turn.assistant.emitted.remove(&item))
                else {
                    continue;
                };
                let reply = Published {
                    item: &item,
                    text: "",
                    status: Status::Cancelled,
                    started_at: streamed.started_at,
                    created_at: Some(streamed.started_at),
                    at: self.now,
                    final_answer: false,
                };
                self.publish(turn, reply);
            }
        }
    }

    /// Text and thinking of a stream event of the main agent. The start of a
    /// message, its usage and its tool calls are handled by the caller.
    pub(crate) fn stream_text(&mut self, turn: &mut TurnState, event: &Value) {
        let index = block_index(event);
        let part = |part: &str, key: &str| {
            event
                .get(part)
                .and_then(|part| str_of(part, key))
                .unwrap_or("")
        };
        match str_of(event, "type").unwrap_or("") {
            "content_block_start" => {
                let Some(message_id) = turn.reasoning.message_id.clone() else {
                    return;
                };
                match part("content_block", "type") {
                    "thinking" => {
                        let at = next(&mut turn.reasoning.next_block, &message_id);
                        let item = format!("{message_id}:thinking:{at}");
                        turn.reasoning.stream_blocks.insert(index, item.clone());
                        self.ensure_reasoning_block(turn, &item);
                        self.reasoning
                            .append(&item, part("content_block", "thinking"), self.now);
                    }
                    "text" => {
                        let at = next(&mut turn.assistant.next_block, &message_id);
                        let item = format!("{message_id}:text:{at}");
                        turn.assistant.stream_blocks.insert(index, item.clone());
                        turn.assistant.last_reply = None;
                        let streamed = StreamedText {
                            started_at: self.now,
                            interrupted: false,
                            text: None,
                        };
                        turn.assistant.items.insert(item.clone(), streamed);
                        turn.ordinal(&item);
                        self.text
                            .append(&item, part("content_block", "text"), self.now);
                    }
                    _ => {}
                }
            }
            "content_block_delta" => match part("delta", "type") {
                "thinking_delta" => {
                    if let Some(item) = turn.reasoning.stream_blocks.get(&index) {
                        self.reasoning
                            .append(item, part("delta", "thinking"), self.now);
                    }
                }
                "text_delta" => {
                    let delta = part("delta", "text");
                    // A retry replaces the abandoned text once it shows its own.
                    if !turn.assistant.abandoned.is_empty()
                        && !js::trim(delta).is_empty()
                        && let Some(message_id) = turn.reasoning.message_id.clone()
                    {
                        self.withdraw_abandoned(turn, &message_id);
                    }
                    if let Some(item) = turn.assistant.stream_blocks.get(&index) {
                        self.text.append(item, delta, self.now);
                    }
                }
                _ => {}
            },
            "content_block_stop" => {
                if let Some(item) = turn.reasoning.stream_blocks.remove(&index) {
                    let (_, update) = self.reasoning.complete(&item, None);
                    self.send_reasoning(turn, update);
                }
                if let Some(item) = turn.assistant.stream_blocks.get(&index).cloned()
                    && turn.assistant.items.contains_key(&item)
                {
                    let (text, update) = self.text.complete(&item, None);
                    self.send_text(turn, update);
                    if let Some(streamed) = turn.assistant.items.get_mut(&item) {
                        streamed.text = Some(text);
                    }
                    turn.assistant.stream_blocks.remove(&index);
                }
            }
            _ => {}
        }
    }

    /// Matches the blocks of a whole message with what was streamed. The CLI
    /// sends one such message per finished block, so blocks are counted over
    /// all messages of one id.
    pub(crate) fn snapshot(
        &mut self,
        turn: &mut TurnState,
        message: &talia_claude_cli::Message,
    ) -> Snapshot {
        let mut snapshot = Snapshot::default();
        let uuid = message.uuid().unwrap_or("");
        if !turn.reasoning.snapshots.insert(uuid.to_owned()) {
            return snapshot;
        }
        let message_id = frames::message_id(message);
        let model = frames::model(message);
        let blocks = frames::blocks(message);
        // Without streaming Claude answers with whole messages only. One with
        // text replaces the abandoned text.
        if model != SYNTHETIC
            && blocks
                .iter()
                .filter_map(|block| str_of(block, "text").filter(|_| is(block, "text")))
                .any(|text| !js::trim(text).is_empty())
        {
            self.withdraw_abandoned(turn, message_id);
        }
        for block in blocks {
            if is(block, "text") {
                let text = str_of(block, "text").unwrap_or("");
                let at = next(&mut turn.assistant.snapshot_block, message_id);
                let item = format!("{message_id}:text:{at}");
                match turn.assistant.items.get(&item).cloned() {
                    None => snapshot.unstreamed.push_str(text),
                    Some(streamed) => {
                        let text = match streamed.text {
                            Some(known) if text.is_empty() || text == known => known,
                            _ => {
                                let last = (!text.is_empty()).then_some(text);
                                let (text, update) = self.text.complete(&item, last);
                                self.send_text(turn, update);
                                text
                            }
                        };
                        if let Some(streamed) = turn.assistant.items.get_mut(&item) {
                            streamed.text = Some(text.clone());
                        }
                        if !text.is_empty() {
                            snapshot.streamed = Some(Reply {
                                item,
                                text,
                                started_at: streamed.started_at,
                            });
                        }
                    }
                }
            }
            if !is(block, "thinking") {
                let update = turn.reasoning.last.take();
                if is(block, "tool_use")
                    && let Some(update) = update
                    && !js::trim(&update.text).is_empty()
                    && update.message_id == message_id
                    && update.follows_thinking
                    && frames::writes_updates_as_thinking(model)
                {
                    self.publish_whole(turn, &update.item, &update.text);
                }
                continue;
            }
            let at = next(&mut turn.reasoning.snapshot_block, message_id);
            let item = format!("{message_id}:thinking:{at}");
            self.ensure_reasoning_block(turn, &item);
            let whole = str_of(block, "thinking").unwrap_or("");
            let last = if whole.is_empty() {
                turn.reasoning.blocks[&item].text.clone()
            } else {
                whole.to_owned()
            };
            let (text, update) = self
                .reasoning
                .complete(&item, (!last.is_empty()).then_some(&last));
            self.send_reasoning(turn, update);
            let follows_thinking = turn
                .reasoning
                .last
                .as_ref()
                .is_some_and(|last| last.message_id == message_id);
            turn.reasoning.last = Some(LastThinking {
                message_id: message_id.to_owned(),
                item,
                text,
                follows_thinking,
            });
        }
        // The same message again must not show streamed text under its uuid.
        if snapshot.streamed.is_some() && snapshot.unstreamed.is_empty() {
            turn.assistant.emitted.insert(uuid.to_owned());
        }
        snapshot
    }

    /// The text of a whole message that was not streamed.
    pub(crate) fn whole_text(
        &mut self,
        turn: &mut TurnState,
        uuid: &str,
        text: String,
        snapshot: Snapshot,
    ) {
        let text = if snapshot.streamed.is_some() {
            snapshot.unstreamed
        } else {
            text
        };
        if !text.is_empty() && self.publish_whole(turn, uuid, &text) {
            turn.assistant.last_reply = Some(Reply {
                item: uuid.to_owned(),
                text,
                started_at: self.now,
            });
        }
    }
}

fn is(block: &Value, kind: &str) -> bool {
    str_of(block, "type") == Some(kind)
}
