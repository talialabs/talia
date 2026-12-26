//! The rest of the server, in memory: a store that keeps the rows of the
//! events written to it and honours the guards, and an agent the test plays.
//! Every call can be told to panic or to fail.

use std::collections::HashMap;
use std::future::pending;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{App, Feature, Need, Registry, assemble};
use talia_contracts::OrchestrationV2MessageMediaSizes;
use talia_kernel::testing::CountingUuids;
use talia_kernel::*;
use talia_model::*;
use talia_prims::{Clock, ManualClock};
use talia_provider::failure::HANDOFF_BUDGET;
use talia_provider::*;
use tokio::sync::{Notify, mpsc};

pub type Events = mpsc::Sender<Result<AdapterEvent, AdapterError>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hazard {
    Panic,
    Fail,
}

/// What happens at the nth call of a name.
pub type Hazards = Arc<dyn Fn(&'static str, usize) -> Option<Hazard> + Send + Sync>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Prompt {
    #[default]
    Accepted,
    Refused,
    /// Refused because no room is left for the history of another agent.
    TooLong,
    /// Refused when the test says so.
    Held,
}

#[derive(Default)]
struct State {
    /// Payloads by record type and id, in the order they were first written.
    rows: HashMap<String, Vec<(String, Value)>>,
    /// Of the items, by thread and id.
    places: HashMap<(String, String), u64>,
    log: Vec<Value>,
    /// The instances whose usage limits were asked to be read again.
    usage_reads: Vec<String>,
    calls: HashMap<&'static str, usize>,
    fail_writes: usize,
    /// Why they fail: SQLite's code, or nothing that another try could help.
    refusal: Option<i32>,
    /// What the hub behind the instance says, if there is one.
    hub: Option<Value>,
    events: Option<AdapterEvents>,
    /// Committed writes that ended the run.
    ends: usize,
    held: Arc<AtomicUsize>,
}

pub struct World {
    state: Mutex<State>,
    pub clock: ManualClock,
    locks: KeyedLocks<ThreadId>,
    hazards: Hazards,
    settings: Arc<ServerSettings>,
    prompt: Prompt,
    background: bool,
    pub refuse: Notify,
    session: ProviderSession,
    outside: Mutex<Option<Need<dyn SessionEventStore>>>,
}

/// The type and id under which an event's payload is kept.
fn row_of(event: &Value) -> (String, String) {
    let kind = event["type"].as_str().unwrap();
    let kind = kind.rsplit_once('.').unwrap().0;
    let id = event["payload"]["id"].as_str().unwrap();
    (kind.to_owned(), id.to_owned())
}

pub const RUN: &str = "run:talia:1";
const ATTEMPT: &str = "run-attempt:talia:1";
const THREAD: &str = "thread:talia";

fn broken(what: &str) -> Cause {
    cause(format!("{what} is broken"))
}

