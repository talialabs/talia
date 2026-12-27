//! The fakes around a start, the same as in tests/upstream/oracle.mjs: they
//! note what they are asked and answer as the scenario says.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_kernel::testing::{CountingUuids, UpsertOverlay};
use talia_kernel::*;
use talia_model::*;
use talia_prims::ManualClock;
use talia_provider::*;
use talia_turn_start::{Services, Starter};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Agent {
    pub open: Option<String>,
    pub ensure: Option<String>,
    pub resume: Option<String>,
    pub interrupt: Option<String>,
    pub fork: Option<String>,
    pub start: Vec<String>,
    pub same_native_id: Option<String>,
    pub compacts: bool,
    pub resumes_turns: bool,
    /// What the session says about each stopped turn.
    pub turns: Option<std::collections::HashMap<String, String>>,
    /// The window it knows the chosen model to have.
    pub window: Option<u64>,
    /// It says that the usage of the model before holds for the chosen one.
    pub reuses: bool,
    /// It would rather read long messages of other threads itself.
    pub reads: bool,
    /// It says which steers of the turn before it read.
    pub receipts: bool,
    /// Whether it puts earlier messages into its history: "yes", "no", or how
    /// it fails.
    pub injects: Option<String>,
    /// It still has background work.
    pub busy: bool,
    /// How applying a copy ends: `none` or `fail`; else it works.
    pub apply: Option<String>,
    /// The copy is dropped while it is applied.
    pub dropped_meanwhile: bool,
    /// Where the session compacts by itself.
    pub threshold: Option<u64>,
}

/// A copy that was compacted beside the session.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Copy {
    pub used_tokens_at_cut: u64,
    pub tokens_at_cut: Option<u64>,
    pub after_token_count: Option<u64>,
    /// When it was made with another model than the run's.
    pub model: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fail {
    pub attempt_id: RunAttemptId,
    pub root_node_id: NodeId,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub child_thread_id: Option<ThreadId>,
    pub provider_thread_id: Option<ProviderThreadId>,
}

/// One file of tests/upstream/recorded.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scenario {
    pub now: String,
    pub run_id: RunId,
    pub records: Value,
    /// Threads the scenario's thread came from.
    #[serde(default)]
    pub others: Vec<Value>,
    #[serde(default)]
    pub fork_runs: std::collections::HashMap<ThreadId, Vec<RunId>>,
    #[serde(default)]
    pub agent: Agent,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub has_conversation: bool,
    #[serde(default)]
    pub routable_subagents: Vec<Route>,
    #[serde(default)]
    pub will_retry: bool,
    #[serde(default)]
    pub above_ceiling: bool,
    #[serde(default)]
    pub stopped_while_opening: bool,
    #[serde(default)]
    pub drops_prompt: bool,
    /// What `/logout` does: whether it was one, or why it failed.
    pub sign_out: Option<Value>,
    pub copy: Option<Copy>,
    pub background_compaction: Option<bool>,
    pub fail: Option<Fail>,
    pub upstream: Value,
}

impl Scenario {
    pub fn read(text: &str) -> Self {
        let capabilities: Value =
            serde_json::from_str(include_str!("../upstream/capabilities.json")).unwrap();
        let mut json: Value = serde_json::from_str(text).unwrap();
        expand(&mut json, &capabilities);
        for_agents(&mut json);
        serde_json::from_value(json).unwrap()
    }
}

/// Upstream's recording in the names talia's agents read. Why a turn failed is
/// told to a person, and stays as upstream has it.
fn for_agents(json: &mut Value) {
    match json {
        Value::Array(items) => items.iter_mut().for_each(for_agents),
        Value::Object(fields) => {
            let failure = fields.remove("failure");
            fields.values_mut().for_each(for_agents);
            if let Some(failure) = failure {
                fields.insert("failure".to_owned(), failure);
            }
        }
        value => talia_agent_names::texts(value),
    }
}

fn expand(json: &mut Value, capabilities: &Value) {
    match json {
        Value::String(text) if text == "$capabilities" => *json = capabilities.clone(),
        Value::Array(items) => items.iter_mut().for_each(|item| expand(item, capabilities)),
        Value::Object(fields) => {
            let values = fields.values_mut();
            values.for_each(|value| expand(value, capabilities));
        }
        _ => {}
    }
}

