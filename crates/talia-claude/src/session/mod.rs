//! One adapter session: `openSession` of `ClaudeAdapter.ts`.
//!
//! [`Shared`] holds the state behind one lock. Every change of it goes through
//! [`Shared::update`], which sends the events in the order they arose and then
//! does what they ask for. A session runs at most one CLI at a time; its lines
//! are read by a task of their own ([`Shared::pump`]).

mod apps;
mod change;
mod compaction;
mod fork;
mod history;
mod offered;
mod open;
mod permissions;
mod rollback;
mod runtime;
mod sign_in;
mod steer;
mod tails;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_claude_cli::{Body, Message, Messages, Query, Transcripts};
use talia_claude_events::{Action, ClaudeEvents, Config, ProcessExit, ProcessId, Step};
use talia_contracts::McpStartupFailureSignIn;
use talia_model::*;
use talia_provider::{
    AdapterError, AdapterEvent, ContinuationDelivery, ContinuationRequest, MCP_SERVER, NativeLog,
    OpenAdapterSession, OpenSession,
};
use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::adapter::{Adapter, DRIVER, capabilities, protocol};
use crate::catalog::Catalog;
use crate::catalog::Selection;
use crate::exit::{Exit, is_conversation_not_found};
use crate::lookup::Files;
use crate::old_names::Told;
use crate::policy::{PolicyKey, QueryPolicy};
use crate::settings::Availability;

/// How long upstream waits for the CLI to do what it was told.
const TEN_SECONDS: Duration = Duration::from_secs(10);
/// How long an interrupted CLI has to say what the turn used. It does that right
/// after it answered the interrupt; upstream hears it because it lists the
/// processes of the machine before it closes a CLI (`trackDescendants`).
const LAST_RESULT: Duration = Duration::from_millis(500);

/// How long a turn's end asks after the MCP servers.
const MCP_STATUS: Duration = Duration::from_secs(2);
const CONTEXT_USAGE: Duration = Duration::from_secs(2);

/// The running CLI (`ClaudeLiveQueryContext`).
struct Live {
    process: ProcessId,
    query: Query,
    native: String,
    /// The thread of the last turn on it.
    thread: ThreadId,
    policy: QueryPolicy,
    key: PolicyKey,
    selection: Selection,
    /// The program file it was started from and the model it started with.
    program: Option<PathBuf>,
    started_model: String,
    /// Another model, for when the running turn is over.
    pending_selection: Option<Selection>,
    launch_settings: Option<Map<String, Value>>,
    cwd: Option<String>,
    /// Where it keeps what running commands print.
    output_root: PathBuf,
    prompt_suggestions: bool,
    /// Whether it said it can serve MCP apps.
    serves_apps: bool,
    /// The permission mode it runs in now, and the one it started in.
    mode: String,
    opened_mode: String,
    initialized: bool,
    stopping: bool,
    /// The messages of the conversation it emitted.
    emitted: HashSet<String>,
    /// How many turns it said the result of.
    results: watch::Sender<u64>,
    /// Cancelled when it is gone and its lines are handled.
    closed: CancellationToken,
    /// What a compaction in the background needs of it.
    copies: compaction::Source,
}

struct State {
    events: ClaudeEvents,
    /// `None` once the session is closed.
    out: Option<mpsc::UnboundedSender<Result<AdapterEvent, AdapterError>>>,
    live: Option<Live>,
    /// Why the last CLI ended.
    last_exit: Option<(ProcessId, Exit)>,
    /// Native threads whose transcript exists, so that a new CLI resumes them.
    opened: HashSet<String>,
    availability: Option<(Option<String>, Availability)>,
    /// Who waits for a person, in the order in which they asked.
    requests: IndexMap<RuntimeRequestId, (permissions::Card, permissions::Pending)>,
    /// MCP servers' questions the user allowed for the session, by server and
    /// message.
    allowed_servers: HashSet<(String, String)>,
    /// Calls that are being moved to the background for a steer.
    moving: HashSet<String>,
    /// What running commands print, by the node of the call.
    tails: HashMap<NodeId, Arc<tails::Running>>,
    /// What the person is told of old tool names once a turn runs.
    to_tell: Told,
    /// What this session said of settings it could not read.
    warned: HashSet<String>,
    /// The models the latest turn began with (`currentTurn.modelCatalog`),
    /// which a steer of it goes by although the manifest changed since.
    turn_models: Option<(ProviderTurnId, Arc<Catalog>)>,
}

