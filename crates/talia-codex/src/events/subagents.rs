//! The subagents Codex starts. Each is a native thread of its own, whose turns
//! are shown in a thread of the app below the one that started it
//! (`registerSubagentThread` and what is around it).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_claude_events::shared::{Kind, Report, notification};
use talia_contracts::OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome;
use talia_contracts::OrchestrationV2SubagentStatus as Status;
use talia_model::*;
use talia_prims::js;
use talia_provider::AdapterEvent;
use talia_rules::{WorkStatus, model_selections_equal};

use super::agent::{
    Change, Owner, Place, Selection, Spawned, Subagent, detail, ids_of, label, make, show_prompt,
};
use super::failure::text_of;
use super::turn::{Phase, Turn};
use super::{Action, Events, Step, records};

/// A turn that started before its thread was known to be a subagent's.
pub(super) struct Early {
    turn: String,
    started_at: Timestamp,
}

impl Events {
    pub fn is_subagent(&self, native_thread: &str) -> bool {
        self.subagents.contains_key(native_thread)
    }

    /// The nearest subagent first, then those above it.
    fn lineage(&self, subagent: Option<&String>) -> impl Iterator<Item = &Subagent> {
        let first = subagent.and_then(|id| self.subagents.get(id));
        std::iter::successors(first, |it| {
            let above = it.owner.subagent.as_ref()?;
            self.subagents.get(above)
        })
    }

    /// `isDescendantCodexTurn`: whether one of these turns, by way of its
    /// subagents, made this one.
    pub(super) fn descends(&self, turn: &Turn, roots: &[String]) -> bool {
        self.lineage(turn.subagent.as_ref())
            .any(|it| roots.contains(&it.owner.native))
    }

    /// `isSubagentOfProviderThread`.
    pub(super) fn descends_from(&self, turn: &Turn, thread: &ProviderThreadId) -> bool {
        self.lineage(turn.subagent.as_ref())
            .any(|it| it.owner.provider_thread == *thread)
    }

    /// The turn a person answers for: its key, and the node of the subagent
    /// that is directly below it.
    pub(super) fn root_of(&self, turn: &str) -> (String, Option<NodeId>) {
        let subagent = self.turns.get(turn).and_then(|it| it.subagent.as_ref());
        match self.lineage(subagent).last() {
            Some(top) => (top.owner.native.clone(), Some(top.task.id.clone())),
            None => (turn.to_owned(), None),
        }
    }

    /// `updateSubagentSelection`: what Codex says a native thread runs on.
    /// An option it did not speak of keeps its value.
    pub(super) fn selects(
        &mut self,
        native_thread: &str,
        model: &Value,
        (effort, tier): (Option<&Value>, Option<&Value>),
        now: Timestamp,
        step: &mut Step,
    ) {
        let Some(model) = text_of(model) else {
            return;
        };
        let known = self.selections.get(native_thread);
        let known = known.and_then(|known| known.options.clone());
        let options = if effort.is_none() && tier.is_none() {
            known
        } else {
            let mut options = known.unwrap_or_default();
            for (id, value) in [("reasoningEffort", effort), ("serviceTier", tier)] {
                let Some(value) = value else {
                    continue;
                };
                options.retain(|(it, _)| *it != id);
                options.extend(text_of(value).map(|value| (id, value.to_owned())));
            }
            Some(options)
        };
        let selection = Selection {
            model: model.to_owned(),
            options,
        };
        self.selections
            .insert(native_thread.to_owned(), selection.clone());
        let Some(subagent) = self.subagents.get_mut(native_thread) else {
            return;
        };
        let task = &mut subagent.task;
        let Some(selection) = selection.on(&task.provider_instance_id) else {
            return;
        };
        if let Some(Some(known)) = &task.model_selection
            && model_selections_equal(known, &selection)
        {
            return;
        }
        task.model = Some(selection.model.as_str().to_owned());
        task.model_selection = Some(Some(selection));
        task.updated_at = now;
        subagent.show(step);
    }

    /// The answer to [`Action::ReadModel`].
    pub fn model_read(&mut self, native_thread: &str, read: &Value, now: Timestamp) -> Step {
        let mut step = Step::default();
        if read["thread"]["id"] == native_thread && !self.selections.contains_key(native_thread) {
            let options = (read.get("reasoningEffort"), read.get("serviceTier"));
            self.selects(native_thread, &read["model"], options, now, &mut step);
        }
        step
    }

    /// `rememberSubagentTurnStarted`.
    pub(super) fn child_started(
        &mut self,
        native_thread: &str,
        turn: &str,
        started_at: Timestamp,
        now: Timestamp,
        step: &mut Step,
    ) {
        let early = Early {
            turn: turn.to_owned(),
            started_at,
        };
        if self.subagents.contains_key(native_thread) {
            self.open_child(native_thread, early, now, step);
        } else {
            let known = self.early.entry(native_thread.to_owned()).or_default();
            known.push(early);
        }
    }