fn records(json: &Value) -> ThreadRecords {
    let mut records = ThreadRecords::of(serde_json::from_value(json["thread"].clone()).unwrap());
    macro_rules! lists {
        ($($field:ident = $name:literal),*) => {
            $(if let Some(rows) = json.get($name) {
                records.$field = serde_json::from_value(rows.clone()).unwrap();
            })*
        };
    }
    lists!(
        runs = "runs",
        attempts = "attempts",
        nodes = "nodes",
        subagents = "subagents",
        provider_sessions = "providerSessions",
        provider_threads = "providerThreads",
        provider_turns = "providerTurns",
        messages = "messages",
        turn_items = "turnItems",
        checkpoint_scopes = "checkpointScopes",
        checkpoints = "checkpoints",
        context_handoffs = "contextHandoffs",
        context_transfers = "contextTransfers"
    );
    records
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Said(&'static str);

type Watch = Box<dyn Fn(&str) + Send>;

pub struct World {
    me: Weak<Self>,
    pub scenario: Scenario,
    /// To see or change what is stored.
    pub records: Mutex<ThreadRecords>,
    others: Vec<ThreadRecords>,
    calls: Mutex<Vec<Value>>,
    writes: Mutex<Vec<Value>>,
    root_run: Mutex<Value>,
    /// What the run's session answered about its login.
    pub login_current: Mutex<Option<bool>>,
    starts: Mutex<Vec<String>>,
    pub clock: Arc<ManualClock>,
    started: AtomicU64,
    session: ProviderSession,
    driver: ProviderDriverKind,
    /// Hears of every write, and of the run's hand-over as "run".
    pub watch: Mutex<Option<Watch>>,
    live_events: Mutex<Vec<tokio::sync::mpsc::UnboundedSender<Arc<StoredEvent>>>>,
    compactions: Arc<BackgroundCompactions>,
    /// Every write is stored, but its answer waits for a permit of this.
    pub answers: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap()
}

impl World {
    pub fn new(scenario: Scenario) -> Arc<Self> {
        let records = records(&scenario.records);
        let others = scenario.others.iter().map(self::records).collect();
        let now = Timestamp::parse(&scenario.now).unwrap().epoch_millis();
        let run = records.runs.iter().find(|run| run.id == scenario.run_id);
        let thread = run.and_then(|run| run.provider_thread_id.as_ref());
        let mut threads = records.provider_threads.iter();
        let thread = threads.find(|it| Some(&it.id) == thread);
        let driver = thread.map(|thread| thread.driver.clone());
        let driver = driver.unwrap_or_else(|| records.provider_sessions[0].driver.clone());
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            session: records.provider_sessions[0].clone(),
            driver,
            starts: Mutex::new(scenario.agent.start.clone()),
            records: Mutex::new(records),
            others,
            scenario,
            calls: Mutex::default(),
            writes: Mutex::default(),
            root_run: Mutex::default(),
            login_current: Mutex::default(),
            clock: Arc::new(ManualClock::at(now)),
            started: AtomicU64::new(0),
            watch: Mutex::default(),
            live_events: Mutex::default(),
            compactions: Arc::default(),
            answers: Mutex::default(),
        })
    }

    pub fn services(self: &Arc<Self>) -> Services {
        let env = Env {
            clock: self.clock.clone(),
            uuids: Arc::new(CountingUuids::default()),
        };
        Services {
            env: Need::ready(Arc::new(env)),
            reads: Need::ready(self.clone()),
            sink: Need::ready(self.clone()),
            sessions: Need::ready(self.clone()),
            policy: Need::ready(self.clone()),
            runs: Need::ready(self.clone()),
            worktrees: Want::absent(),
            leases: Want::absent(),
            sign_ins: Want::ready(self.clone()),
            compactions: Want::ready(Arc::clone(&self.compactions)),
            settings: Want::ready(Arc::new(Switch(
                self.scenario.background_compaction.unwrap_or(true),
            ))),
            launches: Want::absent(),
            handoffs: Want::ready(Arc::new(talia_cmd_fork::Handoffs {
                adapters: Want::absent(),
            })),
        }
    }

    pub fn thread_id(&self) -> ThreadId {
        lock(&self.records).thread.id.clone()
    }

    /// Runs the scenario and returns the same as the oracle.
    pub async fn play(self: &Arc<Self>) -> Value {
        self.hold_copy();
        let starter = Starter::new(self.services());
        let run_id = self.scenario.run_id.clone();
        let result = match self.scenario.fail.clone() {
            Some(fail) => {
                let run = StartingRun {
                    thread_id: self.thread_id(),
                    run_id,
                    attempt_id: fail.attempt_id,
                    root_node_id: fail.root_node_id,
                    message: fail.message,
                };
                starter.fail_starting_run(run).await
            }
            None => {
                let will_retry = self.scenario.will_retry;
                starter.start(&self.thread_id(), &run_id, will_retry).await
            }
        };
        json!({
            "calls": self.calls(),
            "writes": self.writes(),
            "rootRun": *lock(&self.root_run),
            "failed": result.is_err(),
        })
    }

    pub fn calls(&self) -> Vec<Value> {
        lock(&self.calls).clone()
    }
    pub fn writes(&self) -> Vec<Value> {
        lock(&self.writes).clone()
    }
    pub fn called(&self) -> Vec<String> {
        let calls = self.calls();
        let names = calls.iter().map(|call| call["call"].as_str().unwrap());
        names.map(str::to_owned).collect()
    }

    pub fn call(&self, name: &str, mut input: Value) {
        input["call"] = json!(name);
        lock(&self.calls).push(input);
    }

    fn tell(&self, what: &str) {
        if let Some(watch) = &*lock(&self.watch) {
            watch(what);
        }
    }

    fn failure(&self, name: &str) -> AdapterError {
        let records = lock(&self.records);
        let run = records
            .runs
            .iter()
            .find(|run| run.id == self.scenario.run_id);
        let driver = self.driver.clone();
        let thread = run.unwrap().provider_thread_id.clone().unwrap();
        let session = self.session.id.clone();
        let cause = Some(cause(Said("the agent said no")));
        let turn_start = |cause| AdapterError::TurnStart {
            driver: driver.clone(),
            thread: records.thread.id.clone(),
            provider_thread: thread.clone(),
            run: self.scenario.run_id.clone(),
            refused_before_prompt: name == "refused",
            cause,
        };
        match name {
            "open" | "sign-in" => AdapterError::OpenSession {
                driver,
                session,
                requires_sign_in: name == "sign-in",
                cause,
            },
            "signed-out" => AdapterError::OpenSession {
                driver,
                session,
                requires_sign_in: true,
                cause: Some(Arc::new(failure::SignInRequired(Arc::new(Said(
                    "token=abc123",
                ))))),
            },
            "exited" => AdapterError::OpenSession {
                driver,
                session,
                requires_sign_in: false,
                cause: Some(Arc::new(failure::ProcessExited {
                    code: Some(1),
                    signal: None,
                    stderr: Some("Bearer abc123 of a private project".into()),
                })),
            },
            "explained" => AdapterError::OpenSession {
                driver,
                session,
                requires_sign_in: false,
                cause: Some(Arc::new(failure::UserFacing("Try again later.".into()))),
            },
            "resume" => AdapterError::ResumeThread {
                driver,
                session,
                thread,
                cause,
            },
            "in-use" => AdapterError::ThreadInUse {
                driver,
                thread,
                detail: "Another client is using this conversation.".into(),
            },
            "no-answer" => AdapterError::ResumeThread {
                driver,
                session,
                thread,
                cause: Some(Arc::new(OutcomeUnknown)),
            },
            "fork" => AdapterError::ForkThread {
                driver,
                thread,
                cause,
            },
            "ensure" => AdapterError::EnsureThread {
                driver,
                thread: records.thread.id.clone(),
                cause,
            },
            "interrupt" => AdapterError::Interrupt {
                driver,
                thread,
                turn: testing::id("provider-turn:claudeAgent:native-turn-1"),
                cause,
            },
            "turn-start" | "refused" => turn_start(cause),
            "session-lost" => turn_start(Some(Arc::new(NativeSessionLoadFailed))),
            _ => panic!("no failure {name}"),
        }
    }

    fn answer<T>(&self, failure: Option<&String>, value: T) -> Result<T, AdapterError> {
        match failure {
            Some(name) => Err(self.failure(name)),
            None => Ok(value),
        }
    }

    pub fn apply(&self, events: &[Event]) {
        let mut records = lock(&self.records);
        for event in events {
            match &event.body {
                EventBody::TurnItemUpdated(item) => records.turn_items.push((**item).clone()),
                _ => UpsertOverlay.apply(&mut records, std::slice::from_ref(event)),
            }
        }
        for event in events {
            let stored = Arc::new(StoredEvent {
                sequence: 1,
                command_id: None,
                event: event.clone(),
            });
            lock(&self.live_events).retain(|live| live.send(stored.clone()).is_ok());
        }
    }
}