struct Shared {
    adapter: Arc<Adapter>,
    session: ProviderSession,
    session_id: ProviderSessionId,
    /// Where what passes to and from the CLI is recorded.
    native: NativeLog,
    files: Arc<Files>,
    transcripts: Transcripts,
    offered: Arc<offered::Offered>,
    state: Mutex<State>,
    /// Serialises what starts, replaces or reconfigures the CLI.
    turns: tokio::sync::Mutex<()>,
    /// The timer has to look again.
    changed: Arc<Notify>,
    /// Told each time the state changed, for who waits for something in it.
    moved: watch::Sender<()>,
    ended: CancellationToken,
}

pub(crate) fn open(
    adapter: Arc<Adapter>,
    input: &OpenSession,
) -> Result<OpenAdapterSession, AdapterError> {
    let now = adapter.host.env.now();
    let cwd = match &input.runtime_policy.cwd {
        Some(cwd) => cwd.clone(),
        None => std::env::current_dir()
            .unwrap_or_default()
            .display()
            .to_string(),
    };
    let session: ProviderSession = record(json!({
        "id": input.provider_session_id,
        "driver": DRIVER,
        "providerInstanceId": adapter.id,
        "status": "ready",
        "cwd": cwd,
        "model": input.model_selection.model,
        "capabilities": capabilities(),
        "createdAt": now,
        "updatedAt": now,
        "lastError": null,
    }))?;
    let files = Arc::new(Files::new(
        Arc::clone(&adapter.instance),
        &adapter.host.task_list(&input.thread_id),
    ));
    let offered = Arc::new(offered::Offered::new(adapter.loaded_catalog()));
    let events = ClaudeEvents::new(Config {
        instance_id: adapter.id.clone(),
        session: session.clone(),
        models: Arc::clone(&offered) as _,
        lookup: Arc::clone(&files) as _,
        random: Arc::clone(&adapter.host.random),
        memory: adapter.memory.clone(),
    });
    let (out, mut waiting) = mpsc::unbounded_channel();
    // Upstream's queue has no limit; the forwarder gives the consumer its
    // bounded stream without making anyone here wait.
    let (sender, receiver) = mpsc::channel(256);
    tokio::spawn(async move {
        while let Some(event) = waiting.recv().await {
            if sender.send(event).await.is_err() {
                break;
            }
        }
    });
    let shared = Arc::new(Shared {
        transcripts: Transcripts::new(adapter.instance.env.clone()),
        session,
        session_id: input.provider_session_id.clone(),
        native: NativeLog::current(),
        files,
        offered,
        state: Mutex::new(State {
            events,
            out: Some(out),
            live: None,
            last_exit: None,
            opened: HashSet::new(),
            availability: None,
            requests: IndexMap::new(),
            allowed_servers: HashSet::new(),
            moving: HashSet::new(),
            tails: HashMap::new(),
            to_tell: Told::default(),
            warned: HashSet::new(),
            turn_models: None,
        }),
        turns: tokio::sync::Mutex::new(()),
        changed: Arc::new(Notify::new()),
        moved: watch::Sender::new(()),
        ended: CancellationToken::new(),
        adapter,
    });
    tokio::spawn(timer(
        Arc::downgrade(&shared),
        Arc::clone(&shared.changed),
        shared.ended.clone(),
    ));
    Ok(OpenAdapterSession {
        runtime: Arc::new(runtime::ClaudeSession::new(shared)),
        events: receiver,
    })
}

