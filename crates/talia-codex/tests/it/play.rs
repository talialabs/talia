//! A thread whose turns the test plays, with a clock it moves.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_codex::{Host, StoppedCommands};
use talia_contracts::OrchestrationV2TurnItemStatus as TurnItemStatus;
use talia_model::{ProviderThread, ProviderTurnId, TurnItem};
use talia_prims::ManualClock;
use talia_provider::*;
use tokio::sync::mpsc::{Receiver, UnboundedReceiver};
use tokio::task::JoinHandle;

use crate::codex::{Codex, ensure, factory_with, from, native, opened_as, policy, selection};

pub type Done = JoinHandle<Result<(), AdapterError>>;

pub struct Play {
    pub codex: Codex,
    pub clock: Arc<ManualClock>,
    pub runtime: Arc<dyn SessionRuntime>,
    pub thread: ProviderThread,
    pub wakes: UnboundedReceiver<ContinuationRequest>,
    pub mcp: Arc<McpSessions>,
    events: Receiver<Result<AdapterEvent, AdapterError>>,
    seen: Vec<AdapterEvent>,
}

/// Lets everything that can go on by itself do so.
pub async fn settle() {
    for _ in 0..256 {
        tokio::task::yield_now().await;
    }
}

pub async fn soon<T>(work: impl Future<Output = T>) -> T {
    let done = tokio::time::timeout(Duration::from_secs(20), work).await;
    done.expect("it takes too long")
}

impl Play {
    pub async fn new() -> Self {
        Self::with(Path::new("/nowhere"), |_| {}).await
    }

    pub async fn with(home: &Path, change: impl FnOnce(&mut Host)) -> Self {
        Self::open(home, change, Arc::default(), "Codex/0.177.0 (x)").await
    }

    /// One with another version of Codex.
    pub async fn with_codex(agent: &str, change: impl FnOnce(&mut Host)) -> Self {
        Self::open(Path::new("/nowhere"), change, Arc::default(), agent).await
    }

    /// One that is told of stopped commands through `stopped`.
    pub async fn told_of(stopped: Arc<StoppedCommands>) -> Self {
        Self::open(Path::new("/nowhere"), |_| {}, stopped, "Codex/0.177.0 (x)").await
    }

    async fn open(
        home: &Path,
        change: impl FnOnce(&mut Host),
        stopped: Arc<StoppedCommands>,
        agent: &str,
    ) -> Self {
        let clock = Arc::new(ManualClock::at(0));
        let continuations = Arc::<Continuations>::default();
        let mcp = Arc::<McpSessions>::default();
        let (factory, mut codexes) = factory_with(home, 1, |host| {
            host.mcp = Arc::clone(&mcp);
            host.env.clock = clock.clone();
            host.continuations = Arc::clone(&continuations);
            change(host);
        });
        let factory = factory.with_stopped_commands(stopped);
        let mut codex = codexes.remove(0);
        let session = opened_as(agent, &factory, "codex", &json!({}), &mut codex).await;
        let (thread, ()) = tokio::join!(
            session.runtime.ensure_thread(ensure()),
            codex.answers("thread/start", native()),
        );
        Self {
            codex,
            clock,
            runtime: session.runtime,
            thread: thread.unwrap(),
            wakes: continuations.requests().unwrap(),
            mcp,
            events: session.events,
            seen: Vec::new(),
        }
    }

    pub fn message(text: &str) -> TurnMessage {
        TurnMessage {
            message_id: from(json!(format!("message {text}"))),
            text: text.to_owned(),
            attachments: Vec::new(),
            created_by: "user".to_owned(),
            creation_source: "web".to_owned(),
            scheduled_task_id: None,
            sender_thread_id: None,
            carried_steers: Vec::new(),
        }
    }

    pub fn input(&self, text: &str) -> StartTurn {
        let app_thread = talia_contracts::stored::as_written(|| {
            from(json!({
                "id": "thread", "createdBy": "user", "creationSource": "web",
                "projectId": "project", "title": "A test",
                "providerInstanceId": "codex", "modelSelection": selection(),
                "runtimeMode": "full-access", "interactionMode": "default",
                "branch": null, "worktreePath": null,
                "activeProviderThreadId": self.thread.id,
                "lineage": {
                    "parentThreadId": null, "relationshipToParent": null,
                    "rootThreadId": "thread",
                },
                "forkedFrom": null, "createdAt": self.thread.created_at,
                "updatedAt": self.thread.created_at, "archivedAt": null,
                "settledOverride": null, "settledAt": null, "lastVisitedAt": null,
                "deletedAt": null,
            }))
        });
        StartTurn {
            app_thread,
            thread_id: from(json!("thread")),
            run_id: from(json!(format!("run {text}"))),
            run_ordinal: 1,
            native_thread_has_turns: None,
            provider_turn_ordinal: 1,
            restart_continuation_of: None,
            resume: false,
            attempt_id: from(json!(format!("attempt {text}"))),
            root_node_id: from(json!(format!("node {text}"))),
            provider_thread: self.thread.clone(),
            message: Self::message(text),
            inline_context_length: None,
            model_selection: selection(),
            runtime_policy: policy(),
            app_context: Vec::new(),
            agent_feedback: None,
        }
    }

