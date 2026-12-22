//! What is kept of a subagent, and the records made of it.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2SubagentStatus as Status;
use talia_model::*;
use talia_prims::js;
use talia_provider::{AdapterEvent, StartTurn};
use talia_rules::{WorkStatus, subagent_thread_title};

use super::turn::Turn;
use super::{Step, record, records};
use crate::adapter::{DRIVER, driver};

/// The turn that owns a subagent, as far as the subagent needs it. It can end
/// first.
#[derive(Clone)]
pub(super) struct Owner {
    pub native: String,
    pub native_thread: String,
    pub thread: ThreadId,
    pub run: Option<RunId>,
    pub provider_thread: ProviderThreadId,
    pub turn: ProviderTurnId,
    pub parent_node: NodeId,
    pub root_node: NodeId,
    pub input: Arc<StartTurn>,
    /// The subagent whose turn it is.
    pub subagent: Option<String>,
}

impl Owner {
    pub(super) fn of(turn: &Turn) -> Self {
        Self {
            native: turn.native.clone(),
            native_thread: turn.native_thread.clone(),
            thread: turn.thread.clone(),
            run: turn.run.clone(),
            provider_thread: turn.provider_thread.id.clone(),
            turn: turn.id.clone(),
            parent_node: turn.parent_node.clone(),
            root_node: turn.root_node.clone(),
            input: Arc::clone(&turn.input),
            subagent: turn.subagent.clone(),
        }
    }
}

/// `CodexSubagentThreadContext`.
pub(super) struct Subagent {
    pub owner: Owner,
    pub provider_thread: ProviderThread,
    pub thread: Thread,
    /// The root node of its first turn.
    pub root_node: NodeId,
    pub turns: HashSet<String>,
    /// The ordinal of its latest turn.
    pub ordinal: i64,
    pub row: TurnItemId,
    pub row_ordinal: i64,
    pub task: talia_model::Subagent,
}

/// `CodexChildSelection`: what a native thread runs on.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Selection {
    pub model: String,
    /// Ids and values. `None` when Codex never named any.
    pub options: Option<Vec<(&'static str, String)>>,
}

impl Selection {
    pub(super) fn on(&self, instance: &ProviderInstanceId) -> Option<ModelSelection> {
        let mut selection = json!({ "instanceId": instance, "model": self.model });
        if let Some(options) = &self.options {
            let options = options.iter();
            let options = options.map(|(id, value)| json!({ "id": id, "value": value }));
            selection["options"] = options.collect();
        }
        record(selection).ok()
    }
}

/// How a subagent is found in what its owner did.
pub(super) struct Spawned<'a> {
    pub native_thread: &'a str,
    /// The id of its row, which names the thread too.
    pub item: String,
    pub call: &'a str,
    pub prompt: &'a str,
    pub title: Option<&'a str>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a Value>,
    pub number: u64,
    /// Whether its thread shows what it was asked.
    pub shows_prompt: bool,
    /// How many turns it had before this session, for one from before.
    pub resumed: Option<i64>,
}

/// What changes in a subagent's row.
#[derive(Default)]
pub(super) struct Change<'a> {
    pub result: Option<Option<&'a str>>,
    pub ended: Option<Timestamp>,
    pub started: Option<Timestamp>,
    pub reopen: bool,
    pub progress: Option<&'a str>,
}

/// `codexNativeSubagentLabel`.
pub(super) fn label(task: &talia_model::Subagent) -> Option<&str> {
    let title = task.title.as_deref().map(js::trim);
    let title = title.filter(|title| !title.is_empty());
    title.or(Some(js::trim(&task.prompt)).filter(|prompt| !prompt.is_empty()))
}

/// `codexNativeSubagentDetail`.
pub(super) fn detail(task: &talia_model::Subagent) -> String {
    let name = label(task).unwrap_or(task.id.as_str());
    let header = format!("Subagent {}: {name}", task.status.as_str());
    match task.result.as_deref() {
        None | Some("") => header,
        Some(result) => format!("{header}\n\nResult:\n{result}"),
    }
}

/// `makeSubagentChildThread`, as the fields that differ from the parent's.
pub(super) fn child_thread(
    parent: &Thread,
    id: &ThreadId,
    node: &NodeId,
    provider_thread: &ProviderThreadId,
    title: &str,
    selection: &ModelSelection,
    now: Timestamp,
) -> Result<Thread, serde_json::Error> {
    let mut thread = talia_contracts::stored::as_written(|| serde_json::to_value(parent))?;
    if let Some(fields) = thread.as_object_mut() {
        // The remote parent delegated the parent thread, not its subagents.
        for key in ["delegatedFrom", "handoff", "group", "historyOrigin"] {
            fields.shift_remove(key);
        }
    }
    records::merge(
        &mut thread,
        json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": id,
            "title": title,
            "titleRegeneration": null,
            "titleRenamed": false,
            "linkedPullRequest": null,
            "pullRequests": [],
            "issues": [],
            "providerInstanceId": selection.instance_id,
            "modelSelection": selection,
            "activeProviderThreadId": provider_thread,
            "lineage": {
                "parentThreadId": parent.id,
                "relationshipToParent": "subagent",
                "rootThreadId": parent.lineage.root_thread_id,
            },
            "forkedFrom": { "type": "node", "nodeId": node },
            "createdAt": now,
            "updatedAt": now,
            "archivedAt": null,
            "settledOverride": null,
            "settledAt": null,
            "snoozedUntil": null,
            "snoozedAt": null,
            "pinnedAt": null,
            "pinOrderKey": null,
            "autoSettleDisabledAt": null,
            "guestShare": null,
            "lastVisitedAt": null,
            "deletedAt": null,
        }),
    );
    record(thread)
}