impl World {
    pub fn new(
        seed: &[Value],
        mode: Option<&str>,
        prompt: Prompt,
        background: bool,
        hazards: Hazards,
    ) -> Arc<Self> {
        let mut settings = json!({});
        if let Some(mode) = mode {
            settings["responseStreamingMode"] = json!(mode);
        }
        let session = json!({
            "id": "provider-session:talia", "driver": "claudeAgent",
            "providerInstanceId": "claudeAgent", "status": "ready", "cwd": "/nowhere",
            "model": null, "capabilities": capabilities(), "createdAt": "1970-01-01T00:00:00.000Z",
            "updatedAt": "1970-01-01T00:00:00.000Z", "lastError": null,
        });
        let world = Arc::new(Self {
            state: Mutex::default(),
            clock: ManualClock::at(0),
            locks: KeyedLocks::default(),
            hazards,
            settings: Arc::new(serde_json::from_value(settings).unwrap()),
            prompt,
            background,
            refuse: Notify::new(),
            session: serde_json::from_value(session).unwrap(),
            outside: Mutex::default(),
        });
        world.store(seed);
        world
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Events of another part of the server.
    pub fn store(&self, events: &[Value]) {
        self.state().keep(events);
    }

    pub fn put_behind_hub(&self, reset: &Value) {
        self.state().hub = Some(reset.clone());
    }

    pub fn log(&self, entry: Value) {
        self.state().log.push(entry);
    }

    pub fn usage_reads(&self) -> Vec<String> {
        self.state().usage_reads.clone()
    }

    pub fn take_log(&self) -> Vec<Value> {
        std::mem::take(&mut self.state().log)
    }

    pub fn fail_writes(&self, count: usize) {
        self.state().fail_writes = count;
    }

    /// Until it is called again with `None`.
    pub fn refuse_writes(&self, code: Option<i32>) {
        let mut state = self.state();
        state.fail_writes = code.map_or(0, |_| usize::MAX);
        state.refusal = code;
    }

    /// What the failure rows say.
    pub fn failures(&self) -> Vec<String> {
        let state = self.state();
        let items = state.rows.get("turn-item").into_iter().flatten();
        items
            .filter_map(|(_, item)| item["failure"]["message"].as_str())
            .map(str::to_owned)
            .collect()
    }

    pub fn ends(&self) -> usize {
        self.state().ends
    }

    /// Runs that keep the session from being released as idle.
    pub fn held(&self) -> usize {
        self.state().held.load(Ordering::Relaxed)
    }

    pub fn calls(&self) -> HashMap<&'static str, usize> {
        self.state().calls.clone()
    }

