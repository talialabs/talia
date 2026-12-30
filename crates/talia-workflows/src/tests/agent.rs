//! The agent step against threads that stand in for the server's: what it
//! starts, what it takes for the result, and what a restart or a cancel does
//! to the turn.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_kernel::testing::FakeReads;
use talia_kernel::{
    AgentCaller, AgentToolFailure, Cause, DispatchError, DispatchOptions, Dispatched, Dispatcher,
    LinkedCall, LinkedEnvironment, LinkedEnvironments, ReadError, Reads, RecordFilter,
    ServerLaunch, ServerLaunches, SettingsReader, StoredEffect, ThreadGuard, WorkflowLaunch,
};
use talia_model::{
    Command, RecordField, Thread, ThreadId, ThreadRecords, Timestamp, TurnItem, TurnItemId,
};
use talia_prims::Clock as _;
use talia_shell::{ProjectChange, ProjectShells};
use tokio::sync::watch;

use super::{World, world_of};
use crate::opened::Forge;
use crate::store;
use crate::turns::Agents;

/// An agent asked for a result, whose failure the body takes or not.
pub(super) const REVIEW: &str = r#"import { appendFileSync } from "node:fs";
const { workflow, agent } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    const review = yield* agent("review", {
      project: "/work/one",
      brief: "Look",
      returns: Schema.Struct({ ok: Schema.Boolean }),
    });
    appendFileSync(dir + "/log", "ok=" + review.value.ok);
    return review.value;
  }),
);
"#;

pub(super) struct Fake {
    threads: Mutex<FakeReads>,
    /// Every launch asked for: the command and the thread it was asked under.
    pub(super) launches: Mutex<Vec<(String, String)>>,
    commands: Mutex<Vec<Value>>,
    /// A launch is answered once this is `true`.
    pub(super) answering: watch::Sender<bool>,
    /// The next launch is never answered: the server it was asked of dies
    /// first.
    dies: AtomicBool,
    restarting: Mutex<HashSet<String>>,
}

fn run_json(thread: &str, ordinal: u64, message: &str, status: &str) -> Value {
    json!({
        "id": format!("run:{thread}:{ordinal}"),
        "threadId": thread,
        "ordinal": ordinal,
        "providerInstanceId": "codex",
        "modelSelection": { "instanceId": "codex", "model": "gpt-5.4" },
        "providerThreadId": null,
        "userMessageId": message,
        "rootNodeId": format!("node:{thread}:{ordinal}"),
        "activeAttemptId": null,
        "status": status,
        "requestedAt": "2026-01-01T00:00:00.000Z",
        "startedAt": "2026-01-01T00:00:00.000Z",
        "completedAt": null,
        "checkpointId": null,
        "contextHandoffId": null,
        "outputSchema": { "type": "object" },
    })
}

