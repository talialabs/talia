//! The subagents of OpenCode's `task` tool. Each is a session of its own, shown
//! as a thread below the one whose turn called it (`emitSubagent`,
//! `createChildTurn` and what settles a background one, `adapter.ts`).

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_model::*;
use talia_provider::AdapterEvent;
use talia_rules::subagent_thread_title;

use super::records::{self, time};
use super::{NativeThread, Out, State, Turn, record};

/// The turn a call was made in, as far as its subagent needs it: the subagent
/// can go on after it.
#[derive(Clone)]
struct CallTurn {
    thread: ThreadId,
    run: Option<RunId>,
    root_node: NodeId,
    turn: ProviderTurnId,
    provider_thread: ProviderThreadId,
    /// The place of the call's row in the turn.
    ordinal: u64,
}

/// One `task` call, by the id of its part.
#[derive(Clone)]
pub(crate) struct Subagent {
    pub node: NodeId,
    /// The session of OpenCode the call was made in.
    pub owner: String,
    /// The call that had made that session a subagent's, as it stood then.
    owner_call: Option<String>,
    call: CallTurn,
    prompt: String,
    title: Option<String>,
    started: Timestamp,
    child: Option<String>,
    child_thread: Option<ThreadId>,
    child_provider_thread: Option<ProviderThreadId>,
    model: Option<String>,
    result: Option<String>,
    /// The part of a background call that has returned while its session
    /// still works.
    launch: Option<Value>,
}

/// What a thread on a subagent's session has besides.
#[derive(Clone)]
pub(crate) struct ChildThread {
    /// The call that started it.
    pub call: String,
    pub thread: Thread,
    /// The place of its next turn; `None` for one from before talia started,
    /// whose turns have to be counted.
    pub next_turn: Option<i64>,
    policy: talia_provider::RuntimePolicy,
    feedback: String,
    run_ordinal: i64,
}

/// The session a `task` call names (`taskSessionId`).
pub(super) fn session_of_call(part: &Value) -> Option<&str> {
    let state = &part["state"];
    if !matches!(
        state["status"].as_str(),
        Some("running" | "completed" | "error")
    ) {
        return None;
    }
    let metadata = &state["metadata"];
    let id = metadata["sessionId"]
        .as_str()
        .or_else(|| metadata["sessionID"].as_str());
    id.filter(|id| !id.is_empty())
}

/// The model a call's subagent runs on (`toolModel`).
fn model_of_call(part: &Value) -> Option<String> {
    let model = &part["state"]["metadata"]["model"];
    let of = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| model[*key].as_str())
            .filter(|it| !it.is_empty())
    };
    let provider = of(&["providerID", "providerId"])?;
    let model = of(&["modelID", "modelId", "id"])?;
    Some(format!("{provider}/{model}"))
}

/// The way up from `session`, which `call` made a subagent's: the session at
/// the top, and the node of the subagent directly below it (`topLevelRequestOwner`).
///
/// Above the first call it follows what each asking session was when it made
/// its call, not what it is now: a subagent's own subagent can go on with the
/// session above it (`task_id`), and the two would point at each other.
fn climb<'a>(
    calls: &'a IndexMap<String, Subagent>,
    mut session: &'a str,
    mut call: Option<&'a str>,
) -> (&'a str, Option<&'a NodeId>) {
    let mut below = None;
    // No way up is longer than there are calls.
    for _ in 0..calls.len() {
        let Some(subagent) = call.and_then(|call| calls.get(call)) else {
            break;
        };
        if subagent.owner == session {
            break;
        }
        below = Some(&subagent.node);
        session = &subagent.owner;
        call = subagent.owner_call.as_deref();
    }
    (session, below)
}

impl State {
    /// The thread a person answers for when the session `native` asks: the one
    /// at the top, and the node of the subagent directly below it.
    pub(super) fn top_of(&self, native: &str) -> (String, Option<NodeId>) {
        let thread = self.threads.get(native);
        let call = thread.and_then(|it| Some(it.child.as_ref()?.call.as_str()));
        let (top, below) = climb(&self.subagents, native, call);
        (top.to_owned(), below.cloned())
    }