    /// `emitSubagentProviderTurnStarted`.
    fn open_child(&mut self, native_thread: &str, early: Early, now: Timestamp, step: &mut Step) {
        let Early { turn, started_at } = early;
        let Some(subagent) = self.subagents.get_mut(native_thread) else {
            return;
        };
        if !subagent.turns.insert(turn.clone()) {
            return;
        }
        let mut owners = self.turns.values();
        let current = owners.find(|it| {
            it.phase == Phase::Active && it.native_thread == subagent.owner.native_thread
        });
        if let Some(current) = current {
            subagent.owner = Owner::of(current);
        }
        let key = native_thread.to_owned();
        if self
            .lineage(Some(&key))
            .any(|it| self.terminalized.contains(&it.owner.native))
        {
            step.actions.push(Action::Interrupt {
                native_thread: native_thread.to_owned(),
                turn,
            });
            return;
        }
        let Some(subagent) = self.subagents.get_mut(native_thread) else {
            return;
        };
        subagent.ordinal += 1;
        let ordinal = subagent.ordinal;
        let node = if ordinal == 1 {
            subagent.root_node.clone()
        } else {
            records::node_id(&format!("{turn}:thread-root"))
        };
        let mut child = Turn::new(
            Arc::clone(&subagent.owner.input),
            &turn,
            native_thread,
            started_at,
        );
        child.thread = subagent.thread.id.clone();
        child.run = None;
        child.provider_thread = subagent.provider_thread.clone();
        child.ordinal = ordinal;
        child.node = node.clone();
        child.parent_node = node.clone();
        child.root_node = node.clone();
        child.subagent = Some(key);
        self.usage
            .entry(native_thread.to_owned())
            .or_default()
            .begin(&turn);
        let again = ordinal > 1;
        let change = Change {
            started: Some(started_at),
            reopen: again,
            result: again.then_some(None),
            ..Change::default()
        };
        subagent.update(Status::Running, change, now, step);
        subagent.show_thread("active", now, step);
        step.turn(
            &child.thread,
            records::provider_turn(&child, "running", None),
        );
        step.node(subagent.root(&node, Some(&child.id), "running", started_at, None));
        self.turns.insert(turn, child);
    }

    /// `registerSubagentThread`.
    fn register(&mut self, owner: &str, spawned: Spawned<'_>, now: Timestamp, step: &mut Step) {
        let native = spawned.native_thread;
        if spawned.model.is_some() && !self.selections.contains_key(native) {
            let model = json!(spawned.model);
            self.selects(native, &model, (spawned.effort, None), now, step);
        }
        if self.subagents.contains_key(native) {
            return;
        }
        let of_child = self.turns.get(owner).and_then(|turn| turn.subagent.clone());
        let parent = match of_child.and_then(|id| self.subagents.get(&id)) {
            Some(parent) => parent.thread.clone(),
            None => match self.turns.get(owner) {
                Some(turn) => turn.input.app_thread.clone(),
                None => return,
            },
        };
        let selection = self.selections.get(native).cloned();
        let Some(turn) = self.live(owner) else {
            return;
        };
        let row_ordinal = turn.position(&spawned.item, now).ordinal;
        let owner = Owner::of(turn);
        let instance = owner.input.model_selection.instance_id.clone();
        let made = make(
            &owner,
            &parent,
            &spawned,
            selection,
            &instance,
            row_ordinal,
            now,
        );
        let subagent = match made {
            Ok(subagent) => subagent,
            Err(error) => {
                tracing::warn!(%error, "dropped a subagent of Codex");
                return;
            }
        };
        self.startup.is_a_subagent(native, now, step);
        step.events.push(AdapterEvent::AppThreadCreated {
            thread: Box::new(subagent.thread.clone()),
            create_only: spawned.resumed.is_some(),
        });
        let call = records::native_ref(spawned.call);
        step.node(subagent.node(call, "running", None));
        // The next turn of one from before gets a root node of its own.
        if spawned.resumed.is_none() {
            step.node(subagent.root(&subagent.root_node, None, "running", now, None));
        }
        subagent.show_thread("idle", now, step);
        if spawned.shows_prompt && !spawned.prompt.is_empty() {
            let place = Place {
                thread: &subagent.thread.id,
                node: &subagent.root_node,
                provider_thread: &subagent.provider_thread.id,
                turn: None,
                sender: &owner.thread,
                ordinal: 100,
                at: now,
            };
            show_prompt(
                &format!("{}:prompt", spawned.item),
                spawned.prompt,
                &place,
                step,
            );
        }
        subagent.show(step);
        subagent.show_row(step);
        let has_model = subagent.task.model.is_some();
        self.subagents.insert(native.to_owned(), subagent);
        for early in self.early.remove(native).unwrap_or_default() {
            self.open_child(native, early, now, step);
        }
        if !has_model {
            step.actions.push(Action::ReadModel {
                native_thread: native.to_owned(),
            });
        }
    }

