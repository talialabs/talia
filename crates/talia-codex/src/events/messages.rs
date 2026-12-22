//! What Codex writes: replies, reasoning, proposed plans and the todo list.

use serde_json::{Value, json};
use talia_model::*;
use talia_prims::ids;

use super::failure::text_of;
use super::records::{self, Stage};
use super::text::Update;
use super::turn::{Answer, Turn};
use super::{Events, Step};
use crate::adapter::DRIVER;

/// One part of a reasoning item, which is a row of its own.
pub(super) struct ReasoningPart {
    turn: String,
    item: String,
    stream: &'static str,
    index: u64,
}

fn part_key(turn: &str, item: &str, stream: &str, index: u64) -> String {
    json!([turn, item, stream, index]).to_string()
}

/// The three records of a message.
pub(super) struct Artifacts {
    pub node: Value,
    pub message: Value,
    pub item: Value,
}

/// `buildAgentMessageArtifacts`.
pub(super) fn artifacts(turn: &mut Turn, id: &str, text: &str, stage: Stage) -> Artifacts {
    let at = turn.position(id, stage.updated);
    let streaming = stage.ended.is_none();
    let mut fields = json!({
        "messageId": records::message_id(id),
        "text": text,
        "streaming": streaming,
    });
    if let Some(phase) = turn.phases.get(id) {
        fields["phase"] = json!(phase);
    }
    if turn.async_messages.contains(id) {
        fields["delivery"] = json!("async");
    }
    Artifacts {
        node: records::node(turn, id, "assistant_message", at, stage),
        message: json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": records::message_id(id),
            "threadId": turn.thread,
            "runId": turn.run,
            "nodeId": records::node_id(id),
            "role": "assistant",
            "text": text,
            "attachments": [],
            "streaming": streaming,
            "createdAt": at.started_at,
            "updatedAt": stage.updated,
        }),
        item: records::item(turn, id, "assistant_message", at, stage, fields),
    }
}

fn stage(completed: bool, interrupted: bool, now: Timestamp) -> Stage {
    match (completed, interrupted) {
        (false, _) => Stage::running(now),
        (true, false) => Stage::ended("completed", now),
        (true, true) => Stage::ended("interrupted", now),
    }
}

impl Events {
    pub(super) fn message_delta(
        &mut self,
        turn: &str,
        params: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let delta = params["delta"].as_str().unwrap_or_default();
        if delta.is_empty() {
            return;
        }
        self.recovered(turn, now, step);
        let item = params["itemId"].as_str().unwrap_or_default();
        let Some(of) = self.active(turn) else {
            return;
        };
        // Blanks show nothing, so they do not take a reply's place.
        if !of.async_messages.contains(item) && !talia_prims::js::trim(delta).is_empty() {
            of.latest_message = Some(item.to_owned());
        }
        self.messages.append(turn, item, delta, now);
    }

    /// What `agentMessageDeltas` emits. A final answer Codex sends twice, after
    /// it lost the stream, is shown once.
    pub(super) fn show_message(&mut self, update: &Update, now: Timestamp, step: &mut Step) {
        let interrupted = update.completed && self.terminalized.contains(&update.turn);
        let Some(turn) = self.live(&update.turn) else {
            return;
        };
        let is_final = turn.final_answers.contains(&update.item) && !update.discarded;
        if is_final {
            let tagged = turn
                .phases
                .get(&update.item)
                .is_some_and(|it| it == "final_answer");
            let seen = !turn.final_texts.is_empty();
            let duplicate = update.completed
                && seen
                && (update.text.is_empty() || (tagged && turn.final_texts.contains(&update.text)));
            let later = tagged
                && !update.completed
                && (seen || turn.final_answers.first() != Some(&update.item));
            if duplicate || later {
                return;
            }
        }
        let stage = if update.discarded {
            Stage::ended("cancelled", now)
        } else {
            stage(update.completed, interrupted, now)
        };
        let shown = artifacts(turn, &update.item, &update.text, stage);
        step.node(shown.node);
        if update.completed && !update.discarded {
            step.message(shown.message);
        }
        step.item(shown.item);
        if is_final && update.completed {
            turn.images.answer = Some(Answer {
                id: update.item.clone(),
                text: update.text.clone(),
                interrupted,
            });
            turn.final_texts.insert(update.text.clone());
        }
    }

