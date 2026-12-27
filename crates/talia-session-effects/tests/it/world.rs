//! The fakes around an effect, the same as in tests/upstream/effects.mjs: they
//! note what they are asked and answer as the scenario says.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_contracts::stored;
use talia_kernel::testing::{CountingUuids, FakeSink, id};
use talia_kernel::*;
use talia_model::*;
use talia_prims::{Clock, ManualClock};
use talia_provider::*;
use talia_session_effects::{Effects, Services};
use tokio_util::sync::CancellationToken;

/// `null` is another answer than nothing.
fn given<'de, D: serde::Deserializer<'de>>(json: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(json).map(Some)
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Agent {
    pub interrupt: Option<String>,
    pub respond: Option<String>,
    #[serde(deserialize_with = "given")]
    pub subagent: Option<Value>,
    pub steer: Option<String>,
    /// What the turn became while the agent was asked to steer it.
    pub turn: Option<Value>,
    pub references: bool,
    /// Whether it takes a new model and title.
    pub applies: Option<bool>,
    pub apply: Option<String>,
    pub detach: Option<String>,
    #[serde(rename = "failRun")]
    pub fail_run: Option<String>,
}

/// What of the turn is over how many milliseconds after the effect began.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct End {
    pub at: i64,
    #[serde(default)]
    pub turn: bool,
    #[serde(default)]
    pub attempt: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scenario {
    pub name: String,
    pub request: Value,
    pub records: Value,
    #[serde(default)]
    pub agent: Agent,
    #[serde(default = "yes")]
    pub live: bool,
    #[serde(default)]
    pub ends: Vec<End>,
    #[serde(default)]
    pub will_retry: bool,
    #[serde(default)]
    pub dispatch_fails: bool,
    /// The provider instance is disabled in the settings.
    #[serde(default)]
    pub disabled: bool,
    pub upstream: Value,
}

#[derive(Deserialize)]
pub struct Recording {
    pub thread: Value,
    pub scenarios: Vec<Scenario>,
}

pub fn recording() -> Recording {
    let text = include_str!("../upstream/recorded/effects.json");
    let mut recording = serde_json::from_str(text).expect("the recording");
    talia_agent_names::told(&mut recording);
    serde_json::from_value(recording).expect("the recording")
}

pub fn read<T: serde::de::DeserializeOwned>(json: &Value) -> T {
    serde_json::from_value(json.clone()).expect("a record")
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().expect("a lock")
}

pub struct World {
    scenario: Scenario,
    records: Mutex<ThreadRecords>,
    ends: Mutex<Vec<End>>,
    calls: Mutex<Vec<Value>>,
    commands: Mutex<Vec<Value>>,
    clock: Arc<ManualClock>,
    sink: FakeSink,
    session: ProviderSession,
}

impl World {
    pub fn new(thread: &Value, scenario: Scenario) -> Arc<Self> {
        let mut records = ThreadRecords::of(read(thread));
        macro_rules! lists {
            ($($field:ident = $name:literal),*) => {
                $(if let Some(rows) = scenario.records.get($name) {
                    records.$field = read(rows);
                })*
            };
        }
        lists!(
            attempts = "attempts",
            provider_threads = "providerThreads",
            provider_turns = "providerTurns",
            runtime_requests = "runtimeRequests",
            runs = "runs",
            messages = "messages"
        );
        let session = read(&json!({
            "id": "provider-session:claude-1",
            "driver": "claudeAgent",
            "providerInstanceId": "claude-1",
            "status": "running",
            "cwd": "/work",
            "model": null,
            "capabilities": serde_json::from_str::<Value>(include_str!(
                "../upstream/recorded/capabilities.json"
            ))
            .expect("capabilities"),
            "createdAt": "2026-01-02T03:04:00.000Z",
            "updatedAt": "2026-01-02T03:04:00.000Z",
            "lastError": null,
        }));
        Arc::new(Self {
            ends: Mutex::new(scenario.ends.clone()),
            records: Mutex::new(records),
            scenario,
            calls: Mutex::default(),
            commands: Mutex::default(),
            clock: Arc::new(ManualClock::at(0)),
            sink: FakeSink::default(),
            session,
        })
    }

    pub fn effects(self: &Arc<Self>) -> Effects {
        Effects::new(self.services())
    }

    pub fn services(self: &Arc<Self>) -> Services {
        let env = Env {
            clock: self.clock.clone(),
            uuids: Arc::new(CountingUuids::default()),
        };
        let sessions: Arc<dyn Sessions> = Arc::new(Live(self.clone()));
        Services {
            env: Need::ready(Arc::new(env)),
            reads: Need::ready(self.clone()),
            sink: Need::ready(Arc::new(self.sink.clone())),
            sessions: Need::ready(sessions),
            dispatcher: Need::ready(self.clone()),
            settings: Need::ready(self.clone()),
            turns: Need::ready(self.clone()),
            credentials: Want::ready(self.clone()),
            app_notes: Want::absent(),
        }
    }

    pub fn effect(&self) -> PendingEffect {
        PendingEffect {
            id: "effect:command:1:what".into(),
            command_id: id("command:1"),
            thread_id: lock(&self.records).thread.id.clone(),
            request: read(&self.scenario.request),
            available_at: None,
        }
    }

    /// Runs the effect for five seconds and returns the same as the oracle.
    /// `cancel_at` is the millisecond at which a command cancels it.
    pub async fn play(self: &Arc<Self>, cancel_at: Option<i64>) -> Value {
        let cancelled = CancellationToken::new();
        let cancel = cancelled.clone();
        let (effects, effect) = (self.effects(), self.effect());
        let (will_retry, clock) = (self.scenario.will_retry, self.clock.clone());
        let running = tokio::spawn(async move {
            let done = effects.execute(&effect, will_retry, cancelled).await;
            (done, clock.now_millis())
        });
        for now in 1..=50 {
            self.clock.advance(Duration::from_millis(100)).await;
            self.end_until(now * 100).await;
            if cancel_at == Some(now * 100) {
                cancel.cancel();
            }
            self.clock.advance(Duration::ZERO).await;
        }
        assert!(running.is_finished(), "{}", self.scenario.name);
        let (done, took) = running.await.expect("runs");
        let mut played = json!({
            "calls": *lock(&self.calls),
            "commands": *lock(&self.commands),
            "took": took,
        });
        if let Err(error) = done {
            assert!(error.retry);
            played["failed"] = json!(why(&error));
        }
        played
    }

    async fn end_until(&self, now: i64) {
        loop {
            let end = {
                let mut ends = lock(&self.ends);
                match ends.first() {
                    Some(end) if end.at <= now => ends.remove(0),
                    _ => return,
                }
            };
            let mut bodies = Vec::new();
            {
                let mut records = lock(&self.records);
                if end.turn {
                    let turn = &mut records.provider_turns[0];
                    turn.status = talia_contracts::OrchestrationV2ProviderTurnStatus::Interrupted;
                    bodies.push(EventBody::ProviderTurnUpdated(Box::new(turn.clone())));
                }
                if end.attempt {
                    let attempt = &mut records.attempts[0];
                    attempt.status = talia_contracts::OrchestrationV2RunAttemptStatus::Interrupted;
                    bodies.push(EventBody::RunAttemptUpdated(Box::new(attempt.clone())));
                }
            }
            let thread_id = lock(&self.records).thread.id.clone();
            let time = Timestamp::from_epoch_millis(now).expect("a time");
            let events = bodies
                .into_iter()
                .map(|body| EventDraft::new(thread_id.clone(), time, body).with_id(id("event:1")));
            let write = Write {
                events: events.collect(),
                ..Write::default()
            };
            self.sink.write(write).await.expect("writes");
        }
    }

    fn call(&self, name: &str, mut input: Value) {
        input["call"] = json!(name);
        lock(&self.calls).push(input);
    }

    /// Notes the call and says how the agent refuses it.
    fn apply(&self, call: &str, input: Value) -> Option<AdapterError> {
        self.call(call, input);
        let detail = self.scenario.agent.apply.clone()?;
        Some(AdapterError::Protocol {
            driver: self.session.driver.clone(),
            detail,
            reason: None,
            payload: None,
            cause: None,
        })
    }

    fn detach(
        &self,
        session: &ProviderSessionId,
        thread_id: &ThreadId,
        detail: Option<String>,
        native: Option<&ProviderThread>,
    ) -> Option<SessionError> {
        let mut input = json!({ "providerSessionId": session, "threadId": thread_id });
        if let Some(detail) = detail {
            input["detail"] = json!(detail);
        }
        if let Some(native) = native {
            input["handoffProviderThread"] = json!(native);
        }
        self.call("detach", input);
        let text = self.scenario.agent.detach.clone()?;
        Some(SessionError::Failed {
            action: "release",
            id: session.clone(),
            cause: Some(cause(text)),
        })
    }

    fn interrupt_failure(&self, text: &str) -> AdapterError {
        let driver = self.session.driver.clone();
        let thread = id("provider-thread:main");
        let turn = id("provider-turn:claudeAgent:native-1");
        if text == "timeout" {
            return AdapterError::InterruptTimeout {
                driver,
                thread,
                turn,
                timeout_ms: 15_000,
            };
        }
        AdapterError::Interrupt {
            driver,
            thread,
            turn,
            cause: Some(cause(text)),
        }
    }
}

/// The sentence that says why, as the oracle takes it.
fn why(error: &EffectError) -> String {
    let inner = error.cause.as_ref().expect("a cause");
    let text = inner.to_string();
    match inner.source() {
        // Upstream's `ProviderAdapterSteerDeclinedError` has no message.
        Some(cause) if cause.to_string().starts_with("the provider declined") => String::new(),
        Some(cause) if !text.starts_with("Failed to respond to runtime request") => {
            cause.to_string()
        }
        _ => text,
    }
}

impl SettingsReader for World {
    fn current(&self) -> Arc<ServerSettings> {
        let enabled = !self.scenario.disabled;
        let instance = json!({ "driver": "claudeAgent", "enabled": enabled });
        Arc::new(read(
            &json!({ "providerInstances": { "claude-1": instance } }),
        ))
    }
}

fn keep<T: PartialEq>(wanted: &Option<Vec<T>>, value: &T) -> bool {
    wanted.as_ref().is_none_or(|wanted| wanted.contains(value))
}

#[async_trait]
impl Reads for World {
    async fn find_thread(&self, _thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(Some(lock(&self.records).thread.clone()))
    }

    async fn thread_records(
        &self,
        _thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let all = lock(&self.records).clone();
        let mut picked = ThreadRecords::of(all.thread);
        for field in fields {
            match field {
                RecordField::Attempts => {
                    picked.attempts = all.attempts.clone();
                    picked.attempts.retain(|a| keep(&filter.attempt_ids, &a.id));
                }
                RecordField::ProviderThreads => {
                    picked.provider_threads = all.provider_threads.clone();
                    let threads = &mut picked.provider_threads;
                    threads.retain(|t| keep(&filter.provider_thread_ids, &t.id));
                }
                RecordField::ProviderTurns => {
                    picked.provider_turns = all.provider_turns.clone();
                    let turns = &mut picked.provider_turns;
                    turns.retain(|t| keep(&filter.provider_turn_ids, &t.id));
                    turns.retain(|t| {
                        keep(&filter.provider_turn_thread_ids, &t.provider_thread_id)
                            && (filter.provider_turn_attempt_ids.is_none()
                                || t.run_attempt_id.as_ref().is_some_and(|attempt| {
                                    keep(&filter.provider_turn_attempt_ids, attempt)
                                }))
                    });
                }
                RecordField::Runs => {
                    picked.runs = all.runs.clone();
                    picked.runs.retain(|run| {
                        keep(&filter.run_ids, &run.id) && keep(&filter.run_statuses, &run.status)
                    });
                }
                RecordField::Messages => {
                    picked.messages = all.messages.clone();
                    let messages = &mut picked.messages;
                    messages.retain(|message| keep(&filter.message_ids, &message.id));
                }
                RecordField::RuntimeRequests => {
                    picked.runtime_requests = all.runtime_requests.clone();
                }
                other => panic!("{other:?} is not needed"),
            }
        }
        Ok(picked)
    }

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        Err(ReadError::NotBuilt("turn_item"))
    }

    async fn effect_created_at(&self, _effect_id: &str) -> Result<Timestamp, ReadError> {
        Ok(read(&json!("2026-01-02T03:04:07.000Z")))
    }
}