    pub fn status(&self) -> String {
        let state = self.state();
        state.row("run", RUN).unwrap()["status"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub fn payload<T: serde::de::DeserializeOwned>(&self, kind: &str, id: &str) -> T {
        T::deserialize(self.state().row(kind, id).unwrap()).unwrap()
    }

    /// Panics if the test wants a panic here; true if it wants an error.
    fn reach(&self, name: &'static str) -> bool {
        let count = {
            let mut state = self.state();
            let calls = state.calls.entry(name).or_default();
            *calls += 1;
            *calls - 1
        };
        match (self.hazards)(name, count) {
            Some(Hazard::Panic) => panic!("a planned panic in {name}"),
            Some(Hazard::Fail) => true,
            None => false,
        }
    }

    fn fallible(&self, name: &'static str) -> Result<(), Cause> {
        if self.reach(name) {
            Err(broken(name))
        } else {
            Ok(())
        }
    }

    /// Lets every task run until it waits, and time pass.
    pub async fn pass(&self, millis: u64) {
        self.clock.advance(Duration::from_millis(millis)).await;
    }

    /// Stores an event as the session manager does when no run listens.
    pub async fn outside(&self, event: AdapterEvent) {
        let store = {
            let store = self.outside.lock().unwrap();
            Arc::clone(store.as_ref().unwrap().get())
        };
        let thread = THREAD.parse().unwrap();
        let stored = store.store(&self.session, &thread, event).await;
        self.log(json!({ "outside": stored.is_ok() }));
    }

    /// Opens the agent's stream; the run follows it.
    pub fn events(&self) -> Events {
        let (send, receive) = mpsc::channel(64);
        self.state().events = Some(receive);
        send
    }

    fn records<T: serde::de::DeserializeOwned>(&self, kind: &str) -> Vec<(Value, T)> {
        let state = self.state();
        let rows = state.rows.get(kind).into_iter().flatten();
        rows.map(|(_, row)| (row.clone(), T::deserialize(row).unwrap()))
            .collect()
    }

    fn of_thread<T: serde::de::DeserializeOwned>(&self, kind: &str, thread: &ThreadId) -> Vec<T> {
        let rows = self.records(kind).into_iter();
        rows.filter(|(row, _)| row["threadId"] == thread.as_str())
            .map(|(_, record)| record)
            .collect()
    }

    fn current(&self, statuses: &[&str]) -> bool {
        let state = self.state();
        let run = state.row("run", RUN).unwrap();
        run["activeAttemptId"] == ATTEMPT && statuses.contains(&run["status"].as_str().unwrap())
    }
}

fn capabilities() -> Value {
    let text = include_str!("../upstream/capabilities.json");
    serde_json::from_str(text).unwrap()
}

impl State {
    fn row(&self, kind: &str, id: &str) -> Option<&Value> {
        let rows = self.rows.get(kind)?;
        rows.iter().find(|(key, _)| key == id).map(|(_, row)| row)
    }

    /// `TurnItemPositionStore.allocate`: the next free place among the items of
    /// the same run, unless the item has one.
    fn place(&mut self, thread: &str, item: &str, run: Option<&str>) -> u64 {
        let key = (thread.to_owned(), item.to_owned());
        if let Some(place) = self.places.get(&key) {
            return *place;
        }
        let base = run.map_or(0, |_| 1_000_000);
        let others = self.places.iter().filter(|((of, _), _)| of == thread);
        let in_run = others.map(|(_, place)| *place);
        let in_run = in_run.filter(|place| (base..base + 1_000_000).contains(place));
        let place = in_run.max().unwrap_or(base) + 1;
        self.places.insert(key, place);
        place
    }

    /// The events as they are stored: each item in its place.
    fn placed(&mut self, events: Vec<Event>) -> Vec<Event> {
        let place = |event: Event| {
            let mut json = json!(event);
            if json["type"] != "turn-item.updated" {
                return event;
            }
            let item = &json["payload"];
            let text = |key: &str| item[key].as_str().map(str::to_owned);
            let place = self.place(
                &text("threadId").unwrap(),
                &text("id").unwrap(),
                text("runId").as_deref(),
            );
            json["payload"]["ordinal"] = json!(place);
            serde_json::from_value(json).unwrap()
        };
        events.into_iter().map(place).collect()
    }

    fn keep(&mut self, events: &[Value]) {
        for event in events {
            let (kind, id) = row_of(event);
            let rows = self.rows.entry(kind).or_default();
            let payload = event["payload"].clone();
            match rows.iter_mut().find(|(key, _)| *key == id) {
                Some((_, row)) => *row = payload,
                None => rows.push((id, payload)),
            }
        }
    }

    fn holds_guard(&self, guard: Guard) -> (Option<&'static str>, bool) {
        let same = |kind, record: Value| {
            let id = record["id"].as_str().unwrap();
            self.row(kind, id) == Some(&record)
        };
        match guard {
            Guard::None => (None, true),
            Guard::OnlyIf(holds) => (None, holds()),
            Guard::RunCurrent {
                run_id,
                attempt_id,
                status,
                unless_interrupt_requested,
                ..
            } => {
                let run = self.row("run", run_id.as_str()).unwrap();
                let mut holds =
                    run["activeAttemptId"] == json!(attempt_id) && run["status"] == json!(status);
                let mut name = "run";
                if let Some((request, result)) = unless_interrupt_requested {
                    name = "runUnlessInterrupted";
                    holds &= self.row("turn-item", request.as_str()).is_none()
                        || self.row("turn-item", result.as_str()).is_some();
                }
                (Some(name), holds)
            }
            Guard::ProviderThreadOwner {
                provider_thread_id,
                run_id,
                attempt_id,
                last_run_ordinal,
            } => {
                let thread = self.row("provider-thread", provider_thread_id.as_str());
                let run = self.row("run", run_id.as_str()).unwrap();
                let holds = thread.unwrap()["lastRunOrdinal"] == json!(last_run_ordinal)
                    && run["activeAttemptId"] == json!(attempt_id);
                (Some("owner"), holds)
            }
            Guard::TurnItemUnchanged(item) => (Some("item"), same("turn-item", json!(item))),
            Guard::SubagentUnchanged(row) => (Some("subagent"), same("subagent", json!(row))),
            Guard::NotEndedAfter { record, at } => {
                let row = match &record {
                    WorkRecord::Node(id) => self.row("node", id.as_str()),
                    WorkRecord::Subagent(id) => self.row("subagent", id.as_str()),
                    WorkRecord::TurnItem(id) => self.row("turn-item", id.as_str()),
                    WorkRecord::ProviderTurn(id) => self.row("provider-turn", id.as_str()),
                };
                let ended = row.is_some_and(|row| {
                    let active = ["pending", "running", "waiting"];
                    let ended = Timestamp::parse(row["completedAt"].as_str().unwrap_or_default());
                    !active.contains(&row["status"].as_str().unwrap())
                        && ended.is_ok_and(|ended| ended > at)
                });
                (Some("notEnded"), !ended)
            }
            Guard::ProviderThreadUnchanged(_) => panic!("this crate does not use the guard"),
        }
    }
}

#[async_trait]
impl EventSink for World {
    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        let refusal = self.state().refusal;
        let failed = |events: usize| SinkError::Write {
            event_count: events,
            cause: Some(refusal.map_or_else(
                || broken("the disk"),
                |code| {
                    let error = rusqlite::ffi::Error::new(code);
                    cause(rusqlite::Error::SqliteFailure(error, None))
                },
            )),
        };
        let events: Vec<Value> = write.events.iter().map(|event| json!(event)).collect();
        let without_id = |event: &Value| {
            let mut event = event.clone();
            event.as_object_mut().unwrap().remove("id");
            event
        };
        let hazard = self.reach("write");
        let mut state = self.state();
        let unchanged = write.skip_unchanged_node
            && events.iter().all(|event| {
                let (kind, id) = row_of(event);
                state.row(&kind, &id) == Some(&event["payload"])
            });
        // Upstream asks the sink only about tool calls, and compares the other
        // nodes itself.
        if unchanged && events[0]["payload"]["kind"] != "tool_call" {
            return Ok(Written::default());
        }
        let mut entry = Map::new();
        let written: Vec<Value> = events.iter().map(without_id).collect();
        entry.insert("write".into(), json!(written));
        let (guard, holds) = state.holds_guard(write.guard);
        let holds = holds && !unchanged;
        if let Some(guard) = guard {
            entry.insert("guard".into(), json!(guard));
        }
        if !write.effects.is_empty() {
            let effects = write.effects.iter().map(|effect| {
                json!({
                    "id": effect.id, "commandId": effect.command_id,
                    "threadId": effect.thread_id, "request": effect.request,
                })
            });
            entry.insert("effects".into(), effects.collect());
        }
        if let Some(cancel) = write.cancel_effects {
            let cancel = json!({ "effectTypes": cancel.kinds, "reason": cancel.reason });
            entry.insert("cancel".into(), cancel);
        }
        if write.guard_pending_request_cancellations {
            entry.insert("dismisses".into(), json!(true));
        }
        let fails = state.fail_writes > 0;
        if fails || hazard {
            state.fail_writes = state.fail_writes.saturating_sub(1);
            entry.insert("failed".into(), json!(true));
        } else if !holds {
            entry.insert("refused".into(), json!(true));
        }
        state.log.push(Value::Object(entry));
        if fails || hazard {
            return Err(failed(events.len()));
        }
        if !holds {
            return Ok(Written::default());
        }
        if events
            .iter()
            .any(|event| event["type"] == "run.updated" && event["payload"]["status"] != "running")
        {
            state.ends += 1;
        }
        let placed = state.placed(write.events);
        let events: Vec<Value> = placed.iter().map(|event| json!(event)).collect();
        state.keep(&events);
        let stored = placed.into_iter().map(|event| {
            Arc::new(StoredEvent {
                sequence: 1,
                command_id: None,
                event,
            })
        });
        Ok(Written {
            committed: true,
            events: stored.collect(),
        })
    }

    async fn reserve_turn_item(
        &self,
        thread: &ThreadId,
        item: &TurnItemId,
        run: Option<&RunId>,
    ) -> Result<(), SinkError> {
        if self.reach("reserve") {
            return Err(SinkError::Write {
                event_count: 0,
                cause: Some(broken("the disk")),
            });
        }
        let run = run.map(RunId::as_str);
        self.state().place(thread.as_str(), item.as_str(), run);
        self.log(json!({ "reserve": item }));
        Ok(())
    }

    async fn commit_command(&self, _: CommandCommit) -> Result<Committed, SinkError> {
        panic!("a run commits no command")
    }
    async fn commit_rejected(&self, _: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        panic!("a run rejects no command")
    }
    async fn receipt(&self, _: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        panic!("a run reads no receipt")
    }
    async fn latest_sequence(&self, _: Option<&ThreadId>) -> Result<i64, SinkError> {
        panic!("a run reads no sequence")
    }
    fn subscribe(&self, _: Subscription) -> EventStream {
        panic!("a run subscribes to nothing")
    }
}

fn unreadable(name: &str) -> ReadError {
    ReadError::Failed {
        cause: broken(name),
    }
}

#[async_trait]
impl Reads for World {
    async fn find_thread(&self, id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        if self.reach("find_thread") {
            return Err(unreadable("find_thread"));
        }
        let state = self.state();
        Ok(state
            .row("thread", id.as_str())
            .map(|row| serde::Deserialize::deserialize(row).unwrap()))
    }

