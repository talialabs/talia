//! The intake against what upstream's `ThreadMessageIntake.dispatchCommand`
//! did with the same commands, records and files (`tests/upstream/intake.mjs`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{ClientSession, Feature, Need, Registry, ServerOptions, Want};
use talia_contracts::ServerSettings;
use talia_kernel::testing::{FakeReads, FakeSession, FakeSink};
use talia_kernel::{
    CommandIntake, DispatchError, DispatchOptions, Dispatched, Dispatcher, EffectRequest,
    EffectTable, Env, EventSink, KeyedLocks, PendingEffect, Reads, RejectedCommand, ReleaseReason,
    SessionError, Sessions, SettingsReader, StopListener, ThreadGuard, TurnHold, WorkspaceHolds,
};
use talia_model::{
    ClientCommand, Command, Event, EventBody, EventDraft, EventId, ProviderSessionId,
    ProviderThreadId, StoredEvent, ThreadId, ThreadRecords, Timestamp,
};
use talia_prims::{ManualClock, SeededRandom, Uuids};
use talia_provider::{AdapterEvents, OpenSession, SessionRuntime};
use talia_web::IntakeFeature;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const AT: &str = "1970-01-01T00:00:00.000Z";
const THREAD: &str = "thread:a";

fn parsed<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("a record")
}

fn selection() -> Value {
    json!({"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"})
}

/// What upstream's stand-in answered its reads with, as whole records.
fn records(case: &Value) -> ThreadRecords {
    let said = &case["records"];
    let guest = said.get("guest").map(|message| {
        let mut message = message.clone();
        message["text"] = json!("x");
        message["submittedAt"] = json!(AT);
        json!({"id": "share-1", "host": "h", "createdAt": AT, "expiresAt": AT,
            "guestName": null, "messages": [message]})
    });
    let mut thread = json!({
        "createdBy": "user", "creationSource": "web", "id": THREAD, "projectId": "project-a",
        "title": "A thread", "providerInstanceId": "claudeAgent", "modelSelection": selection(),
        "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
        "worktreePath": null, "activeProviderThreadId": null,
        "lineage": {"parentThreadId": null, "relationshipToParent": null, "rootThreadId": THREAD},
        "forkedFrom": null, "createdAt": AT, "updatedAt": AT, "archivedAt": null,
        "settledOverride": null, "settledAt": null, "lastVisitedAt": null,
        "deletedAt": (said["deleted"] == true).then_some(AT),
    });
    if let Some(guest) = guest {
        thread["guestShare"] = guest;
    }
    let agent = said.get("agent").cloned();
    if let Some(agent) = &agent {
        thread["activeProviderThreadId"] = agent["id"].clone();
    }
    let mut records = ThreadRecords::of(parsed(thread));
    records.provider_threads.extend(agent.map(parsed));
    for run in said["runs"].as_array().into_iter().flatten() {
        records.runs.push(parsed(json!({
            "id": run["id"], "threadId": THREAD, "ordinal": 1,
            "providerInstanceId": "claudeAgent", "modelSelection": selection(),
            "providerThreadId": null, "userMessageId": run["userMessageId"], "rootNodeId": null,
            "activeAttemptId": null, "status": run.get("status").cloned().unwrap_or(json!("queued")),
            "requestedAt": AT, "startedAt": null,
            "completedAt": null, "checkpointId": null, "contextHandoffId": null,
        })));
    }
    for request in said["requests"].as_array().into_iter().flatten() {
        let capability = if request["capability"] == "message" {
            json!({"type": "message"})
        } else {
            json!({"type": "live", "providerSessionId": "session-1"})
        };
        records.runtime_requests.push(parsed(json!({
            "id": request["id"], "nodeId": "node-1", "providerTurnId": null,
            "nativeRequestRef": null, "kind": "user_input", "status": "pending",
            "responseCapability": capability, "createdAt": AT, "resolvedAt": null,
        })));
    }
    for message in said["messages"].as_array().into_iter().flatten() {
        records
            .messages
            .push(stored_message(&message["id"], &message["attachments"]));
    }
    records
}