#[async_trait]
impl Dispatcher for World {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let json = match &command {
            Command::Client(command) => stored::to_value(command),
            Command::Internal(command) => stored::to_value(command),
            Command::InterruptEvenIfSettled(command) => stored::to_value(command),
        };
        lock(&self.commands).push(json.expect("a command"));
        if self.scenario.dispatch_fails {
            return Err(DispatchError::AboveCeiling {
                command_id: command.command_id().clone(),
                thread_id: command.thread_id().clone(),
                message: "the command was refused".into(),
            });
        }
        Ok(Dispatched {
            sequence: 1,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, _thread_id: &ThreadId) -> ThreadGuard {
        unreachable!("the effects take no lock")
    }
}

#[async_trait]
impl TurnStarter for World {
    async fn start(&self, _: &ThreadId, _: &RunId, _: bool) -> Result<(), EffectError> {
        unreachable!("an effect starts no turn")
    }
    async fn fail_starting_run(&self, run: StartingRun) -> Result<(), EffectError> {
        self.call(
            "failStartingRun",
            json!({
                "threadId": run.thread_id,
                "runId": run.run_id,
                "attemptId": run.attempt_id,
                "rootNodeId": run.root_node_id,
                "message": run.message,
            }),
        );
        let failure = self.scenario.agent.fail_run.clone();
        failure.map_or(Ok(()), |text| {
            Err(EffectError {
                message: "run".into(),
                retry: true,
                cause: Some(cause(text)),
            })
        })
    }
}

/// Upstream's session manager revokes them itself, so the order says "of the
/// call before".
#[async_trait]
impl McpCredentials for World {
    async fn prepare(&self, _: &ThreadId, _: &ProviderInstanceId) -> McpLease {
        unreachable!("no effect prepares credentials")
    }
    fn touch(&self, _: &ThreadId) {}
    async fn revoke_thread(&self, thread_id: &ThreadId) {
        let mut calls = lock(&self.calls);
        let detach = calls.last_mut().expect("a call");
        assert_eq!(detach["call"], "detach");
        assert_eq!(detach["threadId"], json!(thread_id));
        detach["revokeMcpCredential"] = json!(true);
    }
}

/// The world as the session manager and as its one session.
struct Live(Arc<World>);

#[async_trait]
impl Sessions for Live {
    async fn open(&self, _input: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        unreachable!("an effect opens nothing")
    }
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        assert_eq!(*id, self.0.session.id);
        let live = self.0.scenario.live;
        live.then(|| Arc::new(Self(self.0.clone())) as Arc<dyn SessionRuntime>)
    }
    async fn release(
        &self,
        _id: &ProviderSessionId,
        _reason: ReleaseReason,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!("an effect releases nothing")
    }
    async fn detach(
        &self,
        id: &ProviderSessionId,
        thread_id: &ThreadId,
        detail: Option<String>,
    ) -> Result<(), SessionError> {
        let refused = self.0.detach(id, thread_id, detail, None);
        refused.map_or(Ok(()), Err)
    }
    async fn detach_for_handoff(
        &self,
        id: &ProviderSessionId,
        thread_id: &ThreadId,
        detail: Option<String>,
        provider_thread: &ProviderThread,
    ) -> Result<(), SessionError> {
        let refused = self.0.detach(id, thread_id, detail, Some(provider_thread));
        refused.map_or(Ok(()), Err)
    }
    async fn hold_for_turn(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_id: &ProviderThreadId,
        _run_ordinal: u64,
    ) -> TurnHold {
        TurnHold(None)
    }
    async fn turn_events(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_ids: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!("an effect follows nothing")
    }
    async fn shutdown(&self) {}
}