/// Where a message of a subagent's thread belongs.
pub(super) struct Place<'a> {
    pub thread: &'a ThreadId,
    pub node: &'a NodeId,
    pub provider_thread: &'a ProviderThreadId,
    pub turn: Option<&'a ProviderTurnId>,
    pub sender: &'a ThreadId,
    pub ordinal: i64,
    pub at: Timestamp,
}

/// `makeSubagentConversationArtifacts`, for what the subagent is asked.
pub(super) fn show_prompt(native: &str, text: &str, place: &Place<'_>, step: &mut Step) {
    let (id, at) = (records::message_id(native), place.at);
    step.message(json!({
        "createdBy": "agent",
        "creationSource": "provider",
        "id": id,
        "threadId": place.thread,
        "runId": null,
        "nodeId": place.node,
        "role": "user",
        "senderThreadId": place.sender,
        "text": text,
        "attachments": [],
        "streaming": false,
        "createdAt": at,
        "updatedAt": at,
    }));
    step.item(json!({
        "id": records::item_id(native),
        "threadId": place.thread,
        "runId": null,
        "nodeId": place.node,
        "providerThreadId": place.provider_thread,
        "providerTurnId": place.turn,
        "nativeItemRef": records::native_ref(native),
        "parentItemId": null,
        "ordinal": place.ordinal,
        "status": "completed",
        "title": null,
        "startedAt": at,
        "completedAt": at,
        "updatedAt": at,
        "messageId": id,
        "text": text,
        "createdBy": "agent",
        "creationSource": "provider",
        "type": "user_message",
        "senderThreadId": place.sender,
        "inputIntent": "turn_start",
        "attachments": [],
    }));
}

impl Subagent {
    /// `emitSubagentTaskUpdate`.
    pub(super) fn update(
        &mut self,
        status: Status,
        change: Change<'_>,
        now: Timestamp,
        step: &mut Step,
    ) {
        let task = &mut self.task;
        let settled = !task.status.is_work_active();
        // A late word does not reopen one that ended; only a new turn does.
        if settled && status.is_work_active() && !change.reopen {
            return;
        }
        if change.reopen {
            task.progress = None;
            task.run_id.clone_from(&self.owner.run);
            task.parent_node_id.clone_from(&self.owner.parent_node);
        }
        if !settled || change.reopen {
            task.status = status;
        }
        task.completed_at = if task.status.is_work_active() {
            None
        } else {
            Some(task.completed_at.or(change.ended).unwrap_or(now))
        };
        if let Some(started) = change.started {
            task.started_at = Some(started);
        }
        if let Some(progress) = change.progress {
            task.progress = Some(Some(progress.to_owned()));
        }
        if let Some(result) = change.result {
            task.result = result.map(str::to_owned);
        }
        task.updated_at = now;
        self.show(step);
        self.show_row(step);
    }

    pub(super) fn show(&self, step: &mut Step) {
        step.events.push(AdapterEvent::SubagentUpdated {
            subagent: Box::new(self.task.clone()),
            session_scoped: false,
        });
    }

    pub(super) fn show_row(&self, step: &mut Step) {
        let task = &self.task;
        let mut row = json!({
            "id": self.row,
            "threadId": task.thread_id,
            "runId": task.run_id,
            "nodeId": task.id,
            "providerThreadId": task.provider_thread_id,
            "providerTurnId": self.owner.turn,
            "nativeItemRef": task.native_task_ref,
            "parentItemId": null,
            "ordinal": self.row_ordinal,
            "status": task.status,
            "title": task.title,
            "startedAt": task.started_at,
            "completedAt": task.completed_at,
            "updatedAt": task.updated_at,
            "type": "subagent",
            "subagentId": task.id,
            "origin": task.origin,
            "driver": task.driver,
            "providerInstanceId": task.provider_instance_id,
            "childThreadId": task.child_thread_id,
            "prompt": task.prompt,
        });
        if let Some(Some(progress)) = &task.progress {
            row["progress"] = json!(progress);
        }
        row["result"] = json!(task.result);
        step.item(row);
    }