/// A record of the contract from its JSON: most have many optional fields. A
/// key left out here is left out when the record is written, as upstream does.
fn record<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, AdapterError> {
    let read = talia_contracts::stored::as_written(|| serde_json::from_value(value));
    read.map_err(|error| AdapterError::Protocol {
        driver: crate::adapter::driver(),
        detail: "Failed to build a provider record".to_owned(),
        reason: None,
        payload: None,
        cause: Some(Arc::new(error)),
    })
}

/// Lets time pass for the event translation: streamed text it holds back, and
/// a CLI that stays silent.
async fn timer(shared: Weak<Shared>, changed: Arc<Notify>, ended: CancellationToken) {
    loop {
        let sleep = {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let due = shared.lock().events.next_wakeup();
            let clock = &shared.adapter.host.env.clock;
            due.map(|due| {
                let wait = due.epoch_millis() - clock.now_millis();
                clock.sleep(Duration::from_millis(u64::try_from(wait).unwrap_or(0)))
            })
        };
        let due = async {
            match sleep {
                Some(sleep) => sleep.await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = ended.cancelled() => return,
            () = changed.notified() => {}
            () = due => {
                let Some(shared) = shared.upgrade() else { return };
                shared.update(|state, now| state.events.tick(now));
            }
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where the CLI of `process` runs, and its launch settings.
    fn settings_of(&self, process: ProcessId) -> (Option<String>, Option<Map<String, Value>>) {
        let state = self.lock();
        let live = state.live.as_ref().filter(|live| live.process == process);
        live.map(|live| (live.cwd.clone(), live.launch_settings.clone()))
            .unwrap_or_default()
    }

    fn update(self: &Arc<Self>, change: impl FnOnce(&mut State, Timestamp) -> Step) {
        self.try_update(|state, now| Ok::<_, std::convert::Infallible>((change(state, now), ())))
            .unwrap_or_else(|never| match never {});
    }

    /// Changes the state, sends the events of it and does its actions.
    fn try_update<T, E>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut State, Timestamp) -> Result<(Step, T), E>,
    ) -> Result<T, E> {
        let wanted = self.compacts_in_background();
        let mut reads = Vec::new();
        let (actions, value) = {
            let mut state = self.lock();
            let now = self.adapter.host.env.now();
            let (step, value) = change(&mut state, now)?;
            for event in step.events {
                let process = state.live.as_ref().map(|live| live.process);
                if let Some(read) = state.note_usage(&event, wanted, &self.adapter) {
                    reads.extend(process.map(|process| (process, read)));
                }
                if let AdapterEvent::TurnTerminal { turn, .. } = &event {
                    self.adapter.turn_ended(turn);
                }
                if let AdapterEvent::NodeUpdated(node) = &event {
                    state.end_tail(node);
                }
                state.emit(event);
            }
            (step.actions, value)
        };
        self.changed.notify_one();
        self.moved.send_replace(());
        for (process, read) in reads {
            self.read_threshold(process, read);
        }
        for action in actions {
            self.act(action);
        }
        Ok(value)
    }

    fn act(self: &Arc<Self>, action: Action) {
        match action {
            Action::CloseProcess(process) => {
                if let Some(query) = self.lock().query_of(process) {
                    query.close();
                }
            }
            Action::StopTurn { process, .. } => {
                let shared = Arc::clone(self);
                tokio::spawn(async move {
                    // The CLI kills itself on the way if it does not listen, so
                    // it always exits and the turn always ends.
                    let _ = shared.stop(process).await;
                });
            }
            Action::StopTask { process, task_id } => {
                let Some(query) = self.lock().query_of(process) else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(error) = query.stop_task(&task_id).await {
                        tracing::warn!(%error, "Claude did not stop a background task");
                    }
                });
            }
            Action::ModelSwitched { process, selection } => {
                let (cwd, launch) = self.settings_of(process);
                let catalog = self.models_for(cwd.as_deref(), launch.as_ref());
                let mut running = catalog.compile(&selection);
                // The next turn applies the thread's selection, whatever it is.
                running.query_identity = String::new();
                self.with_live(process, |live| live.selection = running);
            }
            Action::TailOutput {
                process,
                node,
                thread,
                item,
                session_id,
                task_id,
            } => self.tail(process, node, (thread, item), (&session_id, &task_id)),
            Action::OfferWake {
                native_thread_id,
                token,
                thread,
                provider_thread,
                detail,
                notification,
            } => {
                let shared = Arc::downgrade(self);
                self.adapter.host.continuations.offer(ContinuationRequest {
                    delivery: ContinuationDelivery::Buffered,
                    thread_id: thread,
                    provider_thread_id: provider_thread,
                    driver: self.adapter.driver.clone(),
                    detail,
                    notification,
                    current: Arc::new(|| true),
                    retire: Arc::new(move || {
                        if let Some(shared) = shared.upgrade() {
                            shared.update(|state, now| {
                                state.events.retire_wake(&native_thread_id, token, now)
                            });
                        }
                    }),
                });
            }
            Action::SteerWaits { process } => self.move_calls_for_steer(process),
            Action::TurnSettled {
                process,
                turn,
                completed,
            } => {
                self.with_live(process, |live| live.copies.settled(&turn, completed));
                let waits = self.lock().live.as_ref().is_some_and(|live| {
                    live.process == process && live.pending_selection.is_some()
                });
                if waits {
                    let shared = Arc::clone(self);
                    tokio::spawn(async move { shared.select_pending(process).await });
                }
            }
            Action::SessionStarted {
                native_thread_id, ..
            } => {
                self.lock().opened.insert(native_thread_id);
            }
            Action::NativeThreadMoved { from, to } => {
                let mut state = self.lock();
                if state.opened.contains(&from) {
                    state.opened.insert(to.clone());
                }
                if let Some(live) = state.live.as_mut().filter(|live| live.native == from) {
                    live.native = to;
                }
            }
            Action::UsageLimits(info) => {
                if let Some(reports) = &self.adapter.host.rate_limits {
                    reports.rate_limit(&self.adapter.id, &info);
                }
            }
            Action::McpConnected { process, server } => {
                let thread = {
                    let state = self.lock();
                    let live = state.live.as_ref().filter(|live| live.process == process);
                    live.map(|live| live.thread.clone())
                };
                if let Some(thread) = thread {
                    let adapter = &self.adapter;
                    adapter.host.mcp.started(&thread, &adapter.id, &server);
                }
            }
            Action::CheckMcpStartup {
                process,
                thread,
                provider_thread,
            } => {
                let shared = Arc::clone(self);
                tokio::spawn(async move {
                    shared.check_mcp(process, thread, provider_thread).await;
                });
            }
            Action::SteerDropped { .. } | Action::Compacted { .. } => {}
        }
    }

    /// Asks Claude which MCP servers it could not use
    /// (`reportMcpStartupFailures`). A server that needs a sign-in says so
    /// only here, some time after the start.
    async fn check_mcp(
        self: Arc<Self>,
        process: ProcessId,
        thread_id: ThreadId,
        provider_thread_id: ProviderThreadId,
    ) {
        let Some(query) = self.lock().query_of(process) else {
            return;
        };
        let Adapter { id, host, .. } = &*self.adapter;
        let asked = query.mcp_server_status();
        let answer = talia_prims::clock::timeout(&*host.env.clock, MCP_STATUS, asked).await;
        let servers = answer.and_then(Result::ok).unwrap_or_default();
        if servers.iter().any(|server| server["status"] == "pending") {
            self.lock().events.check_mcp_again(process);
        }
        for server in &servers {
            let Some(name) = server["name"].as_str() else {
                continue;
            };
            // Connectors of the account are not this server's to report.
            if server["scope"] == "claudeai" || name == MCP_SERVER {
                continue;
            }
            let sign_in = match server["status"].as_str() {
                Some("connected") => {
                    host.mcp.started(&thread_id, id, name);
                    continue;
                }
                Some("needs-auth") => Some(McpStartupFailureSignIn {
                    thread_id: thread_id.clone(),
                    provider_thread_id: provider_thread_id.clone(),
                }),
                // The CLI only sees a failure where the gateway wants a sign-in.
                Some("failed") => {
                    (host.mcp.gateway_sign_in_required(&thread_id, name)).then(|| {
                        McpStartupFailureSignIn {
                            thread_id: thread_id.clone(),
                            provider_thread_id: provider_thread_id.clone(),
                        }
                    })
                }
                _ => continue,
            };
            host.mcp.failed_to_start(&thread_id, id, name, sign_in);
        }
    }

    /// Interrupts and closes a CLI and waits until it is gone. `false` when it
    /// is still there after ten seconds.
    async fn stop(&self, process: ProcessId) -> Result<bool, talia_claude_cli::Error> {
        let clock = &self.adapter.host.env.clock;
        let live = {
            let state = self.lock();
            let live = state.live.as_ref();
            live.filter(|live| live.process == process).map(|live| {
                (
                    live.query.clone(),
                    live.closed.clone(),
                    live.results.subscribe(),
                )
            })
        };
        let Some((query, closed, mut results)) = live else {
            return Ok(true);
        };
        if !closed.is_cancelled() {
            let answer =
                talia_prims::clock::timeout(&**clock, TEN_SECONDS, query.interrupt(false)).await;
            let heard = matches!(answer, Some(Ok(_)));
            // It can end between the check and the request, or be killed
            // while it is asked.
            use talia_claude_cli::Error;
            if let Some(Err(error)) = answer
                && !matches!(error, Error::Closed | Error::Exited { .. })
                && !closed.is_cancelled()
            {
                return Err(error);
            }
            if heard {
                talia_prims::clock::timeout(&**clock, LAST_RESULT, results.changed()).await;
            }
            query.close();
        }
        let gone = talia_prims::clock::timeout(&**clock, TEN_SECONDS, closed.cancelled()).await;
        Ok(gone.is_some())
    }

    /// Waits, ten seconds at most, for a CLI that was told to close. Its lines end
    /// at once, but the process can still write its transcript, and what its
    /// commands left running is only killed after it.
    async fn gone(&self, query: &Query, closed: &CancellationToken) {
        let clock = &self.adapter.host.env.clock;
        let gone = async {
            closed.cancelled().await;
            query.wait_exit().await;
        };
        talia_prims::clock::timeout(&**clock, TEN_SECONDS, gone).await;
    }

    /// Reads a CLI's lines until they end.
    async fn pump(
        self: Arc<Self>,
        process: ProcessId,
        query: Query,
        mut messages: Messages,
        closed: CancellationToken,
    ) {
        let (mut answered, mut missing) = (false, false);
        let mut failure = None;
        let mut calls = crate::apps::Calls::default();
        while let Some(message) = messages.next().await {
            match message {
                Ok(message) => {
                    answered = true;
                    missing |= is_conversation_not_found(&message);
                    for (id, name) in calls.observe(&message.raw) {
                        self.capture_app(process, &id, &name).await;
                    }
                    self.ask_context(process, &query, &message).await;
                    self.receive(process, &message);
                    if message.raw.get("type").and_then(Value::as_str) == Some("result")
                        && let Some(live) = &self.lock().live
                        && live.process == process
                    {
                        live.results.send_modify(|count| *count += 1);
                    }
                }
                Err(error) => failure = Some(error),
            }
        }
        let exit = match failure {
            Some(error) => {
                let stderr = query.stderr_tail().await;
                Some(Exit::new(error, answered, missing, &stderr))
            }
            None => None,
        };
        if let Some(exit) = &exit {
            tracing::warn!(error = %exit, "Claude's process ended with a failure");
        }
        self.update(|state, now| {
            if let Some(live) = state.live.take_if(|live| live.process == process)
                && matches!(exit, Some(Exit::ConversationNotFound))
            {
                let missing = &self.adapter.missing;
                let mut missing = missing.lock().unwrap_or_else(PoisonError::into_inner);
                missing.insert(live.native);
            }
            let failure = exit.as_ref().map(Exit::failure);
            if let Some(exit) = exit {
                state.last_exit = Some((process, exit));
            }
            state
                .events
                .process_exited(process, ProcessExit { failure }, now)
        });
        closed.cancel();
    }

    /// Before a result ends a turn: what fills the window, which Claude says
    /// from what it holds, without a request to the API.
    async fn ask_context(&self, process: ProcessId, query: &Query, message: &Message) {
        let asks = self.lock().events.before_result(process, message);
        if !asks {
            return;
        }
        let clock = &*self.adapter.host.env.clock;
        let asked = query.get_context_usage(Some("summary"));
        let answer = talia_prims::clock::timeout(clock, CONTEXT_USAGE, asked).await;
        let answer = answer.and_then(Result::ok);
        self.lock()
            .events
            .context_breakdown(process, answer.as_ref());
    }

    fn receive(self: &Arc<Self>, process: ProcessId, message: &Message) {
        let suggested = match &message.body {
            Body::PromptSuggestion(suggested) => Some(suggested),
            _ => None,
        };
        let wanted = suggested.is_some() && self.adapter.host.suggests_prompts();
        let mut started_in = None;
        self.update(|state, now| {
            let live = state.live.as_mut().filter(|live| live.process == process);
            let asked = live.is_some_and(|live| {
                if live.observe(message) {
                    started_in.clone_from(&live.cwd);
                }
                live.prompt_suggestions
            });
            state.note_compaction(message, &self.adapter);
            match suggested {
                Some(suggested) if asked && wanted => {
                    state
                        .events
                        .prompt_suggestion(process, &suggested.suggestion, now)
                }
                _ => state.events.message(process, message, now),
            }
        });
        // `onSessionInit`: what hooks and plugins bring as a session starts is
        // not in a folder that was read before. Nothing waits for the read.
        if let Some((cwd, snapshots)) = started_in.zip(self.adapter.host.snapshots.as_ref()) {
            snapshots.rescan_instance_workspace(&self.adapter.id, &cwd);
        }
    }
}