    async fn thread_records(
        &self,
        id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        if self.reach("thread_records") {
            return Err(unreadable("thread_records"));
        }
        let mut records = ThreadRecords::of(self.payload("thread", id.as_str()));
        for field in fields {
            match field {
                RecordField::Nodes => {
                    records.nodes = self.of_thread("node", id);
                    let wanted = &filter.node_ids;
                    let wants = |node: &Node| wanted.as_ref().is_none_or(|w| w.contains(&node.id));
                    records.nodes.retain(wants);
                }
                RecordField::Subagents => records.subagents = self.of_thread("subagent", id),
                RecordField::TurnItems => records.turn_items = self.of_thread("turn-item", id),
                RecordField::RuntimeRequests => {
                    let rows = self.records::<RuntimeRequest>("runtime-request");
                    records.runtime_requests = rows.into_iter().map(|(_, row)| row).collect();
                    let turns = &filter.provider_turn_ids;
                    let statuses = &filter.runtime_request_statuses;
                    records.runtime_requests.retain(|request| {
                        turns.as_ref().is_none_or(|turns| {
                            request
                                .provider_turn_id
                                .as_ref()
                                .is_some_and(|t| turns.contains(t))
                        }) && statuses
                            .as_ref()
                            .is_none_or(|all| all.iter().any(|s| json!(request.status) == *s))
                    });
                }
                RecordField::ProviderTurns => {
                    let rows = self.records::<ProviderTurn>("provider-turn");
                    records.provider_turns = rows.into_iter().map(|(_, row)| row).collect();
                    if let Some(ids) = &filter.provider_turn_ids {
                        records.provider_turns.retain(|turn| ids.contains(&turn.id));
                    }
                }
                RecordField::Runs => {
                    records.runs = self.of_thread("run", id);
                    if let Some(ids) = &filter.run_ids {
                        records.runs.retain(|run| ids.contains(&run.id));
                    }
                }
                RecordField::Plans => records.plans = self.of_thread("plan", id),
                other => panic!("{other:?} is not in this world"),
            }
        }
        Ok(records)
    }