fn keep<T>(wanted: &Option<Vec<T>>, value: &T) -> bool
where
    T: PartialEq,
{
    wanted.as_ref().is_none_or(|wanted| wanted.contains(value))
}

#[async_trait]
impl Reads for World {
    async fn find_thread(&self, _thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(Some(lock(&self.records).thread.clone()))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        _fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let mut others = self.others.iter();
        let other = others.find(|other| other.thread.id == *thread_id);
        let mut records = other
            .cloned()
            .unwrap_or_else(|| lock(&self.records).clone());
        records
            .messages
            .retain(|row| keep(&filter.message_ids, &row.id));
        records
            .checkpoints
            .retain(|row| keep(&filter.checkpoint_ids, &row.id));
        records.subagents.retain(|row| {
            row.run_id
                .as_ref()
                .is_none_or(|run| keep(&filter.subagent_run_ids, run))
                && keep(&filter.subagent_statuses, &row.status.as_str())
        });
        records.turn_items.retain(|row| {
            let row = serde_json::to_value(row).unwrap();
            let run: Option<RunId> = serde_json::from_value(row["runId"].clone()).unwrap();
            let text = |wanted: &Option<Vec<&'static str>>, name: &str| {
                wanted
                    .as_ref()
                    .is_none_or(|wanted| wanted.iter().any(|kind| row[name] == *kind))
            };
            keep(&filter.turn_item_run_ids, &run)
                && text(&filter.turn_item_types, "type")
                && text(&filter.turn_item_statuses, "status")
        });
        Ok(records)
    }

    async fn fork_source_run_ids(&self, thread_id: &ThreadId) -> Result<Vec<RunId>, ReadError> {
        let runs = self.scenario.fork_runs.get(thread_id);
        Ok(runs.cloned().unwrap_or_default())
    }

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        let records = lock(&self.records);
        let mut items = records.turn_items.iter();
        let found = items.find(|item| serde_json::to_value(item).unwrap()["id"] == json!(item_id));
        Ok(found.cloned())
    }

    async fn turn_start(
        &self,
        _thread_id: &ThreadId,
        _run_id: &RunId,
    ) -> Result<TurnStartContext, ReadError> {
        let routes = self.scenario.routable_subagents.iter();
        let routes = routes.map(|route| RoutableSubagent {
            child_thread_id: route.child_thread_id.clone(),
            provider_thread_id: route.provider_thread_id.clone(),
        });
        Ok(TurnStartContext {
            records: lock(&self.records).clone(),
            omitted_completed_runs: false,
            has_conversation: self.scenario.has_conversation,
            routable_subagents: routes.collect(),
        })
    }
}

