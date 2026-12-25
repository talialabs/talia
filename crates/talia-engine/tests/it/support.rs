//! A server with the engine, the kernel's fakes and handlers written in the test.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use talia_app::{App, Feature, Need, Phase, Registry};
use talia_engine::EngineFeature;
use talia_kernel::testing::{CountingUuids, FakeReads, FakeSink, UpsertOverlay};
use talia_kernel::*;
use talia_model::*;
use talia_prims::ManualClock;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::outbox::FakeOutbox;

/// What happened, in order.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    pub fn add(&self, what: impl Into<String>) {
        self.0.lock().expect("log").push(what.into());
    }
    pub fn all(&self) -> Vec<String> {
        self.0.lock().expect("log").clone()
    }
    pub fn count(&self, what: &str) -> usize {
        self.all().iter().filter(|line| *line == what).count()
    }
    /// Waits until `what` was logged. Tests run on one thread, so this gives
    /// the other tasks their turns.
    pub async fn wait_for(&self, what: &str) {
        for _ in 0..10_000 {
            if self.count(what) > 0 {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("{what} did not happen, only {:?}", self.all());
    }
}

/// Lets every other task run until it waits.
pub async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

type Step = dyn for<'a> Fn(&'a mut Decide<'_>, &'a Command) -> BoxFuture<'a, Result<(), DispatchError>>
    + Send
    + Sync;

/// A handler that is a closure.
pub struct Handler(Box<Step>);

#[async_trait]
impl CommandHandler for Handler {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        (self.0)(cx, command).await
    }
}

pub fn handler<F>(step: F) -> Arc<dyn CommandHandler>
where
    F: for<'a> Fn(&'a mut Decide<'_>, &'a Command) -> BoxFuture<'a, Result<(), DispatchError>>
        + Send
        + Sync
        + 'static,
{
    Arc::new(Handler(Box::new(step)))
}

/// Logs `decide <command id>` and emits one event.
pub fn emits(log: &Log) -> Arc<dyn CommandHandler> {
    let log = log.clone();
    handler(move |cx, command| {
        log.add(format!("decide {}", command.command_id()));
        emit(cx, command);
        Box::pin(async { Ok(()) })
    })
}

pub fn emit(cx: &mut Decide<'_>, command: &Command) {
    cx.emit(EventDraft::new(
        command.thread_id().clone(),
        cx.now(),
        output(1),
    ));
}

/// The smallest event body there is.
pub fn output(value: i64) -> EventBody {
    let payload = json!({
        "runId": "r",
        "output": { "value": value, "submittedAt": "1970-01-01T00:00:00.000Z" },
    });
    let body = EventBody::from_json("run.output-submitted", payload);
    body.expect("a known type").expect("a valid payload")
}

pub type Setup = Box<dyn Fn(&mut Registry) + Send + Sync>;

/// The fake's answers, each after a permit of `gate`, which it gives back.
struct GatedReads {
    inner: FakeReads,
    gate: Arc<Semaphore>,
}

#[async_trait]
impl Reads for GatedReads {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        let _permit = self.gate.acquire().await.expect("open");
        self.inner.find_thread(thread_id).await
    }
    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let _permit = self.gate.acquire().await.expect("open");
        self.inner.thread_records(thread_id, fields, filter).await
    }
    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        self.inner.turn_item(thread_id, item_id).await
    }
    async fn app_owned_children(&self, thread_id: &ThreadId) -> Result<Vec<ThreadId>, ReadError> {
        self.inner.app_owned_children(thread_id).await
    }
    async fn live_nested_threads(
        &self,
        thread_id: &ThreadId,
    ) -> Result<Vec<(ThreadId, ThreadId)>, ReadError> {
        self.inner.live_nested_threads(thread_id).await
    }
}