impl Live {
    /// `true` for the line that says the process has started.
    fn observe(&mut self, message: &Message) -> bool {
        let text = |key: &str| message.raw.get(key).and_then(Value::as_str);
        let own = message.raw.get("parent_tool_use_id") == Some(&Value::Null);
        if own
            && matches!(text("type"), Some("assistant" | "user"))
            && let Some(uuid) = text("uuid")
        {
            self.emitted.insert(uuid.to_owned());
        }
        let subtype = text("subtype");
        if text("type") != Some("system") || !matches!(subtype, Some("init" | "status")) {
            return false;
        }
        if let Some(capabilities) = message.raw.get("capabilities").and_then(Value::as_array) {
            self.serves_apps = crate::apps::supported(capabilities);
        }
        let mode = text("permissionMode");
        if let Some(mode) = mode {
            self.mode = mode.to_owned();
        }
        let first = subtype == Some("init") && !std::mem::replace(&mut self.initialized, true);
        if first && let Some(mode) = mode {
            self.opened_mode = mode.to_owned();
        }
        first
    }
}

impl State {
    fn emit(&self, event: AdapterEvent) {
        if let Some(out) = &self.out {
            // Nobody listens any more: the session is being dropped.
            let _ = out.send(Ok(event));
        }
    }

    fn query_of(&self, process: ProcessId) -> Option<Query> {
        let live = self.live.as_ref();
        live.filter(|live| live.process == process)
            .map(|live| live.query.clone())
    }

    /// The CLI is being closed on purpose.
    fn mark_stopping(&mut self) -> Option<(ProcessId, Query, CancellationToken)> {
        let live = self.live.as_mut()?;
        live.stopping = true;
        self.events.stopping(live.process);
        Some((live.process, live.query.clone(), live.closed.clone()))
    }
}

/// The session id Claude knows a thread by (`getNativeThreadId`).
fn native_id(thread: &ProviderThread) -> Option<&str> {
    let native = thread.native_thread_ref.as_ref()?;
    native.native_id.as_ref().map(|id| id.as_str())
}

fn required_native_id(thread: &ProviderThread) -> Result<&str, AdapterError> {
    native_id(thread).ok_or_else(|| {
        protocol(format!(
            "Provider thread {} is missing a native Claude session id.",
            thread.id
        ))
    })
}
