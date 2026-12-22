//! `delegate_task` to a linked environment: the calls it makes there and the
//! task it records, as `RemoteDelegation.ts` did against the same script
//! (`crates/talia-peers/tests/upstream/record-tasks.sh`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_contracts::OrchestrationV2RemoteTaskChild as RemoteChild;
use talia_kernel::testing::id;
use talia_kernel::{
    AgentCaller, AgentToolFailure, Cause, DelegatedTasks, LinkedCall, LinkedEnvironment,
    LinkedEnvironments, ProjectFolders, RemoteTasks,
};
use talia_model::*;

use crate::compare::{numbered, rows, same_events};
use crate::world::{World, answer};

const RECORDED: &str = include_str!("../upstream/delegate-there.json");

/// The other side of the script, and what followed it here.
pub struct Linked {
    given: Value,
    answers: Mutex<Vec<Value>>,
    log: Mutex<Vec<Value>>,
    /// Told when the thread runs there, before the answer arrives.
    launched: tokio::sync::Notify,
    go_on: tokio::sync::Notify,
}

impl Linked {
    fn of(given: &Value) -> Arc<Self> {
        Arc::new(Self {
            given: given.clone(),
            answers: Mutex::new(rows(&given["answers"]).to_vec()),
            log: Mutex::default(),
            launched: Default::default(),
            go_on: Default::default(),
        })
    }

    fn note(&self, entry: Value) {
        self.log.lock().unwrap().push(entry);
    }
}