#[async_trait]
impl EventSink for World {
    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        self.tell("write");
        let (status, committed) = match &write.guard {
            Guard::None => (Value::Null, true),
            Guard::RunCurrent {
                run_id,
                attempt_id,
                status,
                ..
            } => {
                let records = lock(&self.records);
                let run = records.runs.iter().find(|run| run.id == *run_id).unwrap();
                let current =
                    run.status == *status && run.active_attempt_id.as_ref() == Some(attempt_id);
                (json!(status), current)
            }
            _ => panic!("a start asks only whether the run is current"),
        };
        let moved = write.events.iter().find_map(|event| match &event.body {
            EventBody::TurnItemUpdated(item) => match &**item {
                TurnItem::Handoff(item) => Some(&item.id),
                _ => None,
            },
            _ => None,
        });
        let first = write.turn_item_at_run_start.as_ref();
        assert_eq!(first.map(|(_, item)| item), moved);
        let events = write.events.iter().map(|event| json!(event));
        lock(&self.writes).push(json!({
            "expected": status,
            "events": events.collect::<Vec<_>>(),
            "committed": committed,
        }));
        if committed {
            self.apply(&write.events);
        }
        let answers = lock(&self.answers).clone();
        if let Some(answers) = answers {
            answers.acquire().await.unwrap().forget();
        }
        Ok(Written {
            committed,
            events: Vec::new(),
        })
    }

    async fn latest_sequence(&self, _thread_id: Option<&ThreadId>) -> Result<i64, SinkError> {
        Ok(0)
    }

    fn subscribe(&self, _subscription: Subscription) -> EventStream {
        let (send, receive) = tokio::sync::mpsc::unbounded_channel();
        lock(&self.live_events).push(send);
        Box::pin(futures_util::stream::unfold(
            receive,
            |mut receive| async move { receive.recv().await.map(|event| (Ok(event), receive)) },
        ))
    }

    async fn commit_command(&self, _commit: CommandCommit) -> Result<Committed, SinkError> {
        unreachable!("a start dispatches no command")
    }
    async fn commit_rejected(
        &self,
        _rejected: RejectedCommand,
    ) -> Result<CommandReceipt, SinkError> {
        unreachable!("a start dispatches no command")
    }
    async fn receipt(&self, _command: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        unreachable!("a start dispatches no command")
    }
}

