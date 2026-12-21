//! The sessions between the crates they work with in the server, on a real
//! database: a message starts a run, the run opens a session, and what the
//! agent says ends in the thread's records. Only the agent is played.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{App, Feature, Need, Registry, assemble};
use talia_kernel::testing::{Call, CountingUuids};
use talia_kernel::*;
use talia_model::*;
use talia_prims::{ManualClock, UuidSource};
use talia_provider::*;
use talia_store::{Options, StateDir, Store};
use tokio_util::sync::CancellationToken;

use crate::support::{self, Adapter, Agent, Catalog, id};

/// A test that waits longer than this hangs.
const PATIENCE: Duration = Duration::from_secs(30);

/// What the binary and the crates that are not here provide.
struct Rest {
    clock: ManualClock,
    store: Store,
    env: Env,
    folder: String,
    adapter: Arc<Adapter>,
    services: OnceLock<Services>,
}

struct Services {
    dispatcher: Need<dyn Dispatcher>,
    sink: Need<dyn EventSink>,
    reads: Need<dyn Reads>,
    sessions: Need<dyn Sessions>,
}

struct Defaults;

impl SettingsReader for Defaults {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::new(serde_json::from_value(json!({})).expect("the defaults"))
    }
}

struct Folder(String);

#[async_trait]
impl ProjectFolders for Folder {
    async fn workspace_root(&self, _project: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(Some(self.0.clone()))
    }
}

/// Ids that differ between two servers on one database.
struct Named(&'static str, CountingUuids);

impl UuidSource for Named {
    fn v4(&self) -> String {
        format!("{}-{}", self.0, self.1.v4())
    }
    fn v7(&self) -> String {
        format!("{}-{}", self.0, self.1.v7())
    }
}

/// Passes an interrupt to the live session, until a crate handles this effect.
struct Interrupt(Need<dyn Sessions>, Need<dyn Reads>);

#[async_trait]
impl EffectHandler for Interrupt {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _will_retry: bool,
        _cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let EffectRequest::TurnInterrupt {
            provider_session_id,
            provider_thread_id,
            provider_turn_id,
            ..
        } = &effect.request
        else {
            panic!("another effect: {:?}", effect.request);
        };
        let records = all_records(&**self.1.get(), &effect.thread_id).await;
        let threads = records.provider_threads.into_iter();
        let session = self.0.get().get(provider_session_id).await;
        let session = session.expect("a live session");
        let interrupt = InterruptTurn {
            provider_thread: { threads }
                .find(|thread| thread.id == *provider_thread_id)
                .expect("the thread"),
            provider_turn_id: provider_turn_id.clone(),
            request_runtime_restart: false,
        };
        let interrupted = session.interrupt_turn(interrupt);
        interrupted.await.expect("the agent hears it");
        Ok(())
    }
}

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "rest"
    }

    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.store.clone()));
        app.provides(Arc::new(self.env.clone()));
        app.provides::<dyn SettingsReader>(Arc::new(Defaults));
        app.provides::<dyn ProjectFolders>(Arc::new(Folder(self.folder.clone())));
        app.provides::<dyn AdapterCatalog>(Arc::new(Catalog(Arc::clone(&self.adapter))));
        let services = Services {
            dispatcher: app.needs(),
            sink: app.needs(),
            reads: app.needs(),
            sessions: app.needs(),
        };
        let interrupt = Interrupt(services.sessions.clone(), services.reads.clone());
        app.effect("provider-turn.interrupt", Arc::new(interrupt));
        assert!(self.services.set(services).is_ok(), "registered once");
    }
}

async fn all_records(reads: &dyn Reads, thread: &ThreadId) -> ThreadRecords {
    use RecordField::*;
    let fields = [
        Runs,
        Attempts,
        Nodes,
        ProviderSessions,
        ProviderThreads,
        ProviderTurns,
        Messages,
        TurnItems,
    ];
    let records = reads.thread_records(thread, &fields, RecordFilter::default());
    records.await.expect("the records")
}

/// What a test that waits in vain has to say.
fn describe(records: &ThreadRecords) -> String {
    let mut lines = Vec::new();
    macro_rules! say {
        ($($list:ident),*) => {
            $(for record in &records.$list {
                lines.push(format!("{} {}", stringify!($list), json!(record)));
            })*
        };
    }
    say!(
        runs,
        attempts,
        provider_sessions,
        provider_threads,
        provider_turns,
        turn_items
    );
    lines.join("\n")
}

struct Server {
    rest: Rest,
    app: App,
    running: CancellationToken,
}