#[async_trait]
impl LinkedEnvironments for Linked {
    async fn call(&self, call: LinkedCall) -> Result<Value, AgentToolFailure> {
        assert_eq!(call.environment_id, "environment-there");
        assert_eq!(call.request_namespace, "credential:1");
        assert_eq!(call.follower, None);
        assert_eq!(call.sender.unwrap()["threadId"], "thread:parent");
        self.note(json!({ "call": { "tool": call.tool, "input": call.arguments } }));
        let next = self.answers.lock().unwrap().remove(0);
        if call.tool == "t3_thread_launch" && self.given["refuse"].is_object() {
            self.launched.notify_one();
            self.go_on.notified().await;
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
        unreachable!()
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
impl RemoteTasks for Linked {
    fn follow(&self, parent: &ThreadId, task: &NodeId) {
        self.note(json!({ "follows": [parent, task] }));
    }
    async fn abandon(&self, parent: &ThreadId, child: &RemoteChild) {
        self.note(json!({ "abandons": [parent, child.thread_id] }));
    }
    async fn follow_up(
        &self,
        _: &ThreadId,
        _: &str,
        _: &Map<String, Value>,
        _: Value,
    ) -> Result<Value, AgentToolFailure> {
        unreachable!()
    }
    async fn cancel(
        &self,
        _: &AgentCaller,
        task: &Subagent,
        reason: Option<&str>,
        key: Option<&str>,
    ) -> Result<Value, AgentToolFailure> {
        Ok(json!({ "taskId": task.id, "status": "cancel_requested", "asked": [reason, key] }))
    }
    async fn run_status(&self, _: &AgentCaller, _: &Subagent) -> Option<String> {
        self.given["runStatus"].as_str().map(str::to_owned)
    }
}

#[async_trait]
impl ProjectFolders for Linked {
    async fn workspace_root(&self, _: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(Some("/workspace".to_owned()))
    }
    async fn repository_key(&self, folder: &str) -> Option<String> {
        assert_eq!(folder, "/workspace");
        self.given["repository"].as_str().map(str::to_owned)
    }
}

/// Changes the stored record of the first row of a table.
fn change(start: &mut Value, table: &str, change: impl FnOnce(&mut Value)) {
    let row = &mut start["before"]["tables"][table][0];
    let mut record = serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap();
    change(&mut record);
    if !row["status"].is_null() {
        row["status"] = record["status"].clone();
    }
    row["payload_json"] = json!(record.to_string());
}

const RUNS: &str = "orchestration_v2_projection_runs";

/// The recorded tables, with the case's parent, run and agents.
fn start_of(case: &Value) -> Value {
    let mut start = answer("remote-request");
    change(
        &mut start,
        "orchestration_v2_projection_threads",
        |thread| {
            for key in ["modelSelection", "runtimeMode", "interactionMode"] {
                thread[key] = case["parent"][key].clone();
            }
        },
    );
    change(&mut start, RUNS, |run| {
        run["status"] = case["runs"][0]["status"].clone();
    });
    if !case["providers"].is_null() {
        let mut provider = answer("tool-status-running")["catalog"][0].clone();
        let mut model = provider["models"][0].clone();
        model["capabilities"] = case["providers"][0]["models"][0]["capabilities"].clone();
        provider["instanceId"] = json!("claudeAgent");
        provider["models"] = json!([model]);
        start["catalog"] = json!([provider]);
    }
    start
}

fn caller(case: &Value) -> AgentCaller {
    AgentCaller {
        thread_id: id("thread:parent"),
        instance_id: id(case["caller"].as_str().unwrap_or("claudeAgent")),
        request_namespace: "credential:1".to_owned(),
        may_orchestrate: true,
        environment_id: "environment:here".to_owned(),
    }
}

/// What a call answers, its log, and the events it stored.
async fn delegate(case: &Value) -> (Result<Value, AgentToolFailure>, Vec<Value>, Vec<Value>) {
    let linked = Linked::of(case);
    let world = World::linked(&start_of(case), Some(linked.clone())).await;
    let from = world.last_sequence().await;
    let input = case["asks"]["input"].as_object().unwrap().clone();
    let (this, caller) = (world.services.reactor.clone(), caller(case));
    let call = tokio::spawn(async move { this.delegate(&caller, input).await });
    if case["refuse"].is_object() {
        // The parent's turn ends while the launch is on its way, so the task
        // cannot be recorded.
        linked.launched.notified().await;
        let runs = world
            .rows(&format!("SELECT payload_json FROM {RUNS}"))
            .await;
        let mut run: Value =
            serde_json::from_str(runs[0]["payload_json"].as_str().unwrap()).unwrap();
        run["status"] = json!("completed");
        run["completedAt"] = json!("1970-01-01T00:00:01.000Z");
        let event = json!({
            "id": "event:ended", "type": "run.updated", "threadId": "thread:parent",
            "runId": run["id"], "occurredAt": "1970-01-01T00:00:01.000Z", "payload": run,
        });
        world
            .store(vec![serde_json::from_value(event).unwrap()])
            .await;
        linked.go_on.notify_one();
    }
    while !call.is_finished() {
        tokio::task::yield_now().await;
        if world.clock.sleepers() > 0 {
            world.clock.advance(Duration::from_secs(60)).await;
        }
    }
    let log = std::mem::take(&mut *linked.log.lock().unwrap());
    (call.await.unwrap(), log, world.events_after(from).await)
}

/// The first id made up here is the key of the call, `uuid-1` there.
fn keyed(text: &str) -> String {
    text.replace("ffffffff-0000-4000-8000-000000000000", "uuid-1")
}

#[tokio::test]
async fn tasks_leave_as_upstreams_do() {
    let recorded: Value = serde_json::from_str(RECORDED).unwrap();
    for case in rows(&recorded["cases"]) {
        let name = case["name"].as_str().unwrap();
        let (mine, log, events) = delegate(case).await;
        let expected = &case["expected"];

        let calls = |log: &[Value], tools: bool| -> Vec<Value> {
            { log.iter() }
                .filter(|entry| {
                    let tool = entry["call"]["tool"].as_str();
                    let is_ours =
                        !matches!(tool, None | Some("t3_thread_wait" | "t3_thread_interrupt"));
                    is_ours == tools
                })
                .cloned()
                .collect()
        };
        let sent: Value =
            serde_json::from_str(&keyed(&json!(calls(&log, true)).to_string())).unwrap();
        let theirs = rows(&expected["log"]);
        assert_eq!(sent, json!(calls(theirs, true)), "{name}: calls");

        let command = theirs.iter().find_map(|entry| entry.get("command"));
        if let Err(refused) = &mine {
            let refused = json!({ "code": refused.code, "message": refused.message });
            assert_eq!(refused, expected["answer"]["error"], "{name}");
            let after = match command {
                Some(_) => vec![json!({ "abandons": ["thread:parent", "thread:there"] })],
                None => Vec::new(),
            };
            assert_eq!(calls(&log, false), after, "{name}");
            continue;
        }
        let mine = mine.unwrap();
        assert!(expected["answer"]["ok"].is_object(), "{name}: {mine}");
        let follows = json!({ "follows": ["thread:parent", mine["taskId"]] });
        assert_eq!(calls(&log, false), [follows], "{name}");
        assert_eq!(mine["status"], "running", "{name}");
        let child = &command.unwrap()["remoteChild"];
        for key in ["environmentId", "threadId", "label"] {
            assert_eq!(mine["remoteChild"][key], child[key], "{name}");
        }

        // Upstream's own command stores the same.
        let start = start_of(case);
        let world = World::of(&start).await;
        let from = world.last_sequence().await;
        let command: InternalCommand = serde_json::from_value(command.unwrap().clone()).unwrap();
        world.dispatch(command.into()).await.unwrap();
        let theirs = world.events_after(from).await;
        let events: Vec<Value> = { events.iter() }
            .take(theirs.len())
            .map(|event| serde_json::from_str(&keyed(&event.to_string())).unwrap())
            .collect();
        let known = start["before"].to_string();
        let shown = |events: &[Value]| {
            let lines: Vec<String> = events.iter().map(Value::to_string).collect();
            numbered(&lines.join("\n"), &known)
        };
        if shown(&events) != shown(&theirs) {
            same_events(&start, &events, &theirs);
        }
    }
}

/// The run there tells how far a task is, and its cancel is the follower's.
#[tokio::test]
async fn a_task_there_is_asked_for_and_cancelled_there() {
    let start = answer("tool-status-remote-running");
    let linked = Linked::of(&json!({ "runStatus": "starting" }));
    let world = World::linked(&start, Some(linked)).await;
    let (tasks, caller) = (&world.services.reactor, caller(&json!({})));
    let task: NodeId = id(start["tool"]["arguments"]["taskId"].as_str().unwrap());
    let read = tasks.status(&caller, &task).await.unwrap();
    assert_eq!(read["status"], "starting");

    let cancel = json!({ "taskId": task, "reason": "Not needed", "clientRequestId": "1" });
    let cancel = tasks.cancel(&caller, cancel.as_object().unwrap().clone());
    let expected = json!({
        "taskId": task, "status": "cancel_requested", "asked": ["Not needed", "1"],
    });
    assert_eq!(cancel.await.unwrap(), expected);
}