fn stored_message(id: &Value, attachments: &Value) -> talia_model::Message {
    parsed(json!({
        "createdBy": "user", "creationSource": "web", "id": id, "threadId": THREAD,
        "runId": null, "nodeId": null, "role": "user", "text": "x", "attachments": attachments,
        "streaming": false, "createdAt": AT, "updatedAt": AT,
    }))
}

fn stored(body: EventBody) -> Arc<StoredEvent> {
    let at = Timestamp::parse(AT).expect("a time");
    let thread = ThreadId::new(THREAD).expect("an id");
    let id = EventId::new("event-1").expect("an id");
    let event: Event = EventDraft::new(thread, at, body).with_id(id);
    Arc::new(StoredEvent {
        sequence: 1,
        command_id: None,
        event,
    })
}

/// Records each command and answers as the case says.
struct Engine {
    case: Value,
    dispatched: Mutex<Vec<Value>>,
    locks: KeyedLocks<ThreadId>,
    lock_asked: Notify,
    /// Told of every accepted `thread.stop`, as the engine tells it.
    stops: OnceLock<Want<dyn StopListener>>,
}

impl Engine {
    /// The events upstream's stand-in answered with.
    fn events(&self, command: &Value) -> Vec<Arc<StoredEvent>> {
        let outcome = &self.case["outcome"];
        let earlier = &self.case["earlier"];
        if outcome == "unanswered" {
            return Vec::new();
        }
        if command["type"] == "runtime-request.respond" {
            let files = if outcome == "replay" {
                json!({ "q1": earlier })
            } else {
                command["attachmentsByQuestionId"].clone()
            };
            let item = json!({
                "type": "user_input_request", "id": "item-1", "threadId": THREAD,
                "runId": null, "nodeId": null, "providerThreadId": null,
                "providerTurnId": null, "nativeItemRef": null, "parentItemId": null,
                "ordinal": 1, "status": "completed", "title": null, "startedAt": null,
                "completedAt": null, "updatedAt": AT, "requestId": command["requestId"],
                "questions": [],
                "questionAnswer": {"requestId": command["requestId"], "answers": {},
                    "attachmentsByQuestionId": files},
            });
            return vec![stored(EventBody::TurnItemUpdated(Box::new(parsed(item))))];
        }
        let attachments = match &command["attachments"] {
            _ if outcome == "replay" => earlier.clone(),
            Value::Null => json!([]),
            given => given.clone(),
        };
        let message = stored_message(&json!("message-1"), &attachments);
        vec![stored(EventBody::MessageUpdated(Box::new(message)))]
    }
}

#[async_trait]
impl Dispatcher for Engine {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Client(client) = &command else {
            panic!("a client's command");
        };
        let wire = serde_json::to_value(client).expect("JSON");
        self.dispatched.lock().expect("the list").push(wire.clone());
        match self.case["outcome"].as_str() {
            Some("rejected") => Err(DispatchError::rejected(&command, "why")),
            Some("failed") => Err(DispatchError::failed(&command, talia_kernel::cause("why"))),
            _ => {
                if wire["type"] == "thread.stop"
                    && let Some(listener) = self.stops.get().and_then(Want::get)
                {
                    listener.stopped(command.thread_id());
                }
                Ok(Dispatched {
                    sequence: 1,
                    events: self.events(&wire),
                    replayed: self.case["replayed"] == true,
                })
            }
        }
    }

    async fn dispatch_held_with(
        &self,
        _lock: &ThreadGuard,
        command: Command,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        if let Some(why) = options.called_off {
            return Err(DispatchError::failed(&command, talia_kernel::cause(why)));
        }
        self.dispatch(command, options).await
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        self.lock_asked.notify_one();
        self.locks.thread(thread_id.clone()).await
    }
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// The recorder's `settled`: the folder and the ids this run made.
fn settle(text: &str, directory: &Path, given: &str) -> String {
    let text = text.replace(&*directory.to_string_lossy(), "<dir>");
    let mut out = String::new();
    let mut at = 0;
    while at < text.len() {
        match text.get(at..at + 36) {
            Some(uuid) if is_uuid(uuid) => {
                out.push_str(if given.contains(uuid) { uuid } else { "<new>" });
                at += 36;
            }
            _ => {
                let c = text[at..].chars().next().expect("a character");
                out.push(c);
                at += c.len_utf8();
            }
        }
    }
    out
}