impl Server {
    /// On the database and the project in `folder`.
    async fn start(folder: &Path, name: &'static str) -> Self {
        // Shown when the test fails: the effects report their errors there.
        let log = tracing_subscriber::fmt().with_test_writer().try_init();
        drop(log);
        let options = Options::new(StateDir::new(folder.join("state")));
        let project = folder.join("project");
        std::fs::create_dir_all(&project).expect("a folder");
        let clock = ManualClock::at(0);
        let adapter = Adapter::new(clock.clone());
        let mut behaviour = adapter.behaviour.lock().unwrap();
        behaviour.features.background_tasks_end_with_process = true;
        drop(behaviour);
        let rest = Rest {
            store: Store::open(options).await.expect("a database"),
            folder: project.display().to_string(),
            adapter,
            env: Env {
                clock: Arc::new(clock.clone()),
                uuids: Arc::new(Named(name, CountingUuids::default())),
            },
            services: OnceLock::new(),
            clock,
        };
        let app = assemble(&[
            &rest,
            &talia_fold::Fold,
            &talia_log::LogFeature,
            &talia_reads::ReadsFeature,
            &talia_engine::EngineFeature,
            &talia_sessions::SessionsFeature,
            &talia_session_effects::SessionEffects,
            &talia_run::RunFeature,
            &talia_turn_start::TurnStartFeature,
            &talia_cmd_message::CmdMessage,
            &talia_cmd_control::CmdControl,
        ]);
        let app = app.unwrap_or_else(|problems| panic!("{problems}"));
        let running = CancellationToken::new();
        for (_, feature, hook) in &app.start {
            let started = hook(running.clone()).await;
            started.unwrap_or_else(|error| panic!("{feature} does not start: {error}"));
        }
        Self { rest, app, running }
    }

    fn services(&self) -> &Services {
        self.rest.services.get().expect("registered")
    }

    async fn stop(self) {
        for (feature, hook) in &self.app.stop {
            let stopped = hook().await;
            stopped.unwrap_or_else(|error| panic!("{feature} does not stop: {error}"));
        }
        self.running.cancel();
        self.rest.store.close().await;
    }

    async fn create_thread(&self) {
        let event = support::event("thread:1", "thread.created", &support::thread("thread:1"));
        let write = Write {
            events: vec![parsed(event)],
            ..Write::default()
        };
        let written = self.services().sink.get().write(write).await;
        written.expect("the thread is stored");
    }

    async fn dispatch(&self, command: Value) {
        let command: ClientCommand = parsed(command);
        let dispatcher = self.services().dispatcher.get();
        let done = dispatcher.dispatch(command.into(), DispatchOptions::default());
        done.await.expect("the command is accepted");
    }

    async fn send(&self, number: i64) {
        self.dispatch(json!({
            "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
            "commandId": format!("command:{number}"), "threadId": "thread:1",
            "messageId": format!("message:{number}"), "text": "Hello", "attachments": [],
            "dispatchMode": { "type": "start_immediately" }, "deliveryIntent": "auto",
        }))
        .await;
    }

    /// Reads the thread until it is as the caller wants.
    async fn until(&self, what: &str, done: impl Fn(&ThreadRecords) -> bool) -> ThreadRecords {
        self.until_later(what, Duration::ZERO, done).await
    }

    /// The same, and time passes between the looks.
    async fn until_later(
        &self,
        what: &str,
        step: Duration,
        done: impl Fn(&ThreadRecords) -> bool,
    ) -> ThreadRecords {
        let last = Mutex::new(String::new());
        let wait = async {
            loop {
                let reads = &**self.services().reads.get();
                let records = all_records(reads, &id("thread:1")).await;
                if done(&records) {
                    return records;
                }
                *last.lock().unwrap() = describe(&records);
                self.rest.clock.advance(step).await;
            }
        };
        let found = tokio::time::timeout(PATIENCE, wait).await;
        found.unwrap_or_else(|_| panic!("no {what}:\n{}", last.lock().unwrap()))
    }

    async fn run(&self, number: u64, status: &str) -> ThreadRecords {
        self.until(&format!("run {number} {status}"), |records| {
            let run = records.runs.iter().find(|run| run.ordinal == number);
            run.is_some_and(|run| json!(run.status) == status)
        })
        .await
    }