    /// `registerSubagentThreads`: a call that starts agents.
    pub(super) fn spawned(&mut self, turn: &str, item: &Value, now: Timestamp, step: &mut Step) {
        let call = item["id"].as_str().unwrap_or_default();
        if item["tool"] == "spawnAgent" {
            let started = item["receiverThreadIds"].as_array().into_iter().flatten();
            for (number, native) in (1..).zip(started.filter_map(Value::as_str)) {
                let spawned = Spawned {
                    native_thread: native,
                    item: format!("{call}:{native}"),
                    call,
                    prompt: item["prompt"].as_str().unwrap_or_default(),
                    title: None,
                    model: item["model"].as_str().filter(|model| !model.is_empty()),
                    effort: item.get("reasoningEffort"),
                    number,
                    shows_prompt: true,
                    resumed: None,
                };
                self.register(turn, spawned, now, step);
            }
        }
        self.agents_are(item, now, step);
    }

    /// `updateSubagentStates`: what a call says of the agents it knows.
    pub(super) fn agents_are(&mut self, item: &Value, now: Timestamp, step: &mut Step) {
        for (native, state) in item["agentsStates"].as_object().into_iter().flatten() {
            let Some(subagent) = self.subagents.get_mut(native) else {
                continue;
            };
            let status = match state["status"].as_str() {
                Some("pendingInit") => Status::Pending,
                Some("running") => Status::Running,
                Some("interrupted") => Status::Interrupted,
                Some("completed") => Status::Completed,
                Some("shutdown") => Status::Cancelled,
                _ => Status::Failed,
            };
            let change = Change {
                result: state["message"].as_str().map(Some),
                ..Change::default()
            };
            subagent.update(status, change, now, step);
        }
    }

    /// The subagent an item speaks of that this session does not know, and
    /// that may be from before it: its thread in the app and at the provider.
    pub fn unknown_agent(
        &self,
        method: &str,
        params: &Value,
    ) -> Option<(ThreadId, ProviderThreadId)> {
        let item = &params["item"];
        let speaks = matches!(method, "item/started" | "item/completed")
            && item["type"] == "subAgentActivity"
            && item["kind"] == "interacted";
        let native = item["agentThreadId"].as_str().filter(|_| speaks)?;
        (!self.subagents.contains_key(native)).then(|| ids_of(native))
    }

    /// `registerSubagentActivity`. `before` is how many turns the agent had
    /// before this session.
    pub(super) fn activity(
        &mut self,
        turn: &str,
        item: &Value,
        before: i64,
        now: Timestamp,
        step: &mut Step,
    ) {
        let native = item["agentThreadId"].as_str().unwrap_or_default();
        let kind = item["kind"].as_str().unwrap_or_default();
        // After a restart the first word of an agent is that it was talked to.
        let resumed = kind == "interacted" && !self.subagents.contains_key(native);
        if kind == "started" || resumed {
            let Some(owner) = self.live(turn) else {
                return;
            };
            // An agent can talk to its root, which is nobody's subagent.
            let root = owner.input.provider_thread.native_thread_ref.as_ref();
            let root = root.and_then(|root| root.native_id.as_ref());
            if resumed && root.is_some_and(|root| root.as_str() == native) {
                return;
            }
            let root_node = owner.root_node.clone();
            let siblings = self.subagents.values();
            let siblings = siblings.filter(|it| it.owner.root_node == root_node);
            let call = item["id"].as_str().unwrap_or_default();
            let spawned = Spawned {
                native_thread: native,
                item: format!("{call}:{native}"),
                call,
                prompt: "",
                title: item["agentPath"].as_str(),
                model: None,
                effort: None,
                number: siblings.count() as u64 + 1,
                shows_prompt: false,
                resumed: resumed.then_some(before),
            };
            self.register(turn, spawned, now, step);
            return;
        }
        let status = match kind {
            "interrupted" => Status::Interrupted,
            "completed" => Status::Completed,
            _ => return,
        };
        if let Some(subagent) = self.subagents.get_mut(native) {
            subagent.update(status, Change::default(), now, step);
        }
    }

    /// `reportSubagentProgress`: what a subagent does now is a line in the row
    /// its owner shows.
    pub(super) fn progress(&mut self, turn: &str, line: &str, now: Timestamp, step: &mut Step) {
        let line = js::trim(line);
        let subagent = self.turns.get(turn).and_then(|it| it.subagent.as_ref());
        let subagent = subagent.and_then(|id| self.subagents.get_mut(id));
        if let Some(subagent) = subagent
            && !line.is_empty()
            && subagent.task.status.is_work_active()
            && subagent.task.progress.as_ref().and_then(Option::as_deref) != Some(line)
        {
            let change = Change {
                progress: Some(line),
                ..Change::default()
            };
            subagent.update(subagent.task.status, change, now, step);
        }
    }

