//! The subagents of OpenCode's `subagent` tool. Each is a session of its own,
//! shown as a thread below the one whose turn called it (`startCall`,
//! `attachChild`, `settleCall`, `startChildTurn` and `emitSubagent` of
//! `v2/adapter.ts`). One that runs in the background is over with its report.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_model::*;
use talia_prims::js;
use talia_provider::AdapterEvent;
use talia_rules::subagent_thread_title;

use super::place::Place;
use super::turn::Since;
use super::with_model;
use super::{End, Shared, State, Thread, Turn};
use crate::session::{Out, child_thread, record};

/// A call by the session it was made in and its id there.
pub(super) type CallKey = (String, String);

/// One `subagent` call (`SubagentCall`).
pub(super) struct Call {
    /// The turn it was made in, which it can outlive.
    turn: Arc<Place>,
    native: String,
    ordinal: i64,
    started: Timestamp,
    prompt: String,
    title: Option<String>,
    agent: Option<String>,
    model: Option<String>,
    pub background: bool,
    /// Which run of that session answers it, counted here, and what the run
    /// said last: a report names only the session.
    run: Option<i64>,
    answer: Option<String>,
    /// The session that answers it, once OpenCode has said which.
    child: Option<String>,
    child_thread: Option<ThreadId>,
    child_provider_thread: Option<ProviderThreadId>,
    status: &'static str,
    result: Option<String>,
    completed: Option<Timestamp>,
}

/// What a thread on a subagent's session has besides.
pub(super) struct Child {
    /// The call that started or last prompted it.
    pub call: CallKey,
    /// The session of the thread at the top.
    pub root: String,
    app_thread: Box<talia_model::Thread>,
    /// How many turns it has had here.
    turns: i64,
    /// What it was told, until a turn shows it.
    pub prompt: Option<String>,
    /// The first that came into its inbox while it rested: its next turn
    /// begins after it.
    pub queued: Option<String>,
}

/// The calls that a report answers.
pub(super) struct Answered {
    /// The one it is of.
    pub call: Option<CallKey>,
    /// Those of the same run.
    joined: Vec<CallKey>,
    /// Those of earlier runs, whose own reports were lost, with what each said.
    lost: Vec<(CallKey, Option<String>)>,
}

impl Call {
    pub fn runs(&self) -> bool {
        self.status == "running"
    }

    pub fn child(&self) -> Option<&str> {
        self.child.as_deref()
    }

    pub fn native(&self) -> &str {
        &self.native
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn child_thread(&self) -> Option<&ThreadId> {
        self.child_thread.as_ref()
    }

    /// What a person sees of it while it runs beside the turns.
    pub fn task(&self) -> Option<Value> {
        if !self.runs() || !self.background {
            return None;
        }
        let mut task = json!({ "taskId": self.native, "kind": "subagent" });
        let title = js::trim(self.title.as_deref().unwrap_or_default());
        if !title.is_empty() {
            task["description"] = title.into();
        }
        if let Some(thread) = &self.child_thread {
            task["childThreadId"] = json!(thread);
        }
        Some(task)
    }
}

/// `subagentOutput`: what the report of a subagent holds.
fn output_of(text: &str) -> &str {
    let inside = || {
        let rest = text.trim().strip_prefix("<subagent")?;
        if rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let (_, rest) = rest.split_once('>')?;
        let rest = rest.strip_suffix("</subagent>")?;
        let rest = rest.strip_prefix('\n').unwrap_or(rest);
        Some(rest.strip_suffix('\n').unwrap_or(rest))
    };
    inside().unwrap_or(text)
}

impl State {
    /// The session of the thread a person answers for when `session` asks
    /// (`rootOf`).
    pub(super) fn root_of<'a>(&'a self, session: &'a str) -> &'a str {
        match self.threads.get(session).and_then(|it| it.child.as_ref()) {
            Some(child) => &child.root,
            None => self.owners.get(session).map_or(session, String::as_str),
        }
    }