    /// Starts a run whose native turn has this id.
    pub async fn start(&mut self, text: &str, id: &str) -> ProviderTurnId {
        let turn = self.input(text);
        self.start_with(turn, id).await
    }

    pub async fn start_with(&mut self, turn: StartTurn, id: &str) -> ProviderTurnId {
        let runtime = Arc::clone(&self.runtime);
        let started = tokio::spawn(async move { runtime.start_turn(turn).await });
        self.begins(id).await;
        soon(started).await.unwrap().unwrap();
        let mut found = None;
        self.until(|event| match event {
            AdapterEvent::TurnUpdated { turn, .. } => {
                found = Some(turn.id.clone());
                true
            }
            _ => false,
        })
        .await;
        found.unwrap()
    }

    /// Codex is asked for a turn and starts it. Gives what it was asked with.
    pub async fn begins(&mut self, id: &str) -> Value {
        let turn = json!({ "id": id, "items": [], "status": "inProgress", "startedAt": 1 });
        let asked = soon(self.codex.takes("turn/start", json!({ "turn": turn }))).await;
        settle().await;
        asked
    }

    pub async fn says(&mut self, method: &str, params: Value) {
        let message = json!({ "method": method, "params": params });
        self.codex.say(message).await;
        settle().await;
    }

    pub async fn item(&mut self, thread: &str, turn: &str, item: Value) {
        let params = json!({
            "threadId": thread, "turnId": turn, "item": item,
            "startedAtMs": 0, "completedAtMs": 0,
        });
        self.says("item/completed", params).await;
    }

    pub async fn ends(&mut self, thread: &str, turn: &str, status: &str, error: Value) {
        let turn = json!({
            "id": turn, "items": [], "status": status, "error": error,
            "startedAt": 1, "completedAt": 1,
        });
        self.says(
            "turn/completed",
            json!({ "threadId": thread, "turn": turn }),
        )
        .await;
    }

    /// Codex gives a turn up.
    pub async fn fails(&mut self, turn: &str, error: &Value) {
        let params = json!({
            "threadId": "native", "turnId": turn, "willRetry": false, "error": error,
        });
        self.says("error", params).await;
        self.ends("native", turn, "failed", error.clone()).await;
    }

    /// The turn starts a subagent, whose thread has this id.
    pub async fn spawns(&mut self, turn: &str, child: &str) {
        let item = json!({
            "type": "subAgentActivity", "id": format!("call of {child}"), "kind": "started",
            "agentThreadId": child, "agentPath": format!("/root/{child}"),
        });
        self.item("native", turn, item).await;
        // Nobody said which model it has.
        let model = json!({ "thread": { "id": child, "model": "gpt" } });
        let asked = soon(self.codex.takes("thread/read", model)).await;
        assert_eq!(asked["threadId"], child);
        let turn = json!({
            "id": format!("turn of {child}"), "items": [],
            "status": "inProgress", "startedAt": 1,
        });
        self.says("turn/started", json!({ "threadId": child, "turn": turn }))
            .await;
    }

    pub fn stops(&self, turn: &ProviderTurnId) -> Done {
        self.stops_with(turn, false)
    }

    /// The same for a turn that is over, which stops what it left.
    pub fn stops_rest(&self, turn: &ProviderTurnId) -> Done {
        self.stops_with(turn, true)
    }

    fn stops_with(&self, turn: &ProviderTurnId, request_runtime_restart: bool) -> Done {
        let runtime = Arc::clone(&self.runtime);
        let input = InterruptTurn {
            provider_thread: self.thread.clone(),
            provider_turn_id: turn.clone(),
            request_runtime_restart,
        };
        tokio::spawn(async move { runtime.interrupt_turn(input).await })
    }

    pub async fn passes(&self, millis: u64) {
        self.clock.advance(Duration::from_millis(millis)).await;
        settle().await;
    }

    /// Reads events up to this one.
    pub async fn until(&mut self, mut is_it: impl FnMut(&AdapterEvent) -> bool) {
        loop {
            let event = soon(self.events.recv()).await.unwrap().unwrap();
            let found = is_it(&event);
            self.seen.push(event);
            if found {
                return;
            }
        }
    }

    /// Everything that was said so far.
    pub async fn seen(&mut self) -> &[AdapterEvent] {
        settle().await;
        while let Ok(event) = self.events.try_recv() {
            self.seen.push(event.unwrap());
        }
        &self.seen
    }

    /// Whether the stream of events ended with an error.
    pub async fn is_lost(&mut self) -> bool {
        loop {
            match soon(self.events.recv()).await {
                Some(Ok(event)) => self.seen.push(event),
                Some(Err(_)) => return true,
                None => return false,
            }
        }
    }