/// The services the engine needs, and whatever a test adds.
struct Rest {
    clock: ManualClock,
    sink: Arc<dyn EventSink>,
    outbox: FakeOutbox,
    reads: FakeReads,
    reading: Arc<Semaphore>,
    setup: Setup,
    dispatcher: Mutex<Option<Need<dyn Dispatcher>>>,
}

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "test"
    }
    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        }));
        app.provides::<dyn EventSink>(self.sink.clone());
        app.provides::<dyn Outbox>(Arc::new(self.outbox.clone()));
        app.provides::<dyn Reads>(Arc::new(GatedReads {
            inner: self.reads.clone(),
            gate: self.reading.clone(),
        }));
        app.provides::<dyn Overlay>(Arc::new(UpsertOverlay));
        *self.dispatcher.lock().expect("dispatcher") = Some(app.needs());
        (self.setup)(app);
    }
}

pub struct Server {
    pub clock: ManualClock,
    pub outbox: FakeOutbox,
    pub app: App,
    pub stop: CancellationToken,
    dispatcher: Need<dyn Dispatcher>,
}

pub struct Build {
    pub sink: Arc<dyn EventSink>,
    pub reads: FakeReads,
    /// Without a permit in it, reads of threads wait.
    pub reading: Arc<Semaphore>,
}

impl Default for Build {
    fn default() -> Self {
        Self {
            sink: Arc::new(FakeSink::default()),
            reads: FakeReads::default(),
            reading: Arc::new(Semaphore::new(1)),
        }
    }
}

impl Build {
    pub fn sink(sink: impl EventSink + 'static) -> Self {
        Self {
            sink: Arc::new(sink),
            ..Self::default()
        }
    }

    pub fn threads(mut self, threads: impl IntoIterator<Item = Thread>) -> Self {
        for thread in threads {
            let records = ThreadRecords::of(thread);
            self.reads
                .threads
                .insert(records.thread.id.clone(), records);
        }
        self
    }

    pub fn with(self, setup: impl Fn(&mut Registry) + Send + Sync + 'static) -> Server {
        let clock = ManualClock::at(0);
        let outbox = FakeOutbox::new(&clock);
        let rest = Rest {
            outbox: outbox.clone(),
            clock: clock.clone(),
            sink: self.sink,
            reads: self.reads,
            reading: self.reading,
            setup: Box::new(setup),
            dispatcher: Mutex::default(),
        };
        let app = talia_app::assemble(&[&EngineFeature, &rest]).expect("the features fit");
        let dispatcher = rest.dispatcher.lock().expect("dispatcher").take();
        Server {
            clock,
            outbox,
            app,
            stop: CancellationToken::new(),
            dispatcher: dispatcher.expect("registered"),
        }
    }
}

impl Server {
    pub fn dispatcher(&self) -> Arc<dyn Dispatcher> {
        self.dispatcher.get().clone()
    }

    pub async fn dispatch(&self, command: Command) -> Result<Dispatched, DispatchError> {
        let dispatcher = self.dispatcher();
        dispatcher
            .dispatch(command, DispatchOptions::default())
            .await
    }

    /// Dispatches in a task, up to where it first waits.
    pub async fn spawn(
        &self,
        command: Command,
    ) -> tokio::task::JoinHandle<Result<Dispatched, DispatchError>> {
        let dispatcher = self.dispatcher();
        let task = tokio::spawn(async move {
            dispatcher
                .dispatch(command, DispatchOptions::default())
                .await
        });
        settle().await;
        task
    }

    pub async fn start(&self) {
        self.start_through(Phase::Background).await;
    }

    pub async fn start_through(&self, last: Phase) {
        for (phase, _, hook) in &self.app.start {
            if *phase <= last {
                hook(self.stop.clone()).await.expect("starts");
            }
        }
    }