    /// Whether a call above `session` runs in the background.
    pub(super) fn below_background(&self, session: &str) -> bool {
        let mut session = session;
        // No way up is longer than there are calls.
        for _ in 0..=self.calls.len() {
            let Some(child) = self.threads.get(session).and_then(|it| it.child.as_ref()) else {
                break;
            };
            if self.calls.get(&child.call).is_some_and(|it| it.background) {
                return true;
            }
            session = &child.call.0;
        }
        false
    }

    /// The turn that shows what `session` asks or runs: of a subagent in the
    /// background that of its call, also when it has ended, else the one that
    /// runs in the thread at the top (`requestTurn`).
    pub(super) fn place_for(&self, session: &str) -> Option<Arc<Place>> {
        let (mut current, mut background) = (session, None);
        for _ in 0..=self.calls.len() {
            let Some(child) = self.threads.get(current).and_then(|it| it.child.as_ref()) else {
                break;
            };
            let call = self.calls.get(&child.call);
            background = call.filter(|it| it.background).or(background);
            current = &child.call.0;
        }
        if let Some(call) = background {
            return call.runs().then(|| Arc::clone(&call.turn));
        }
        let top = self.threads.get(self.root_of(session))?;
        top.turn.as_ref().map(|it| Arc::clone(&it.place))
    }

    /// OpenCode names a subagent's session before the call says it is one.
    pub(super) fn session_created(&mut self, data: &Value) {
        let (Some(id), Some(parent)) = (data["sessionID"].as_str(), data["parentID"].as_str())
        else {
            return;
        };
        if let Some(caller) = self.strays.get(parent).cloned() {
            self.strays.insert(id.to_owned(), caller);
            return;
        }
        if !self.threads.contains_key(parent) && !self.owners.contains_key(parent) {
            return;
        }
        let root = self.root_of(parent).to_owned();
        self.owners.insert(id.to_owned(), root);
        self.announced.insert(id.to_owned(), data.clone());
        self.born_in_wake(parent, id);
    }

    /// What a tool event of `session`'s running turn says of a subagent. The
    /// session returned has no rules of this thread yet.
    pub(super) fn subagent_event(
        &mut self,
        out: &mut Out,
        session: &str,
        kind: &str,
        data: &Value,
    ) -> Option<String> {
        let id = data["id"].as_str()?;
        let key = (session.to_owned(), id.to_owned());
        if kind == "session.tool.input.started" {
            if data["name"] == "subagent" {
                self.start_call(out, key);
            }
            return None;
        }
        let call = self
            .calls
            .get_mut(&key)
            .filter(|it| it.status == "running")?;
        let metadata = &data["metadata"];
        let named = metadata["sessionID"].as_str().filter(|it| !it.is_empty());
        match kind {
            "session.tool.called" => {
                let input = &data["input"];
                let text = |key: &str| input[key].as_str().map(str::to_owned);
                if let Some(prompt) = text("prompt") {
                    call.prompt = prompt;
                }
                call.title = text("description").or_else(|| call.title.take());
                call.agent = text("agent");
                call.model = text("model").or_else(|| call.model.take());
                call.background = input["background"] == true;
                self.emit_call(out, &key);
            }
            "session.tool.progress" => return self.attach_child(out, &key, named?),
            "session.tool.success" => {
                let written = named.and_then(|child| self.attach_child(out, &key, child));
                // A background call returns at its launch: a report ends it.
                if metadata["status"] == "running" {
                    if let Some(call) = self.calls.get_mut(&key)
                        && !call.background
                    {
                        call.background = true;
                        self.emit_call(out, &key);
                    }
                    return written;
                }
                let content = data["content"].as_array().into_iter().flatten();
                let text = content
                    .filter(|part| part["type"] == "text")
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                let result = output_of(&text).to_owned();
                self.settle_call(out, &key, "completed", Some(result));
                return written;
            }
            "session.tool.failed" => {
                let error = &data["error"];
                let status = match error["type"].as_str() {
                    Some("aborted") => "interrupted",
                    _ => "failed",
                };
                let message = error["message"].as_str().map(str::to_owned);
                self.settle_call(out, &key, status, message);
            }
            _ => {}
        }
        None
    }