impl Fake {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            threads: Mutex::new(FakeReads {
                threads: HashMap::new(),
            }),
            launches: Mutex::default(),
            commands: Mutex::default(),
            answering: watch::Sender::new(true),
            dies: AtomicBool::new(false),
            restarting: Mutex::default(),
        })
    }

    fn add_thread(&self, id: &str) {
        let thread: Thread = serde_json::from_value(json!({
            "createdBy": "system",
            "creationSource": "server",
            "id": id,
            "projectId": "project:one",
            "title": "t",
            "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "gpt-5.4" },
            "runtimeMode": "full-access",
            "interactionMode": "default",
            "branch": null,
            "worktreePath": null,
            "activeProviderThreadId": null,
            "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id },
            "forkedFrom": null,
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-01T00:00:00.000Z",
            "archivedAt": null,
            "settledOverride": null,
            "settledAt": null,
            "lastVisitedAt": null,
            "deletedAt": null,
        }))
        .unwrap();
        let mut reads = self.threads.lock().unwrap();
        reads
            .threads
            .insert(thread.id.clone(), ThreadRecords::of(thread));
    }

    fn add_run(&self, thread: &str, message: &str, status: &str) {
        let mut reads = self.threads.lock().unwrap();
        let records = reads
            .threads
            .get_mut(&ThreadId::new(thread).unwrap())
            .unwrap();
        let ordinal = records.runs.len() as u64 + 1;
        let run = run_json(thread, ordinal, message, status);
        records.runs.push(serde_json::from_value(run).unwrap());
    }

    /// Ends the run `ordinal` of the thread as `status`, with `output` submitted.
    pub(super) fn end(&self, thread: &str, ordinal: u64, status: &str, output: Option<Value>) {
        let mut reads = self.threads.lock().unwrap();
        let records = reads
            .threads
            .get_mut(&ThreadId::new(thread).unwrap())
            .unwrap();
        let index = usize::try_from(ordinal).unwrap() - 1;
        let mut run = serde_json::to_value(&records.runs[index]).unwrap();
        run["status"] = json!(status);
        if let Some(output) = output {
            run["output"] = json!({ "value": output, "submittedAt": "2026-01-01T00:00:01.000Z" });
        }
        records.runs[index] = serde_json::from_value(run).unwrap();
    }

    /// The run `ordinal` goes on with the turn of `source`, and ended at `at`.
    fn continues(&self, thread: &str, ordinal: u64, source: u64, at: i64) {
        let mut reads = self.threads.lock().unwrap();
        let records = reads
            .threads
            .get_mut(&ThreadId::new(thread).unwrap())
            .unwrap();
        let index = usize::try_from(ordinal).unwrap() - 1;
        let mut run = serde_json::to_value(&records.runs[index]).unwrap();
        run["restartContinuationOfRunId"] = json!(format!("run:{thread}:{source}"));
        run["completedAt"] = serde_json::to_value(Timestamp::from_epoch_millis(at)).unwrap();
        records.runs[index] = serde_json::from_value(run).unwrap();
    }

    fn statuses(&self, thread: &str) -> Vec<String> {
        let reads = self.threads.lock().unwrap();
        let records = &reads.threads[&ThreadId::new(thread).unwrap()];
        { records.runs.iter() }
            .map(|run| {
                serde_json::to_value(run.status)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    /// The thread the step made.
    pub(super) fn made(&self) -> String {
        self.launches.lock().unwrap()[0].1.clone()
    }

    fn threads_made(&self) -> usize {
        self.threads.lock().unwrap().threads.len()
    }

    fn sent(&self, kind: &str) -> Vec<Value> {
        let commands = self.commands.lock().unwrap().clone();
        { commands.into_iter() }
            .filter(|command| command["type"] == kind)
            .collect()
    }

    fn agents(self: &Arc<Self>) -> Agents {
        Agents {
            launches: self.clone(),
            dispatcher: self.clone(),
            reads: self.clone(),
            providers: None,
            projects: self.clone(),
            worktrees: None,
            linked: None,
            environment: "here".to_owned(),
        }
    }
}

#[async_trait]
impl ServerLaunches for Fake {
    async fn launch_for_server(&self, _launch: ServerLaunch) -> Result<ThreadId, String> {
        Err("not asked".to_owned())
    }

    async fn launch_for_workflow(&self, launch: WorkflowLaunch) -> Result<ThreadId, String> {
        let input = serde_json::to_value(&launch.input).unwrap();
        let thread = input["threadId"].as_str().unwrap().to_owned();
        let command = input["commandId"].as_str().unwrap().to_owned();
        let message = input["initialMessage"]["messageId"].as_str().unwrap();
        self.launches
            .lock()
            .unwrap()
            .push((command, thread.clone()));
        let id = ThreadId::new(thread.as_str()).unwrap();
        // As the server's: the same command makes the thread once.
        if !self.threads.lock().unwrap().threads.contains_key(&id) {
            self.add_thread(&thread);
            self.add_run(&thread, message, "running");
        }
        if self.dies.swap(false, Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let mut answering = self.answering.subscribe();
        answering.wait_for(|answers| *answers).await.unwrap();
        Ok(id)
    }
}

#[async_trait]
impl Dispatcher for Fake {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Client(command) = command else {
            panic!("not a client's command");
        };
        let command = serde_json::to_value(*command).unwrap();
        self.commands.lock().unwrap().push(command.clone());
        let thread = command["threadId"].as_str().unwrap();
        if command["type"] == "thread.issue.link" {
        } else if command["type"] == "message.dispatch" {
            self.add_run(thread, command["messageId"].as_str().unwrap(), "running");
        } else {
            let run = command["runId"].as_str().unwrap();
            let ordinal = run.rsplit(':').next().unwrap().parse().unwrap();
            self.end(thread, ordinal, "interrupted", None);
        }
        Ok(Dispatched {
            sequence: 1,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, _thread_id: &ThreadId) -> ThreadGuard {
        panic!("no lock is taken");
    }
}

#[async_trait]
impl Reads for Fake {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        let threads = self.threads.lock().unwrap().clone();
        threads.find_thread(thread_id).await
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let threads = self.threads.lock().unwrap().clone();
        threads.thread_records(thread_id, fields, filter).await
    }

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }

    async fn effect_is_unsettled(&self, effect_id: &str) -> Result<bool, ReadError> {
        Ok(self.restarting.lock().unwrap().contains(effect_id))
    }

    async fn stored_effect(&self, _effect_id: &str) -> Result<Option<StoredEffect>, ReadError> {
        Ok(None)
    }
}

#[async_trait]
impl ProjectShells for Fake {
    fn changes(&self, _after_sequence: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        futures_util::stream::pending().boxed()
    }

    async fn list(&self) -> Result<Vec<talia_contracts::OrchestrationProjectShell>, Cause> {
        Ok(vec![
            serde_json::from_value(json!({
                "id": "project:one",
                "title": "One",
                "workspaceRoot": "/work/one",
                "defaultModelSelection": { "instanceId": "codex", "model": "gpt-5.4" },
                "scripts": [],
                "createdAt": "2026-01-01T00:00:00.000Z",
                "updatedAt": "2026-01-01T00:00:00.000Z",
            }))
            .unwrap(),
        ])
    }
}

struct On;

impl SettingsReader for On {
    fn current(&self) -> Arc<ServerSettings> {
        let held = json!({ "workflowsEnabled": true });
        Arc::new(serde_json::from_value(held).unwrap())
    }
}

/// A world whose agent steps act on `fake`.
pub(super) async fn with_agents(source: &str, fake: &Arc<Fake>) -> Option<World> {
    let mut world = world_of(source).await?;
    world.outside.settings = Some(Arc::new(On));
    world.outside.agents = Some(fake.agents());
    world.restart().await;
    Some(world)
}

impl World {
    /// Lets time pass for the watch until `done`.
    pub(super) async fn watched(&self, what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            self.clock.advance(Duration::from_millis(250)).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what} never came");
    }

    pub(super) async fn ends(&self, run: &str, status: &str) {
        for _ in 0..500 {
            if self.status(run).await == status {
                return;
            }
            self.clock.advance(Duration::from_millis(250)).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{status} never came: {}", self.status(run).await);
    }

    async fn step(&self, run: &str) -> (String, Option<String>) {
        let run = run.to_owned();
        self.store
            .read(move |conn| -> talia_store::Result<_> {
                let steps = store::steps(conn, &run)?;
                let step = steps.into_iter().next().unwrap();
                Ok((step.status, step.detail))
            })
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn a_restart_between_the_launch_and_its_record_starts_no_second_agent() {
    let fake = Fake::new();
    let Some(mut world) = with_agents(REVIEW, &fake).await else {
        return;
    };
    fake.dies.store(true, Ordering::SeqCst);
    let run = world.start("k").await;
    until_launched(&fake, 1).await;

    world.restart().await;
    until_launched(&fake, 2).await;
    let asked = fake.launches.lock().unwrap().clone();
    assert_eq!(asked[0], asked[1], "the same ids, so the server starts one");
    assert_eq!(fake.threads_made(), 1);

    world.ends(&run, "waiting").await;
    fake.end(&fake.made(), 1, "completed", Some(json!({ "ok": true })));
    world.ends(&run, "completed").await;
    assert_eq!(world.log(), "ok=true");
    assert_eq!(world.step(&run).await.0, "completed");

    // Neither is it asked anything again.
    world.restart().await;
    assert_eq!(fake.launches.lock().unwrap().len(), 2);
}

async fn until_launched(fake: &Arc<Fake>, times: usize) {
    super::until("the launch", || {
        fake.launches.lock().unwrap().len() >= times
    })
    .await;
}

#[tokio::test]
async fn a_turn_watched_when_the_server_stops_is_watched_by_the_next() {
    let fake = Fake::new();
    let Some(mut world) = with_agents(REVIEW, &fake).await else {
        return;
    };
    let run = world.start("k").await;
    world.ends(&run, "waiting").await;
    let thread = fake.made();

    // A restart cuts the turn, and the server goes on with it in another run.
    world.engine.stop().await;
    fake.end(&thread, 1, "interrupted", None);
    let going_on = format!("effect:restart-continuation:run:{thread}:1");
    fake.restarting.lock().unwrap().insert(going_on.clone());
    world.restart().await;
    world.clock.advance(Duration::from_secs(5)).await;
    assert_eq!(world.status(&run).await, "waiting", "it is not over yet");

    fake.add_run(&thread, "message:going-on", "running");
    {
        let mut reads = fake.threads.lock().unwrap();
        let id = ThreadId::new(thread.as_str()).unwrap();
        let records = reads.threads.get_mut(&id).unwrap();
        let mut next = serde_json::to_value(&records.runs[1]).unwrap();
        next["restartContinuationOfRunId"] = json!(format!("run:{thread}:1"));
        records.runs[1] = serde_json::from_value(next).unwrap();
    }
    fake.restarting.lock().unwrap().remove(&going_on);
    fake.end(&thread, 2, "completed", Some(json!({ "ok": false })));
    world.ends(&run, "completed").await;
    assert_eq!(world.log(), "ok=false");
    assert_eq!(fake.launches.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_cancel_between_the_launch_and_its_record_still_stops_the_turn() {
    let fake = Fake::new();
    let Some(world) = with_agents(REVIEW, &fake).await else {
        return;
    };
    fake.answering.send_replace(false);
    let run = world.start("k").await;
    until_launched(&fake, 1).await;

    world.engine.cancel(&run, None).await.unwrap();
    assert_eq!(
        world.step(&run).await.0,
        "running",
        "its turn is not known yet"
    );
    assert!(fake.sent("run.interrupt").is_empty());

    fake.answering.send_replace(true);
    world
        .watched("the stop", || !fake.sent("run.interrupt").is_empty())
        .await;
    assert_eq!(fake.statuses(&fake.made()), ["interrupted"]);
    for _ in 0..100 {
        if world.step(&run).await.0 != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let cancelled = ("failed".to_owned(), Some("cancelled".to_owned()));
    assert_eq!(world.step(&run).await, cancelled);
}

/// A restart cut the turn, and the try to go on with it failed before it
/// reached the agent. Another follows, which a cancel has to stop too.
#[tokio::test]
async fn a_cancel_waits_for_the_next_try_of_a_continuation() {
    let fake = Fake::new();
    let Some(world) = with_agents(REVIEW, &fake).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    let thread = fake.made();
    fake.end(&thread, 1, "interrupted", None);
    fake.add_run(&thread, "message:continued", "failed");
    fake.continues(&thread, 2, 1, world.clock.now_millis());

    // The next try is not stored yet.
    world.engine.cancel(&run, None).await.unwrap();
    assert!(fake.sent("run.interrupt").is_empty());
    assert_eq!(world.step(&run).await.0, "running");

    fake.add_run(&thread, "message:again", "running");
    fake.continues(&thread, 3, 2, world.clock.now_millis());
    world.engine.recover_cancels().await.unwrap();
    assert_eq!(
        fake.statuses(&thread),
        ["interrupted", "failed", "interrupted"]
    );
}

#[tokio::test]
async fn a_cancel_stops_the_turn_the_run_started_and_no_later_one() {
    let fake = Fake::new();
    let Some(world) = with_agents(REVIEW, &fake).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    let thread = fake.made();
    // The agent's turn is over, and a person has written to the thread since.
    fake.end(&thread, 1, "completed", None);
    fake.add_run(&thread, "message:person", "running");

    world.engine.cancel(&run, None).await.unwrap();
    assert!(fake.sent("run.interrupt").is_empty());
    assert_eq!(fake.statuses(&thread), ["completed", "running"]);
    assert_eq!(world.step(&run).await.0, "failed");
}

#[tokio::test]
async fn a_turn_without_its_result_is_asked_again_and_then_pauses_the_run() {
    let fake = Fake::new();
    let Some(world) = with_agents(REVIEW, &fake).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    let thread = fake.made();
    for ordinal in 1..=3 {
        world
            .watched("the turn", || fake.statuses(&thread).len() >= ordinal)
            .await;
        fake.end(&thread, ordinal as u64, "completed", None);
    }
    world.ends(&run, "paused").await;
    let asked = fake.sent("message.dispatch");
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!(
        asked[0]["text"],
        "Your turn ended without an accepted result. Do not redo the work: call \
         `t3_submit_output` now with the result of what you did."
    );
    assert_eq!(
        asked[0]["dispatchMode"],
        json!({ "type": "queue_after_active" })
    );
    let (status, detail) = world.step(&run).await;
    assert_eq!(status, "failed");
    assert_eq!(
        detail.unwrap(),
        "the agent did not return a result: its turn ended with none accepted"
    );

    // Resuming starts the job again, in a thread of its own.
    world.engine.resume(&run).await.unwrap();
    until_launched(&fake, 2).await;
    assert_eq!(fake.threads_made(), 2);
    let second = fake.launches.lock().unwrap()[1].1.clone();
    fake.end(&second, 1, "completed", Some(json!({ "ok": true })));
    world.ends(&run, "completed").await;
    assert_eq!(world.log(), "ok=true");
}

#[tokio::test]
async fn an_agent_past_its_time_is_stopped() {
    let source = r#"import { appendFileSync } from "node:fs";
const { workflow, agent } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    const slow = yield* agent.try("slow", { project: "project:one", brief: "Look", timeout: "90 seconds" });
    appendFileSync(dir + "/log", slow.reason);
    return null;
  }),
);
"#;
    let fake = Fake::new();
    let Some(world) = with_agents(source, &fake).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    world.clock.advance(Duration::from_secs(91)).await;
    world.ends(&run, "completed").await;
    assert_eq!(fake.statuses(&fake.made()), ["interrupted"]);
    assert_eq!(
        world.log(),
        "the agent's turn was stopped: it was not done after 1m 30s"
    );
}

/// The tools of a linked environment: its one turn ends when `over` says.
struct Far {
    calls: Mutex<Vec<(String, Value)>>,
    over: watch::Sender<bool>,
    /// How it now fails: with this code, or `blank` for an answer that names
    /// no thread.
    fails: Mutex<&'static str>,
    /// What the next waits for the turn say, before the others hold: `down`,
    /// or `works` for a turn still at work.
    waits: Mutex<VecDeque<&'static str>>,
}

impl Far {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::default(),
            over: watch::Sender::new(false),
            fails: Mutex::default(),
            waits: Mutex::default(),
        })
    }

    fn calls(&self, tool: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|(name, _)| name == tool)
            .map(|(_, arguments)| arguments.clone())
            .collect()
    }
}

