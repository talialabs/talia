//! One adapter session: `openSession` of `adapter.ts`. One Pi serves one
//! thread.
//!
//! The state is behind one lock, which upstream calls the session's event
//! permit: the pump holds it while it handles what Pi wrote, and a caller while
//! it installs a turn or answers a question. A response to a request reaches
//! its caller without the lock ([`crate::rpc`]).

mod finalize;
mod fork;
mod items;
mod native;
mod outside;
mod prompts;
mod pump;
mod runtime;
mod subagents;
mod suggest;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};

use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use talia_model::*;
use talia_provider::{AdapterError, AdapterEvent, McpSession, NativeLog, SteerStatus};
use tokio::sync::{Mutex, Notify, mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

use crate::adapter::Instance;
use crate::rpc::Connection;

pub(crate) use native::open;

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

/// Which of Pi's messages a send is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    TurnStart,
    Steer,
}

/// A prompt that waits for Pi's acknowledgement, or for a compaction to end.
#[derive(Clone)]
struct Prompt {
    id: String,
    turn: ProviderTurnId,
    kind: Kind,
    record: Value,
    steer: Option<MessageId>,
}

/// Text or reasoning that is still being written.
struct StreamItem {
    reasoning: bool,
    text: String,
    completed: bool,
    flush_scheduled: bool,
    published: bool,
    started: Timestamp,
}

struct Compaction {
    native: String,
    started: Timestamp,
}

#[derive(Clone)]
struct Retrying {
    retry: ProviderRetry,
    failure: ProviderFailure,
    started: Timestamp,
    ordinal: u64,
}

/// What a turn's assistant messages reported of their tokens.
#[derive(Default)]
struct Usage {
    messages: u64,
    counted: u64,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
}

/// What Pi's session tree says of a turn.
struct TreeRefs {
    /// `None` keeps the made-up reference; `Some(None)`: the turn left nothing.
    native_turn: Option<Option<String>>,
    leaf: Option<String>,
    retained: Option<Vec<String>>,
}

struct Turn {
    thread: ThreadId,
    run: RunId,
    run_ordinal: i64,
    root_node: NodeId,
    provider_thread: ProviderThreadId,
    id: ProviderTurnId,
    /// The record as it was first sent.
    record: Map<String, Value>,
    ordinals: std::collections::HashMap<String, u64>,
    next_ordinal: u64,
    /// Counts assistant messages, which name their blocks.
    message: u64,
    streams: IndexMap<String, StreamItem>,
    tool_args: std::collections::HashMap<String, Value>,
    tool_started: std::collections::HashMap<String, Timestamp>,
    /// Calls shown from the model's stream that have not started to run.
    streamed_tools: IndexMap<String, String>,
    /// The arguments of those, by content block, while they are written.
    stream_blocks: std::collections::HashMap<u64, (String, String, String)>,
    /// How many bytes of a running command have been sent.
    command_bytes: std::collections::HashMap<String, u64>,
    interrupted: bool,
    native_aborted: bool,
    saw_activity: bool,
    may_be_command_only: bool,
    compaction_after: Option<u64>,
    live_used: Option<u64>,
    message_usage: Option<Map<String, Value>>,
    usage: Usage,
    used_subagents: bool,
    /// It has ended, so what is still said of it comes late.
    over: bool,
    settle_generation: u64,
    /// An extension may start compaction right after `agent_settled`.
    settle_when_idle: bool,
    compaction_cancelled: bool,
    manual_compaction: bool,
    compaction: Option<Compaction>,
    retrying: Option<Retrying>,
    failure: Option<ProviderFailure>,
    /// Steers Pi queued, in send order.
    unread_steers: VecDeque<MessageId>,
    stop_refs: Option<Option<TreeRefs>>,
    reported_model: Option<String>,
    /// Its prompt took over work Pi had started by itself.
    adopted_wake: bool,
    /// Why Pi refused that prompt, which outlasts what the work reports.
    rejected: Option<ProviderFailure>,
    /// What the turn was started with, for what may be suggested after it.
    input: Box<talia_provider::StartTurn>,
    /// Pi gave the model a prompt of this turn's.
    has_model_prompt: bool,
    /// The steers sent, and the last one Pi gave the model.
    steers: Vec<talia_provider::TurnMessage>,
    last_steer: Option<talia_provider::TurnMessage>,
}

