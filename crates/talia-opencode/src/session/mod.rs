//! One adapter session: `openSession` of `adapter.ts`.
//!
//! The state is behind one lock. The task that reads the server's events and
//! the callers of the session change it through [`Shared::update`], which sends
//! the events of a change before the next one begins. What waits for the server
//! does so outside the lock.

mod children;
mod compaction;
pub(crate) mod events;
mod history;
mod open;
mod records;
mod requests;
mod subagents;
mod threads;
mod turns;
mod wake;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_model::*;
use talia_prims::Clock;
use talia_provider::{AdapterError, AdapterEvent};
use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::adapter::Instance;
use crate::client::{Client, ClientError};
use crate::usage::Usage;

pub(crate) use open::open;
pub(crate) use records::time;
pub(crate) use subagents::child_thread;

/// What the events of one change go into.
pub(crate) struct Out {
    driver: ProviderDriverKind,
    pub now: Timestamp,
    events: Vec<AdapterEvent>,
}

/// A record of the contract from its JSON. A key left out here is left out when
/// the record is written, as upstream does.
pub(crate) fn record<T: DeserializeOwned>(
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
pub(crate) fn patched<T: DeserializeOwned + serde::Serialize>(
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

impl Out {
    pub fn new(driver: ProviderDriverKind, now: Timestamp) -> Self {
        Self {
            driver,
            now,
            events: Vec::new(),
        }
    }

    pub fn into_events(self) -> Vec<AdapterEvent> {
        self.events
    }

    pub fn native_ref(&self, id: &str, strength: &str) -> Value {
        json!({"driver": self.driver, "nativeId": id, "strength": strength})
    }

    pub fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }

    fn read<T: DeserializeOwned>(&self, value: Value) -> Option<Box<T>> {
        match record(&self.driver, value) {
            Ok(record) => Some(Box::new(record)),
            Err(error) => {
                let error: &dyn std::error::Error = &error;
                tracing::error!(
                    error,
                    cause = error.source(),
                    "dropped a record of an OpenCode turn"
                );
                None
            }
        }
    }

    pub fn push(&mut self, event: AdapterEvent) {
        self.events.push(event);
    }

    pub fn node(&mut self, value: Value) {
        let node = self.read(value).map(AdapterEvent::NodeUpdated);
        self.events.extend(node);
    }

    pub fn message(&mut self, value: Value) {
        let message = self.read(value).map(AdapterEvent::MessageUpdated);
        self.events.extend(message);
    }

    pub fn item(&mut self, value: Value) {
        let item = self.read(value);
        self.events
            .extend(item.map(|item| AdapterEvent::TurnItemUpdated {
                item,
                rate_limited: None,
                retry_model: None,
                session_scoped: false,
            }));
    }

    pub fn plan(&mut self, value: Value) {
        let plan = self.read(value).map(AdapterEvent::PlanUpdated);
        self.events.extend(plan);
    }
}

/// What a replaced or edited server said about a model.
#[derive(Debug, Clone)]
pub(crate) struct CatalogModel {
    pub variants: HashSet<String>,
    /// The tokens a request may hold.
    pub window: Option<f64>,
    /// What a background compaction works out its threshold from.
    pub limit: Option<compaction::Limit>,
}

/// Whether OpenCode has taken a prompt, so that the session going idle can end
/// the turn (`advanceOpenCodePromptAdmission`).
#[derive(Debug, Default)]
pub(crate) struct Admission {
    pub generation: u64,
    pub pending: bool,
    pub accepted: bool,
    pub observed: bool,
    pub idle_seen: bool,
    pub status_sequence: u64,
    /// The generation whose status is being asked for.
    pub reconciling: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Signal {
    Accepted,
    AssistantCompleted,
    Idle,
    UserMessage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Hold,
    ReconcileIdle,
    Release,
}

impl Admission {
    pub fn advance(&mut self, signal: Signal) -> Action {
        if !self.pending {
            return Action::Release;
        }
        match signal {
            Signal::AssistantCompleted => {
                self.accepted = true;
                self.observed = true;
                self.pending = false;
                return Action::Release;
            }
            Signal::Idle => {
                self.idle_seen = true;
                return Action::Hold;
            }
            Signal::Accepted => self.accepted = true,
            Signal::UserMessage => self.observed = true,
        }
        if !self.accepted || !self.observed {
            return Action::Hold;
        }
        if self.idle_seen {
            return Action::ReconcileIdle;
        }
        self.pending = false;
        Action::Release
    }
}

/// The retry a turn is in.
#[derive(Debug, Clone)]
pub(crate) struct Retry {
    pub retry: ProviderRetry,
    pub failure: ProviderFailure,
    pub started_at: Timestamp,
}

pub(crate) struct Turn {
    pub thread: ThreadId,
    /// `None` for a turn of a subagent, which no run of talia's asked for.
    pub run: Option<RunId>,
    /// False for such a turn.
    pub is_root: bool,
    /// The thread as it was: subagents' threads are made like it.
    pub app_thread: Thread,
    pub root_node: NodeId,
    /// The id of the session's thread record, which its rows name.
    pub provider_thread: ProviderThreadId,
    /// The thread the turn was asked of, which its end names. A fork's record
    /// has another id than the one talia made for it.
    pub asked_thread: ProviderThreadId,
    pub id: ProviderTurnId,
    /// The record as it was first sent.
    pub record: serde_json::Map<String, Value>,
    pub run_ordinal: i64,
    pub started_at: Timestamp,
    pub ordinals: HashMap<String, u64>,
    pub next_ordinal: u64,
    pub usage: Usage,
    /// Its text and reasoning parts, by id.
    pub parts: IndexMap<String, Value>,
    pub message_parts: HashMap<String, Vec<String>>,
    pub tool_names: HashMap<String, String>,
    pub mcp_servers: Option<Vec<String>>,
    /// The running text or reasoning node last sent; deltas repeat it.
    pub running_node: Option<String>,
    /// The part whose deltas wait to be sent.
    pub held_text: Option<String>,
    pub native_user_message: Option<String>,
    /// The prompt of the user that has not been sent yet.
    pub unsent_prompt: Option<String>,
    pub admission_message: Option<String>,
    pub admission: Admission,
    pub interrupted: bool,
    pub context_overflow: Option<ProviderFailure>,
    pub plan: Option<PlanId>,
    pub retry: Option<Retry>,
    /// Cancelled by Stop: the request that submits the prompt is dropped.
    pub cancel: CancellationToken,
    /// True when that request is over.
    pub settled: watch::Sender<bool>,
    /// A prompt is being submitted.
    pub submitting: bool,
    /// An earlier steer may have reached OpenCode.
    pub uncertain: bool,
    pub selection: ModelSelection,
    pub policy: talia_provider::RuntimePolicy,
    pub feedback: String,
    /// True once what OpenCode was still doing of its own when the turn came
    /// is over; the prompt is sent then. `None` once it was, or when there was
    /// nothing.
    pub prior_wake: Option<watch::Sender<bool>>,
    /// The messages of that work: a reply to one does not say the prompt was
    /// taken.
    pub prior_wake_prompts: HashSet<String>,
}

impl Turn {
    /// A turn of a subagent's session, which OpenCode began by itself.
    #[allow(clippy::too_many_arguments)]
    fn child(
        app_thread: Thread,
        root_node: NodeId,
        provider_thread: ProviderThreadId,
        id: ProviderTurnId,
        record: serde_json::Map<String, Value>,
        started_at: Timestamp,
        run_ordinal: i64,
        policy: talia_provider::RuntimePolicy,
        feedback: String,
    ) -> Self {
        Self {
            thread: app_thread.id.clone(),
            run: None,
            is_root: false,
            selection: app_thread.model_selection.clone(),
            app_thread,
            root_node,
            asked_thread: provider_thread.clone(),
            provider_thread,
            id,
            record,
            run_ordinal,
            started_at,
            ordinals: Default::default(),
            next_ordinal: 1,
            usage: Default::default(),
            parts: Default::default(),
            message_parts: Default::default(),
            tool_names: Default::default(),
            mcp_servers: None,
            running_node: None,
            held_text: None,
            native_user_message: None,
            unsent_prompt: None,
            admission_message: None,
            admission: Admission {
                accepted: true,
                observed: true,
                ..Admission::default()
            },
            interrupted: false,
            context_overflow: None,
            plan: None,
            retry: None,
            cancel: CancellationToken::new(),
            settled: watch::channel(false).0,
            submitting: false,
            uncertain: false,
            policy,
            feedback,
            prior_wake: None,
            prior_wake_prompts: Default::default(),
        }
    }

    /// The node of a subagent's turn in its thread.
    fn root_turn(&self, native: Value, status: &str, completed: Option<Timestamp>) -> Value {
        json!({
            "id": self.root_node,
            "threadId": self.thread,
            "runId": null,
            "parentNodeId": null,
            "rootNodeId": self.root_node,
            "kind": "root_turn",
            "status": status,
            "countsForRun": false,
            "providerThreadId": self.provider_thread,
            "providerTurnId": self.id,
            "nativeItemRef": native,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": self.started_at,
            "completedAt": completed,
        })
    }

    /// The place of an item of the turn among its items.
    pub fn ordinal(&mut self, native: &str) -> u64 {
        if let Some(ordinal) = self.ordinals.get(native) {
            return *ordinal;
        }
        let ordinal = self.next_ordinal;
        self.next_ordinal += 1;
        self.ordinals.insert(native.to_owned(), ordinal);
        ordinal
    }
}

/// A session of OpenCode that a thread is on.
pub(crate) struct NativeThread {
    pub record: ProviderThread,
    pub turn: Option<Turn>,
    pub roles: HashMap<String, String>,
    pub user_messages: Vec<String>,
    pub permission: Vec<Value>,
    pub requests: IndexMap<RuntimeRequestId, RuntimeRequest>,
    pub next_generation: u64,
    /// Work OpenCode began by itself, which no run has taken.
    pub wake: Option<wake::Wake>,
    /// Set for the session of a subagent.
    pub child: Option<subagents::ChildThread>,
    /// How its latest turn ended.
    pub last_status: Option<&'static str>,
    /// The model of its latest turn, whose compaction point is asked for.
    pub compaction_model: Option<String>,
}

impl NativeThread {
    fn new(
        record: ProviderThread,
        permission: Vec<Value>,
        child: Option<subagents::ChildThread>,
    ) -> Self {
        Self {
            record,
            turn: None,
            roles: Default::default(),
            user_messages: Vec::new(),
            permission,
            requests: Default::default(),
            next_generation: 1,
            wake: None,
            child,
            last_status: None,
            compaction_model: None,
        }
    }
}

pub(crate) struct State {
    /// `None` once the session is closed.
    out: Option<mpsc::UnboundedSender<Result<AdapterEvent, AdapterError>>>,
    pub session: ProviderSession,
    /// The threads of the session, by the id of OpenCode's session.
    pub threads: IndexMap<String, NativeThread>,
    /// The questions that wait for an answer, by OpenCode's id.
    pub requests: IndexMap<String, requests::Pending>,
    /// Those answered already, which must not be shown again.
    pub answered: HashSet<String>,
    /// Why the server's events ended.
    pub lost: Option<ProviderFailure>,
    pub closing: bool,
    pub connected: bool,
    pub catalog: HashMap<String, Option<CatalogModel>>,
    /// Whether a running turn reports its usage after each step, for a
    /// background compaction to start from. The switch as it last stood.
    pub reports_usage: bool,
    /// The commands that wait for their message to show up.
    pub receipts: HashMap<String, watch::Sender<bool>>,
    /// The sessions of subagents, and the `task` calls whose subagent has its
    /// rules.
    pub children: HashMap<String, children::Child>,
    pub named: std::collections::HashSet<String>,
    /// The thread's session each session below one belongs to.
    pub related: HashMap<String, String>,
    /// The sessions OpenCode says are at work.
    pub busy: HashSet<String>,
    /// The sessions made below a thread's that have said nothing yet: a
    /// background call returns before its subagent is at work.
    pub unstarted: HashSet<String>,
    /// The `task` calls, by their parts.
    pub subagents: IndexMap<String, subagents::Subagent>,
    /// How a subagent's session failed before it had a turn.
    pub error_outcomes: HashMap<String, &'static str>,
    /// How many wakes there were.
    wakes: u64,
    /// When held text is to be sent.
    pub text_due: Option<i64>,
    message_clock: (i64, u32),
}

impl State {
    /// A session with no thread yet. `out` takes its events.
    fn new(
        session: ProviderSession,
        out: Option<mpsc::UnboundedSender<Result<AdapterEvent, AdapterError>>>,
    ) -> Self {
        Self {
            out,
            session,
            threads: Default::default(),
            requests: Default::default(),
            answered: Default::default(),
            lost: None,
            closing: false,
            connected: false,
            catalog: Default::default(),
            reports_usage: false,
            receipts: Default::default(),
            children: Default::default(),
            named: Default::default(),
            related: Default::default(),
            busy: Default::default(),
            unstarted: Default::default(),
            subagents: Default::default(),
            error_outcomes: Default::default(),
            wakes: 0,
            text_due: None,
            message_clock: (-1, 0),
        }
    }

    /// `msg_`, the time, and random characters (`makeOpenCodeMessageId`): the
    /// ids of OpenCode's messages sort by when they were written.
    pub fn message_id(&mut self, now: i64, random: [u8; 28]) -> String {
        const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let counter = if self.message_clock.0 == now {
            self.message_clock.1 + 1
        } else {
            1
        };
        self.message_clock = (now, counter);
        let time = u64::try_from(now).unwrap_or(0);
        let encoded = time.wrapping_mul(0x1000).wrapping_add(counter.into()) & 0xffff_ffff_ffff;
        let tail = random
            .iter()
            .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
            .collect::<String>();
        format!("msg_{encoded:012x}{tail}")
    }

    /// Changes the session's record: `status`, and `lastError` when given.
    pub fn session_status(&mut self, status: &str, error: Option<Value>, out: &mut Out) {
        let mut patch = json!({"status": status, "updatedAt": out.now});
        if let Some(error) = error {
            patch["lastError"] = error;
        }
        if let Some(changed) = patched(&out.driver, &self.session, patch) {
            self.session = changed;
            out.push(AdapterEvent::SessionUpdated(Box::new(self.session.clone())));
        }
    }

    pub fn last_error(&self) -> Value {
        json!(self.session.last_error)
    }

    pub fn thread_changed(&mut self, native: &str, out: &mut Out, mut patch: Value) {
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        patch["updatedAt"] = json!(out.now);
        if let Some(changed) = patched(&out.driver, &thread.record, patch) {
            thread.record = changed;
            out.push(AdapterEvent::ThreadUpdated {
                thread: Box::new(thread.record.clone()),
                pending_background_work: None,
                session_scoped: false,
                retained_native_turn_ids: None,
            });
        }
    }
}

pub(crate) struct Shared {
    pub instance: Arc<Instance>,
    pub thread_id: ThreadId,
    pub session_id: ProviderSessionId,
    pub opened: ProviderSession,
    pub cwd: String,
    /// What the session was opened with.
    pub policy: talia_provider::RuntimePolicy,
    pub client: Client,
    pub external: bool,
    /// The server, until the session is closed.
    server: Mutex<Option<open::Server>>,
    state: Mutex<State>,
    /// What the server is told of talia's own tools.
    pub orchestration: Option<String>,
    /// Whether talia's MCP server was added.
    pub own_tools: bool,
    /// Orders the server's events with a turn taking what a wake holds, so
    /// that what was held is handled before what comes after.
    pub order: tokio::sync::Mutex<()>,
    /// One at a time: a turn being set up, Stop, and a wake being cancelled.
    pub lifecycle: tokio::sync::Mutex<()>,
    /// The reader has to look at the time again.
    pub changed: Notify,
    pub ended: CancellationToken,
    /// The compacted copies made beside this session.
    pub copies: compaction::Copies,
}

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn update<T>(&self, change: impl FnOnce(&mut State, &mut Out) -> T) -> T {
        let (result, held) = {
            let mut state = self.lock();
            let mut out = Out {
                driver: self.instance.driver.clone(),
                now: self.instance.host.env.now(),
                events: Vec::new(),
            };
            let result = change(&mut state, &mut out);
            if let Some(sender) = &state.out {
                for event in out.events {
                    // Nobody listens any more: the session is being dropped.
                    let _ = sender.send(Ok(event));
                }
            }
            (result, state.text_due.is_some())
        };
        if held {
            self.changed.notify_one();
        }
        result
    }

    pub fn driver(&self) -> &ProviderDriverKind {
        &self.instance.driver
    }

    pub fn protocol(&self, detail: impl Into<String>) -> AdapterError {
        AdapterError::Protocol {
            driver: self.instance.driver.clone(),
            detail: detail.into(),
            reason: None,
            payload: None,
            cause: None,
        }
    }

    /// The id of OpenCode's session behind a thread.
    pub fn native_id(&self, thread: &ProviderThread) -> Result<String, AdapterError> {
        let id = thread
            .native_thread_ref
            .as_ref()
            .and_then(|native| native.native_id.as_ref());
        id.map(|id| id.as_str().to_owned()).ok_or_else(|| {
            self.protocol(format!(
                "Provider thread {} has no OpenCode session id",
                thread.id
            ))
        })
    }

    /// The catalog's entry for `provider/model`, asked for once
    /// (`readOpenCodeCatalogModel`).
    pub async fn catalog_model(&self, model: &str) -> Option<CatalogModel> {
        let (provider, name) = parse_model(model)?;
        let key = format!("{provider}/{name}");
        if let Some(found) = self.lock().catalog.get(&key) {
            return found.clone();
        }
        let clock = &*self.instance.host.env.clock;
        let entry = read_catalog_model(&self.client, clock, provider, name).await?;
        self.lock().catalog.insert(key, entry.clone());
        entry
    }

    /// `GET /session/status`: whether a session of OpenCode is at work.
    pub async fn busy(&self, native: &str) -> Result<bool, ClientError> {
        let statuses = self.client.get("/session/status").await?;
        Ok(statuses
            .get(native)
            .is_some_and(|status| status["type"] != "idle"))
    }
}

/// What `GET /provider` says of one model; the outer `None`: it did not answer.
pub(crate) async fn read_catalog_model(
    client: &Client,
    clock: &dyn Clock,
    provider: &str,
    name: &str,
) -> Option<Option<CatalogModel>> {
    let asked = client.get("/provider");
    let limit = std::time::Duration::from_secs(10);
    let body = talia_prims::timeout(clock, limit, asked).await?.ok()?;
    let listed = body["all"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|it| it["id"] == provider)
        .and_then(|it| it["models"].get(name));
    Some(listed.map(|model| {
        CatalogModel {
            variants: model["variants"]
                .as_object()
                .into_iter()
                .flat_map(|it| it.keys().cloned())
                .collect(),
            window: model["limit"]["input"]
                .as_f64()
                .or_else(|| model["limit"]["context"].as_f64()),
            limit: model["limit"]["context"]
                .as_f64()
                .map(|context| compaction::Limit {
                    context,
                    input: model["limit"]["input"].as_f64(),
                    output: model["limit"]["output"].as_f64().unwrap_or(0.0),
                }),
        }
    }))
}

/// A text option of a selection.
pub(crate) fn option_of(selection: &ModelSelection, name: &str) -> Option<String> {
    let mut options = selection.options.iter().flat_map(|it| it.iter());
    let found = options.find(|it| it.id.as_str() == name)?;
    let value = serde_json::to_value(&found.value).ok()?;
    value.as_str().map(str::to_owned)
}

/// `parseOpenCodeModelSlug`.
pub(crate) fn parse_model(slug: &str) -> Option<(&str, &str)> {
    let slug = talia_prims::js::trim(slug);
    let at = slug
        .find('/')
        .filter(|at| *at > 0 && *at + 1 < slug.len())?;
    Some((&slug[..at], &slug[at + 1..]))
}