fn settled(value: &Value, directory: &Path, given: &str) -> Value {
    let text = settle(&value.to_string(), directory, given);
    serde_json::from_str(&text).expect("JSON")
}

/// The intake over one case's records and files.
struct Prepared {
    intake: Need<dyn CommandIntake>,
    effects: Need<EffectTable>,
    engine: Arc<Engine>,
    directory: PathBuf,
    _home: tempfile::TempDir,
}

/// Everything the intake asks for.
struct Ports {
    engine: Arc<Engine>,
    sink: FakeSink,
    reads: FakeReads,
    state_dir: PathBuf,
    settings: Option<Arc<ServerSettings>>,
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        self.0.clone()
    }
}

impl Feature for Ports {
    fn name(&self) -> &'static str {
        "test ports"
    }

    fn register(&self, app: &mut Registry) {
        let _ = self.engine.stops.set(app.wants());
        app.provides::<dyn Dispatcher>(self.engine.clone());
        app.provides::<dyn EventSink>(Arc::new(self.sink.clone()));
        app.provides::<dyn Reads>(Arc::new(self.reads.clone()));
        if let Some(settings) = &self.settings {
            app.provides::<dyn SettingsReader>(Arc::new(Settings(settings.clone())));
        }
        app.provides(Arc::new(ServerOptions {
            host: None,
            port: 0,
            base_dir: self.state_dir.clone(),
            state_dir: self.state_dir.clone(),
            cwd: self.state_dir.clone(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        }));
        let clock = Arc::new(ManualClock::at(0));
        let random = Arc::new(SeededRandom::from_text("intake"));
        app.provides(Arc::new(Env {
            uuids: Arc::new(Uuids::new(random, clock.clone())),
            clock,
        }));
    }
}

/// Asks for the intake and the effects, as the engine does.
struct Probe(
    OnceLock<Need<dyn CommandIntake>>,
    OnceLock<Need<EffectTable>>,
);

impl Feature for Probe {
    fn name(&self) -> &'static str {
        "test probe"
    }

    fn register(&self, app: &mut Registry) {
        let _ = self.0.set(app.needs::<dyn CommandIntake>());
        let _ = self.1.set(app.needs::<EffectTable>());
    }
}

struct Live(Arc<FakeSession>);

#[async_trait]
impl Sessions for Live {
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        let session = Arc::clone(&self.0);
        (session.provider_session().id == *id).then_some(session as Arc<dyn SessionRuntime>)
    }
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        panic!("a message opens no session here")
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a message releases no session")
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a message detaches no session")
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        panic!("a message holds no session")
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        panic!("a message reads no events")
    }
    async fn shutdown(&self) {}
}

/// A workspace that is never free, and tells when somebody waits for it.
#[derive(Default)]
struct Held {
    asked: Notify,
}

#[async_trait]
impl WorkspaceHolds for Held {
    fn is_held(&self, _thread_id: &ThreadId) -> bool {
        true
    }

    async fn released(&self, _thread_id: &ThreadId) {
        self.asked.notify_one();
        std::future::pending().await
    }
}

struct Holding(Option<Arc<Held>>);

/// The live agent of the thread.
struct Agent(Option<Arc<FakeSession>>);