    async fn turn_item(
        &self,
        _thread: &ThreadId,
        id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        if self.reach("turn_item") {
            return Err(unreadable("turn_item"));
        }
        let state = self.state();
        Ok(state
            .row("turn-item", id.as_str())
            .map(|row| serde::Deserialize::deserialize(row).unwrap()))
    }
}

#[async_trait]
impl Dispatcher for World {
    async fn dispatch(&self, _: Command, _: DispatchOptions) -> Result<Dispatched, DispatchError> {
        panic!("a run dispatches nothing")
    }
    async fn lock_thread(&self, id: &ThreadId) -> ThreadGuard {
        self.reach("lock_thread");
        self.locks.thread(id.clone()).await
    }
}

impl SettingsReader for World {
    fn current(&self) -> Arc<ServerSettings> {
        self.reach("settings");
        Arc::clone(&self.settings)
    }
}

#[async_trait]
impl CheckpointScopes for World {
    async fn prepare_root_run_scope(&self, _: RootScopeInput) -> Result<CheckpointScope, Cause> {
        panic!("the scope is prepared by the caller")
    }
    async fn capture_baseline(&self, _: BaselineInput) -> Result<(), Cause> {
        self.fallible("baseline")
    }
}

#[async_trait]
impl ProviderSnapshots for World {
    fn current(&self) -> Vec<ProviderSnapshot> {
        let mut auth = json!({ "status": "authenticated" });
        if self.state().hub.is_some() {
            auth["endpoint"] = json!("https://hub.example");
        }
        let snapshot = json!({
            "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
            "installed": true, "version": null, "status": "ready", "auth": auth,
            "checkedAt": "1970-01-01T00:00:00.000Z", "models": [], "slashCommands": [], "skills": [],
        });
        vec![serde_json::from_value(snapshot).unwrap()]
    }

