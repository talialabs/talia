//! The subagents an agent starts: the records beside the turn that started them
//! (`emitSubagent`, and what `finalizeTurn` does with them).

use std::collections::HashSet;

use serde_json::{Value, json};
use talia_model::*;

use super::emit::Emit;
use super::turn::{Ending, Turn};
use crate::flavor::{SubagentReport, SubagentStatus};
use crate::model::CallStatus;

/// A subagent of the running turn.
#[derive(Debug, Clone)]
pub(crate) struct Subagent {
    /// What is known of it: the prompt and title it started with, the rest as
    /// last said.
    report: SubagentReport,
    thread: ThreadId,
    ordinal: i64,
    provider_thread: Option<ProviderThreadId>,
    started: Timestamp,
}

/// `acpSubagentStatusIsTerminal`
fn is_over(status: SubagentStatus) -> bool {
    !matches!(
        status,
        SubagentStatus::Pending | SubagentStatus::Running | SubagentStatus::Waiting
    )
}

impl Turn {
    /// Takes in what a tool call says about a subagent.
    pub fn subagent(&mut self, emit: &mut Emit<'_>, mut report: SubagentReport) {
        // Some agents answer Stop by failing what was running.
        if self.interrupted && report.status == SubagentStatus::Failed {
            report.status = SubagentStatus::Interrupted;
        }
        report.model = report
            .model
            .map(|model| talia_prims::js::trim(&model).to_owned())
            .filter(|model| !model.is_empty());
        let known = self.subagents.get(&report.task).or_else(|| {
            let session = report.session.as_ref()?;
            let mut all = self.subagents.values();
            all.find(|known| known.report.session.as_ref() == Some(session))
        });
        let (mut subagent, is_new) = match known.cloned() {
            Some(mut known) => {
                let over = is_over(report.status);
                if is_over(known.report.status) && (!over || known.report.status == report.status) {
                    return;
                }
                known.report.status = report.status;
                known.report.model = report.model.or(known.report.model);
                known.report.result = report.result.or(known.report.result);
                (known, false)
            }
            None => {
                if report.prompt.is_empty() && report.title.is_none() {
                    return;
                }
                self.close_texts_for_tool(emit);
                let native = format!("{}:task:{}", self.session, report.task);
                let thread = derive::subagent_thread(
                    &emit.names.driver,
                    Some(&emit.names.instance),
                    &native,
                    |_| false,
                );
                let mut first = report.clone();
                first.session = None;
                let subagent = Subagent {
                    report: first,
                    thread,
                    ordinal: self.ordinal(&report.task),
                    provider_thread: None,
                    started: emit.now,
                };
                (subagent, true)
            }
        };
        if is_new {
            let number = self.subagents.len() + 1;
            self.open_subagent_thread(emit, &subagent, number);
        }
        if subagent.report.session.is_none()
            && let Some(session) = report.session
        {
            subagent.provider_thread = Some(self.subagent_session(emit, &subagent, &session));
            subagent.report.session = Some(session);
        }
        self.subagent_records(emit, &subagent);
        self.subagents
            .insert(subagent.report.task.clone(), subagent);
    }