impl Feature for Agent {
    fn name(&self) -> &'static str {
        "test agent"
    }

    fn register(&self, app: &mut Registry) {
        if let Some(session) = &self.0 {
            app.provides::<dyn Sessions>(Arc::new(Live(session.clone())));
        }
    }
}

impl Feature for Holding {
    fn name(&self) -> &'static str {
        "test holds"
    }

    fn register(&self, app: &mut Registry) {
        if let Some(held) = &self.0 {
            app.provides::<dyn WorkspaceHolds>(held.clone());
        }
    }
}

async fn prepare(case: &Value, settings: Option<Arc<ServerSettings>>) -> Prepared {
    prepare_holding(case, settings, None).await
}

async fn prepare_holding(
    case: &Value,
    settings: Option<Arc<ServerSettings>>,
    held: Option<Arc<Held>>,
) -> Prepared {
    prepare_with(case, settings, held, None).await
}

async fn prepare_with(
    case: &Value,
    settings: Option<Arc<ServerSettings>>,
    held: Option<Arc<Held>>,
    session: Option<Arc<FakeSession>>,
) -> Prepared {
    let home = tempfile::tempdir().expect("a temporary folder");
    let state_dir = home.path().to_owned();
    let directory = state_dir.join("attachments");
    std::fs::create_dir_all(&directory).expect("the folder");
    for (name, content) in case["files"].as_object().expect("files") {
        let content = content.as_str().expect("text");
        std::fs::write(directory.join(name), content).expect("a file");
    }
    let sink = FakeSink::default();
    if case["receipt"] == true {
        sink.commit_rejected(RejectedCommand {
            command_id: parsed(case["command"]["commandId"].clone()),
            thread_id: parsed(json!(THREAD)),
            command_type: "message.dispatch",
            rejected_at: Timestamp::parse(AT).expect("a time"),
            error: "why".to_owned(),
        })
        .await
        .expect("a receipt");
    }
    let engine = Arc::new(Engine {
        case: case.clone(),
        dispatched: Mutex::new(Vec::new()),
        locks: KeyedLocks::default(),
        lock_asked: Notify::new(),
        stops: OnceLock::new(),
    });
    let ports = Ports {
        engine: engine.clone(),
        sink,
        reads: FakeReads::with(records(case)),
        state_dir,
        settings,
    };
    let probe = Probe(OnceLock::new(), OnceLock::new());
    let holding = Holding(held);
    let agent = Agent(session);
    talia_app::assemble(&[&ports, &holding, &agent, &IntakeFeature, &probe])
        .expect("the features fit");
    Prepared {
        intake: probe.0.into_inner().expect("registered"),
        effects: probe.1.into_inner().expect("registered"),
        engine,
        directory,
        _home: home,
    }
}

async fn dispatch(
    intake: &Need<dyn CommandIntake>,
    case: &Value,
) -> Result<Dispatched, DispatchError> {
    let scopes: BTreeSet<String> = (case["managesProviders"] == true)
        .then(|| "providers:manage".to_owned())
        .into_iter()
        .collect();
    let session = ClientSession {
        session_id: "session".to_owned(),
        client_id: "client".to_owned(),
        scopes,
        query: BTreeMap::new(),
    };
    intake
        .get()
        .dispatch(parsed(case["command"].clone()), &session)
        .await
}

async fn run(case: &Value) -> Value {
    let Prepared {
        intake,
        engine,
        directory,
        _home,
        effects: _,
    } = prepare(case, None).await;
    let error = match dispatch(&intake, case).await {
        Ok(_) => Value::Null,
        Err(error @ DispatchError::Attachment { .. }) => {
            json!({"tag": "AttachmentClaimError", "message": error.to_string()})
        }
        Err(error @ DispatchError::ProvidersManageRequired) => {
            json!({"tag": "EnvironmentAuthorizationError", "message": error.to_string()})
        }
        Err(DispatchError::Rejected { .. }) => json!({"tag": "OrchestratorCommandRejectedError"}),
        Err(DispatchError::Dispatch { .. }) => json!({"tag": "OrchestratorDispatchError"}),
        Err(error) => panic!("{error:?}"),
    };

    let given = case.to_string();
    let dispatched = engine.dispatched.lock().expect("the list").clone();
    let mut files: Vec<String> = std::fs::read_dir(&directory)
        .expect("the folder")
        .map(|entry| {
            entry
                .expect("a file")
                .file_name()
                .into_string()
                .expect("text")
        })
        .map(|name| settle(&name, &directory, &given))
        .collect();
    files.sort();
    json!({
        "name": case["name"],
        "dispatched": settled(&Value::Array(dispatched), &directory, &given),
        "error": error,
        "files": files,
    })
}