#[async_trait]
impl LinkedEnvironments for Far {
    async fn call(&self, call: LinkedCall) -> Result<Value, AgentToolFailure> {
        assert_eq!(call.environment_id, "laptop");
        let arguments = Value::Object(call.arguments);
        self.calls
            .lock()
            .unwrap()
            .push((call.tool.clone(), arguments.clone()));
        let fails = *self.fails.lock().unwrap();
        match fails {
            "" => {}
            "blank" if call.tool == "t3_thread_launch" => {
                return Ok(json!({ "threadId": " ", "runId": "r1" }));
            }
            "blank" => {}
            code => {
                return Err(AgentToolFailure {
                    code,
                    message: "no route".to_owned(),
                });
            }
        }
        Ok(match call.tool.as_str() {
            "t3_project_list" => json!({ "projects": [], "nextCursor": null }),
            "t3_project_create" => json!({ "id": "p9" }),
            "t3_thread_launch" => json!({ "threadId": "far:1", "runId": "r1" }),
            "t3_thread_wait" => {
                let said = self.waits.lock().unwrap().pop_front();
                match said {
                    Some("works") => {
                        return Ok(json!({ "timedOut": true, "runId": "r1", "status": "running" }));
                    }
                    Some(_) => {
                        return Err(AgentToolFailure {
                            code: "orchestration_error",
                            message: "no route".to_owned(),
                        });
                    }
                    None => {}
                }
                let mut over = self.over.subscribe();
                over.wait_for(|over| *over).await.unwrap();
                json!({ "timedOut": false, "runId": "r1", "status": "completed" })
            }
            "t3_thread_read" if arguments["view"] == "messages" => json!({
                "items": [{
                    "type": "assistant_message", "runId": "r1", "itemId": "i", "text": "Done there",
                }],
                "hasMore": false, "nextPosition": null, "earlierPosition": null,
            }),
            "t3_thread_read" => {
                json!({ "items": [], "recentRuns": [{ "runId": "r1", "status": "completed" }] })
            }
            "t3_thread_interrupt" => json!({ "status": "interrupt_requested" }),
            other => panic!("{other} was not expected"),
        })
    }

