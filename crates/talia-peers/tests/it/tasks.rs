//! Following tasks in linked environments: every call over the link and every
//! command here, as `RemoteDelegation.ts` made them against the same script
//! (`tests/upstream/record-tasks.sh`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Environment, Feature, HookError, Need, Registry, assemble};
use talia_kernel::testing::{FakeSink, id};
use talia_kernel::{
    AgentCaller, AgentToolFailure, DispatchError, DispatchOptions, Dispatched, Dispatcher, Env,
    EventSink, LinkedCall, LinkedEnvironment, LinkedEnvironments, ReadError, Reads, RecordFilter,
    RemoteTasks, ThreadGuard, TurnStartContext, Write,
};
use talia_model::*;
use talia_peers::{TaskServices, Tasks};
use talia_prims::{ManualClock, UuidSource};

const RECORDED: &str = include_str!("../upstream/expected/tasks.json");
const MINUTES: Duration = Duration::from_secs(300);

/// The other side of the script, and this side's records.
struct Stage {
    given: Value,
    state: Mutex<Value>,
    log: Mutex<Vec<Value>>,
    sink: FakeSink,
    uuids: AtomicU64,
}

/// Puts what a case leaves out into a record.
fn filled(mut whole: Value, part: &Value) -> Value {
    let part = part.as_object().unwrap().clone();
    whole.as_object_mut().unwrap().extend(part);
    whole
}

const NOW: &str = "2026-01-01T00:00:30.000Z";

fn thread(part: &Value) -> Thread {
    let whole = json!({
        "createdBy": "user", "creationSource": "web", "branch": null, "worktreePath": null,
        "pullRequests": [], "activeProviderThreadId": null,
        "lineage": {
            "parentThreadId": null, "relationshipToParent": null, "rootThreadId": "thread:parent",
        },
        "forkedFrom": null, "createdAt": NOW, "updatedAt": NOW, "settledOverride": null,
        "settledAt": null, "snoozedUntil": null, "snoozedAt": null, "lastVisitedAt": NOW,
    });
    serde_json::from_value(filled(whole, part)).unwrap()
}

fn run(part: &Value) -> Run {
    let whole = json!({
        "threadId": "thread:parent",
        "modelSelection": { "instanceId": "claudeAgent", "model": "claude-opus-5-5" },
        "providerThreadId": null, "activeAttemptId": null, "queuePosition": null,
        "requestedAt": NOW, "startedAt": NOW, "completedAt": null, "checkpointId": null,
        "contextHandoffId": null,
    });
    serde_json::from_value(filled(whole, part)).unwrap()
}

fn subagent(part: &Value) -> Subagent {
    let mut part = part.clone();
    part.as_object_mut().unwrap().remove("open");
    let whole = json!({
        "threadId": "thread:parent", "parentNodeId": "node:root", "origin": "app_owned",
        "createdBy": "agent", "providerThreadId": null, "childThreadId": null,
        "nativeTaskRef": null, "prompt": "Do it", "updatedAt": NOW,
    });
    serde_json::from_value(filled(whole, &part)).unwrap()
}

fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