    /// A `task` part (`emitSubagent`). `outcome` is how the session of a
    /// background call ended.
    pub(super) fn subagent_part(
        &mut self,
        native: &str,
        part: &Value,
        outcome: Option<&str>,
        out: &mut Out,
    ) {
        let Some(id) = part["id"].as_str() else {
            return;
        };
        let now = out.now;
        let driver = out.driver().clone();
        let state = &part["state"];
        let input = &state["input"];
        let prompt = input["prompt"].as_str().unwrap_or_default();
        let title = records::tool_title(part)
            .or_else(|| input["description"].as_str())
            .map(str::to_owned);
        let owner = self.threads.get(native);
        let owner_call = owner.and_then(|it| Some(it.child.as_ref()?.call.clone()));
        if let Some(turn) = self.threads.get_mut(native).and_then(|it| it.turn.as_mut()) {
            turn.usage.subagents = true;
            if !self.subagents.contains_key(id) {
                let started = match state["status"].as_str() {
                    Some("pending") => now,
                    _ => time(&state["time"]["start"], now),
                };
                let subagent = Subagent {
                    node: derive::node_from_provider_item(&driver, id),
                    owner: native.to_owned(),
                    owner_call,
                    call: CallTurn {
                        thread: turn.thread.clone(),
                        run: turn.run.clone(),
                        root_node: turn.root_node.clone(),
                        turn: turn.id.clone(),
                        provider_thread: turn.provider_thread.clone(),
                        ordinal: turn.ordinal(id),
                    },
                    prompt: prompt.to_owned(),
                    title: title.clone(),
                    started,
                    child: None,
                    child_thread: None,
                    child_provider_thread: None,
                    model: None,
                    result: None,
                    launch: None,
                };
                self.subagents.insert(id.to_owned(), subagent);
            }
        }
        // A call of a turn that is over still speaks of a background subagent.
        let Some(known) = self.subagents.get_mut(id) else {
            return;
        };
        if let Some(model) = model_of_call(part) {
            known.model = Some(model);
        }
        if known.child.is_none()
            && let Some(child) = session_of_call(part)
        {
            let child = child.to_owned();
            self.open_child(native, id, &child, input["task_id"] == child.as_str(), out);
        }
        let Some(known) = self.subagents.get_mut(id) else {
            return;
        };
        let ran = state["status"] == "completed";
        if ran && let Some(output) = state["output"].as_str() {
            known.result = Some(output.to_owned());
        }
        let shown = records::tool_status(part);
        let working = known
            .child
            .as_ref()
            .is_some_and(|child| self.busy.contains(child) || self.unstarted.contains(child));
        known.launch = (outcome.is_none() && shown == "completed" && working).then(|| part.clone());
        let status = match (&known.launch, outcome) {
            (Some(_), _) => "running",
            (None, Some(outcome)) => outcome,
            (None, None) => shown,
        };
        let completed = match (&known.launch, outcome) {
            (Some(_), _) => None,
            (None, Some(_)) => Some(now),
            (None, None) => matches!(state["status"].as_str(), Some("completed" | "error"))
                .then(|| time(&state["time"]["end"], now)),
        };
        let known = known.clone();
        known.emit(id, status, completed, &self.session, out);
    }