    async fn refresh(&self, _instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        ProviderSnapshots::current(self)
    }

    async fn refresh_usage(&self, instance: &ProviderInstanceId) {
        self.state().usage_reads.push(instance.to_string());
    }
}

/// Every folder is on the branch upstream's recorder has it on.
#[async_trait]
impl VcsStatusRefresh for World {
    async fn refresh_local_status(&self, _cwd: &str) -> Result<CheckedOut, Cause> {
        Ok(CheckedOut::default())
    }

    async fn checked_out_branch(&self, _cwd: &str) -> Option<String> {
        Some("talia/renamed".to_owned())
    }
}

#[async_trait]
impl Sessions for World {
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        panic!("the session is open")
    }
    async fn get(&self, _: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        panic!("the session is given")
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a run releases no session")
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a run detaches nothing")
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        self.reach("hold");
        let held = Arc::clone(&self.state().held);
        held.fetch_add(1, Ordering::Relaxed);
        TurnHold(Some(Box::new(move || {
            held.fetch_sub(1, Ordering::Relaxed);
        })))
    }
    async fn turn_events(
        &self,
        id: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        if self.reach("turn_events") {
            return Err(SessionError::Failed {
                action: "open",
                id: id.clone(),
                cause: None,
            });
        }
        Ok(self.state().events.take().expect("one subscription"))
    }
    async fn shutdown(&self) {}
}

#[async_trait]
impl SessionRuntime for World {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.session.provider_instance_id
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.session.driver
    }
    fn provider_session(&self) -> &ProviderSession {
        &self.session
    }
    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.log(json!({ "prompt": true }));
        let refused = AdapterError::TurnStart {
            driver: self.session.driver.clone(),
            thread: input.thread_id,
            provider_thread: input.provider_thread.id,
            run: input.run_id,
            refused_before_prompt: false,
            cause: Some(match self.prompt {
                Prompt::TooLong => cause(KnownFailure(HANDOFF_BUDGET.to_owned())),
                _ => broken("the agent"),
            }),
        };
        if self.reach("start_turn") {
            return Err(refused);
        }
        match self.prompt {
            Prompt::Accepted => Ok(()),
            Prompt::Refused | Prompt::TooLong => Err(refused),
            Prompt::Held => {
                self.refuse.notified().await;
                Err(refused)
            }
        }
    }
    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        let mut entry = json!({ "interrupt": input.provider_turn_id });
        if input.request_runtime_restart {
            entry["restart"] = json!(true);
        }
        self.log(entry);
        if self.reach("interrupt_turn") {
            // An agent that does not answer.
            pending::<()>().await;
        }
        Ok(())
    }
    async fn has_background_work(&self, _: Option<&ProviderThread>) -> bool {
        self.reach("has_background_work");
        self.background
    }
    async fn ensure_thread(&self, _: EnsureThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("ensure"))
    }
    async fn resume_thread(&self, _: ResumeThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("resume"))
    }
    async fn steer_turn(&self, _: SteerTurn) -> Result<(), AdapterError> {
        Err(self.unsupported("steer"))
    }
    async fn respond_to_request(&self, _: RequestResponse) -> Result<(), AdapterError> {
        Err(self.unsupported("respond"))
    }
    async fn read_thread_snapshot(
        &self,
        _: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        Err(self.unsupported("snapshot"))
    }
    async fn rollback_thread(&self, _: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        Err(self.unsupported("rollback"))
    }
    async fn fork_thread(&self, _: ForkThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("fork"))
    }
    async fn close(&self) {}
}