#[async_trait]
impl SessionRuntime for Live {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.session.provider_instance_id
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.0.session.driver
    }
    fn provider_session(&self) -> &ProviderSession {
        &self.0.session
    }
    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            stop_subagent: self.0.scenario.agent.subagent.is_some(),
            apply_model_selection: self.0.scenario.agent.applies != Some(false),
            apply_thread_title: self.0.scenario.agent.applies != Some(false),
            prefers_message_references: self.0.scenario.agent.references,
            ..SessionFeatures::default()
        }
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
        if let Some(text) = &self.0.scenario.agent.interrupt {
            return Err(self.0.interrupt_failure(text));
        }
        self.0.end_until(0).await;
        Ok(())
    }
    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        let mut call = json!({ "requestId": input.request_id });
        if let Some(decision) = &input.decision {
            call["decision"] = json!(decision);
        }
        if let Some(feedback) = &input.feedback {
            call["feedback"] = json!(feedback);
        }
        if let Some(answers) = &input.answers {
            call["answers"] = answers.clone();
        }
        self.0.call("respond", call);
        match &self.0.scenario.agent.respond {
            None => Ok(()),
            Some(text) => Err(AdapterError::RespondToRequest {
                driver: self.0.session.driver.clone(),
                request: input.request_id,
                cause: Some(cause(text.clone())),
            }),
        }
    }
    async fn stop_subagent(
        &self,
        input: StopSubagent,
    ) -> Result<Option<SubagentOutcome>, AdapterError> {
        self.0.call(
            "stopSubagent",
            json!({
                "providerThread": input.provider_thread,
                "nativeTaskId": input.native_task_id,
                "requestedAt": input.requested_at,
            }),
        );
        let answer = self.0.scenario.agent.subagent.as_ref().expect("supported");
        if let Some(text) = answer.as_str() {
            return Err(self.0.interrupt_failure(text));
        }
        if answer.is_null() {
            return Ok(None);
        }
        Ok(Some(SubagentOutcome {
            status: match answer["status"].as_str() {
                Some("completed") => "completed",
                Some("cancelled") => "cancelled",
                other => panic!("no status {other:?}"),
            },
            completed_at: read(&answer["completedAt"]),
            result: read(&answer["result"]),
        }))
    }
    async fn ensure_thread(&self, _input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("ensure"))
    }
    async fn resume_thread(&self, _input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("resume"))
    }
    async fn start_turn(&self, _input: StartTurn) -> Result<(), AdapterError> {
        Err(self.unsupported("start"))
    }
    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        let message = &input.message;
        let mut sent = json!({
            "messageId": message.message_id,
            "text": message.text,
            "attachments": message.attachments,
            "createdBy": message.created_by,
            "creationSource": message.creation_source,
        });
        if let Some(task) = &message.scheduled_task_id {
            sent["scheduledTaskId"] = json!(task);
        }
        if let Some(sender) = &message.sender_thread_id {
            sent["senderThreadId"] = json!(sender);
        }
        let mut call = json!({
            "threadId": input.thread_id,
            "runId": input.run_id,
            "providerThread": input.provider_thread,
            "providerTurnId": input.provider_turn_id,
            "message": sent,
        });
        if let Some(selection) = &input.model_selection {
            call["modelSelection"] = json!(selection);
        }
        if input.requeued_if_unread {
            call["requeuedIfUnread"] = json!(true);
        }
        assert!(input.app_context.is_empty() && message.carried_steers.is_empty());
        self.0.call("steerTurn", call);
        let agent = &self.0.scenario.agent;
        if let Some(status) = &agent.turn {
            lock(&self.0.records).provider_turns[0].status = read(status);
        }
        let (driver, thread) = (self.driver().clone(), input.provider_thread.id);
        let turn = input.provider_turn_id;
        match agent.steer.as_deref() {
            None => Ok(()),
            Some("unsupported") => Err(AdapterError::SteerUnsupported { driver, thread }),
            Some("declined") => Err(AdapterError::SteerDeclined {
                driver,
                thread,
                turn,
            }),
            Some(text) => Err(AdapterError::Steer {
                driver,
                thread,
                turn,
                cause: Some(cause(text.to_owned())),
            }),
        }
    }
    async fn apply_model_selection(
        &self,
        thread: &ProviderThread,
        selection: ModelSelection,
    ) -> Result<(), AdapterError> {
        let input = json!({ "providerThread": thread, "modelSelection": selection });
        self.0
            .apply("applyModelSelection", input)
            .map_or(Ok(()), Err)
    }
    async fn apply_thread_title(
        &self,
        thread: &ProviderThread,
        title: String,
    ) -> Result<(), AdapterError> {
        let input = json!({ "providerThread": thread, "title": title });
        self.0.apply("applyThreadTitle", input).map_or(Ok(()), Err)
    }
    async fn read_thread_snapshot(
        &self,
        _thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        Err(self.unsupported("read"))
    }
    async fn rollback_thread(
        &self,
        _input: RollbackThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        Err(self.unsupported("rollback"))
    }
    async fn fork_thread(&self, _input: ForkThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("fork"))
    }
    async fn close(&self) {}
}