impl Turn {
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
}

/// The thread of the session.
struct NativeThread {
    record: ProviderThread,
    turn: Option<Turn>,
    /// The last turn to end, one of [`State::past`], where late extension
    /// output goes.
    settled: Option<ProviderTurnId>,
    /// Files an extension moved this thread off.
    superseded: HashSet<String>,
}

/// What Pi is set to, as far as this session knows.
#[derive(Default)]
struct Choices {
    model: Option<String>,
    thinking: Option<String>,
    /// Pi reloads extensions on paths unseen, so a chosen tier is sent again.
    tier_may_be_set: bool,
    name: Option<String>,
    /// Pi's own defaults, which "Pi default" goes back to.
    baseline_model: Option<(String, String)>,
    baseline_thinking: Option<String>,
    context_window: Option<u64>,
    /// `get_available_models`, once asked.
    models: Option<Vec<Value>>,
}

struct State {
    driver: ProviderDriverKind,
    env: talia_kernel::Env,
    /// `None` once the session is closed.
    out: Option<mpsc::UnboundedSender<Result<AdapterEvent, AdapterError>>>,
    session: ProviderSession,
    /// The session as last sent, readable without the lock.
    shown: Arc<StdMutex<ProviderSession>>,
    thread: Option<NativeThread>,
    prompts: IndexMap<RuntimeRequestId, prompts::Pending>,
    approvals: HashSet<String>,
    /// Answers of the user's own words whose input is still to be asked for, by
    /// how its title begins.
    follow_ups: std::collections::HashMap<String, std::collections::VecDeque<String>>,
    choices: Choices,
    subagents: subagents::Subagents,
    leaf: Option<String>,
    /// A failed `get_entries` leaves the boundary unknown until the next one.
    leaf_stale: bool,
    next_prompt: u64,
    awaiting: Vec<Prompt>,
    compactions_awaiting: Vec<(ProviderTurnId, Kind)>,
    /// Pi refuses every prompt while it compacts, so they are held.
    compacting: bool,
    held: Vec<Prompt>,
    rejected_held: usize,
    /// A held prompt that was just let go has not started its run yet.
    released: Option<ProviderTurnId>,
    stop_requested: bool,
    unsolicited: bool,
    closed: bool,
    /// A rollback waits for the pump to get through what Pi wrote before it.
    barrier: Option<oneshot::Sender<()>>,
    registration_attempted: bool,
    last_file: Option<String>,
    out_of_turn_errors: Vec<Value>,
    /// Work Pi started by itself that no turn has taken yet.
    wake: Option<outside::Wake>,
    next_wake: u64,
    /// The calls that run, and the turn each began in.
    open_tools: HashMap<String, ProviderTurnId>,
    /// Turns that are over and can still be spoken of.
    past: Vec<Turn>,
    /// Which Pi is the live one: a replaced one's end is not the session's.
    generation: u64,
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
                    "dropped a record of a Pi turn"
                );
                None
            }
        }
    }

    fn native_ref(&self, id: &str, strength: &str) -> Value {
        json!({"driver": self.driver, "nativeId": id, "strength": strength})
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
        self.item_of(value, false);
    }

    fn item_of(&self, value: Value, session_scoped: bool) {
        if let Some(item) = self.read(value) {
            self.emit(AdapterEvent::TurnItemUpdated {
                item,
                rate_limited: None,
                retry_model: None,
                session_scoped,
            });
        }
    }

    fn steer(&self, turn: &Turn, message: MessageId, status: SteerStatus, at_prompt_start: bool) {
        self.emit(AdapterEvent::SteerUpdated {
            thread: turn.thread.clone(),
            run: turn.run.clone(),
            message,
            status,
            at_prompt_start,
        });
    }

    fn patch_session(&mut self, patch: Value) {
        if let Some(changed) = patched(&self.driver, &self.session, patch) {
            self.set_session(changed);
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

    /// `updateProviderSession`.
    fn session_status(&mut self, status: &str, error: Option<&str>) {
        let mut patch = json!({
            "status": status,
            "lastError": error,
            "updatedAt": self.now(),
        });
        if status == "stopped" || self.unsolicited {
            patch["extensionStatuses"] = json!([]);
        }
        self.patch_session(patch);
    }

    /// The same status once more, after something else of it changed.
    fn session_changed(&mut self, mut patch: Value) {
        patch["updatedAt"] = json!(self.now());
        self.patch_session(patch);
    }

    /// `updateProviderThread`.
    fn thread_changed(&mut self, mut patch: Value, retained: Option<Vec<String>>) {
        patch["updatedAt"] = json!(self.now());
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        if let Some(changed) = patched(&self.driver, &thread.record, patch) {
            thread.record = changed;
            let record = thread.record.clone();
            self.emit(AdapterEvent::ThreadUpdated {
                thread: Box::new(record),
                pending_background_work: None,
                session_scoped: false,
                retained_native_turn_ids: retained,
            });
        }
    }

    /// The running turn, taken out so that the state can be used beside it;
    /// [`Self::put_turn`] puts it back.
    fn take_turn(&mut self) -> Option<Turn> {
        self.thread.as_mut().and_then(|thread| thread.turn.take())
    }

    fn put_turn(&mut self, turn: Turn) {
        if let Some(thread) = self.thread.as_mut() {
            thread.turn = Some(turn);
        }
    }

    fn turn(&self) -> Option<&Turn> {
        self.thread.as_ref().and_then(|thread| thread.turn.as_ref())
    }

    /// The file of the thread's native session.
    fn native_file(&self) -> Option<&str> {
        let reference = self.thread.as_ref()?.record.native_thread_ref.as_ref()?;
        reference.native_id.as_ref().map(|id| id.as_str())
    }

    /// Whether `file` names this thread's session, now or before an extension
    /// moved it.
    fn is_live_file(&self, file: Option<&str>) -> bool {
        file == self.native_file()
            || file.is_some_and(|file| {
                self.thread
                    .as_ref()
                    .is_some_and(|thread| thread.superseded.contains(file))
            })
    }
}

/// What all of a session shares. It does not change once the session is open,
/// but for the connection and the state.
struct Shared {
    instance: Arc<Instance>,
    thread_id: ThreadId,
    session_id: ProviderSessionId,
    cwd: String,
    runtime_mode: String,
    launch_args: Vec<String>,
    extension: PathBuf,
    mcp: Option<Arc<McpSession>>,
    environment: crate::launch::Env,
    connection: StdMutex<Arc<Connection>>,
    state: Mutex<State>,
    /// Pi was started on a session file and has not answered yet.
    activating: watch::Sender<bool>,
    /// Held while the thread is registered, which may replace a Pi that fails.
    lifecycle: Mutex<()>,
    shown: Arc<StdMutex<ProviderSession>>,
    /// A rollback is changing Pi's session.
    rolling_back: AtomicBool,
    /// Every sent prompt has been acknowledged.
    drained: Notify,
    /// The wake a run is asked for, 0 for none. Read without the lock.
    asked: Arc<AtomicU64>,
    ended: CancellationToken,
    /// The suggestion being asked for in each thread.
    samplers: StdMutex<HashMap<ThreadId, CancellationToken>>,
    /// Where what passes to and from Pi is recorded.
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