/// As `ProviderTurnStartService.makeRunControls`.
#[async_trait]
impl RunControls for World {
    async fn should_start_turn(&self) -> Result<bool, Cause> {
        self.fallible("should_start")?;
        Ok(self.current(&["running"]))
    }
    async fn should_finalize(&self) -> Result<bool, Cause> {
        self.fallible("should_finalize")?;
        Ok(self.current(&["starting", "running"]))
    }
    async fn has_unpaired_interrupt_request(&self) -> bool {
        self.reach("unpaired");
        let state = self.state();
        let item = |signal| {
            let id = derive::run_signal_turn_item(&RUN.parse().unwrap(), signal);
            state.row("turn-item", id.as_str()).is_some()
        };
        item("interrupt-request") && !item("interrupt-result")
    }
    async fn interrupt_reason(&self) -> Option<String> {
        self.reach("interrupt_reason");
        let items = self.records::<Value>("turn-item").into_iter();
        items
            .map(|(row, _)| row)
            .find(|row| row["type"] == "run_interrupt_request")
            .map(|row| row["message"].as_str().unwrap().to_owned())
    }
    async fn latest_provider_turn_ordinal(&self) -> Result<u64, Cause> {
        Ok(0)
    }
    async fn workspace_moved(&self) -> bool {
        self.reach("workspace_moved");
        false
    }
    async fn unsettled_work(
        &self,
        thread: &ThreadId,
        ids: &[NodeId],
    ) -> Result<Option<ThreadRecords>, Cause> {
        self.fallible("unsettled")?;
        if self.state().row("thread", thread.as_str()).is_none() {
            return Ok(None);
        }
        let mut records = ThreadRecords::of(self.payload("thread", thread.as_str()));
        records.nodes = self.of_thread("node", thread);
        records.nodes.retain(|node| ids.contains(&node.id));
        records.subagents = self.of_thread("subagent", thread);
        records.subagents.retain(|row| ids.contains(&row.id));
        let items = self.records::<TurnItem>("turn-item").into_iter();
        let open = [json!("pending"), json!("running"), json!("waiting")];
        records.turn_items = items
            .filter(|(row, _)| row["threadId"] == thread.as_str() && open.contains(&row["status"]))
            .map(|(_, item)| item)
            .collect();
        Ok(Some(records))
    }
}

/// Knows the one picture of `run.mjs`.
#[async_trait]
impl MediaSizes for World {
    async fn read(&self, markdown: &str, _: &str) -> Option<OrchestrationV2MessageMediaSizes> {
        if self.reach("picture sizes") {
            return None;
        }
        let path = "/tmp/talia-run-picture/one.png";
        let size = json!({ path: { "width": 640, "height": 480 } });
        { markdown.contains(path) }.then(|| serde_json::from_value(size).unwrap())
    }
}

#[async_trait]
impl HubResets for World {
    async fn reset_at(
        &self,
        driver: &ProviderDriverKind,
        endpoint: &str,
        model: Option<&str>,
    ) -> Option<String> {
        if self.reach("hub") {
            return None;
        }
        self.log(json!({ "hub": [driver, endpoint, model] }));
        let reset = self.state().hub.clone();
        reset.and_then(|reset| reset.as_str().map(str::to_owned))
    }
}

#[async_trait]
impl DelegateLaunches for World {
    async fn acquire(&self, _: DelegatedLaunch) -> Result<Box<dyn Admission>, LaunchError> {
        unreachable!("a run is admitted before it is executed")
    }
    async fn accepted(&self, attempt: &RunAttemptId) {
        self.log(json!({ "launch": "accepted", "attempt": attempt }));
    }
    async fn finish(&self, attempt: &RunAttemptId, succeeded: bool) {
        self.log(json!({ "launch": "finish", "attempt": attempt, "succeeded": succeeded }));
    }
    async fn observe(&self, report: LimitReport<'_>) {
        let cooldown = report.cooldown.map(|cooldown| {
            let reported = cooldown.reported;
            let mut json = json!({ "model": cooldown.model, "resetAt": reported.reset_at });
            if let Some(window) = reported.window_id {
                json["windowId"] = window.into();
            }
            if let Some(reset) = reported.account_reset_at {
                json["accountResetAt"] = json!(reset);
            }
            json
        });
        self.log(json!({
            "launch": "observe",
            "instance": report.instance,
            "item": report.item.id,
            "resetAt": report.item.failure.reset_at,
            "model": report.model,
            "rateLimited": report.rate_limited,
            "cooldown": cooldown,
        }));
    }
    async fn restore(&self, _: StoredLimit) {}
    async fn quota_blocks(&self) -> Vec<QuotaBlock> {
        Vec::new()
    }
}