    pub async fn shut_down(&self) {
        let hooks = async {
            for (_, hook) in &self.app.stop {
                hook().await.expect("stops");
            }
        };
        // Fails instead of hanging when something does not end.
        let patience = async {
            for _ in 0..100_000 {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            () = hooks => self.stop.cancel(),
            () = patience => panic!("the server does not stop"),
        }
    }
}

pub fn command(json: Value) -> Command {
    let command: ClientCommand = serde_json::from_value(json).expect("a command");
    command.into()
}

/// A plain command of one thread.
pub fn simple(kind: &str, id: &str, thread: &str) -> Command {
    command(json!({ "type": kind, "commandId": id, "threadId": thread }))
}

pub fn archive(id: &str, thread: &str) -> Command {
    simple("thread.archive", id, thread)
}

/// A user's message with `more` fields.
pub fn message_json(id: &str, thread: &str, more: Value) -> Value {
    let mut message = json!({
        "type": "message.dispatch", "commandId": id, "threadId": thread, "messageId": "m",
        "text": "hello", "attachments": [], "createdBy": "user", "creationSource": "web",
        "dispatchMode": { "type": "start_immediately" },
    });
    for (key, value) in more.as_object().expect("an object") {
        message[key] = value.clone();
    }
    message
}

pub fn message(id: &str, thread: &str, more: Value) -> Command {
    command(message_json(id, thread, more))
}

pub fn thread(id: &str, more: Value) -> Thread {
    let mut thread = json!({
        "createdBy": "user", "creationSource": "web", "id": id, "projectId": "p",
        "title": "T", "providerInstanceId": "claudeAgent",
        "modelSelection": { "instanceId": "claudeAgent", "model": "m" },
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": null, "worktreePath": null, "activeProviderThreadId": null,
        "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id },
        "forkedFrom": null,
        "createdAt": "1970-01-01T00:00:00.000Z", "updatedAt": "1970-01-01T00:00:00.000Z",
        "archivedAt": null, "settledOverride": null, "settledAt": null,
        "lastVisitedAt": null, "deletedAt": null,
    });
    for (key, value) in more.as_object().expect("an object") {
        thread[key] = value.clone();
    }
    serde_json::from_value(thread).expect("a thread")
}

/// A thread that works on a task `parent` delegated.
pub fn delegated(id: &str, parent: &str) -> Thread {
    thread(
        id,
        json!({
            "lineage": {
                "parentThreadId": parent, "relationshipToParent": "subagent", "rootThreadId": parent,
            },
            "forkedFrom": { "type": "node", "nodeId": "n" },
        }),
    )
}

/// Every command that may change nothing and still succeeds
/// (`Orchestrator.ts:19466-19486`), each with an id of its own.
/// `thread.pull-request-watch.checks-reopen` does not exist here yet.
pub fn may_change_nothing() -> Vec<Command> {
    let clients = [
        json!({ "type": "thread.visit", "visitedAt": "1970-01-01T00:00:00.000Z" }),
        json!({
            "type": "thread.pull-request.watch", "host": "h", "repository": "r", "number": 1,
            "watching": false,
        }),
        json!({ "type": "thread.stop" }),
        json!({ "type": "subagent.stop", "runId": "r", "subagentId": "n" }),
        json!({ "type": "thread.guest-share.close" }),
        json!({ "type": "queued-run.reorder", "runId": "r", "beforeRunId": null }),
        json!({ "type": "thread.group.set", "group": null }),
        json!({ "type": "thread.delete", "onlyIfUnused": true }),
        json!({
            "type": "delegated_task.completion-delivery.acknowledge", "parentThreadId": "t",
            "taskId": "n", "observedByRunId": null,
        }),
    ];
    let mut commands: Vec<_> = clients
        .into_iter()
        .enumerate()
        .map(|(n, mut json)| {
            json["commandId"] = json!(format!("nothing{n}"));
            json["threadId"] = json!("t");
            command(json)
        })
        .collect();
    let turn = json!({ "threadId": "t", "providerThreadId": "pt", "providerTurnId": "u" });
    for kind in [
        "thread.background-work.settle",
        "thread.interrupt.unresponsive",
    ] {
        let mut json = turn.clone();
        json["type"] = json!(kind);
        json["commandId"] = json!(kind);
        let internal: InternalCommand = serde_json::from_value(json).expect("a command");
        commands.push(internal.into());
    }
    let interrupt = json!({
        "type": "run.interrupt", "commandId": "interrupt", "threadId": "t", "runId": "r",
    });
    let interrupt = serde_json::from_value(interrupt).expect("a command");
    commands.push(Command::InterruptEvenIfSettled(Box::new(interrupt)));
    commands
}