    /// The thread the subagent's words are read in, with the task it was given.
    fn open_subagent_thread(&mut self, emit: &mut Emit<'_>, subagent: &Subagent, number: usize) {
        let report = &subagent.report;
        let parent = &self.input.app_thread;
        let now = emit.now;
        let title = talia_rules::subagent_thread_title(
            parent.title.as_str(),
            report.title.as_deref(),
            &report.prompt,
            number as u64,
        );
        let mut selection = self.input.model_selection.clone();
        if let Some(Ok(model)) = report.model.as_deref().map(str::parse) {
            selection.model = model;
        }
        let node = emit.names.node(&report.task);
        match child_thread(
            parent,
            subagent.thread.clone(),
            node,
            &title,
            selection,
            now,
        ) {
            Some(thread) => emit
                .out
                .push(talia_provider::AdapterEvent::AppThreadCreated {
                    thread: Box::new(thread),
                    create_only: false,
                }),
            None => tracing::error!("a subagent's thread has no title"),
        }
        let native = format!("{}:prompt", report.task);
        let id = emit.names.message(&native);
        let root = emit.names.node(&format!("{}:child-root", report.task));
        let sender = &self.input.thread_id;
        emit.message(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": id,
            "threadId": subagent.thread,
            "runId": null,
            "nodeId": root,
            "role": "user",
            "senderThreadId": sender,
            "text": report.prompt,
            "attachments": [],
            "streaming": false,
            "createdAt": now,
            "updatedAt": now,
        }));
        emit.item(json!({
            "id": emit.names.item(&native),
            "threadId": subagent.thread,
            "runId": null,
            "nodeId": root,
            "providerThreadId": null,
            "providerTurnId": null,
            "nativeItemRef": emit.names.native(&native, "weak"),
            "parentItemId": null,
            "ordinal": 100,
            "status": "completed",
            "title": null,
            "startedAt": now,
            "completedAt": now,
            "updatedAt": now,
            "messageId": id,
            "text": report.prompt,
            "createdBy": "agent",
            "creationSource": "provider",
            "type": "user_message",
            "senderThreadId": sender,
            "inputIntent": "turn_start",
            "attachments": [],
        }));
    }

    /// The record of the session the subagent runs in (`makeProviderThread`).
    fn subagent_session(
        &self,
        emit: &mut Emit<'_>,
        subagent: &Subagent,
        session: &str,
    ) -> ProviderThreadId {
        let names = emit.names;
        let id = derive::provider_thread(&names.driver, Some(&names.instance), session);
        let thread = super::emit::record::<ProviderThread>(
            &names.driver,
            json!({
                "id": id,
                "driver": names.driver,
                "providerInstanceId": names.instance,
                "providerSessionId": self.input.provider_thread.provider_session_id,
                "appThreadId": subagent.thread,
                "ownerNodeId": null,
                "nativeThreadRef": names.native(session, "strong"),
                "nativeConversationHeadRef": null,
                "status": "idle",
                "firstRunOrdinal": null,
                "lastRunOrdinal": null,
                "handoffIds": [],
                "forkedFrom": {
                    "providerThreadId": self.input.provider_thread.id,
                    "providerTurnId": self.id,
                },
                "contextUsage": null,
                "nativeMetadata": names.scoped.then(|| json!({"itemIdentityVersion": 2})),
                "createdAt": emit.now,
                "updatedAt": emit.now,
            }),
        );
        match thread {
            Ok(thread) => emit.thread(thread, false),
            Err(error) => tracing::error!(%error, "dropped the session of a subagent"),
        }
        id
    }

    /// The subagent as it now is: in the turn, and in its own thread.
    fn subagent_records(&self, emit: &mut Emit<'_>, subagent: &Subagent) {
        let report = &subagent.report;
        let status = report.status;
        let now = emit.now;
        let completed = is_over(status).then_some(now);
        let node = emit.names.node(&report.task);
        let native = emit.names.native(&report.task, "strong");
        let turn = &self.input;
        let selection = &turn.model_selection;
        let driver = &emit.names.driver;
        let task = json!({
            "id": node,
            "threadId": turn.thread_id,
            "runId": turn.run_id,
            "parentNodeId": turn.root_node_id,
            "origin": "provider_native",
            "createdBy": "agent",
            "driver": driver,
            "providerInstanceId": selection.instance_id,
            "providerThreadId": subagent.provider_thread,
            "childThreadId": subagent.thread,
            "nativeTaskRef": native,
            "prompt": report.prompt,
            "title": report.title,
            "result": report.result,
            "startedAt": subagent.started,
            "model": report.model,
            "status": status,
            "completedAt": completed,
            "updatedAt": now,
        });
        let in_turn = json!({
            "id": node,
            "threadId": turn.thread_id,
            "runId": turn.run_id,
            "parentNodeId": turn.root_node_id,
            "rootNodeId": turn.root_node_id,
            "kind": "subagent",
            "status": status,
            "countsForRun": false,
            "providerThreadId": turn.provider_thread.id,
            "providerTurnId": self.id,
            "nativeItemRef": native,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": subagent.started,
            "completedAt": completed,
        });
        let root = emit.names.node(&format!("{}:child-root", report.task));
        let own: Value = json!({
            "id": root,
            "threadId": subagent.thread,
            "runId": null,
            "parentNodeId": null,
            "rootNodeId": root,
            "kind": "root_turn",
            "status": status,
            "countsForRun": false,
            "providerThreadId": subagent.provider_thread,
            "providerTurnId": null,
            "nativeItemRef": native,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": subagent.started,
            "completedAt": completed,
        });
        let item = json!({
            "id": emit.names.item(&report.task),
            "threadId": turn.thread_id,
            "runId": turn.run_id,
            "nodeId": node,
            "providerThreadId": turn.provider_thread.id,
            "providerTurnId": self.id,
            "nativeItemRef": native,
            "parentItemId": null,
            "ordinal": subagent.ordinal,
            "status": status,
            "title": report.title,
            "startedAt": subagent.started,
            "completedAt": completed,
            "updatedAt": now,
            "type": "subagent",
            "subagentId": node,
            "origin": "provider_native",
            "driver": driver,
            "providerInstanceId": selection.instance_id,
            "childThreadId": subagent.thread,
            "prompt": report.prompt,
            "result": report.result,
        });
        emit.node(in_turn);
        emit.subagent(task);
        emit.node(own);
        emit.item(item);
    }

    /// Nothing is left to say that a subagent is working once the turn that
    /// started it is over (`subagentsIdleOnTurnCompletion`).
    pub fn settle_subagents(&mut self, emit: &mut Emit<'_>, ending: Ending) {
        let status = match ending {
            Ending::Completed => SubagentStatus::Idle,
            Ending::Interrupted => SubagentStatus::Interrupted,
            Ending::Cancelled => SubagentStatus::Cancelled,
            Ending::Failed => SubagentStatus::Failed,
        };
        let working = [SubagentStatus::Pending, SubagentStatus::Running];
        self.restate(emit, status, |_, known| working.contains(&known));
    }

    /// A reply is over: a subagent whose launch is over too is idle
    /// (`canIdleOutlivingSubagent`). Upstream leaves those running that `agy`'s
    /// files still show at work; talia does not read them for this yet.
    pub fn idle_subagents(&mut self, emit: &mut Emit<'_>) {
        let launching: HashSet<String> = self
            .tools
            .values()
            .filter(|call| !call.status.is_some_and(CallStatus::is_terminal))
            .map(|call| call.id.clone())
            .collect();
        self.restate(emit, SubagentStatus::Idle, |task, known| {
            known == SubagentStatus::Running && !launching.contains(task)
        });
    }

    /// Gives the subagents that `which` picks a state of its own word.
    fn restate(
        &mut self,
        emit: &mut Emit<'_>,
        status: SubagentStatus,
        which: impl Fn(&str, SubagentStatus) -> bool,
    ) {
        let picked = self
            .subagents
            .iter()
            .filter(|(task, subagent)| which(task, subagent.report.status));
        let reports: Vec<SubagentReport> = picked
            .map(|(_, subagent)| SubagentReport {
                status,
                result: None,
                ..subagent.report.clone()
            })
            .collect();
        for report in reports {
            self.subagent(emit, report);
        }
    }
}