#[tokio::test]
async fn commands_are_prepared_as_upstream_prepares_them() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/intake-cases.json")).expect("the cases");
    let expected: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/intake.json"))
            .expect("the recording");
    assert_eq!(cases.len(), expected.len());
    for (case, expected) in cases.iter().zip(&expected) {
        assert_eq!(&run(case).await, expected, "{}", case["name"]);
    }
}

/// `assertDispatchTargetEnabled`, which the recording does not reach: it is
/// the thread service's, which the recorder stands in for.
#[tokio::test]
async fn a_turned_off_provider_is_refused_unless_the_command_was_handled() {
    let settings: Arc<ServerSettings> = Arc::new(parsed(json!({
        "providerInstances": {"claudeAgent": {"driver": "claudeAgent", "enabled": false}},
    })));
    let mut case = json!({
        "files": {}, "records": {}, "outcome": "echo", "receipt": false,
        "command": {
            "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
            "commandId": "command-1", "threadId": THREAD, "messageId": "message-1",
            "text": "Hello", "attachments": [], "dispatchMode": {"type": "start_immediately"},
        },
    });

    let new = prepare(&case, Some(settings.clone())).await;
    let error = dispatch(&new.intake, &case).await.expect_err("refused");
    assert_eq!(
        error.to_string(),
        "Provider instance \"claudeAgent\" is disabled for project project-a."
    );
    assert!(new.engine.dispatched.lock().expect("the list").is_empty());

    case["receipt"] = json!(true);
    let again = prepare(&case, Some(settings)).await;
    dispatch(&again.intake, &case).await.expect("replayed");
    assert_eq!(again.engine.dispatched.lock().expect("the list").len(), 1);
}

/// `retryPreparation`: only a stopped run's retry waits for the folder, and a
/// Stop calls that wait off, a client's or one another part of the server sends.
#[tokio::test]
async fn a_stop_calls_off_a_retry_that_waits_for_the_folder() {
    let held = Arc::new(Held::default());

    let failed = of_run("failed", retry());
    let at_once = prepare_holding(&failed, None, Some(held.clone())).await;
    dispatch(&at_once.intake, &failed).await.expect("sent");

    for of_a_client in [true, false] {
        let interrupted = of_run("interrupted", retry());
        let stopped = prepare_holding(&interrupted, None, Some(held.clone())).await;
        let waiting = sent_alone(&stopped, interrupted);
        held.asked.notified().await;
        if of_a_client {
            let stop = of_run("interrupted", stop());
            dispatch(&stopped.intake, &stop).await.expect("sent");
        } else {
            stop_past_the_intake(&stopped).await;
        }
        assert_called_off(&stopped, waiting).await;
    }
}

/// `dispatchPreparedRunRetry` looks under the thread's lock: a Stop that is
/// decided while the retry waits for that lock calls it off too.
#[tokio::test]
async fn a_stop_calls_off_a_retry_that_waits_for_the_thread() {
    let failed = of_run("failed", retry());
    let stopped = prepare(&failed, None).await;
    let lock = stopped.engine.locks.thread(parsed(json!(THREAD))).await;
    let waiting = sent_alone(&stopped, failed);
    stopped.engine.lock_asked.notified().await;
    stop_past_the_intake(&stopped).await;
    drop(lock);
    assert_called_off(&stopped, waiting).await;
}

