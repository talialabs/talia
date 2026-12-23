//! One adapter session: `openSession` of `adapter.ts`. One `muse serve` serves
//! one thread.
//!
//! The state is behind one lock, which upstream calls the session's event
//! permit: the pump holds it while it handles what Muse wrote, and a caller
//! while it changes something. What is done under it never waits for Muse.
//! Calls that change the session are made one at a time (upstream's `commands`).

mod agents;
mod finish;
mod items;
mod open;
mod pump;
mod requests;
mod runtime;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};

use indexmap::{IndexMap, IndexSet};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use talia_claude_events::shared::Report;
use talia_model::*;
use talia_provider::{AdapterError, AdapterEvent, NativeLog};
use tokio::sync::{Mutex, mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::adapter::Instance;
use crate::msp::{Connection, Incoming};
use crate::protocol::Item;

pub use finish::{is_usage_limit, reset_at};
pub(crate) use open::open;

/// A record of the contract from its JSON. A key left out here is left out when
/// the record is written, as upstream does.
fn record<T: DeserializeOwned>(
    driver: &ProviderDriverKind,
    value: Value,
) -> Result<T, AdapterError> {
    let read = talia_contracts::stored::as_written(|| serde_json::from_value(value));
    read.map_err(|error| AdapterError::Protocol {
        driver: driver.clone(),
        detail: "Failed to build a provider record".to_owned(),
        reason: None,
        payload: None,
        cause: Some(Arc::new(error)),
    })
}

/// A record with some of its fields replaced.
fn patched<T: DeserializeOwned + serde::Serialize>(
    driver: &ProviderDriverKind,
    current: &T,
    patch: Value,
) -> Option<T> {
    let mut value = serde_json::to_value(current).ok()?;
    let fields = value.as_object_mut()?;
    if let Value::Object(patch) = patch {
        fields.extend(patch);
    }
    record(driver, value)
        .map_err(|error| {
            let error: &dyn std::error::Error = &error;
            tracing::error!(error, cause = error.source(), "could not change a record");
        })
        .ok()
}

/// What Muse says, and the flush of what it has streamed.
enum Inbox {
    Muse { epoch: u64, event: Incoming },
    Flush { turn: String },
}

/// A row that says the model is asked again.
struct Retry {
    method: String,
    native: String,
    retry: ProviderRetry,
    cause: String,
    code: Option<String>,
    running: bool,
}

/// A turn: the running one, or one whose agents still work.
struct Turn {
    /// The id talia started it with, which Muse gives it too.
    native: String,
    thread: ThreadId,
    run: RunId,
    run_ordinal: i64,
    root_node: NodeId,
    provider_thread: ProviderThreadId,
    app_thread: Box<Thread>,
    selection: ModelSelection,
    /// The `ProviderTurn` as it now stands.
    record: Map<String, Value>,
    id: ProviderTurnId,
    /// Turns Muse started inside this one, which end it no sooner.
    joined: HashSet<String>,
    items: IndexMap<String, Item>,
    ordinals: HashMap<String, u64>,
    next_ordinal: u64,
    started: HashMap<String, Timestamp>,
    /// Items with words that are not shown yet.
    dirty: IndexSet<String>,
    settled_requests: HashSet<String>,
    retries: Vec<Retry>,
    done: watch::Sender<bool>,
    todo_plan: Option<String>,
    flush_scheduled: bool,
    interrupted: bool,
    compact: bool,
}

impl Turn {
    fn owns(&self, turn: &str) -> bool {
        turn == self.native || self.joined.contains(turn)
    }

    /// The place of an item of the turn among its items.
    fn ordinal(&mut self, native: &str) -> u64 {
        if let Some(ordinal) = self.ordinals.get(native) {
            return *ordinal;
        }
        let ordinal = self.next_ordinal;
        self.next_ordinal += 1;
        self.ordinals.insert(native.to_owned(), ordinal);
        ordinal
    }

    fn launched_subagents(&self) -> bool {
        self.items.values().any(|item| item.kind == "subagent")
    }
}

/// A thread of a subagent. Muse cannot be read for what goes on in it, so it
/// holds the task and the result.
struct Child {
    session: String,
    thread: ThreadId,
    app_thread: Box<Thread>,
    root_node: NodeId,
    parent: ThreadId,
    status: String,
    result: Option<String>,
}

/// A turn Muse started by itself, whose events wait for a run to take them.
struct Wake {
    native: String,
    events: Vec<(String, Value)>,
}

/// Shared with the request to take it over, which may withdraw it.
type HeldWake = Arc<StdMutex<Option<Wake>>>;

struct State {
    driver: ProviderDriverKind,
    instance: ProviderInstanceId,
    env: talia_kernel::Env,
    /// The thread the session was opened for.
    thread_id: ThreadId,
    session_id: ProviderSessionId,
    runtime_mode: String,
    /// `None` once the session is over.
    out: Option<mpsc::UnboundedSender<Result<AdapterEvent, AdapterError>>>,
    inbox: mpsc::UnboundedSender<Inbox>,
    session: ProviderSession,
    /// The session as last sent, readable without the lock.
    shown: Arc<StdMutex<ProviderSession>>,
    thread: Option<ProviderThread>,
    native_session: Option<String>,
    /// Which `muse serve` is the live one.
    epoch: u64,
    closed: bool,
    broken: bool,
    /// Only a host that failed while idle is started again.
    relaunchable: bool,
    /// Muse takes MCP servers of a session.
    session_mcp: bool,
    has_t3_mcp: bool,
    has_browser: bool,
    active: Option<String>,
    turns: HashMap<String, Turn>,
    /// The record of the last turn to end.
    last_turn: Option<Map<String, Value>>,
    /// The latest report of the account's limits.
    usage: Option<Value>,
    ended: HashMap<String, Timestamp>,
    pending: IndexMap<RuntimeRequestId, requests::Pending>,
    next_request: u64,
    finished: HashSet<String>,
    /// Running agents and workflows, by item, with the turn that started each.
    observed: IndexMap<String, String>,
    children: HashMap<String, Child>,
    titles: HashMap<String, String>,
    finished_background: Vec<Report>,
    wake: HeldWake,
}

impl State {
    fn now(&self) -> Timestamp {
        self.env.now()
    }

    fn emit(&self, event: AdapterEvent) {
        if let Some(out) = &self.out {
            // Nobody listens any more: the session is being dropped.
            let _ = out.send(Ok(event));
        }
    }

    fn read<T: DeserializeOwned>(&self, value: Value) -> Option<Box<T>> {
        match record(&self.driver, value) {
            Ok(record) => Some(Box::new(record)),
            Err(error) => {
                let error: &dyn std::error::Error = &error;
                tracing::error!(
                    error,
                    cause = error.source(),
                    "dropped a record of a Muse turn"
                );
                None
            }
        }
    }

    fn native_ref(&self, id: &str) -> Value {
        json!({"driver": self.driver, "nativeId": id, "strength": "strong"})
    }

    fn node(&self, value: Value) {
        if let Some(node) = self.read(value) {
            self.emit(AdapterEvent::NodeUpdated(node));
        }
    }

    fn message(&self, value: Value) {
        if let Some(message) = self.read(value) {
            self.emit(AdapterEvent::MessageUpdated(message));
        }
    }

    fn item(&self, value: Value) {
        if let Some(item) = self.read(value) {
            self.emit(AdapterEvent::TurnItemUpdated {
                item,
                rate_limited: None,
                retry_model: None,
                session_scoped: false,
            });
        }
    }

    fn turn_updated(&self, thread: Option<&ThreadId>, record: &Map<String, Value>) {
        if let Some(turn) = self.read(Value::Object(record.clone())) {
            self.emit(AdapterEvent::TurnUpdated {
                thread: thread.cloned(),
                turn,
                retained_requests: None,
            });
        }
    }

    fn set_session(&mut self, session: ProviderSession) {
        self.shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone_from(&session);
        self.session = session;
        self.emit(AdapterEvent::SessionUpdated(Box::new(self.session.clone())));
    }

    /// `updateSession`.
    fn session_status(&mut self, status: &str, error: Option<&str>) {
        // The banner shows the failure's bounded and redacted text.
        let error = error.map(|message| {
            talia_provider::failure::provider_failure(talia_provider::failure::FailureInput {
                message: Some(message),
                ..Default::default()
            })
            .message
        });
        let patch = json!({ "status": status, "lastError": error, "updatedAt": self.now() });
        if let Some(changed) = patched(&self.driver, &self.session, patch) {
            self.set_session(changed);
        }
    }

    /// `reportStartupPhase`.
    fn startup_phase(&mut self, phase: Option<&str>) {
        let mut session = json!(self.session);
        let Some(fields) = session.as_object_mut() else {
            return;
        };
        if fields.get("startupPhase").and_then(Value::as_str) == phase {
            return;
        }
        match phase {
            Some(phase) => fields.insert("startupPhase".to_owned(), phase.into()),
            None => fields.remove("startupPhase"),
        };
        fields.insert("updatedAt".to_owned(), json!(self.now()));
        if let Ok(changed) = record::<ProviderSession>(&self.driver, session) {
            self.set_session(changed);
        }
    }

    fn set_model(&mut self, model: &str) {
        if let Some(changed) = patched(&self.driver, &self.session, json!({ "model": model })) {
            self.shown
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone_from(&changed);
            self.session = changed;
        }
    }

    fn model(&self) -> Option<String> {
        json!(self.session)["model"].as_str().map(str::to_owned)
    }

    /// `updateThread`.
    fn thread_changed(&mut self, mut patch: Value) {
        patch["updatedAt"] = json!(self.now());
        let Some(thread) = self.thread.as_ref() else {
            return;
        };
        let Some(changed) = patched(&self.driver, thread, patch) else {
            return;
        };
        self.thread = Some(changed.clone());
        self.emit(AdapterEvent::ThreadUpdated {
            thread: Box::new(changed),
            pending_background_work: None,
            session_scoped: false,
            retained_native_turn_ids: None,
        });
    }

    fn held_wake(&self) -> std::sync::MutexGuard<'_, Option<Wake>> {
        self.wake.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a turn out so that the state can be used beside it;
    /// [`Self::put_turn`] puts it back.
    fn take_turn(&mut self, native: &str) -> Option<Turn> {
        self.turns.remove(native)
    }

    /// Keeps the turn while it runs or an agent of it still works.
    fn put_turn(&mut self, turn: Turn) {
        if self.active.as_deref() == Some(&turn.native)
            || self.observed.values().any(|owner| *owner == turn.native)
        {
            self.turns.insert(turn.native.clone(), turn);
        }
    }

    fn take_active(&mut self) -> Option<Turn> {
        let native = self.active.clone()?;
        self.take_turn(&native)
    }

    fn running(&self) -> Option<&Turn> {
        self.turns.get(self.active.as_deref()?)
    }
}

/// What all of a session shares.
struct Shared {
    instance: Arc<Instance>,
    thread_id: ThreadId,
    session_id: ProviderSessionId,
    model: ModelSelection,
    cwd: String,
    runtime_mode: String,
    /// The native session the thread is to go on with.
    initial_native: Option<String>,
    /// What `muse serve` runs with.
    environment: crate::serve::EnvOfSession,
    connection: StdMutex<Arc<Connection>>,
    state: Mutex<State>,
    commands: Mutex<()>,
    shown: Arc<StdMutex<ProviderSession>>,
    wake: HeldWake,
    ended: CancellationToken,
    /// Where what passes to and from the host is recorded.
    native: NativeLog,
}

impl Shared {
    fn connection(&self) -> Arc<Connection> {
        Arc::clone(
            &self
                .connection
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.instance.driver
    }

    fn protocol(&self, detail: impl Into<String>) -> AdapterError {
        AdapterError::Protocol {
            driver: self.instance.driver.clone(),
            detail: detail.into(),
            reason: None,
            payload: None,
            cause: None,
        }
    }
}