/// Provides the world to the crate and takes the executor from it.
struct Rest {
    world: Arc<World>,
    executor: Mutex<Option<Need<dyn RunExecutor>>>,
    outside: Mutex<Option<Need<dyn SessionEventStore>>>,
}

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "world"
    }
    fn register(&self, app: &mut Registry) {
        let world = || Arc::clone(&self.world);
        app.provides::<dyn EventSink>(world());
        app.provides::<dyn Reads>(world());
        app.provides::<dyn Dispatcher>(world());
        app.provides::<dyn Sessions>(world());
        app.provides::<dyn SettingsReader>(world());
        app.provides::<dyn CheckpointScopes>(world());
        app.provides::<dyn DelegateLaunches>(world());
        app.provides::<dyn MediaSizes>(world());
        app.provides::<dyn ProviderSnapshots>(world());
        app.provides::<dyn HubResets>(world());
        app.provides::<dyn VcsStatusRefresh>(world());
        app.provides(Arc::new(Env {
            clock: Arc::new(self.world.clock.clone()) as Arc<dyn Clock>,
            uuids: Arc::new(CountingUuids::default()),
        }));
        *self.executor.lock().unwrap() = Some(app.needs::<dyn RunExecutor>());
        *self.outside.lock().unwrap() = Some(app.needs::<dyn SessionEventStore>());
    }
}

pub fn executor(world: &Arc<World>) -> (App, Arc<dyn RunExecutor>) {
    let rest = Rest {
        world: Arc::clone(world),
        executor: Mutex::default(),
        outside: Mutex::default(),
    };
    let app = assemble(&[&rest, &talia_run::RunFeature]).unwrap();
    *world.outside.lock().unwrap() = rest.outside.lock().unwrap().take();
    let executor = rest.executor.lock().unwrap().take().unwrap();
    let executor = Arc::clone(executor.get());
    (app, executor)
}

pub fn root_run(world: &Arc<World>, text: &str, resume: bool) -> RootRun {
    RootRun {
        command_id: "command:talia".parse().unwrap(),
        app_thread: world.payload("thread", THREAD),
        provider_session_id: "provider-session:talia".parse().unwrap(),
        session: Arc::clone(world) as Arc<dyn SessionRuntime>,
        run: world.payload("run", RUN),
        root_node: world.payload("node", "node:talia:root"),
        checkpoint_scope: world.payload("checkpoint-scope", "checkpoint-scope:talia"),
        provider_thread: world.payload("provider-thread", "provider-thread:talia"),
        attempt: world.payload("run-attempt", ATTEMPT),
        baseline: None,
        provider_turn_ordinal: 1,
        native_thread_has_turns: None,
        resume,
        related_thread_ids: Vec::new(),
        related_provider_thread_ids: Vec::new(),
        message: TurnMessage {
            message_id: "message:talia:prompt".parse().unwrap(),
            text: text.to_owned(),
            attachments: Vec::new(),
            created_by: "user".to_owned(),
            creation_source: "web".to_owned(),
            scheduled_task_id: None,
            sender_thread_id: None,
            carried_steers: Vec::new(),
        },
        inline_context_length: None,
        model_selection: serde_json::from_value(
            json!({ "instanceId": "claudeAgent", "model": "claude-test" }),
        )
        .unwrap(),
        runtime_policy: RuntimePolicy {
            runtime_mode: serde_json::from_value(json!("full-access")).unwrap(),
            interaction_mode: serde_json::from_value(json!("default")).unwrap(),
            cwd: Some("/nowhere".to_owned()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: std::collections::BTreeMap::default(),
        },
        controls: Arc::clone(world) as Arc<dyn RunControls>,
    }
}