#[async_trait]
impl PolicyResolver for World {
    async fn resolve(
        &self,
        thread: &Thread,
        _selection: &ModelSelection,
        _include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause> {
        if self.scenario.above_ceiling {
            // The resolver's own text; upstream's went into the recording.
            let writes = &self.scenario.upstream["writes"];
            let message = &writes[0]["events"][0]["payload"]["failure"]["message"];
            let message = message.as_str().unwrap().to_owned();
            return Err(Arc::new(PolicyAboveCeiling(message)));
        }
        Ok(RuntimePolicy {
            runtime_mode: thread.runtime_mode,
            interaction_mode: thread.interaction_mode,
            cwd: Some("/work/project".into()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        })
    }
}

/// The session; the calls go to the world.
struct Session(Arc<World>);

/// The setting of compaction in the background.
struct Switch(bool);

impl SettingsReader for Switch {
    fn current(&self) -> Arc<ServerSettings> {
        let settings = json!({ "backgroundCompactionEnabled": self.0 });
        Arc::new(serde_json::from_value(settings).unwrap())
    }
}

impl World {
    /// Holds the scenario's copy as the watcher does once it is compacted.
    fn hold_copy(self: &Arc<Self>) {
        let Some(copy) = &self.scenario.copy else {
            return;
        };
        let (source, start) = {
            let records = lock(&self.records);
            let run = records
                .runs
                .iter()
                .find(|run| run.id == self.scenario.run_id);
            let run = run.unwrap();
            let id = run.provider_thread_id.clone().unwrap();
            let mut threads = records.provider_threads.iter();
            let thread = threads.find(|thread| thread.id == id).unwrap();
            let mut selection = run.model_selection.clone();
            if let Some(model) = &copy.model {
                selection.model = model.parse().unwrap();
            }
            let start = CompactionStart {
                app_thread_id: records.thread.id.clone(),
                provider_thread_id: id.clone(),
            };
            let source = CompactionSource {
                app_thread_id: records.thread.id.clone(),
                provider_thread_id: id,
                provider_session_id: thread.provider_session_id.clone().unwrap(),
                provider_instance_id: thread.provider_instance_id.clone(),
                source_native_thread_id: "native-1".to_owned(),
                model_selection: selection,
                requires_unpinned_head: true,
                used_tokens_at_cut: copy.used_tokens_at_cut,
            };
            (source, start)
        };
        let prepared = PreparedCompaction {
            native_thread_id: "native-compacted".to_owned(),
            source_native_thread_id: "native-1".to_owned(),
            cut_point: "native-turn-2".to_owned(),
            after_token_count: copy.after_token_count,
            tokens_at_cut: copy.tokens_at_cut,
        };
        let thread = start.provider_thread_id.clone();
        let attempt = self.compactions.reserve(start).unwrap();
        assert!(self.compactions.begin(attempt, source));
        let owner = Arc::new(Session(Arc::clone(self)));
        assert!(self.compactions.finish(&thread, attempt, prepared, owner));
    }
}

#[async_trait]
impl Sessions for World {
    async fn open(&self, input: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        self.call(
            "open",
            json!({
                "providerSessionId": input.provider_session_id,
                "model": input.model_selection.model,
                "cwd": input.runtime_policy.cwd,
                "allowPromptSuggestions": input.allow_prompt_suggestions,
                "resumeFrom": input.resume_from.map(|session| session.id),
                "initialNativeThreadId": input.initial_native_thread_id,
                "itemIdentityV2": input.item_identity_v2,
            }),
        );
        match self.scenario.agent.open.as_deref() {
            Some("workspace-missing") => {
                let writes = &self.scenario.upstream["writes"];
                let message = &writes[0]["events"][0]["payload"]["failure"]["message"];
                let message = message.as_str().unwrap().to_owned();
                return Err(SessionError::WorkspaceMissing(message));
            }
            Some(name) => {
                return Err(SessionError::Failed {
                    action: "open",
                    id: input.provider_session_id,
                    cause: Some(cause(self.failure(name))),
                });
            }
            None => {}
        }
        if self.scenario.stopped_while_opening {
            let mut records = lock(&self.records);
            let mut runs = records.runs.iter_mut();
            let run = runs.find(|run| run.id == self.scenario.run_id).unwrap();
            run.status = RunStatus::Cancelled;
        }
        Ok(self.session())
    }

    async fn get(&self, _id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        self.scenario.live.then(|| self.session())
    }

    async fn forget_loaded_thread(
        &self,
        _id: &ProviderSessionId,
        _thread_id: &ThreadId,
        thread: &ProviderThread,
    ) {
        self.call("forgetLoaded", json!({ "providerThread": thread }));
    }

    async fn detach(
        &self,
        id: &ProviderSessionId,
        _thread_id: &ThreadId,
        detail: Option<String>,
    ) -> Result<(), SessionError> {
        self.call(
            "detach",
            json!({ "providerSessionId": id, "detail": detail }),
        );
        Ok(())
    }

    async fn hold_for_turn(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_id: &ProviderThreadId,
        _run_ordinal: u64,
    ) -> TurnHold {
        TurnHold(None)
    }

    async fn release(
        &self,
        _id: &ProviderSessionId,
        _reason: ReleaseReason,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!("a start releases no session")
    }
    async fn turn_events(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_ids: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!("the executor asks for the events")
    }
    async fn shutdown(&self) {}
}

impl World {
    fn session(&self) -> Arc<dyn SessionRuntime> {
        Arc::new(Session(self.me.upgrade().unwrap()))
    }
}

fn turn(input: &StartTurn) -> Value {
    let attachments = json!(input.message.attachments);
    let attachments = attachments.as_array().unwrap().iter();
    let attachments: Vec<&Value> = attachments.map(|attachment| &attachment["id"]).collect();
    json!({
        "providerThread": input.provider_thread,
        "text": input.message.text,
        "attachments": attachments,
        "inlineContextLength": input.inline_context_length,
        "resume": input.resume,
        "restartContinuationOf": input.restart_continuation_of,
    })
}

#[async_trait]
impl SessionRuntime for Session {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.session.provider_instance_id
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.0.driver
    }
    fn provider_session(&self) -> &ProviderSession {
        &self.0.session
    }
    fn is_usage_login_current(&self, retry: Option<(&str, &str)>) -> Option<bool> {
        Some(retry.is_some())
    }
    fn model_context_window(&self, _selection: &ModelSelection) -> Option<u64> {
        self.0.scenario.agent.window
    }
    fn can_reuse_context_usage(&self, _previous: &ModelSelection, _next: &ModelSelection) -> bool {
        self.0.scenario.agent.reuses
    }
    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            prefers_message_references: self.0.scenario.agent.reads,
            restart_steer_receipts: self.0.scenario.agent.receipts,
            compact: self.0.scenario.agent.compacts,
            resume_turn: self.0.scenario.agent.resumes_turns,
            native_turn_kept: self.0.scenario.agent.turns.is_some(),
            inject_history: self.0.scenario.agent.injects.is_some(),
            ..SessionFeatures::default()
        }
    }
    fn prepares_compaction(&self) -> bool {
        self.0.scenario.copy.is_some()
    }
    async fn compaction_threshold(&self, _native_thread_id: &str) -> Option<u64> {
        self.0.scenario.agent.threshold
    }
    async fn apply_prepared_compaction(
        &self,
        thread: &ProviderThread,
        prepared: &PreparedCompaction,
        selection: &ModelSelection,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        let world = &self.0;
        world.call(
            "applyPreparedCompaction",
            json!({
                "providerThread": thread,
                "prepared": prepared.native_thread_id,
                "model": selection.model,
            }),
        );
        let agent = &world.scenario.agent;
        if agent.dropped_meanwhile {
            drop(world.compactions.drop_where(|_, _| true));
        }
        match agent.apply.as_deref() {
            Some("none") => Ok(None),
            Some("fail") => Err(world.failure("resume")),
            _ => {
                let mut applied = json!(thread);
                applied["nativeThreadRef"] = json!({
                    "driver": world.driver,
                    "nativeId": prepared.native_thread_id,
                    "strength": "strong",
                });
                Ok(Some(serde_json::from_value(applied).unwrap()))
            }
        }
    }
    async fn discard_prepared_compaction(&self, prepared: &PreparedCompaction) {
        let discarded = json!({ "prepared": prepared.native_thread_id });
        self.0.call("discardPreparedCompaction", discarded);
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        let world = &self.0;
        world.call(
            "ensureThread",
            json!({
                "title": input.title,
                "model": input.model_selection.model,
                "cwd": input.runtime_policy.cwd,
                "providerSessionId": input.provider_session_id,
                "existing": input.existing,
                "forceNew": input.force_new,
            }),
        );
        let agent = &world.scenario.agent;
        let started = world.started.fetch_add(1, Ordering::Relaxed) + 1;
        let native = agent.same_native_id.clone();
        let native = native.unwrap_or_else(|| format!("native-new-{started}"));
        let mut thread = json!(input.existing.unwrap());
        thread["nativeThreadRef"] =
            json!({ "driver": world.driver, "nativeId": native, "strength": "strong" });
        thread["status"] = json!("idle");
        world.answer(
            agent.ensure.as_ref(),
            serde_json::from_value(thread).unwrap(),
        )
    }

    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        self.0.call(
            "resumeThread",
            json!({
                "providerThread": input.provider_thread,
                "model": input.model_selection.unwrap().model,
                "cwd": input.runtime_policy.unwrap().cwd,
                "importedNativeSession": input.imported_native_session,
                "restartContinuationRun": input.restart_continuation_run,
            }),
        );
        let mut thread = json!(input.provider_thread);
        thread["status"] = json!("idle");
        let thread = serde_json::from_value(thread).unwrap();
        self.0.answer(self.0.scenario.agent.resume.as_ref(), thread)
    }

    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.0.call("startTurn", turn(&input));
        let mut starts = lock(&self.0.starts);
        let failure = (!starts.is_empty()).then(|| starts.remove(0));
        drop(starts);
        self.0.answer(failure.as_ref(), ())
    }

    async fn has_background_work(&self, _thread: Option<&ProviderThread>) -> bool {
        self.0.scenario.agent.busy
    }

    async fn inject_history(
        &self,
        thread: &ProviderThread,
        messages: Vec<HistoricalMessage>,
        context: String,
    ) -> Result<bool, AdapterError> {
        self.0.call(
            "injectHistory",
            json!({ "providerThread": thread, "messages": messages, "context": context }),
        );
        match self.0.scenario.agent.injects.as_deref() {
            Some("yes") => Ok(true),
            Some("no") => Ok(false),
            // The user stops the run while the history goes in.
            Some("stopped") => {
                let mut records = lock(&self.0.records);
                let mut runs = records.runs.iter_mut();
                let run = runs.find(|run| run.id == self.0.scenario.run_id);
                run.expect("the run").status = RunStatus::Cancelled;
                Ok(true)
            }
            failure => self.0.answer(failure.map(str::to_owned).as_ref(), true),
        }
    }

    async fn native_turn_kept(
        &self,
        thread: &ProviderThread,
        native_turn_id: &str,
    ) -> Result<bool, AdapterError> {
        let world = &self.0;
        world.call(
            "nativeTurnKept",
            json!({ "providerThread": thread, "nativeTurnId": native_turn_id }),
        );
        let turns = world.scenario.agent.turns.as_ref();
        let said = turns.and_then(|turns| turns.get(native_turn_id));
        match said.map(String::as_str) {
            Some("kept") => Ok(true),
            Some("dropped") => Ok(false),
            Some("stopped") => {
                let mut records = lock(&world.records);
                let mut runs = records.runs.iter_mut();
                let run = runs.find(|run| run.id == world.scenario.run_id);
                run.expect("the run").status = RunStatus::Cancelled;
                Ok(false)
            }
            said => Err(world.failure(said.expect("an answer for the turn"))),
        }
    }

    async fn compact_thread(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.0.call("compactThread", turn(&input));
        Ok(())
    }

    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        self.0.call(
            "interruptTurn",
            json!({
                "providerThread": input.provider_thread,
                "providerTurnId": input.provider_turn_id,
                "requestRuntimeRestart": input.request_runtime_restart,
            }),
        );
        self.0.answer(self.0.scenario.agent.interrupt.as_ref(), ())
    }

    async fn steer_turn(&self, _input: SteerTurn) -> Result<(), AdapterError> {
        unreachable!("a start does not steer")
    }
    async fn respond_to_request(&self, _input: RequestResponse) -> Result<(), AdapterError> {
        unreachable!("a start answers no request")
    }
    async fn read_thread_snapshot(
        &self,
        _thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        unreachable!("a start reads no snapshot")
    }
    async fn rollback_thread(&self, _: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        unreachable!("a start rolls nothing back")
    }
    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        let world = &self.0;
        let turns = input.source_turns.iter().map(|turn| turn.id.clone());
        world.call(
            "forkThread",
            json!({
                "source": input.source,
                "sourceTurns": turns.collect::<Vec<_>>(),
                "turn": input.turn,
                "message": input.message.map(|message| message.id),
                "targetThreadId": input.target_thread,
                "model": input.model_selection.unwrap().model,
                "cwd": input.runtime_policy.unwrap().cwd,
            }),
        );
        let said = world.scenario.agent.fork.as_deref();
        if said.is_some_and(|said| said.starts_with("stopped")) {
            let mut records = lock(&world.records);
            let mut runs = records.runs.iter_mut();
            let run = runs.find(|run| run.id == world.scenario.run_id);
            run.expect("the run").status = RunStatus::Cancelled;
        }
        if said.is_some_and(|said| said != "stopped") {
            return Err(world.failure("fork"));
        }
        let mut thread = json!(input.source);
        thread["id"] = json!("provider-thread:minted");
        thread["appThreadId"] = json!(input.target_thread);
        thread["nativeThreadRef"] =
            json!({ "driver": world.driver, "nativeId": "native-copy", "strength": "strong" });
        thread["forkedFrom"] = json!({ "providerThreadId": input.source.id });
        thread["status"] = json!("idle");
        Ok(serde_json::from_value(thread).unwrap())
    }
    async fn close(&self) {}
}