    /// The thread of a subagent's session, made when a call first names it.
    fn open_child(&mut self, owner: &str, call: &str, child: &str, resumed: bool, out: &mut Out) {
        let driver = out.driver().clone();
        let now = out.now;
        let Some(subagent) = self.subagents.get(call) else {
            return;
        };
        let thread_id = derive::subagent_thread(&driver, None, child, |_| false);
        let provider_thread_id = derive::provider_thread(&driver, None, child);
        // The turn of the call gives what the subagent works with.
        let Some(turn) = self.threads.get(owner).and_then(|it| it.turn.as_ref()) else {
            return;
        };
        let instance = &self.session.provider_instance_id;
        let model = subagent.model.clone();
        let model = model.unwrap_or_else(|| turn.selection.model.to_string());
        let title = subagent_thread_title(
            turn.app_thread.title.as_str(),
            subagent.title.as_deref(),
            &subagent.prompt,
            subagent.call.ordinal,
        );
        let selection = json!({"instanceId": instance, "model": model});
        let app_thread = child_thread(
            &turn.app_thread,
            &thread_id,
            &subagent.node,
            &provider_thread_id,
            &title,
            selection,
            now,
        );
        let provider_thread = record::<ProviderThread>(
            &driver,
            json!({
                "id": provider_thread_id,
                "driver": driver,
                "providerInstanceId": instance,
                "providerSessionId": self.session.id,
                "appThreadId": thread_id,
                "ownerNodeId": subagent.node,
                "nativeThreadRef": out.native_ref(child, "strong"),
                "nativeConversationHeadRef": null,
                "status": "active",
                "firstRunOrdinal": null,
                "lastRunOrdinal": null,
                "handoffIds": [],
                "forkedFrom": null,
                "createdAt": now,
                "updatedAt": now,
            }),
        );
        let (app_thread, provider_thread) = match (app_thread, provider_thread) {
            (Ok(app_thread), Ok(provider_thread)) => (app_thread, provider_thread),
            (Err(error), _) => {
                tracing::error!(%error, "dropped a subagent of OpenCode");
                return;
            }
            (_, Err(error)) => {
                tracing::error!(%error, "dropped a subagent of OpenCode");
                return;
            }
        };
        let kept = ChildThread {
            call: call.to_owned(),
            thread: app_thread.clone(),
            next_turn: None,
            policy: turn.policy.clone(),
            feedback: turn.feedback.clone(),
            run_ordinal: turn.run_ordinal,
        };
        match self.threads.get_mut(child) {
            // A call with `task_id` goes on with a subagent of before, whose
            // turns already have their places.
            Some(known) if known.child.is_some() => {
                let next_turn = known.child.as_ref().and_then(|it| it.next_turn);
                known.record = provider_thread.clone();
                known.child = Some(ChildThread { next_turn, ..kept });
            }
            _ => {
                let kept = ChildThread {
                    next_turn: (!resumed).then_some(1),
                    ..kept
                };
                self.threads.insert(
                    child.to_owned(),
                    NativeThread::new(provider_thread.clone(), Vec::new(), Some(kept)),
                );
            }
        }
        if let Some(subagent) = self.subagents.get_mut(call) {
            subagent.child = Some(child.to_owned());
            subagent.child_thread = Some(thread_id);
            subagent.child_provider_thread = Some(provider_thread_id);
        }
        let root = self.owner_of(owner).unwrap_or_else(|| owner.to_owned());
        self.related.insert(child.to_owned(), root);
        out.push(AdapterEvent::AppThreadCreated {
            thread: Box::new(app_thread),
            create_only: false,
        });
        out.push(AdapterEvent::ThreadUpdated {
            thread: Box::new(provider_thread),
            pending_background_work: None,
            session_scoped: false,
            retained_native_turn_ids: None,
        });
    }

    /// A message of the user's side in a subagent's session that runs no turn
    /// starts one (`createChildTurn`).
    pub(super) fn child_turn(&mut self, native: &str, message: &Value, out: &mut Out) {
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        if thread.turn.is_some() {
            return;
        }
        let Some(child) = thread.child.as_mut() else {
            return;
        };
        let Some(message_id) = message["id"].as_str() else {
            return;
        };
        let driver = out.driver().clone();
        let ordinal = child.next_turn.unwrap_or(1);
        child.next_turn = Some(ordinal + 1);
        let started = time(&message["time"]["created"], out.now);
        let root_node =
            derive::node_from_provider_item(&driver, &format!("{native}:root:{message_id}"));
        let id = derive::provider_turn(&driver, message_id);
        let turn_record = json!({
            "id": id,
            "providerThreadId": thread.record.id,
            "nodeId": root_node,
            "runAttemptId": null,
            "nativeTurnRef": out.native_ref(message_id, "weak"),
            "ordinal": ordinal,
            "status": "running",
            "startedAt": started,
            "completedAt": null,
        });
        let Value::Object(turn_record) = turn_record else {
            return;
        };
        let mut turn = Turn::child(
            child.thread.clone(),
            root_node,
            thread.record.id.clone(),
            id,
            turn_record,
            started,
            child.run_ordinal,
            child.policy.clone(),
            child.feedback.clone(),
        );
        turn.native_user_message = Some(message_id.to_owned());
        turn.usage.prompts.insert(message_id.to_owned());
        let asked = out.native_ref(message_id, "weak");
        out.node(turn.root_turn(asked, "running", None));
        records::provider_turn(&turn, out, "running", None, false, None);
        thread.turn = Some(turn);
    }