fn retry() -> Value {
    json!({
        "type": "prepared-run.retry", "commandId": "command-1", "threadId": THREAD,
        "runId": "run-1",
    })
}

fn stop() -> Value {
    json!({"type": "thread.stop", "commandId": "command-2", "threadId": THREAD})
}

/// `command` over a thread whose only run has `status`.
fn of_run(status: &str, command: Value) -> Value {
    json!({
        "files": {}, "outcome": "echo", "receipt": false,
        "records": {"runs": [{"id": "run-1", "userMessageId": "message-1", "status": status}]},
        "command": command,
    })
}

fn sent_alone(prepared: &Prepared, case: Value) -> JoinHandle<Result<(), DispatchError>> {
    let intake = prepared.intake.clone();
    tokio::spawn(async move { dispatch(&intake, &case).await.map(drop) })
}

/// As an agent's `t3_thread_interrupt` sends it: straight to the engine.
async fn stop_past_the_intake(prepared: &Prepared) {
    let stop: ClientCommand = parsed(stop());
    let options = DispatchOptions::default();
    let sent = prepared.engine.dispatch(stop.into(), options).await;
    sent.expect("sent");
}

/// The retry failed, and only the Stop reached the engine.
async fn assert_called_off(prepared: &Prepared, waiting: JoinHandle<Result<(), DispatchError>>) {
    let error = waiting.await.expect("the task").expect_err("called off");
    let why = std::error::Error::source(&error).map(ToString::to_string);
    assert_eq!(
        why.as_deref(),
        Some("Workspace preparation retry was stopped.")
    );
    let sent = prepared.engine.dispatched.lock().expect("the list");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["type"], "thread.stop");
}

/// A file of the thread by its number, as an upload is stored.
fn attachment(number: u8) -> String {
    format!("thread-a-00000000-0000-4000-8000-0000000000{number:02}-txt")
}

async fn clean(prepared: &Prepared, ids: &[String], skip_referenced: Option<bool>) {
    let cleanup = prepared.effects.get().get("attachment.cleanup");
    let effect = PendingEffect {
        id: "effect:c:attachment.cleanup".into(),
        command_id: parsed(json!("c")),
        thread_id: parsed(json!(THREAD)),
        request: EffectRequest::AttachmentCleanup {
            attachment_ids: ids.to_vec(),
            skip_referenced,
        },
        available_at: None,
    };
    let cleanup = cleanup.expect("a handler");
    let done = cleanup.execute(&effect, true, CancellationToken::new());
    done.await.expect("cleaned up");
}

/// `ResourceCleanupService.cleanupAttachments`: the file and the text beside
/// it, inside the folder only, and never what a link points to.
#[tokio::test]
async fn cleanup_removes_only_files_nothing_names_and_only_in_the_folder() {
    let (kept, gone, linked, text_only) =
        (attachment(1), attachment(2), attachment(3), attachment(4));
    let name = |id: &str| format!("{id}.txt");
    let case = json!({
        "records": {"messages": [{"id": "message-1", "attachments": [{
            "type": "file", "id": kept, "name": "a.txt", "mimeType": "text/plain", "sizeBytes": 1,
        }]}]},
        "files": {
            (name(&kept)): "kept", (name(&gone)): "gone",
            (format!("{gone}.txt.txt")): "its text",
            (format!("{text_only}.txt.txt")): "text whose file went earlier",
        },
    });
    let prepared = prepare(&case, None).await;
    let directory = &prepared.directory;
    let outside = directory.parent().expect("the home").join("outside.txt");
    std::fs::write(&outside, "not an attachment").expect("a file");
    std::os::unix::fs::symlink(&outside, directory.join(name(&linked))).expect("a link");
    let here = |file: String| directory.join(file).symlink_metadata().is_ok();

    let ids = [
        kept.clone(),
        gone.clone(),
        linked.clone(),
        text_only.clone(),
        "../outside".to_owned(),
        "../outside-txt".to_owned(),
    ];
    clean(&prepared, &ids, Some(true)).await;
    assert!(here(name(&kept)), "a message still names it");
    assert!(!here(name(&gone)) && !here(format!("{gone}.txt.txt")));
    assert!(!here(name(&linked)), "the link goes");
    assert!(outside.exists(), "what it points to stays");
    assert!(!here(format!("{text_only}.txt.txt")));

    // A deleted thread's own files go whatever its records still say.
    clean(&prepared, &ids, None).await;
    assert!(!here(name(&kept)));
    assert!(outside.exists());
}