    /// `item/completed` of a message.
    pub(super) fn message_completed(
        &mut self,
        turn: &str,
        item: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let id = item["id"].as_str().unwrap_or_default();
        let text = item["text"].as_str().unwrap_or_default();
        let phase = item["phase"].as_str();
        let Some(of) = self.live(turn) else {
            return;
        };
        let asks = item["questions"]
            .as_array()
            .is_some_and(|it| !it.is_empty());
        if item["delivery"] == "async" && asks {
            of.final_answers.shift_remove(id);
            self.ask_in_message(turn, item, now, step);
            return;
        }
        if let Some(phase) = phase {
            of.phases.insert(id.to_owned(), phase.to_owned());
        }
        if item["delivery"] == "async" {
            of.async_messages.insert(id.to_owned());
        } else if text_of(&item["text"]).is_some() {
            of.latest_message = Some(id.to_owned());
        }
        let is_final = phase.is_none_or(|phase| phase == "final_answer");
        if is_final {
            of.final_answers.insert(id.to_owned());
        }
        let before = of.final_texts.clone();
        let update = self.messages.complete(turn, id, Some(text));
        self.show_message(&update, now, step);
        if let Some(of) = self.live(turn) {
            of.final_answers.shift_remove(id);
        }
        let is_new = !update.text.is_empty()
            && (phase != Some("final_answer") || !before.contains(&update.text));
        if is_final && (before.is_empty() || is_new) {
            self.answered(turn, &update.text, now, step);
        }
    }

    pub(super) fn reasoning_delta(
        &mut self,
        turn: &str,
        params: &Value,
        stream: &'static str,
        now: Timestamp,
        step: &mut Step,
    ) {
        let delta = params["delta"].as_str().unwrap_or_default();
        if delta.is_empty() || self.active(turn).is_none() {
            return;
        }
        self.recovered(turn, now, step);
        let index = params[format!("{stream}Index")].as_u64().unwrap_or(0);
        let item = params["itemId"].as_str().unwrap_or_default();
        let key = self.reasoning_part(turn, item, stream, index);
        // The place is taken now, so that a tool that follows comes after it.
        if let Some(of) = self.active(turn) {
            of.position(&key, now);
        }
        self.reasoning.append(turn, &key, delta, now);
    }

    fn reasoning_part(
        &mut self,
        turn: &str,
        item: &str,
        stream: &'static str,
        index: u64,
    ) -> String {
        let key = part_key(turn, item, stream, index);
        let part = ReasoningPart {
            turn: turn.to_owned(),
            item: item.to_owned(),
            stream,
            index,
        };
        self.parts.insert(key.clone(), part);
        key
    }

    pub(super) fn show_reasoning(&mut self, update: &Update, now: Timestamp, step: &mut Step) {
        let interrupted = self.terminalized.contains(&update.turn);
        let Some(native) = self.parts.get(&update.item).map(|part| part.item.clone()) else {
            return;
        };
        let Some(turn) = self.active(&update.turn) else {
            return;
        };
        let mut stage = stage(update.completed, false, now);
        if interrupted {
            stage.status = "interrupted";
        }
        let mut shown = artifacts(turn, &update.item, &update.text, stage);
        shown.node["kind"] = json!("reasoning");
        shown.node["nativeItemRef"] = records::native_ref(&native);
        shown.item["type"] = json!("reasoning");
        shown.item["nativeItemRef"] = records::native_ref(&native);
        if let Some(fields) = shown.item.as_object_mut() {
            fields.remove("messageId");
        }
        step.node(shown.node);
        step.item(shown.item);
    }

