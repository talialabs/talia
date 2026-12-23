//! Muse's subagents and the agents of its workflows (`publishNativeSubagent`,
//! `publishWorkflowAgents`).

use serde_json::{Value, json};
use talia_model::*;
use talia_provider::AdapterEvent;
use talia_rules::subagent_thread_title;

use super::items::{Base, task_id};
use super::{Child, State, Turn};
use crate::protocol::Item;

fn settled(status: &str) -> bool {
    status != "running" && status != "pending"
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

impl State {
    fn child_identity(&self, child: &Child, native: &str) -> String {
        format!("{}:child:{}:{native}", self.instance, child.session)
    }

    fn child_root(&mut self, item: &str, status: &str, time: Timestamp) {
        let Some(child) = self.children.get_mut(item) else {
            return;
        };
        status.clone_into(&mut child.status);
        let node = json!({
            "id": child.root_node,
            "threadId": child.thread,
            "runId": null,
            "parentNodeId": null,
            "rootNodeId": child.root_node,
            "kind": "root_turn",
            "status": status,
            "countsForRun": false,
            "providerThreadId": null,
            "providerTurnId": null,
            "nativeItemRef": {
                "driver": self.driver, "nativeId": child.session, "strength": "strong",
            },
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": child.app_thread.created_at,
            "completedAt": settled(status).then_some(time),
        });
        self.node(node);
    }

    /// The task, or the result, as a message of the child's thread.
    fn child_message(&self, item: &str, from_user: bool, text: &str, time: Timestamp) {
        let Some(child) = self.children.get(item) else {
            return;
        };
        let suffix = if from_user { "prompt" } else { "result" };
        let identity = self.child_identity(child, suffix);
        let message = derive::message_from_provider_item(&self.driver, &identity);
        let mut record = json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": message,
            "threadId": child.thread,
            "runId": null,
            "nodeId": child.root_node,
            "role": if from_user { "user" } else { "assistant" },
            "text": text,
            "attachments": [],
            "streaming": false,
            "createdAt": time,
            "updatedAt": time,
        });
        let mut row = json!({
            "id": derive::turn_item_from_provider_item(&self.driver, &identity),
            "threadId": child.thread,
            "runId": null,
            "nodeId": child.root_node,
            "providerThreadId": null,
            "providerTurnId": null,
            "nativeItemRef": self.native_ref(&child.session),
            "parentItemId": null,
            "ordinal": if from_user { 1 } else { 2 },
            "status": "completed",
            "title": null,
            "startedAt": time,
            "completedAt": time,
            "updatedAt": time,
            "messageId": message,
            "text": text,
        });
        if from_user {
            record["senderThreadId"] = json!(child.parent);
            row["createdBy"] = "agent".into();
            row["creationSource"] = "provider".into();
            row["type"] = "user_message".into();
            row["senderThreadId"] = json!(child.parent);
            row["inputIntent"] = "turn_start".into();
            row["attachments"] = json!([]);
        } else {
            row["type"] = "assistant_message".into();
            row["streaming"] = false.into();
        }
        self.message(record);
        self.item(row);
    }

    /// Makes the child's thread once Muse names its session.
    #[allow(clippy::too_many_arguments)]
    fn ensure_child(
        &mut self,
        turn: &Turn,
        item: &Item,
        parent_node: &NodeId,
        title: &str,
        prompt: &str,
        status: &str,
        time: Timestamp,
    ) {
        if self.children.contains_key(&item.item_id) {
            return;
        }
        let Some(session) = item.child_session_id.as_deref().filter(|it| !it.is_empty()) else {
            return;
        };
        let thread =
            derive::subagent_thread(&self.driver, Some(&self.instance), session, |_| false);
        let Some(app_thread) = child_thread(
            &turn.app_thread,
            thread.clone(),
            parent_node.clone(),
            title,
            turn.selection.clone(),
            time,
        ) else {
            return;
        };
        let root_node = derive::node_from_provider_item(
            &self.driver,
            &format!("{}:child:{session}:thread-root", self.instance),
        );
        self.emit(AdapterEvent::AppThreadCreated {
            thread: Box::new(app_thread.clone()),
            create_only: false,
        });
        self.children.insert(
            item.item_id.clone(),
            Child {
                session: session.to_owned(),
                thread,
                app_thread: Box::new(app_thread),
                root_node,
                parent: turn.thread.clone(),
                status: status.to_owned(),
                result: None,
            },
        );
        self.child_root(&item.item_id, status, time);
        if !prompt.is_empty() {
            self.child_message(&item.item_id, true, prompt, time);
        }
    }

    pub(super) fn publish_subagent(
        &mut self,
        turn: &mut Turn,
        item: &Item,
        base: Base,
        status: &str,
        time: Timestamp,
    ) {
        let prompt = item
            .objective
            .clone()
            .or_else(|| item.fallback_text.clone())
            .unwrap_or_default();
        let done = settled(status);
        let key = format!("subagent:{}", item.item_id);
        if done {
            self.ended.entry(key.clone()).or_insert(time);
        } else {
            self.ended.remove(&key);
        }
        let completed = done.then(|| *self.ended.get(&key).unwrap_or(&time));
        if !self.titles.contains_key(&key) {
            let title = subagent_thread_title(
                turn.app_thread.title.as_ref(),
                item.role.as_deref(),
                &prompt,
                self.children.len() as u64 + 1,
            );
            self.titles.insert(key.clone(), title);
        }
        let title = self.titles.get(&key).cloned().unwrap_or_default();
        self.ensure_child(turn, item, &base.node, &title, &prompt, status, time);
        let result = item
            .result
            .as_ref()
            .map(|it| it.text.clone().unwrap_or_else(|| it.summary.clone()))
            .or_else(|| {
                (status == "failed")
                    .then(|| item.failure_reason.clone())
                    .flatten()
            });
        let task = self.native_ref(&task_id(item));
        let child = self
            .children
            .get(&item.item_id)
            .map(|child| child.thread.clone());
        self.subagent(json!({
            "id": base.node,
            "threadId": turn.thread,
            "runId": turn.run,
            "parentNodeId": turn.root_node,
            "origin": "provider_native",
            "createdBy": "agent",
            "driver": self.driver,
            "providerInstanceId": self.instance,
            "providerThreadId": turn.provider_thread,
            "childThreadId": child,
            "nativeTaskRef": task,
            "prompt": prompt,
            "title": title,
            "model": null,
            "status": status,
            "result": result,
            "startedAt": base.started,
            "completedAt": completed,
            "updatedAt": time,
        }));
        self.node(json!({
            "id": base.node,
            "threadId": turn.thread,
            "runId": turn.run,
            "parentNodeId": turn.root_node,
            "rootNodeId": turn.root_node,
            "kind": "subagent",
            "status": status,
            "countsForRun": false,
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": task,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": base.started,
            "completedAt": completed,
        }));
        let mut fields = base.fields;
        for (name, value) in [
            ("nativeItemRef", task),
            ("type", "subagent".into()),
            ("status", status.into()),
            ("title", title.into()),
            ("completedAt", json!(completed)),
            ("subagentId", json!(base.node)),
            ("origin", "provider_native".into()),
            ("driver", json!(self.driver)),
            ("providerInstanceId", json!(self.instance)),
            ("childThreadId", json!(child)),
            ("prompt", prompt.into()),
            ("result", json!(result)),
        ] {
            fields.insert(name.to_owned(), value);
        }
        self.item(Value::Object(fields));
        let Some(known) = self.children.get(&item.item_id) else {
            return;
        };
        if known.status != status {
            self.child_root(&item.item_id, status, time);
        }
        let new = result.filter(|it| done && !talia_prims::js::trim(it).is_empty());
        if let Some(new) = new
            && let Some(known) = self.children.get_mut(&item.item_id)
            && known.result.as_deref() != Some(new.as_str())
        {
            known.result = Some(new.clone());
            self.child_message(&item.item_id, false, &new, time);
        }
    }

    fn subagent(&self, value: Value) {
        if let Some(subagent) = self.read(value) {
            self.emit(AdapterEvent::SubagentUpdated {
                subagent,
                session_scoped: false,
            });
        }
    }

    pub(super) fn publish_workflow_agents(
        &mut self,
        turn: &mut Turn,
        item: &Item,
        workflow: &Base,
        workflow_status: &str,
    ) {
        // Later attempts of a child replace earlier ones, in the first's place.
        let mut latest = indexmap::IndexMap::new();
        for child in item.children.iter().flatten() {
            latest.insert(child.child_id.as_str(), child);
        }
        for (index, child) in latest.values().enumerate() {
            let time = self.now();
            let native = format!("{}:agent:{}", item.item_id, child.child_id);
            let base = self.base(turn, &native, time);
            // A failed attempt has a `failureKind`, even when its terminal says
            // completed.
            let status = match child.terminal.as_deref() {
                Some("completed") if child.failure_kind.is_none() => "completed",
                Some("cancelled") => "cancelled",
                Some(_) => "failed",
                None if workflow_status != "running" => workflow_status,
                None if child.status == "scheduled" => "pending",
                None => "running",
            };
            let done = settled(status);
            // Children are sent again with every change; each keeps its first end.
            let key = format!("{}:{}:{}", item.item_id, child.child_id, child.attempt);
            if done {
                self.ended.entry(key.clone()).or_insert(time);
            }
            // Later revisions drop the label; the last one seen is kept.
            if let Some(label) = &child.label
                && !talia_prims::js::trim(label).is_empty()
            {
                self.titles
                    .insert(key.clone(), talia_prims::js::trim(label).to_owned());
            }
            let title = self
                .titles
                .get(&key)
                .cloned()
                .unwrap_or_else(|| format!("Agent {}", index + 1));
            let result = child
                .failure_reason
                .clone()
                .or_else(|| child.failure_kind.clone());
            let completed = done.then(|| *self.ended.get(&key).unwrap_or(&time));
            let task = self.native_ref(&child.child_id);
            self.subagent(json!({
                "id": base.node,
                "threadId": turn.thread,
                "runId": turn.run,
                "parentNodeId": workflow.node,
                "origin": "provider_native",
                "createdBy": "agent",
                "driver": self.driver,
                "providerInstanceId": self.instance,
                "providerThreadId": turn.provider_thread,
                "childThreadId": null,
                "nativeTaskRef": task,
                "prompt": title,
                "title": title,
                "model": null,
                "status": status,
                "result": result,
                "startedAt": base.started,
                "completedAt": completed,
                "updatedAt": time,
            }));
            self.node(json!({
                "id": base.node,
                "threadId": turn.thread,
                "runId": turn.run,
                "parentNodeId": workflow.node,
                "rootNodeId": turn.root_node,
                "kind": "subagent",
                "status": status,
                "countsForRun": false,
                "providerThreadId": turn.provider_thread,
                "providerTurnId": turn.id,
                "nativeItemRef": task,
                "runtimeRequestId": null,
                "checkpointScopeId": null,
                "startedAt": base.started,
                "completedAt": completed,
            }));
            let mut fields = base.fields;
            for (name, value) in [
                ("nativeItemRef", task),
                ("parentItemId", json!(workflow.id)),
                ("type", "subagent".into()),
                ("status", status.into()),
                ("title", title.clone().into()),
                ("completedAt", json!(completed)),
                ("subagentId", json!(base.node)),
                ("origin", "provider_native".into()),
                ("driver", json!(self.driver)),
                ("providerInstanceId", json!(self.instance)),
                ("childThreadId", Value::Null),
                ("prompt", title.into()),
                ("result", json!(result)),
            ] {
                fields.insert(name.to_owned(), value);
            }
            self.item(Value::Object(fields));
        }
    }
}