/// "Done" of the app: a message that names the work whose action the user has done.
#[tokio::test]
async fn what_the_user_has_done_no_longer_waits_for_them() {
    let task = |id: &str, more: Value| {
        let mut task = json!({"taskId": id, "kind": "command", "awaited": true});
        let more = more.as_object().expect("fields").clone();
        task.as_object_mut().expect("a task").extend(more);
        task
    };
    let marked = json!({"needsUserAction": true, "userAction": {"action": "Approve the move"}});
    let agent = json!({
        "id": "provider-thread:1", "driver": "claudeAgent", "providerInstanceId": "claudeAgent",
        "providerSessionId": "session:1", "appThreadId": THREAD, "ownerNodeId": null,
        "nativeThreadRef": null, "nativeConversationHeadRef": null, "status": "idle",
        "firstRunOrdinal": 1, "lastRunOrdinal": 1, "handoffIds": [], "forkedFrom": null,
        "createdAt": AT, "updatedAt": AT,
        "pendingBackgroundTasks": [
            task("sign-in", marked.clone()), task("other", marked), task("build", json!({})),
        ],
    });
    let case = |outcome: &str, done: Value, replayed: bool| {
        json!({
            "files": {}, "records": {"agent": agent}, "outcome": outcome, "replayed": replayed,
            "command": {
                "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
                "commandId": "command-1", "threadId": THREAD, "messageId": "message-1",
                "text": "Done: Approve the move", "attachments": [],
                "dispatchMode": {"type": "start_immediately"}, "doneTaskIds": done,
            },
        })
    };
    for (outcome, done, replayed, taken) in [
        // Work that waits for no one, or is not there, is not touched.
        (
            "echo",
            json!(["sign-in", "build", "gone"]),
            false,
            vec!["sign-in"],
        ),
        ("echo", json!(["build"]), false, vec![]),
        ("echo", json!([]), false, vec![]),
        ("echo", json!(["sign-in"]), true, vec![]),
        ("rejected", json!(["sign-in"]), false, vec![]),
    ] {
        let mut recorded: Value = serde_json::from_str(include_str!(
            "../../../talia-mcp/tests/fixtures/provider-session.json"
        ))
        .expect("a session");
        recorded["id"] = json!("session:1");
        let (live, _, _) = FakeSession::new(parsed(recorded), parsed(agent.clone()));
        let live = Arc::new(live.with_tasks(&["sign-in", "other", "build"]));
        let case = case(outcome, done, replayed);
        let prepared = prepare_with(&case, None, None, Some(live.clone())).await;
        let sent = dispatch(&prepared.intake, &case).await;
        assert_eq!(sent.is_ok(), outcome == "echo");
        let asked: Vec<_> = { live.awaited().into_iter() }
            .map(|it| (it.task_ids, it.awaited, it.needs_user_action))
            .collect();
        let expected: Vec<_> = { (!taken.is_empty()).then_some(taken).into_iter() }
            .map(|ids| (ids.into_iter().map(str::to_owned).collect(), true, false))
            .collect();
        assert_eq!(asked, expected, "{case}");
    }

    // Without the agent's process the message still goes.
    let alone = case("echo", json!(["sign-in"]), false);
    let prepared = prepare(&alone, None).await;
    dispatch(&prepared.intake, &alone).await.expect("sent");
}