    /// The nth agent process, and the turn it was asked for last.
    async fn asked(&self, agent: usize, turns: usize) -> (Arc<Agent>, StartTurn) {
        let wait = async {
            loop {
                let agent = self.rest.adapter.agents.lock().unwrap().get(agent).cloned();
                let calls = agent.iter().flat_map(|agent| agent.fake.calls());
                let started = calls.filter_map(|call| match call {
                    Call::StartTurn(turn) => Some(*turn),
                    _ => None,
                });
                if let Some(turn) = started.skip(turns - 1).last() {
                    return (agent.expect("it was asked"), turn);
                }
                let reads = self.services().reads.get();
                reads.find_thread(&id("thread:1")).await.unwrap();
            }
        };
        let asked = tokio::time::timeout(PATIENCE, wait).await;
        match asked {
            Ok(asked) => asked,
            Err(_) => {
                let reads = &**self.services().reads.get();
                let records = all_records(reads, &id("thread:1")).await;
                panic!(
                    "agent {agent} was not asked for turn {turns}:\n{}",
                    describe(&records)
                )
            }
        }
    }
}

fn parsed<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("a record")
}

const AT: &str = "1970-01-01T00:00:00.000Z";

/// The agent's side of one turn.
struct Turn {
    agent: Arc<Agent>,
    asked: StartTurn,
    id: String,
}

impl Turn {
    async fn begin((agent, asked): (Arc<Agent>, StartTurn)) -> Self {
        let turn = Self {
            id: format!("turn:{}", asked.run_ordinal),
            agent,
            asked,
        };
        turn.status("running").await;
        turn
    }

    async fn status(&self, status: &str) {
        let asked = &self.asked;
        let turn = json!({
            "id": self.id, "providerThreadId": asked.provider_thread.id,
            "nodeId": asked.root_node_id, "runAttemptId": asked.attempt_id,
            "nativeTurnRef": { "driver": "codex", "nativeId": self.id, "strength": "strong" },
            "ordinal": asked.provider_turn_ordinal, "status": status, "startedAt": AT,
            "completedAt": (status != "running").then_some(AT),
        });
        let turn = AdapterEvent::TurnUpdated {
            thread: Some(asked.thread_id.clone()),
            turn: Box::new(parsed(turn)),
            retained_requests: None,
        };
        self.agent.emit(turn).await;
    }

    async fn item(&self, name: &str, status: &str, own: Value) {
        let asked = &self.asked;
        let mut item = json!({
            "id": format!("item:{}:{name}", asked.run_ordinal), "threadId": asked.thread_id,
            "runId": asked.run_id, "nodeId": asked.root_node_id,
            "providerThreadId": asked.provider_thread.id, "providerTurnId": self.id,
            "nativeItemRef": null, "parentItemId": null, "ordinal": 0, "status": status,
            "title": null, "startedAt": AT, "updatedAt": AT,
            "completedAt": (status != "running").then_some(AT),
        });
        let own = own.as_object().expect("fields").clone();
        item.as_object_mut().expect("fields").extend(own);
        let item = AdapterEvent::TurnItemUpdated {
            item: Box::new(parsed(item)),
            rate_limited: None,
            retry_model: None,
            session_scoped: false,
        };
        self.agent.emit(item).await;
    }

    async fn command(&self, status: &str) {
        let own = json!({ "type": "command_execution", "input": "npm test" });
        self.item("command", status, own).await;
    }

    async fn end(&self, status: TerminalStatus) {
        let terminal = AdapterEvent::TurnTerminal {
            provider_thread: self.asked.provider_thread.id.clone(),
            turn: id(&self.id),
            run_ordinal: self.asked.run_ordinal,
            status,
            disposition: Disposition::Reusable,
            prompt_dropped: false,
            retained_requests: None,
        };
        self.agent.emit(terminal).await;
    }

    async fn complete(&self) {
        self.status("completed").await;
        self.end(TerminalStatus::Completed { reason: None }).await;
    }
}

/// Type, status and text of the items of a run.
fn items(records: &ThreadRecords, turn: &Turn) -> Vec<Value> {
    let items = records.turn_items.iter().map(|item| json!(item));
    items
        .filter(|item| item["runId"] == turn.asked.run_id.as_str())
        .map(|item| json!([item["type"], item["status"], item["text"]]))
        .collect()
}

fn session_statuses(records: &ThreadRecords) -> Vec<Value> {
    let sessions = records.provider_sessions.iter();
    sessions.map(|session| json!(session.status)).collect()
}