impl Stage {
    fn state(&self) -> MutexGuard<'_, Value> {
        self.state.lock().unwrap()
    }
    fn note(&self, entry: Value) {
        self.log.lock().unwrap().push(entry);
    }

    /// `apply` of the recorder.
    fn apply(&self, command: &Value) -> Option<Value> {
        let mut state = self.state();
        let kind = command["type"].as_str().unwrap();
        let tasks = state["tasks"].as_array_mut().unwrap();
        if kind == "delegated_task.remote.request" {
            let id = format!("node:recorded:{}", command["commandId"].as_str().unwrap());
            if tasks.iter().any(|task| task["id"] == *id) {
                return None;
            }
            tasks.push(json!({
                "id": id,
                "title": command["title"],
                "status": if command["queued"] == true { "pending" } else { "running" },
                "result": null,
                "runId": command["parentRunId"],
                "driver": command["driver"],
                "providerInstanceId": command["modelSelection"]["instanceId"],
                "model": command["modelSelection"]["model"],
                "remoteChild": command["remoteChild"],
                "startedAt": null,
                "completedAt": null,
            }));
            return tasks.last().cloned();
        }
        let task = { tasks.iter_mut() }.find(|task| task["id"] == command["taskId"])?;
        match kind {
            "delegated_task.remote.start" => task["status"] = json!("running"),
            "delegated_task.remote.complete" if !task["result"].is_null() => {
                if command["stoppedThere"] == "stopped" {
                    task["remoteChild"]["stoppedThere"] = json!(true);
                }
            }
            "delegated_task.remote.complete" => {
                for key in ["status", "result", "executedModel", "remoteResultRunId"] {
                    if let Some(value) = command.get(key) {
                        task[key] = value.clone();
                    }
                }
                if command.get("stoppedThere").is_some() {
                    task["remoteChild"]["stoppedThere"] = json!(true);
                }
            }
            _ => return None,
        }
        Some(task.clone())
    }

    async fn store(&self, command: &Value) -> Vec<Arc<StoredEvent>> {
        let Some(task) = self.apply(command) else {
            return Vec::new();
        };
        let event = json!({
            "id": format!("event:{}", self.log.lock().unwrap().len()),
            "type": "subagent.updated",
            "threadId": "thread:parent",
            "occurredAt": NOW,
            "payload": subagent(&task),
        });
        let write = Write {
            events: vec![serde_json::from_value(event).unwrap()],
            ..Write::default()
        };
        self.sink.write(write).await.unwrap().events
    }
}

#[async_trait]
impl Reads for Stage {
    async fn find_thread(&self, _: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(Some(thread(&self.given["parent"])))
    }
    async fn thread_records(
        &self,
        _: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let mut records = ThreadRecords::of(thread(&self.given["parent"]));
        let state = self.state();
        if fields.contains(&RecordField::Runs) {
            records.runs = rows(&state["runs"]).map(run).collect();
            records.runs.retain(|run| {
                let message = filter.run_for_message_id.as_ref();
                let statuses = filter.run_statuses.as_ref();
                message.is_none_or(|message| run.user_message_id == *message)
                    && statuses.is_none_or(|statuses| statuses.contains(&run.status))
            });
        }
        if fields.contains(&RecordField::Subagents) {
            records.subagents = rows(&state["tasks"]).map(subagent).collect();
            records.subagents.retain(|task| {
                let ids = filter.subagent_ids.as_ref();
                let result = filter.subagent_remote_result.as_ref();
                ids.is_none_or(|ids| ids.contains(&task.id))
                    && result.is_none_or(|result| {
                        let run = task.remote_result_run_id.as_ref();
                        task.result.is_some()
                            && run.is_some_and(|run| run.as_ref() == Some(&result.run_id))
                    })
            });
        }
        Ok(records)
    }
    async fn open_remote_tasks(&self) -> Result<Vec<(ThreadId, NodeId)>, ReadError> {
        let state = self.state();
        let open = rows(&state["tasks"]).filter(|task| task["open"] == true);
        Ok(open
            .map(|task| (id("thread:parent"), id(task["id"].as_str().unwrap())))
            .collect())
    }
    async fn thread_attachment_ids(&self, _: &ThreadId, _: bool) -> Result<Vec<String>, ReadError> {
        unreachable!()
    }
    async fn live_nested_threads(
        &self,
        _: &ThreadId,
    ) -> Result<Vec<(ThreadId, ThreadId)>, ReadError> {
        unreachable!()
    }
    async fn turn_item(&self, _: &ThreadId, _: &TurnItemId) -> Result<Option<TurnItem>, ReadError> {
        unreachable!()
    }
    async fn turn_start(&self, _: &ThreadId, _: &RunId) -> Result<TurnStartContext, ReadError> {
        unreachable!()
    }
}