    fn start_call(&mut self, out: &mut Out, key: CallKey) {
        let Some(turn) = self.threads.get_mut(&key.0).and_then(|it| it.turn.as_mut()) else {
            return;
        };
        turn.used_subagents = true;
        let native = format!("{}{}", turn.scope, key.1);
        let call = Call {
            ordinal: turn.ordinal(&native),
            turn: Arc::clone(&turn.place),
            native,
            started: out.now,
            prompt: String::new(),
            title: None,
            agent: None,
            model: None,
            background: false,
            run: None,
            answer: None,
            child: None,
            child_thread: None,
            child_provider_thread: None,
            status: "running",
            result: None,
            completed: None,
        };
        self.calls.insert(key.clone(), call);
        self.emit_call(out, &key);
    }

    /// Whether `session` is `top` or one of its subagents' sessions.
    pub(super) fn is_under(&self, session: &str, top: &str) -> bool {
        let mut current = session;
        for _ in 0..=self.threads.len() {
            if current == top {
                return true;
            }
            let child = self.threads.get(current).and_then(|it| it.child.as_ref());
            let Some(child) = child else {
                return false;
            };
            current = &child.call.0;
        }
        false
    }

    pub(super) fn running_calls(&self) -> Vec<CallKey> {
        let running = self.calls.iter().filter(|(_, it)| it.status == "running");
        running.map(|(key, _)| key.clone()).collect()
    }

    /// The calls below `session` that run in the background, each with the
    /// sessions to stop for it: before a call has named its own, all that were
    /// announced to its caller.
    pub(super) fn background_calls(&self, session: &str) -> Vec<(CallKey, Vec<String>)> {
        let mut found = Vec::new();
        for (key, call) in &self.calls {
            if call.status != "running" || !call.background || !self.is_under(&key.0, session) {
                continue;
            }
            let children = match &call.child {
                Some(child) => vec![child.clone()],
                None => { self.announced.iter() }
                    .filter(|(_, info)| info["parentID"] == key.0)
                    .map(|(id, _)| id.clone())
                    .collect(),
            };
            found.push((key.clone(), children));
        }
        found
    }

    /// Whether a subagent runs although its call is over.
    pub(super) fn answers_reports(&self, session: &str) -> bool {
        self.threads.get(session).is_some_and(|thread| {
            let call = thread
                .child
                .as_ref()
                .and_then(|it| self.calls.get(&it.call));
            thread.busy && call.is_some_and(|it| it.status != "running")
        })
    }

    /// The calls of `caller` that a report of the session `child` answers. It
    /// names only the session, and reports come in order: it is of the oldest
    /// open run, unless that one ended with another text. Then that one's own
    /// report is lost.
    pub(super) fn answered_by(&self, caller: &str, child: &str, text: &str) -> Answered {
        let output = output_of(text);
        let open: Vec<(&CallKey, &Call)> = { self.calls.iter() }
            .filter(|(key, call)| {
                key.0 == caller && call.runs() && call.child.as_deref() == Some(child)
            })
            .collect();
        let mut started: Vec<_> = { open.iter() }
            .filter_map(|(key, call)| Some((*key, *call, call.run?)))
            .collect();
        started.sort_by_key(|(_, _, run)| *run);
        let says = |call: &Call| call.answer.as_deref() == Some(output);
        let next = { started.iter() }.find(|(_, call, _)| call.answer.is_none() || says(call));
        let written = next.filter(|(_, call, _)| says(call));
        let lost = { started.iter() }
            .filter(|(_, _, run)| written.is_some_and(|(_, _, written)| run < written))
            .map(|(key, call, _)| ((*key).clone(), call.answer.clone()))
            .collect();
        // The oldest call, or the one of that run, with those that joined it.
        let call = match written {
            Some((key, call, _)) => Some((*key, *call)),
            None => open.first().copied(),
        };
        let joined = match call.map(|(key, call)| (key, call.run)) {
            None => Vec::new(),
            Some((key, None)) => vec![key.clone()],
            Some((_, run)) => { open.iter() }
                .filter(|(_, call)| call.run == run)
                .map(|(key, _)| (*key).clone())
                .collect(),
        };
        Answered {
            call: call.map(|(key, _)| key.clone()),
            joined,
            lost,
        }
    }