    pub async fn begins_item(&mut self, thread: &str, turn: &str, item: Value) {
        let params = json!({
            "threadId": thread, "turnId": turn, "item": item, "startedAtMs": 0,
        });
        self.says("item/started", params).await;
    }

    /// A command as it is now: in progress, or ended with this output.
    pub async fn command(&mut self, of: (&str, &str), id: &str, process: &str, status: &str) {
        let done = status != "inProgress";
        let item = json!({
            "type": "commandExecution", "id": id, "command": format!("run {id}"),
            "cwd": "/", "processId": process, "status": status, "commandActions": [],
            "aggregatedOutput": done.then(|| format!("{id} is done\n")),
            "exitCode": done.then_some(0), "durationMs": null,
        });
        match done {
            true => self.item(of.0, of.1, item).await,
            false => self.begins_item(of.0, of.1, item).await,
        }
    }

    /// Codex asks something.
    pub async fn asks(&mut self, id: &str, method: &str, params: Value) {
        let request = json!({ "id": id, "method": method, "params": params });
        self.codex.say(request).await;
        settle().await;
    }

    pub async fn decides(&self, request: &Value, decision: &str) {
        let answer = RequestResponse {
            request_id: from(request["id"].clone()),
            decision: Some(from(json!(decision))),
            feedback: None,
            answers: None,
        };
        self.runtime.respond_to_request(answer).await.unwrap();
    }

    /// What was shown of one kind so far, in order.
    async fn shown<T: serde::Serialize>(
        &mut self,
        of: impl Fn(&AdapterEvent) -> Option<&T>,
    ) -> Vec<Value> {
        let seen = self.seen().await.iter();
        seen.filter_map(of)
            .map(|it| serde_json::to_value(it).unwrap())
            .collect()
    }

    /// Every state of the rows of this type.
    pub async fn rows(&mut self, kind: &str) -> Vec<Value> {
        let mut rows = {
            self.shown(|event| match event {
                AdapterEvent::TurnItemUpdated { item, .. } => Some(&**item),
                _ => None,
            })
        }
        .await;
        rows.retain(|row| row["type"] == kind);
        rows
    }

    /// The rows of this type as they are now.
    pub async fn latest(&mut self, kind: &str) -> Vec<Value> {
        let mut rows = indexmap::IndexMap::new();
        for row in self.rows(kind).await {
            rows.insert(row["id"].to_string(), row);
        }
        rows.into_values().collect()
    }

    pub async fn nodes(&mut self) -> Vec<Value> {
        {
            self.shown(|event| match event {
                AdapterEvent::NodeUpdated(node) => Some(&**node),
                _ => None,
            })
        }
        .await
    }

    pub async fn messages(&mut self) -> Vec<Value> {
        {
            self.shown(|event| match event {
                AdapterEvent::MessageUpdated(message) => Some(&**message),
                _ => None,
            })
        }
        .await
    }

    pub async fn turns(&mut self) -> Vec<Value> {
        {
            self.shown(|event| match event {
                AdapterEvent::TurnUpdated { turn, .. } => Some(&**turn),
                _ => None,
            })
        }
        .await
    }

    pub async fn subagents(&mut self) -> Vec<Value> {
        {
            self.shown(|event| match event {
                AdapterEvent::SubagentUpdated { subagent, .. } => Some(&**subagent),
                _ => None,
            })
        }
        .await
    }

    pub async fn requests(&mut self) -> Vec<Value> {
        {
            self.shown(|event| match event {
                AdapterEvent::RuntimeRequestUpdated { request, .. } => Some(&**request),
                _ => None,
            })
        }
        .await
    }

    /// What became of the steers: message and status.
    pub async fn steers(&mut self) -> Vec<(String, String)> {
        let seen = self.seen().await.iter();
        seen.filter_map(|event| match event {
            AdapterEvent::SteerUpdated {
                message, status, ..
            } => Some((message.to_string(), format!("{status:?}").to_lowercase())),
            _ => None,
        })
        .collect()
    }

    /// How the runs ended.
    pub async fn ended(&mut self) -> Vec<TerminalStatus> {
        let events = self.seen().await.iter();
        events
            .filter_map(|event| match event {
                AdapterEvent::TurnTerminal { status, .. } => Some(status.clone()),
                _ => None,
            })
            .collect()
    }

    /// The rows of retries as they are now: attempt, of how many, and status.
    pub async fn retries(&mut self) -> Vec<(u64, u64, TurnItemStatus)> {
        let mut rows = indexmap::IndexMap::new();
        for event in self.seen().await {
            if let AdapterEvent::TurnItemUpdated { item, .. } = event
                && let TurnItem::Error(row) = &**item
                && let Some(Some(retry)) = &row.retry
            {
                let max = retry.max_attempts.unwrap_or(0);
                rows.insert(row.id.clone(), (retry.attempt, max, row.status));
            }
        }
        rows.into_values().collect()
    }
}