    /// `completeReasoning`.
    pub(super) fn reasoning_completed(
        &mut self,
        turn: &str,
        item: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let id = item["id"].as_str().unwrap_or_default();
        for stream in ["summary", "content"] {
            let count = item[stream].as_array().map_or(0, Vec::len);
            for index in 0..count {
                self.reasoning_part(turn, id, stream, index as u64);
            }
        }
        let parts: Vec<(String, &'static str, u64)> = self
            .parts
            .iter()
            .filter(|(_, part)| part.turn == turn && part.item == id)
            .map(|(key, part)| (key.clone(), part.stream, part.index))
            .collect();
        for (key, stream, index) in parts {
            let text = usize::try_from(index)
                .ok()
                .and_then(|index| item[stream].get(index)?.as_str())
                .filter(|text| !text.is_empty());
            let update = self.reasoning.complete(turn, &key, text);
            if !update.text.is_empty() {
                self.show_reasoning(&update, now, step);
            }
            self.parts.shift_remove(&key);
        }
    }

    pub(super) fn forget_reasoning(&mut self, turn: &str) {
        self.parts.retain(|_, part| part.turn != turn);
    }

    pub(super) fn plan_delta(
        &mut self,
        turn: &str,
        params: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let delta = params["delta"].as_str().unwrap_or_default();
        if delta.is_empty() || self.active(turn).is_none() {
            return;
        }
        self.recovered(turn, now, step);
        let item = params["itemId"].as_str().unwrap_or_default();
        self.plans.append(turn, item, delta, now);
    }

    pub(super) fn plan_completed(
        &mut self,
        turn: &str,
        item: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let text = item["text"].as_str().filter(|text| !text.is_empty());
        let id = item["id"].as_str().unwrap_or_default();
        let update = self.plans.complete(turn, id, text);
        self.show_plan(&update, now, step);
    }

    /// `resolvePlanId`.
    fn plan_id(&mut self, turn: &str, key: &str) -> Option<PlanId> {
        if let Some(id) = self.plan_ids.get(key) {
            return Some(id.clone());
        }
        let of = self.turns.get(turn)?;
        let run = of.run.as_ref().map(RunId::as_str);
        let id = ids::plan(of.thread.as_str(), DRIVER, run, &self.uuids.v4());
        let id = PlanId::try_from(id).ok()?;
        self.plan_ids.insert(key.to_owned(), id.clone());
        Some(id)
    }

    /// `buildProposedPlanArtifacts`. A finished plan stays active until the
    /// user has it implemented.
    pub(super) fn show_plan(&mut self, update: &Update, now: Timestamp, step: &mut Step) {
        let interrupted = update.completed && self.terminalized.contains(&update.turn);
        if self.live(&update.turn).is_none() {
            return;
        }
        let plan = self.plan_id(&update.turn, &update.item);
        let Some(turn) = self.live(&update.turn) else {
            return;
        };
        let stage = stage(update.completed, interrupted, now);
        let at = turn.position(&update.item, now);
        let fields = json!({
            "planId": plan,
            "markdown": update.text,
            "streaming": !update.completed,
        });
        step.node(records::node(turn, &update.item, "plan", at, stage));
        step.plan(json!({
            "id": plan,
            "threadId": turn.thread,
            "runId": turn.run,
            "nodeId": records::node_id(&update.item),
            "kind": "proposed_plan",
            "status": "active",
            "markdown": update.text,
        }));
        step.item(records::item(
            turn,
            &update.item,
            "proposed_plan",
            at,
            stage,
            fields,
        ));
    }

    /// `turn/plan/updated`: the whole list each time, one row per turn.
    pub(super) fn todo_list(
        &mut self,
        turn: &str,
        params: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        if self.active(turn).is_none() {
            return;
        }
        let explanation = text_of(&params["explanation"]);
        let listed = params["plan"].as_array().cloned().unwrap_or_default();
        if !listed.is_empty() || explanation.is_some() {
            self.recovered(turn, now, step);
        }
        let steps: Vec<Value> = listed
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let number = index + 1;
                let text = text_of(&step["step"]).map(str::to_owned);
                json!({
                    "id": format!("step-{number}"),
                    "text": text.unwrap_or_else(|| format!("Step {number}")),
                    "status": match step["status"].as_str() {
                        Some("inProgress") => "running",
                        Some("completed") => "completed",
                        _ => "pending",
                    },
                })
            })
            .collect();
        let key = format!("turn-plan:{turn}");
        let plan = self.plan_id(turn, &key);
        let Some(of) = self.active(turn) else {
            return;
        };
        // Nothing later completes the row.
        let stage = Stage::ended("completed", now);
        let at = of.position(&key, now);
        let mut fields = json!({ "planId": plan, "steps": steps });
        let mut record = json!({
            "id": plan,
            "threadId": of.thread,
            "runId": of.run,
            "nodeId": records::node_id(&key),
            "kind": "todo_list",
            "status": "active",
            "steps": steps,
        });
        if let Some(explanation) = explanation {
            fields["explanation"] = json!(explanation);
            record["explanation"] = json!(explanation);
        }
        step.node(records::node(of, &key, "todo_list", at, stage));
        step.plan(record);
        step.item(records::item(of, &key, "todo_list", at, stage, fields));
    }
}