    pub(super) fn settle_answered(
        &mut self,
        out: &mut Out,
        answered: Answered,
        status: &'static str,
        text: &str,
    ) {
        for (key, said) in answered.lost {
            self.settle_call(out, &key, "completed", said);
        }
        for key in answered.joined {
            let result = Some(output_of(text).to_owned());
            self.settle_call(out, &key, status, result);
        }
    }

    /// The thread of a subagent's session, made when a call first names it.
    fn attach_child(&mut self, out: &mut Out, key: &CallKey, session: &str) -> Option<String> {
        if self.calls.get(key)?.child.is_some() {
            return None;
        }
        let info = self.announced.shift_remove(session);
        let driver = out.driver().clone();
        let instance = self.session.provider_instance_id.clone();
        let thread_id = derive::subagent_thread(&driver, Some(&instance), session, |_| false);
        let provider_thread_id = derive::provider_thread(&driver, Some(&instance), session);
        let root = self.root_of(&key.0).to_owned();
        let (directory, policy, rules) = {
            let top = self.threads.get(&root)?;
            (
                self.threads.get(&key.0)?.directory.clone(),
                top.policy.clone(),
                self.threads.get(session).and_then(|it| it.rules.clone()),
            )
        };
        let call = self.calls.get_mut(key)?;
        let info = info.as_ref();
        let named = info.and_then(|info| info["model"].is_object().then(|| info["model"].clone()));
        if let Some(model) = &named
            && let (Some(provider), Some(id)) = (model["providerID"].as_str(), model["id"].as_str())
        {
            call.model = Some(format!("{provider}/{id}"));
        }
        if call.title.is_none() {
            call.title = info.and_then(|info| info["title"].as_str().map(str::to_owned));
        }
        let node = derive::node_from_provider_item(&driver, &call.native);
        let title = subagent_thread_title(
            call.turn.app_thread.title.as_str(),
            call.title.as_deref(),
            &call.prompt,
            u64::try_from(call.ordinal).unwrap_or(0),
        );
        let model = call
            .model
            .clone()
            .unwrap_or_else(|| call.turn.model.clone());
        let selection = json!({ "instanceId": instance, "model": model });
        let app_thread = child_thread(
            &call.turn.app_thread,
            &thread_id,
            &node,
            &provider_thread_id,
            &title,
            selection,
            out.now,
        );
        let provider_thread = record::<ProviderThread>(
            &driver,
            json!({
                "id": provider_thread_id,
                "driver": driver,
                "providerInstanceId": instance,
                "providerSessionId": self.session.id,
                "appThreadId": thread_id,
                "ownerNodeId": node,
                "nativeThreadRef": out.native_ref(session, "strong"),
                "nativeConversationHeadRef": null,
                "status": "active",
                "firstRunOrdinal": null,
                "lastRunOrdinal": null,
                "handoffIds": [],
                "forkedFrom": null,
                "createdAt": out.now,
                "updatedAt": out.now,
            }),
        );
        let (app_thread, provider_thread) = match (app_thread, provider_thread) {
            (Ok(app_thread), Ok(provider_thread)) => (app_thread, provider_thread),
            (Err(error), _) => {
                tracing::error!(%error, "dropped a subagent of OpenCode");
                return None;
            }
            (_, Err(error)) => {
                tracing::error!(%error, "dropped a subagent of OpenCode");
                return None;
            }
        };
        call.child = Some(session.to_owned());
        call.child_thread = Some(thread_id);
        call.child_provider_thread = Some(provider_thread_id);
        let prompt = Some(call.prompt.clone());
        let agent = info.and_then(|info| info["agent"].as_str().map(str::to_owned));
        let agent = agent.or_else(|| call.agent.clone());
        let allowed = info.and_then(|info| info["permissions"].as_array().cloned());
        let before = self.threads.get(session);
        let turns = before
            .and_then(|it| Some(it.child.as_ref()?.turns))
            .unwrap_or(0);
        // It joined a run that goes on, which is reported once for all.
        if before.is_some_and(|it| it.turn.is_some()) {
            call.run = Some(turns);
        }
        let child = Child {
            call: key.clone(),
            root: root.clone(),
            app_thread: Box::new(app_thread.clone()),
            turns,
            prompt,
            queued: None,
        };
        let thread = self.threads.entry(session.to_owned()).or_insert_with(|| {
            Thread::new(provider_thread.clone(), directory.clone(), policy.clone())
        });
        thread.directory = directory;
        thread.policy = policy;
        thread.model = named.or_else(|| thread.model.take());
        thread.record = with_model(&driver, &instance, provider_thread, thread.model.as_ref());
        if let Some(agent) = agent {
            thread.agent = agent;
        }
        thread.rules = allowed.or(rules);
        thread.child = Some(child);
        thread.session_scoped = false;
        self.owners.insert(session.to_owned(), root);
        out.push(AdapterEvent::AppThreadCreated {
            thread: Box::new(app_thread),
            create_only: false,
        });
        self.thread(out, session, json!({}));
        self.emit_call(out, key);
        info.is_none().then(|| session.to_owned())
    }