    /// What a subagent was told, in its thread (`projectChildUserPart`).
    pub(super) fn child_prompt(turn: &mut Turn, part: &Value, out: &mut Out) {
        let (Some(message), Some(text)) = (part["messageID"].as_str(), part["text"].as_str())
        else {
            return;
        };
        let driver = out.driver().clone();
        let message_id = derive::message_from_provider_item(&driver, message);
        let item_id = derive::turn_item_from_provider_item(&driver, message);
        let now = out.now;
        out.message(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": message_id,
            "threadId": turn.thread,
            "runId": null,
            "nodeId": turn.root_node,
            "role": "user",
            "text": text,
            "attachments": [],
            "streaming": false,
            "createdAt": turn.started_at,
            "updatedAt": now,
        }));
        let ordinal = turn.ordinal(message);
        out.item(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": item_id,
            "threadId": turn.thread,
            "runId": null,
            "nodeId": turn.root_node,
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": out.native_ref(message, "strong"),
            "parentItemId": null,
            "ordinal": ordinal,
            "status": "completed",
            "title": null,
            "startedAt": turn.started_at,
            "completedAt": now,
            "updatedAt": now,
            "type": "user_message",
            "messageId": message_id,
            "inputIntent": "turn_start",
            "text": text,
            "attachments": [],
        }));
    }

    /// The session of a background subagent is over: its call is too
    /// (`settleLaunchedSubagents`).
    pub(super) fn settle_subagents(&mut self, child: &str, outcome: Option<&str>, out: &mut Out) {
        let ended = self.error_outcomes.remove(child);
        let last = self.threads.get(child).and_then(|it| it.last_status);
        let outcome = outcome
            .or(ended)
            .or(last.filter(|it| *it != "completed"))
            .unwrap_or("completed");
        let launched: Vec<(String, Value)> = self
            .subagents
            .values()
            .filter(|it| it.child.as_deref() == Some(child))
            .filter_map(|it| Some((it.owner.clone(), it.launch.clone()?)))
            .collect();
        for (owner, part) in launched {
            self.subagent_part(&owner, &part, Some(outcome), out);
        }
    }

    /// Stop of a thread ends the background calls below it: no idle says so
    /// for one that had not begun (`interruptLaunchedSubagents`).
    pub(super) fn interrupt_subagents(&mut self, root: &str, out: &mut Out) {
        let launched: Vec<(String, Value)> = self
            .subagents
            .values()
            .filter(|it| self.top_of(&it.owner).0 == root)
            .filter_map(|it| Some((it.owner.clone(), it.launch.clone()?)))
            .collect();
        for (owner, part) in launched {
            self.subagent_part(&owner, &part, Some("interrupted"), out);
        }
    }
}

impl Subagent {
    /// Its node and row in the thread of the call, and the subagent itself.
    fn emit(
        &self,
        id: &str,
        status: &str,
        completed: Option<Timestamp>,
        session: &ProviderSession,
        out: &mut Out,
    ) {
        let driver = out.driver().clone();
        let item = derive::turn_item_from_provider_item(&driver, id);
        let native = out.native_ref(id, "strong");
        let call = &self.call;
        let provider_thread = self.child_provider_thread.as_ref();
        out.node(json!({
            "id": self.node,
            "threadId": call.thread,
            "runId": call.run,
            "parentNodeId": call.root_node,
            "rootNodeId": call.root_node,
            "kind": "subagent",
            "status": status,
            "countsForRun": false,
            "providerThreadId": provider_thread.unwrap_or(&call.provider_thread),
            "providerTurnId": call.turn,
            "nativeItemRef": native,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": self.started,
            "completedAt": completed,
        }));
        let subagent = record::<talia_model::Subagent>(
            &driver,
            json!({
                "id": self.node,
                "threadId": call.thread,
                "runId": call.run,
                "parentNodeId": call.root_node,
                "origin": "provider_native",
                "createdBy": "agent",
                "driver": driver,
                "providerInstanceId": session.provider_instance_id,
                "providerThreadId": self.child_provider_thread,
                "childThreadId": self.child_thread,
                "nativeTaskRef": native,
                "prompt": self.prompt,
                "title": self.title,
                "model": self.model,
                "status": status,
                "result": self.result,
                "startedAt": self.started,
                "completedAt": completed,
                "updatedAt": out.now,
            }),
        );
        match subagent {
            Ok(subagent) => out.push(AdapterEvent::SubagentUpdated {
                subagent: Box::new(subagent),
                session_scoped: false,
            }),
            Err(error) => tracing::error!(%error, "dropped a subagent of OpenCode"),
        }
        out.item(json!({
            "id": item,
            "threadId": call.thread,
            "runId": call.run,
            "nodeId": self.node,
            "providerThreadId": call.provider_thread,
            "providerTurnId": call.turn,
            "nativeItemRef": native,
            "parentItemId": null,
            "ordinal": call.ordinal,
            "status": status,
            "title": self.title,
            "startedAt": self.started,
            "completedAt": completed,
            "updatedAt": out.now,
            "type": "subagent",
            "subagentId": self.node,
            "origin": "provider_native",
            "driver": driver,
            "providerInstanceId": session.provider_instance_id,
            "childThreadId": self.child_thread,
            "prompt": self.prompt,
            "result": self.result,
        }));
    }
}