#[async_trait]
impl Dispatcher for Stage {
    async fn dispatch(
        &self,
        command: Command,
        _: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let kind = command.kind();
        let sent = match &command {
            Command::Internal(command) => serde_json::to_value(command),
            Command::Client(command) => serde_json::to_value(command),
            other => panic!("{} is not sent here", other.kind()),
        };
        let sent = sent.unwrap();
        self.note(json!({ "command": sent }));
        {
            let mut state = self.state();
            let left = state["refuse"][kind].as_u64().unwrap_or(0);
            if left > 0 {
                state["refuse"][kind] = json!(left - 1);
                return Err(DispatchError::ProvidersManageRequired);
            }
        }
        Ok(Dispatched {
            sequence: 1,
            events: self.store(&sent).await,
            replayed: false,
        })
    }
    async fn lock_thread(&self, _: &ThreadId) -> ThreadGuard {
        unreachable!()
    }
}

#[async_trait]
impl LinkedEnvironments for Stage {
    async fn call(&self, call: LinkedCall) -> Result<Value, AgentToolFailure> {
        assert_eq!(call.environment_id, "environment-there");
        assert_eq!(call.request_namespace, "remote-task:thread:parent");
        assert_eq!(
            call.sender,
            Some(json!({
                "environmentId": "environment:here", "threadId": "thread:parent", "title": "Parent",
            }))
        );
        let mut entry = json!({ "tool": call.tool, "input": call.arguments });
        if let Some(cursor) = call.follower.unwrap().question_cursor {
            entry["cursor"] = json!(cursor);
        }
        self.note(json!({ "call": entry }));
        let next = {
            let mut state = self.state();
            let answers = state["answers"].as_array_mut().unwrap();
            (!answers.is_empty()).then(|| answers.remove(0))
        };
        let Some(next) = next else {
            return std::future::pending().await;
        };
        for command in rows(&next["meanwhile"]) {
            self.store(command).await;
        }
        assert!(next["dies"] != true, "a defect of the script");
        if next["hangs"] == true {
            return std::future::pending().await;
        }
        match next.get("error") {
            None => Ok(next["ok"].clone()),
            Some(error) => Err(AgentToolFailure {
                code: error["code"].as_str().unwrap().to_owned().leak(),
                message: error["message"].as_str().unwrap().to_owned(),
            }),
        }
    }
    async fn list(&self) -> Result<Vec<Value>, AgentToolFailure> {
        unreachable!()
    }
    async fn find(&self, _: &str) -> Result<Option<LinkedEnvironment>, AgentToolFailure> {
        let link = self.given.get("link").filter(|link| !link.is_null());
        Ok(link.map(|link| LinkedEnvironment {
            label: link["label"].as_str().unwrap().to_owned(),
            access: serde_json::from_value(link["access"].clone()).unwrap(),
        }))
    }
    async fn waits_by_run(&self, _: &str) -> Result<bool, AgentToolFailure> {
        Ok(self.given["waitsByRun"] == true)
    }
    async fn unlink(&self, _: &str) -> Result<Value, AgentToolFailure> {
        unreachable!()
    }
    async fn ask_for_link(
        &self,
        _: &AgentCaller,
        _: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        unreachable!()
    }
}

#[async_trait]
impl Environment for Stage {
    async fn descriptor(&self) -> Result<Value, HookError> {
        Ok(json!({ "environmentId": "environment:here" }))
    }
}

impl UuidSource for Stage {
    fn v4(&self) -> String {
        format!("uuid-{}", self.uuids.fetch_add(1, Ordering::Relaxed) + 1)
    }
    fn v7(&self) -> String {
        unreachable!()
    }
}

struct Rest {
    stage: Arc<Stage>,
    clock: ManualClock,
    services: Mutex<Option<TaskServices>>,
}

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "test"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids: self.stage.clone(),
        }));
        app.provides::<dyn Environment>(self.stage.clone());
        app.provides::<dyn Reads>(self.stage.clone());
        app.provides::<dyn EventSink>(Arc::new(self.stage.sink.clone()));
        app.provides::<dyn Dispatcher>(self.stage.clone());
        app.provides::<dyn LinkedEnvironments>(self.stage.clone());
        fn of<T: ?Sized + Send + Sync + 'static>(app: &mut Registry) -> Need<T> {
            app.needs()
        }
        *self.services.lock().unwrap() = Some(TaskServices {
            env: of(app),
            environment: of(app),
            reads: of(app),
            sink: of(app),
            dispatcher: of(app),
            linked: of(app),
        });
    }
}