    /// Its node in the thread of its owner.
    pub(super) fn node(&self, native: Value, status: &str, ended: Option<Timestamp>) -> Value {
        let owner = &self.owner;
        json!({
            "id": self.task.id,
            "threadId": owner.thread,
            "runId": owner.run,
            "parentNodeId": owner.parent_node,
            "rootNodeId": owner.root_node,
            "kind": "subagent",
            "status": status,
            "countsForRun": false,
            "providerThreadId": self.provider_thread.id,
            "providerTurnId": owner.turn,
            "nativeItemRef": native,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": self.task.started_at,
            "completedAt": ended,
        })
    }

    /// The root node of one of its turns.
    pub(super) fn root(
        &self,
        node: &NodeId,
        turn: Option<&ProviderTurnId>,
        status: &str,
        started: Timestamp,
        ended: Option<Timestamp>,
    ) -> Value {
        json!({
            "id": node,
            "threadId": self.thread.id,
            "runId": null,
            "parentNodeId": null,
            "rootNodeId": node,
            "kind": "root_turn",
            "status": status,
            "countsForRun": false,
            "providerThreadId": self.provider_thread.id,
            "providerTurnId": turn,
            "nativeItemRef": self.task.native_task_ref,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": started,
            "completedAt": ended,
        })
    }

    pub(super) fn show_thread(&self, status: &str, now: Timestamp, step: &mut Step) {
        let mut thread = self.provider_thread.clone();
        thread.updated_at = now;
        if let Ok(status) = record(json!(status)) {
            thread.status = status;
        }
        step.events.push(AdapterEvent::ThreadUpdated {
            thread: Box::new(thread),
            pending_background_work: None,
            session_scoped: false,
            retained_native_turn_ids: None,
        });
    }

    pub fn is_running(&self) -> bool {
        self.task.status == Status::Running
    }
}

/// The ids of a subagent by its native thread.
pub(super) fn ids_of(native: &str) -> (ThreadId, ProviderThreadId) {
    let driver = driver();
    (
        derive::subagent_thread(&driver, None, native, |_| false),
        derive::provider_thread(&driver, None, native),
    )
}

pub(super) fn make(
    owner: &Owner,
    parent: &Thread,
    spawned: &Spawned<'_>,
    selection: Option<Selection>,
    instance: &ProviderInstanceId,
    row_ordinal: i64,
    now: Timestamp,
) -> Result<Subagent, serde_json::Error> {
    let native = spawned.native_thread;
    let (child, provider_thread_id) = ids_of(native);
    let node = records::node_id(&spawned.item);
    let provider_thread: ProviderThread = record(json!({
        "id": provider_thread_id,
        "driver": DRIVER,
        "providerInstanceId": instance,
        "providerSessionId": owner.input.provider_thread.provider_session_id,
        "appThreadId": child,
        "ownerNodeId": null,
        "nativeThreadRef": records::native_ref(native),
        "nativeConversationHeadRef": null,
        "status": "idle",
        "firstRunOrdinal": null,
        "lastRunOrdinal": null,
        "handoffIds": [],
        "forkedFrom": {
            "providerThreadId": owner.provider_thread,
            "providerTurnId": owner.turn,
        },
        "createdAt": now,
        "updatedAt": now,
    }))?;
    let reported = selection.and_then(|selection| selection.on(instance));
    let model = match &reported {
        Some(reported) => Some(reported.model.as_str().to_owned()),
        None => spawned.model.map(str::to_owned),
    };
    let mut task = json!({
        "id": node,
        "threadId": owner.thread,
        "runId": owner.run,
        "parentNodeId": owner.parent_node,
        "origin": "provider_native",
        "createdBy": "agent",
        "driver": DRIVER,
        "providerInstanceId": instance,
        "providerThreadId": provider_thread_id,
        "childThreadId": child,
        "nativeTaskRef": records::native_ref(&spawned.item),
        "prompt": spawned.prompt,
        "title": spawned.title,
        "model": model,
        "status": "running",
        "result": null,
        "startedAt": now,
        "completedAt": null,
        "updatedAt": now,
    });
    if let Some(reported) = &reported {
        task["modelSelection"] = json!(reported);
    }
    // Its effort can differ from the parent's. Until Codex says it, none is
    // shown.
    let shown = reported.unwrap_or_else(|| {
        let mut own = owner.input.model_selection.clone();
        if let Some(Ok(model)) = model.map(TryInto::try_into) {
            own.model = model;
        }
        let options = own.options.map(|options| options.0).unwrap_or_default();
        let options = options.into_iter();
        let options = options.filter(|option| option.id.as_str() != "reasoningEffort");
        own.options = Some(talia_contracts::ProviderOptionSelections(options.collect()));
        own
    });
    let title = subagent_thread_title(
        parent.title.as_str(),
        spawned.title,
        spawned.prompt,
        spawned.number,
    );
    Ok(Subagent {
        thread: child_thread(
            parent,
            &child,
            &node,
            &provider_thread_id,
            &title,
            &shown,
            now,
        )?,
        provider_thread,
        root_node: records::node_id(&format!("{}:thread-root", spawned.item)),
        turns: HashSet::new(),
        ordinal: spawned.resumed.unwrap_or(0),
        row: records::item_id(&spawned.item),
        row_ordinal,
        task: record(task)?,
        owner: owner.clone(),
    })
}