#[tokio::test]
async fn a_turn_and_an_interrupted_one_in_one_session() {
    let folder = tempfile::tempdir().expect("a folder");
    let server = Server::start(folder.path(), "a").await;
    server.create_thread().await;

    server.send(1).await;
    let turn = Turn::begin(server.asked(0, 1).await).await;
    turn.command("running").await;
    turn.command("completed").await;
    let said = json!({
        "type": "assistant_message", "messageId": "message:said", "text": "Done", "streaming": false,
    });
    turn.item("said", "completed", said).await;
    turn.complete().await;
    let records = server.run(1, "completed").await;
    assert_eq!(
        items(&records, &turn),
        [
            json!(["user_message", "completed", "Hello"]),
            json!(["command_execution", "completed", null]),
            json!(["assistant_message", "completed", "Done"]),
        ]
    );
    assert_eq!(session_statuses(&records), ["ready"]);

    server.send(2).await;
    let turn = Turn::begin(server.asked(0, 2).await).await;
    turn.command("running").await;
    server
        .until("running command", |records| {
            items(records, &turn).len() == 2
        })
        .await;
    server
        .dispatch(json!({
            "type": "run.interrupt", "commandId": "command:stop", "threadId": "thread:1",
            "runId": turn.asked.run_id,
        }))
        .await;
    let agent = Arc::clone(&turn.agent);
    let heard = || {
        let calls = agent.fake.calls();
        calls
            .iter()
            .any(|call| matches!(call, Call::InterruptTurn(_)))
    };
    server.until("interrupt", |_| heard()).await;
    turn.command("interrupted").await;
    turn.status("interrupted").await;
    turn.end(TerminalStatus::Interrupted { reason: None }).await;
    let records = server.run(2, "interrupted").await;
    assert_eq!(
        items(&records, &turn)[..2],
        [
            json!(["user_message", "completed", "Hello"]),
            json!(["command_execution", "interrupted", null]),
        ]
    );
    // The session goes on.
    assert_eq!(server.rest.adapter.agents.lock().unwrap().len(), 1);
    assert_eq!(turn.agent.closes(), 0);
    server.stop().await;
}

#[tokio::test]
async fn a_process_that_dies_and_the_next_message() {
    let folder = tempfile::tempdir().expect("a folder");
    let server = Server::start(folder.path(), "a").await;
    server.create_thread().await;

    server.send(1).await;
    let turn = Turn::begin(server.asked(0, 1).await).await;
    turn.command("running").await;
    server
        .until("running command", |records| {
            items(records, &turn).len() == 2
        })
        .await;
    turn.agent.die();
    server.run(1, "failed").await;
    let records = server
        .until("ended session and command", |records| {
            let open = items(records, &turn)
                .iter()
                .any(|item| item[1] == "running");
            session_statuses(records) == ["error"] && !open
        })
        .await;
    let ended = json!(["command_execution", "interrupted", null]);
    assert_eq!(items(&records, &turn)[1], ended);
    assert_ne!(json!(records.provider_turns[0].status), "running");

    // The same conversation in a new process.
    server.send(2).await;
    let next = Turn::begin(server.asked(1, 1).await).await;
    assert_eq!(resumed(&next.agent), Some("provider-thread:1".to_owned()));
    next.complete().await;
    let records = server.run(2, "completed").await;
    assert_eq!(session_statuses(&records), ["ready"]);
    server.stop().await;
}

/// The native id of the conversation the agent was told to continue.
fn resumed(agent: &Agent) -> Option<String> {
    agent.fake.calls().into_iter().find_map(|call| match call {
        Call::ResumeThread(resume) => {
            let native = json!(resume.provider_thread.native_thread_ref);
            Some(native["nativeId"].as_str()?.to_owned())
        }
        _ => None,
    })
}

#[tokio::test]
async fn a_restart_continues_the_conversation() {
    let folder = tempfile::tempdir().expect("a folder");
    let first = Server::start(folder.path(), "a").await;
    first.create_thread().await;
    first.send(1).await;
    let turn = Turn::begin(first.asked(0, 1).await).await;
    turn.complete().await;
    first.run(1, "completed").await;
    first.stop().await;
    assert_eq!(turn.agent.closes(), 1);

    let second = Server::start(folder.path(), "b").await;
    let records = second.until("records", |_| true).await;
    assert_eq!(session_statuses(&records), ["stopped"]);
    second.send(2).await;
    let next = Turn::begin(second.asked(0, 1).await).await;
    let opened = second.rest.adapter.opened.lock().unwrap()[0].clone();
    let before = opened.resume_from.expect("the stored session");
    assert_eq!(before.id, records.provider_sessions[0].id);
    assert_eq!(resumed(&next.agent), Some("provider-thread:1".to_owned()));
    next.complete().await;
    let records = second.run(2, "completed").await;
    assert_eq!(session_statuses(&records), ["ready"]);
    second.stop().await;
}