/// `makeSubagentChildThread`.
fn child_thread(
    parent: &Thread,
    id: ThreadId,
    node: NodeId,
    title: &str,
    selection: ModelSelection,
    now: Timestamp,
) -> Option<Thread> {
    use talia_contracts::OrchestrationV2Actor as Actor;
    use talia_contracts::OrchestrationV2AppThreadForkedFrom as ForkedFrom;
    use talia_contracts::OrchestrationV2AppThreadForkedFromNode as ForkedFromNode;
    use talia_contracts::OrchestrationV2AppThreadLineage as Lineage;
    use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
    use talia_contracts::OrchestrationV2CreationSource as Source;

    Some(Thread {
        created_by: Actor::Agent,
        creation_source: Source::Provider,
        id,
        title: title.parse().ok()?,
        title_regeneration: Some(None),
        title_renamed: Some(Some(false)),
        linked_pull_request: Some(None),
        pull_requests: Some(Some(Vec::new())),
        issues: Some(Some(Vec::new())),
        history_origin: Some(None),
        provider_instance_id: selection.instance_id.clone(),
        model_selection: selection,
        active_provider_thread_id: None,
        delegated_from: None,
        handoff: None,
        group: None,
        lineage: Lineage {
            parent_thread_id: Some(parent.id.clone()),
            relationship_to_parent: Some(Relationship::Subagent),
            root_thread_id: parent.lineage.root_thread_id.clone(),
            side_chat: None,
            side_chat_context_thread_id: None,
            workflow_step: None,
        },
        forked_from: Some(ForkedFrom::Node(ForkedFromNode {
            r#type: Default::default(),
            node_id: node,
        })),
        created_at: now,
        updated_at: now,
        archived_at: None,
        settled_override: None,
        settled_at: None,
        snoozed_until: Some(None),
        snoozed_at: Some(None),
        pinned_at: Some(None),
        pin_order_key: Some(None),
        auto_settle_disabled_at: Some(None),
        guest_share: Some(None),
        last_visited_at: None,
        deleted_at: None,
        ..parent.clone()
    })
}