    async fn list(&self) -> Result<Vec<Value>, AgentToolFailure> {
        Ok(Vec::new())
    }

    async fn find(&self, _: &str) -> Result<Option<LinkedEnvironment>, AgentToolFailure> {
        Ok(None)
    }

    async fn waits_by_run(&self, _: &str) -> Result<bool, AgentToolFailure> {
        Ok(true)
    }

    async fn unlink(&self, _: &str) -> Result<Value, AgentToolFailure> {
        Ok(Value::Null)
    }

    async fn ask_for_link(
        &self,
        _: &AgentCaller,
        _: serde_json::Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        Ok(Value::Null)
    }
}

const FAR: &str = r#"import { appendFileSync } from "node:fs";
const { workflow, agent } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    const far = yield* agent("far", { project: "/there/app", brief: "Look", environment: "laptop" });
    appendFileSync(dir + "/log", far.value + " on " + far.thread.environment);
  }),
);
"#;

async fn with_far(fake: &Arc<Fake>, far: &Arc<Far>) -> Option<World> {
    with_source(FAR, fake, far).await
}

async fn with_source(source: &str, fake: &Arc<Fake>, far: &Arc<Far>) -> Option<World> {
    let mut world = with_agents(source, fake).await?;
    world.outside.agents = Some(Agents {
        linked: Some(far.clone()),
        ..fake.agents()
    });
    world.restart().await;
    Some(world)
}