/// `makeSubagentChildThread`, as the fields that differ from the parent's.
pub(crate) fn child_thread(
    parent: &Thread,
    id: &ThreadId,
    node: &NodeId,
    provider_thread: &ProviderThreadId,
    title: &str,
    selection: Value,
    now: Timestamp,
) -> Result<Thread, String> {
    let mut thread = talia_contracts::stored::as_written(|| serde_json::to_value(parent))
        .map_err(|error| error.to_string())?;
    let Some(fields) = thread.as_object_mut() else {
        return Err("a thread is not an object".to_owned());
    };
    // The remote parent delegated the parent thread, not its subagents.
    for key in ["delegatedFrom", "handoff", "group", "historyOrigin"] {
        fields.shift_remove(key);
    }
    let changed = json!({
        "createdBy": "agent",
        "creationSource": "provider",
        "id": id,
        "title": title,
        "titleRegeneration": null,
        "titleRenamed": false,
        "linkedPullRequest": null,
        "pullRequests": [],
        "issues": [],
        "providerInstanceId": selection["instanceId"],
        "modelSelection": selection,
        "activeProviderThreadId": provider_thread,
        "lineage": {
            "parentThreadId": parent.id,
            "relationshipToParent": "subagent",
            "rootThreadId": parent.lineage.root_thread_id,
        },
        "forkedFrom": {"type": "node", "nodeId": node},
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
    });
    if let Value::Object(changed) = changed {
        fields.extend(changed);
    }
    talia_contracts::stored::as_written(|| serde_json::from_value(thread))
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call of the session `owner`, which `owner_call` had made a subagent's.
    fn call(owner: &str, owner_call: Option<&str>, node: &str) -> Subagent {
        let text = |text: &str| text.to_owned();
        Subagent {
            node: NodeId::try_from(text(node)).unwrap(),
            owner: text(owner),
            owner_call: owner_call.map(text),
            call: CallTurn {
                thread: ThreadId::try_from(text("thread")).unwrap(),
                run: None,
                root_node: NodeId::try_from(text("root")).unwrap(),
                turn: ProviderTurnId::try_from(text("turn")).unwrap(),
                provider_thread: ProviderThreadId::try_from(text("provider")).unwrap(),
                ordinal: 1,
            },
            prompt: String::new(),
            title: None,
            started: Timestamp::from_epoch_millis(0).unwrap(),
            child: None,
            child_thread: None,
            child_provider_thread: None,
            model: None,
            result: None,
            launch: None,
        }
    }

    #[test]
    fn a_subagent_that_goes_on_with_the_one_above_it_still_leads_to_the_top() {
        // `root` made `first`, that made `second`, and that goes on with
        // `first`: the call that made `first` a subagent's is now `back`.
        let calls = IndexMap::from([
            ("one".to_owned(), call("root", None, "node-one")),
            ("two".to_owned(), call("first", Some("one"), "node-two")),
            ("back".to_owned(), call("second", Some("two"), "node-back")),
        ]);
        let (top, below) = climb(&calls, "first", Some("back"));
        assert_eq!(top, "root");
        assert_eq!(below.map(NodeId::as_str), Some("node-one"));
    }
}