    /// `settleCall`
    pub(super) fn settle_call(
        &mut self,
        out: &mut Out,
        key: &CallKey,
        status: &'static str,
        result: Option<String>,
    ) {
        let Some(call) = self.calls.get_mut(key).filter(|it| it.status == "running") else {
            return;
        };
        call.status = status;
        call.completed = Some(out.now);
        if result.is_some() {
            call.result = result;
        }
        if let Some(child) = call.child.clone() {
            let nested: Vec<CallKey> = self
                .calls
                .iter()
                .filter(|(key, call)| {
                    key.0 == child
                        && call.status == "running"
                        && (!call.background || status == "failed")
                })
                .map(|(key, _)| key.clone())
                .collect();
            for nested in nested {
                let status = match status {
                    "completed" => "interrupted",
                    status => status,
                };
                self.settle_call(out, &nested, status, None);
            }
            if status != "completed" {
                self.finish(out, &child, End::Interrupted);
            }
            let patch = json!({ "status": "idle", "updatedAt": out.now });
            self.thread(out, &child, patch);
        }
        self.emit_call(out, key);
    }

    /// The calls a turn leaves running end with it, but for those that go on in
    /// the background.
    pub(super) fn settle_calls_of(
        &mut self,
        out: &mut Out,
        session: &str,
        turn: &ProviderTurnId,
        status: &'static str,
    ) {
        let made: Vec<CallKey> = self
            .calls
            .iter()
            .filter(|(key, call)| {
                key.0 == session
                    && call.turn.id == *turn
                    && call.status == "running"
                    && (!call.background || status == "failed")
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in made {
            self.settle_call(out, &key, status, None);
        }
    }

    /// A turn of a subagent's session ended: its calls own its settlement.
    pub(super) fn child_turn_ended(
        &mut self,
        out: &mut Out,
        session: &str,
        end: &End,
        answer: Option<String>,
    ) {
        let Some(child) = self.threads.get(session).and_then(|it| it.child.as_ref()) else {
            return;
        };
        let (call, run) = (child.call.clone(), child.turns);
        for attached in self.calls.values_mut() {
            if attached.child.as_deref() == Some(session) && attached.run == Some(run) {
                attached.answer.clone_from(&answer);
            }
        }
        let foreground = self.calls.get(&call).is_some_and(|it| !it.background);
        if foreground && !matches!(end, End::Completed) {
            self.settle_call(out, &call, end.status(), None);
        }
        // A failed subagent sends no report.
        if let End::Failed(failure) = end {
            let attached: Vec<CallKey> = self
                .calls
                .iter()
                .filter(|(_, call)| {
                    call.child.as_deref() == Some(session) && call.status == "running"
                })
                .map(|(key, _)| key.clone())
                .collect();
            for key in attached {
                self.settle_call(out, &key, "failed", Some(failure.message.to_string()));
            }
        }
    }

    /// `emitSubagent`: the call's node and row in the thread it was made in,
    /// and the subagent itself.
    fn emit_call(&mut self, out: &mut Out, key: &CallKey) {
        let Some(call) = self.calls.get(key) else {
            return;
        };
        let driver = out.driver().clone();
        let node = derive::node_from_provider_item(&driver, &call.native);
        let native = out.native_ref(&call.native, "strong");
        let turn = &call.turn;
        let completed = call.completed;
        out.node(json!({
            "id": node,
            "threadId": turn.thread,
            "runId": turn.run,
            "parentNodeId": turn.root,
            "rootNodeId": turn.root,
            "kind": "subagent",
            "status": call.status,
            "countsForRun": false,
            "providerThreadId": call.child_provider_thread.as_ref().unwrap_or(&turn.provider_thread),
            "providerTurnId": turn.id,
            "nativeItemRef": native,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": call.started,
            "completedAt": completed,
        }));
        let subagent = record::<talia_model::Subagent>(
            &driver,
            json!({
                "id": node,
                "threadId": turn.thread,
                "runId": turn.run,
                "parentNodeId": turn.root,
                "origin": "provider_native",
                "createdBy": "agent",
                "driver": driver,
                "providerInstanceId": self.session.provider_instance_id,
                "providerThreadId": call.child_provider_thread,
                "childThreadId": call.child_thread,
                "nativeTaskRef": native,
                "prompt": call.prompt,
                "title": call.title,
                "model": call.model,
                "status": call.status,
                "result": call.result,
                "startedAt": call.started,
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
            "id": derive::turn_item_from_provider_item(&driver, &call.native),
            "threadId": turn.thread,
            "runId": turn.run,
            "nodeId": node,
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": native,
            "parentItemId": null,
            "ordinal": call.ordinal,
            "status": call.status,
            "title": call.title,
            "startedAt": call.started,
            "completedAt": completed,
            "updatedAt": out.now,
            "type": "subagent",
            "subagentId": node,
            "origin": "provider_native",
            "driver": driver,
            "providerInstanceId": self.session.provider_instance_id,
            "childThreadId": call.child_thread,
            "prompt": call.prompt,
            "result": call.result,
        }));
        self.sync_roster(out, &key.0);
    }
}

impl Shared {
    /// A subagent's session began to run: its turn (`startChildTurn`).
    pub(super) fn start_child_turn(&self, state: &mut State, out: &mut Out, session: &str) {
        let top = state.threads.get(state.root_of(session));
        let top = top.and_then(|it| it.record.app_thread_id.clone());
        let Some(thread) = state.threads.get_mut(session) else {
            return;
        };
        if thread.turn.is_some() {
            return;
        }
        let Some(child) = thread.child.as_mut() else {
            return;
        };
        let Some(call) = state.calls.get(&child.call) else {
            return;
        };
        child.turns += 1;
        let run = child.turns;
        let driver = out.driver().clone();
        let native = format!("{session}:turn:{}", child.turns);
        let root = derive::node_from_provider_item(&driver, &format!("{native}:root"));
        let id = derive::provider_turn(&driver, &native);
        let asked = out.native_ref(&native, "weak");
        let record = json!({
            "id": id,
            "providerThreadId": thread.record.id,
            "nodeId": root,
            "runAttemptId": null,
            "nativeTurnRef": asked,
            "ordinal": child.turns,
            "status": "running",
            "startedAt": out.now,
            "completedAt": null,
        });
        let Value::Object(record) = record else {
            return;
        };
        let model = child.app_thread.model_selection.model.to_string();
        let window = self.listed_window(&thread.directory, &model);
        let place = Place::new(
            child.app_thread.id.clone(),
            None,
            root.clone(),
            call.turn.run_ordinal,
            thread.record.id.clone(),
            id.clone(),
            format!("{session}:"),
            child.app_thread.clone(),
            model,
            child.turns,
        );
        let mcp = Arc::clone(&self.instance.host.mcp);
        let planned = thread.record.id.clone();
        let mut turn = Turn::new(place, planned, record.clone(), window, mcp);
        if let Some(top) = top {
            turn.tools_thread = top;
        }
        turn.began = child.queued.take().map(Since::After);
        out.node(turn.root_turn(&asked, "running", None));
        turn.send(out, record);
        thread.session_scoped = false;
        if let Some(prompt) = child.prompt.take().filter(|it| !it.is_empty()) {
            turn.prompt(out, &format!("{native}:prompt"), &prompt, &call.turn.thread);
        }
        thread.turn = Some(turn);
        for call in state.calls.values_mut() {
            if call.child.as_deref() == Some(session) && call.status == "running" {
                call.run.get_or_insert(run);
            }
        }
    }
}