#[tokio::test]
async fn an_agent_in_a_linked_environment_is_started_once_and_seen_out_after_a_restart() {
    let (fake, far) = (Fake::new(), Far::new());
    let Some(mut world) = with_far(&fake, &far).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    world.restart().await;
    world.engine.sweep().await.unwrap();
    far.over.send_replace(true);
    world.ends(&run, "completed").await;
    assert_eq!(world.log(), "Done there on laptop");

    let launched = far.calls("t3_thread_launch");
    assert_eq!(launched.len(), 1, "{launched:?}");
    assert_eq!(launched[0]["projectId"], "p9");
    assert_eq!(launched[0]["message"], "Look");
    assert_eq!(
        launched[0]["workflowRun"],
        json!({ "environmentId": "here", "runId": run, "workflow": "t", "step": "far" })
    );
    assert_eq!(
        far.calls("t3_project_create"),
        [json!({ "title": "app", "workspaceRoot": "/there/app" })]
    );
    assert!(fake.launches.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_step_waits_for_a_machine_out_of_reach_and_its_turn_never_runs_twice() {
    const ROUND: usize = 6;
    let source = FAR.replace("agent(", "agent.try(").replace(
        r#"far.value + " on " + far.thread.environment"#,
        "far.value ?? far.reason",
    );
    let down = |rounds: usize| vec!["down"; rounds * ROUND];
    let lost = "the agent's turn was cut short: Environment laptop refused t3_thread_wait: \
                no route; its turn may still be running";
    for (waits, said) in [
        (down(3), "Done there"),
        // Seen at work in between: a new drop, not the same one.
        ([down(3), vec!["works"], down(3)].concat(), "Done there"),
        (down(4), lost),
    ] {
        let (fake, far) = (Fake::new(), Far::new());
        let count = waits.len();
        *far.waits.lock().unwrap() = waits.into();
        far.over.send_replace(true);
        let Some(world) = with_source(&source, &fake, &far).await else {
            return;
        };
        let run = world.start("k").await;
        // The tries of one round take a minute, more than `ends` lets pass.
        for _ in 0..500 {
            if far.waits.lock().unwrap().is_empty() {
                break;
            }
            world.clock.advance(Duration::from_secs(2)).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        world.ends(&run, "completed").await;
        assert_eq!(world.log(), said, "{count}");
        assert_eq!(far.calls("t3_thread_launch").len(), 1, "{count}");
        assert!(far.calls("t3_thread_interrupt").is_empty(), "{count}");
    }
}

#[tokio::test]
async fn cancelling_a_run_stops_its_turn_in_the_linked_environment() {
    let (fake, far) = (Fake::new(), Far::new());
    let Some(world) = with_far(&fake, &far).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    world.engine.cancel(&run, None).await.unwrap();
    world
        .watched("the stop", || !far.calls("t3_thread_interrupt").is_empty())
        .await;
    assert_eq!(
        far.calls("t3_thread_interrupt")[0],
        json!({ "threadId": "far:1", "runId": "r1", "reason": "Its workflow run was cancelled" })
    );
}

#[tokio::test]
async fn a_linked_machine_that_cannot_be_used_pauses_the_run() {
    for (fails, tool, tries, said) in [
        ("orchestration_error", "t3_project_list", 6, "no route"),
        ("capability_denied", "t3_project_list", 1, "no route"),
        (
            "blank",
            "t3_thread_launch",
            6,
            "did not match this version. Update both environments.",
        ),
    ] {
        let (fake, far) = (Fake::new(), Far::new());
        *far.fails.lock().unwrap() = fails;
        let Some(world) = with_far(&fake, &far).await else {
            return;
        };
        let run = world.start("k").await;
        world.ends(&run, "paused").await;
        assert_eq!(far.calls(tool).len(), tries, "{fails}");
        let (_, detail) = world.step(&run).await;
        let detail = detail.unwrap();
        assert!(detail.contains(said), "{fails}: {detail}");
    }
}

#[tokio::test]
async fn cancel_asks_a_machine_that_is_gone_once_and_again_until_it_refuses_for_good() {
    let (fake, far) = (Fake::new(), Far::new());
    let Some(world) = with_far(&fake, &far).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    let asked = || far.calls("t3_thread_interrupt").len();
    let running = async || {
        let run = run.clone();
        world
            .store
            .read(move |conn| store::running_threads(conn, &run))
            .await
            .unwrap()
            .len()
    };

    *far.fails.lock().unwrap() = "orchestration_error";
    // Without the server's time passing: no tries with rests between them.
    world.engine.cancel(&run, None).await.unwrap();
    assert_eq!((asked(), running().await), (1, 1));
    // The sweep leaves it to the loop of its own.
    world.engine.sweep().await.unwrap();
    assert_eq!(asked(), 1);
    world.engine.recover_cancels().await.unwrap();
    assert_eq!((asked(), running().await), (2, 1));

    // Unlinked: asking again cannot help.
    *far.fails.lock().unwrap() = "capability_denied";
    world.engine.recover_cancels().await.unwrap();
    assert_eq!((asked(), running().await), (3, 0));
    world.engine.recover_cancels().await.unwrap();
    assert_eq!(asked(), 3);
}

#[tokio::test]
async fn an_agents_thread_shows_the_issue_its_job_is_about() {
    let fake = Fake::new();
    let source = REVIEW.replace(
        r#"brief: "Look","#,
        r#"brief: "Look",
      issue: { projectId: "p", tracker: "github", host: "github.com", scope: "acme/app", key: "1" },"#,
    );
    let Some(mut world) = with_agents(&source, &fake).await else {
        return;
    };
    let forge = Arc::new(super::forge::Forged::default());
    world.outside.forge = Some(Forge {
        issues: forge.clone(),
        pull_requests: forge.clone(),
        projects: forge.clone(),
    });
    world.restart().await;
    let run = world.start("k").await;
    let linked = || {
        let commands = fake.commands.lock().unwrap();
        commands
            .iter()
            .find(|command| command["type"] == "thread.issue.link")
            .cloned()
    };
    world.watched("the link", || linked().is_some()).await;
    let command = linked().unwrap();
    assert_eq!(command["threadId"], fake.made());
    assert_eq!(command["displayKey"], "#1");
    assert_eq!(command["source"], "agent");

    world.ends(&run, "waiting").await;
    fake.end(&fake.made(), 1, "completed", Some(json!({ "ok": true })));
    world.ends(&run, "completed").await;
    let touched = world
        .store
        .read(move |conn| store::references(conn, &run))
        .await
        .unwrap();
    assert_eq!(touched[0].kind, "issue");
    assert_eq!(touched[0].steps_json, r#"["review"]"#);
}