async fn play(given: &Value) -> Value {
    let mut state = json!({ "runs": [], "tasks": [], "answers": [], "refuse": {} });
    state = filled(state, given);
    let stage = Arc::new(Stage {
        given: given.clone(),
        state: Mutex::new(state),
        log: Mutex::default(),
        sink: FakeSink::default(),
        uuids: AtomicU64::new(0),
    });
    let rest = Rest {
        stage: stage.clone(),
        clock: ManualClock::at(0),
        services: Mutex::default(),
    };
    let _app = assemble(&[&rest]).unwrap_or_else(|problems| panic!("{problems:?}"));
    let tasks = Tasks::new(rest.services.lock().unwrap().take().unwrap());

    let caller = AgentCaller {
        thread_id: id("thread:parent"),
        instance_id: id("claudeAgent"),
        request_namespace: "credential:1".to_owned(),
        may_orchestrate: true,
        environment_id: "environment:here".to_owned(),
    };
    let asks = &given["asks"];
    let first = || subagent(&given["tasks"][0]);
    let text = |key: &str| asks["input"][key].as_str();
    let answered = match asks["kind"].as_str() {
        None => None,
        Some("cancel") => {
            let task = first();
            let cancel = tasks.cancel(&caller, &task, text("reason"), text("clientRequestId"));
            Some(cancel.await)
        }
        Some("status") => Some(Ok(json!(tasks.run_status(&caller, &first()).await))),
        Some("followUp") => {
            let environment = asks["environmentId"].as_str().unwrap();
            let input = asks["input"].as_object().unwrap();
            let thread = id("thread:parent");
            let sent = tasks.follow_up(&thread, environment, input, asks["sent"].clone());
            Some(sent.await)
        }
        Some(other) => panic!("nothing asks {other}"),
    };
    let answer = answered.map(|answered| match answered {
        Ok(ok) => json!({ "ok": ok }),
        Err(refused) => json!({ "error": { "code": refused.code, "message": refused.message } }),
    });
    if given["starts"] == true {
        tasks.start(Default::default()).await;
    }
    // Until nothing more happens.
    let (mut quiet, mut noted) = (0, 0);
    while quiet < 200 {
        tokio::task::yield_now().await;
        if rest.clock.sleepers() > 0 {
            rest.clock.advance(MINUTES).await;
            quiet = 0;
        }
        let now = stage.log.lock().unwrap().len();
        quiet = if now == noted { quiet + 1 } else { 0 };
        noted = now;
    }
    let mut tasks = stage.state()["tasks"].take();
    for task in tasks.as_array_mut().unwrap() {
        task.as_object_mut().unwrap().remove("open");
    }
    let log = std::mem::take(&mut *stage.log.lock().unwrap());
    json!({ "answer": answer, "log": log, "tasks": tasks })
}

fn shown(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap()
}

#[tokio::test]
async fn tasks_are_followed_as_upstream_does() {
    let mut recorded: Value = serde_json::from_str(RECORDED).unwrap();
    // The other machine is asked in upstream's words. What is written into a
    // thread here is for its agent.
    for case in recorded["cases"].as_array_mut().unwrap() {
        let log = case["expected"]["log"].as_array_mut().unwrap();
        let written = log.iter_mut().filter(|entry| entry.get("call").is_none());
        written.for_each(talia_agent_names::told);
    }
    let mut wrong = Vec::new();
    for case in rows(&recorded["cases"]) {
        let mine = play(case).await;
        let theirs = &case["expected"];
        if mine != *theirs {
            let name = case["name"].as_str().unwrap();
            let (mine, theirs) = (shown(&mine), shown(theirs));
            wrong.push(format!("{name}\n--- mine\n{mine}\n--- upstream\n{theirs}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ\n{}",
        wrong.len(),
        wrong.join("\n\n")
    );
}