    /// The final answer of a subagent is its result.
    pub(super) fn answered(&mut self, turn: &str, text: &str, now: Timestamp, step: &mut Step) {
        let subagent = self.turns.get(turn).and_then(|it| it.subagent.as_ref());
        if let Some(subagent) = subagent.and_then(|id| self.subagents.get_mut(id)) {
            let change = Change {
                result: Some(Some(text)),
                ..Change::default()
            };
            subagent.update(subagent.task.status, change, now, step);
        }
    }

    /// `emitSubagentUserMessage`: what a subagent is told after its first turn.
    pub(super) fn child_told(&mut self, turn: &str, item: &Value, at: Timestamp, step: &mut Step) {
        let Some(id) = item["id"].as_str() else {
            return;
        };
        let content = item["content"].as_array().into_iter().flatten();
        let texts: Vec<&str> = content
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect();
        let text = texts.join("\n");
        let text = js::trim(&text);
        let Some(subagent) = self
            .turns
            .get(turn)
            .and_then(|turn| self.subagents.get(turn.subagent.as_ref()?))
        else {
            return;
        };
        let sender = subagent.owner.thread.clone();
        let Some(turn) = self.live(turn) else {
            return;
        };
        if turn.ordinal == 1 || text.is_empty() {
            return;
        }
        let at = turn.position(id, at);
        let place = Place {
            thread: &turn.thread,
            node: &turn.root_node,
            provider_thread: &turn.provider_thread.id,
            turn: Some(&turn.id),
            sender: &sender,
            ordinal: at.ordinal,
            at: at.started_at,
        };
        show_prompt(id, text, &place, step);
    }

    /// The part of `finalizeCodexTurn` for the turn of a subagent.
    pub(super) fn child_ended(
        &mut self,
        turn: &str,
        status: &'static str,
        ended: Timestamp,
        now: Timestamp,
        step: &mut Step,
    ) {
        let Some(turn) = self.turns.get(turn) else {
            return;
        };
        let Some(subagent) = { turn.subagent.as_ref() }.and_then(|id| self.subagents.get_mut(id))
        else {
            return;
        };
        let root = subagent.root(
            &turn.node,
            Some(&turn.id),
            status,
            turn.started_at,
            Some(ended),
        );
        step.node(root);
        subagent.show_thread("idle", ended, step);
        let native = json!(subagent.task.native_task_ref);
        step.node(subagent.node(native, status, Some(ended)));
        let change = Change {
            ended: Some(ended),
            ..Change::default()
        };
        let state = match status {
            "completed" => Status::Completed,
            "interrupted" => Status::Interrupted,
            _ => Status::Failed,
        };
        subagent.update(state, change, now, step);
        // Codex does not wake a turn that ended, so nobody would read the
        // result. What a subagent of a subagent did is told to its owner, and
        // a turn that runs is told by Codex.
        let owner = &subagent.owner;
        let outcome = match status {
            "completed" => Outcome::Completed,
            "failed" => Outcome::Failed,
            _ => return,
        };
        let is_answered = self.turns.values().any(|it| {
            let active = it.phase == Phase::Active && it.subagent.is_none();
            active && it.provider_thread.id == owner.provider_thread
        }) || self.continuing.contains_key(&owner.native_thread);
        if owner.subagent.is_some() || self.terminalized.contains(&owner.native) || is_answered {
            return;
        }
        let task = &subagent.task;
        let told = notification(&[Report {
            kind: Kind::Subagent,
            label: label(task).map(str::to_owned),
            outcome,
            thread: task.child_thread_id.clone(),
            exit_code: None,
        }]);
        step.actions.push(Action::Wake {
            thread: owner.thread.clone(),
            provider_thread: owner.provider_thread.clone(),
            detail: detail(task),
            notification: told.map(Box::new),
        });
    }

    pub(super) fn has_running_subagent(&self) -> bool {
        self.subagents.values().any(Subagent::is_running)
    }

    /// `markSubagentUsage`.
    pub(super) fn has_subagents(&mut self, turn: &str) {
        if let Some(thread) = self.live(turn).map(|it| it.native_thread.clone()) {
            self.usage.entry(thread).or_default().has_subagents(turn);
        }
    }

    /// Whether a subagent, or one below it, may still ask on behalf of this
    /// turn.
    pub(super) fn owns_subagents(&self, turn: &str) -> bool {
        self.subagents.iter().any(|(id, it)| {
            let mut above = self.lineage(Some(id));
            it.task.status.is_work_active() && above.any(|it| it.owner.native == turn)
        })
    }
}