#[async_trait]
impl RunExecutor for World {
    fn fork_baseline(&self, input: BaselineInput) -> BoxFuture<'static, ()> {
        self.call(
            "forkBaseline",
            json!({
                "ordinalWithinScope": input.ordinal_within_scope,
                "sourceOrdinalWithinScope": input.source_ordinal_within_scope,
            }),
        );
        std::future::ready(()).boxed()
    }

    /// What the oracle's executor does with the session.
    async fn start_root_run(&self, input: RootRun) -> Result<(), RunError> {
        self.tell("run");
        let message = &input.message;
        let mut message_json = json!({
            "messageId": message.message_id,
            "text": message.text,
            "attachments": message.attachments,
            "createdBy": message.created_by,
            "creationSource": message.creation_source,
        });
        if let Some(task) = &message.scheduled_task_id {
            message_json["scheduledTaskId"] = json!(task);
        }
        if !message.carried_steers.is_empty() {
            message_json["carriedSteerMessageIds"] = json!(message.carried_steers);
        }
        if let Some(sender) = &message.sender_thread_id {
            message_json["senderThreadId"] = json!(sender);
        }
        *lock(&self.root_run) = json!({
            "commandId": input.command_id,
            "providerSessionId": input.provider_session_id,
            "run": input.run,
            "rootNode": input.root_node,
            "attempt": input.attempt,
            "providerThread": input.provider_thread,
            "checkpointScopeId": input.checkpoint_scope.id,
            "providerTurnOrdinal": input.provider_turn_ordinal,
            "nativeThreadHasTurns": input.native_thread_has_turns,
            "resume": input.resume,
            "relatedThreadIds": input.related_thread_ids,
            "relatedProviderThreadIds": input.related_provider_thread_ids,
            "message": message_json,
            "model": input.model_selection.model,
            "shouldStart": input.controls.should_start_turn().await.unwrap(),
            "shouldFinalize": input.controls.should_finalize().await.unwrap(),
        });
        let retry = Some(("a@example.com", "work"));
        *lock(&self.login_current) = input.session.is_usage_login_current(retry);
        let compact =
            message.attachments.is_empty() && message.text.trim().to_lowercase() == "/compact";
        let turn = StartTurn {
            thread_id: input.app_thread.id.clone(),
            app_thread: input.app_thread,
            run_id: input.run.id.clone(),
            run_ordinal: input.run.ordinal as i64,
            native_thread_has_turns: input.native_thread_has_turns,
            provider_turn_ordinal: input.provider_turn_ordinal as i64,
            restart_continuation_of: input.run.restart_continuation_of_run_id.flatten(),
            resume: input.resume,
            attempt_id: input.attempt.id,
            root_node_id: input.root_node.id,
            provider_thread: input.provider_thread,
            message: input.message,
            inline_context_length: input.inline_context_length,
            model_selection: input.model_selection,
            runtime_policy: input.runtime_policy,
            app_context: Vec::new(),
            agent_feedback: None,
        };
        let sent = if compact {
            input.session.compact_thread(turn.clone()).await
        } else {
            input.session.start_turn(turn.clone()).await
        };
        if self.scenario.drops_prompt {
            let dropped = input.controls.dropped_inline_handoffs().await;
            lock(&self.root_run)["dropped"] = json!(dropped);
        }
        let Err(error) = sent else { return Ok(()) };
        let recovered = input.controls.recover_lost_session(&turn, &error).await;
        lock(&self.root_run)["recovered"] = match recovered {
            Ok(thread) => json!(thread),
            Err(_) => json!("failed"),
        };
        Err(error.into())
    }
}

impl SignInGate for World {
    fn admit(&self, _: &ProviderInstanceId) -> Result<SignInPass, Cause> {
        Ok(SignInPass::default())
    }

    fn prompt_command<'a>(
        &'a self,
        instance: &'a ProviderInstanceId,
        text: &'a str,
        sent_by_person: bool,
    ) -> BoxFuture<'a, Result<bool, String>> {
        let Some(answer) = &self.scenario.sign_out else {
            return Box::pin(async { Ok(false) });
        };
        self.call(
            "promptCommand",
            json!({
                "instanceId": instance,
                "text": text,
                "hasAttachments": false,
                "sentByPerson": sent_by_person,
            }),
        );
        Box::pin(async move {
            answer
                .as_bool()
                .ok_or_else(|| answer.as_str().unwrap().to_owned())
        })
    }
}
