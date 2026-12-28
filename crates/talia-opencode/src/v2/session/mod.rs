//! A session on an OpenCode 2 server (`v2/adapter.ts`): threads, turns, what a
//! turn streams and asks, Stop, compaction, subagents, undo, fork, steering,
//! and what OpenCode goes on with when no turn runs.

mod background;
mod goals;
mod history;
mod images;
mod models;
mod place;
mod reconnect;
mod shells;
mod steer;
mod subagents;
mod submit;
mod turn;
mod user_tools;
mod wakes;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use hyper::Method;
use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value, json};
use talia_acp::prompt::{Harness, runtime_instructions};
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_model::*;
use talia_prims::{js, timeout};
use talia_provider::{
    AdapterError, AdapterEvent, AwaitTasks, Disposition, EnsureThread, ForkThread, InterruptTurn,
    OpenAdapterSession, OpenSession, RequestResponse, ResumeThread, RollbackTarget, RollbackThread,
    RuntimePolicy, SessionFeatures, SessionRuntime, StartTurn, SteerTurn, ThreadSnapshot,
    UnmatchedTasks,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use self::background::Reported;
use self::goals::Goal;
use self::history::HistoryError;
use self::images::Image;
use self::models::{Model, Models};
use self::place::Place;
use self::shells::{Ended, Shell};
use self::subagents::{Call, CallKey, Child};
use self::turn::{End, Native, Pending, Turn};
use self::wakes::{External, HeldShells, Wake};
use super::api::{Api, Failure};
use super::rules;
use super::server::Connection;
use crate::adapter::Instance;
use crate::session::{Out, patched, record};
use crate::version;

/// How long Stop, an answer and the event stream's opening may take.
const CONFIRM: Duration = Duration::from_secs(10);
/// `ACTIVE_CHECK_TIMEOUT`
const ACTIVE_CHECK: Duration = Duration::from_secs(5);
const UNANSWERED: &str = "OpenCode is waiting on a request T3 Code couldn't answer.";
/// `OPENCODE_2_STILL_STOPPING`
const STILL_STOPPING: &str =
    "OpenCode is still stopping the previous turn. Send the message again in a moment.";
const GONE: &str =
    "The OpenCode session no longer exists. Send the message again to continue in a new session.";
/// The errors that say OpenCode did not take a prompt (`CLEAR_PROMPT_REJECTIONS`).
const CLEAR_REJECTIONS: [&str; 5] = [
    "InvalidRequestError",
    "ConflictError",
    "UnauthorizedError",
    "CommandNotFoundError",
    "SkillNotFoundError",
];
/// `MCP_TOOL_RELOAD_SETTLE`
const TOOLS_SETTLE: Duration = Duration::from_millis(250);
/// The reads that only decorate a turn.
const INVENTORY: Duration = Duration::from_secs(5);
/// An entry of an older session is written over, so that nothing stays of the
/// names that agents had before.
const INSTRUCTIONS_KEY: &str = "t3-code";
const DECLINED: &str = "The user declined this request.";
const BACKGROUND_WAIT: &str = "To wait for a background shell you started (tests, a build), call `t3_background_wait` with `taskIds: [\"<shellId>\"]` before you end your turn. If it ends only after the user acts, such as approving a sign-in link you sent, also pass `needsUserAction: true`. Do not mark work you leave running, or PRs.";

type Sender = mpsc::UnboundedSender<Sent>;

/// On its way to whoever reads the session's events.
enum Sent {
    Event(Box<AdapterEvent>),
    /// Told once everything before it can be read.
    Reached(oneshot::Sender<()>),
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Refused(String);

fn cause(
    error: impl std::error::Error + Send + Sync + 'static,
) -> Option<Arc<dyn std::error::Error + Send + Sync>> {
    Some(Arc::new(error))
}

/// `OpenCode2ProviderCapabilities`, with goals from the version on that has
/// them.
pub(crate) fn capabilities(probed: &str) -> ProviderCapabilities {
    static BASE: OnceLock<Value> = OnceLock::new();
    let mut value = BASE
        .get_or_init(|| {
            serde_json::from_str(include_str!("../../../data/capabilities2.json"))
                .expect("the embedded capabilities are generated and tested")
        })
        .clone();
    value["turns"]["supportsNativeGoals"] = version::native_goals(probed).into();
    talia_contracts::stored::as_written(|| serde_json::from_value(value))
        .expect("the embedded capabilities are generated and tested")
}

/// A permission or a form, by OpenCode's id.
enum Asked {
    Permission(String),
    Form(String),
}

struct Thread {
    record: ProviderThread,
    directory: String,
    agent: String,
    /// As OpenCode names it.
    model: Option<Value>,
    rules: Option<Vec<Value>>,
    policy: RuntimePolicy,
    /// What the user allowed for the rest of the session.
    grants: Vec<Value>,
    instructions: Option<String>,
    /// T3's own server as added here: its name, folder and credential.
    mcp: Option<(String, String, String)>,
    /// The user's servers as registered here: name and folder.
    user_mcp: Vec<(String, String)>,
    turn: Option<Turn>,
    /// Told when an execution starts, while a command waits for its reply.
    command_start: Option<oneshot::Sender<()>>,
    /// An execution runs, as far as the events said.
    busy: bool,
    /// An execution talia gave up may still say that it ended: that end is not
    /// the next turn's.
    unsettled: bool,
    /// Its start has been seen, so the next start is another execution.
    unsettled_started: bool,
    /// How many executions began, to tell whether one did during a check.
    starts: u64,
    goal: Goal,
    /// Steers of an ended turn that OpenCode may still hold.
    stranded: IndexSet<String>,
    /// The scripts that run beside its turns.
    scripts: IndexSet<String>,
    /// OpenCode has not yet said which scripts run; those that are over since
    /// (`pendingScriptDiscovery`).
    unread_scripts: Option<HashSet<String>>,
    /// The images its turns asked for.
    images: IndexMap<String, Image>,
    /// The reports of such work that wait in its inbox, by their ids there.
    reports: IndexMap<String, Reported>,
    /// What another client sent and the model has not read.
    external: IndexMap<String, External>,
    /// What it ran unasked, until a run takes it.
    wakes: Vec<Wake>,
    /// The jobs and subagents that Stop ended: their reports wake nobody.
    stopped: HashSet<String>,
    /// What it runs beside its turns was read from OpenCode rather than seen,
    /// until a turn begins (`sessionScopedBackground`).
    session_scoped: bool,
    /// Whether work beneath the session was last said to be running.
    published: Option<bool>,
    /// Set for a subagent's session.
    child: Option<Child>,
}

impl Thread {
    /// A session of which nothing has been seen yet.
    fn new(record: ProviderThread, directory: String, policy: RuntimePolicy) -> Self {
        Self {
            record,
            directory,
            agent: "build".to_owned(),
            model: None,
            rules: None,
            policy,
            grants: Vec::new(),
            instructions: None,
            mcp: None,
            user_mcp: Vec::new(),
            turn: None,
            command_start: None,
            busy: false,
            unsettled: false,
            unsettled_started: false,
            starts: 0,
            goal: Goal::default(),
            stranded: IndexSet::new(),
            scripts: IndexSet::new(),
            unread_scripts: None,
            images: IndexMap::new(),
            reports: IndexMap::new(),
            external: IndexMap::new(),
            wakes: Vec::new(),
            stopped: HashSet::new(),
            session_scoped: false,
            published: None,
            child: None,
        }
    }
}

struct State {
    out: Option<Sender>,
    session: ProviderSession,
    threads: IndexMap<String, Thread>,
    pending: IndexMap<String, Pending>,
    /// Why the server is not heard (`streamFailure`).
    stream_failure: Option<&'static str>,
    calls: IndexMap<CallKey, Call>,
    /// The sessions OpenCode made for a subagent, by the session at the top.
    owners: HashMap<String, String>,
    /// What OpenCode said of one that no call has named yet.
    announced: IndexMap<String, Value>,
    /// Sessions whose staged revert is being cleared, each with who is told
    /// that the execution this runs has ended.
    clearing: HashMap<String, Option<oneshot::Sender<()>>>,
    /// Sessions that may still have a staged revert.
    staged: HashSet<String>,
    /// Sessions of subagents nobody will hear of, each with its caller: they
    /// are stopped, and refused what they ask.
    strays: IndexMap<String, String>,
    /// The user's servers that a thread left behind, by name and folder. They
    /// are tried again at the close.
    stranded_mcp: Vec<(String, String)>,
    /// The shells that outlast their calls, and how those ended that OpenCode
    /// spoke of (`shellInfo`).
    shells: IndexMap<String, Shell>,
    known_shells: IndexMap<String, Option<Ended>>,
    /// The shells of the wake that is replayed.
    replaying: HeldShells,
}

struct Shared {
    instance: Arc<Instance>,
    session_id: ProviderSessionId,
    /// The thread the session was opened for, and its policy.
    thread_id: ThreadId,
    policy: RuntimePolicy,
    cwd: String,
    /// Another one after a lost event stream.
    connection: Mutex<Arc<Connection>>,
    /// The server is not talia's to stop.
    external: bool,
    opened: ProviderSession,
    state: Mutex<State>,
    models: Models,
    /// A session of OpenCode is set up by one at a time (`sessionGates`).
    gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    ended: CancellationToken,
    /// Events are taken one after the other, and what a run replays goes in
    /// between two of them (`lock`).
    order: tokio::sync::Mutex<()>,
    /// Told when a shell may have begun.
    shells_begun: tokio::sync::Notify,
    /// Told when the server is heard again, or never will be.
    reconnected: tokio::sync::Notify,
}

pub(crate) async fn open(
    instance: Arc<Instance>,
    input: OpenSession,
) -> Result<OpenAdapterSession, AdapterError> {
    let failed = |detail: String| AdapterError::OpenSession {
        driver: instance.driver.clone(),
        session: input.provider_session_id.clone(),
        requires_sign_in: false,
        cause: cause(Refused(detail)),
    };
    let cwd = match &input.runtime_policy.cwd {
        Some(cwd) => cwd.clone(),
        None => instance.host.cwd.display().to_string(),
    };
    let home = instance.host.cwd.display().to_string();
    let connection = instance.v2.connect(&home, &instance.env).await;
    let connection = connection.map_err(failed)?;
    let probed = instance.probed_version().unwrap_or_default();
    let now = instance.host.env.now();
    let session: ProviderSession = record(
        &instance.driver,
        json!({
            "id": input.provider_session_id,
            "driver": instance.driver,
            "providerInstanceId": instance.id,
            "status": "ready",
            "cwd": cwd,
            "model": input.model_selection.model,
            "capabilities": capabilities(&probed),
            "createdAt": now,
            "updatedAt": now,
            "lastError": null,
        }),
    )?;
    let events = timeout(&*instance.host.env.clock, CONFIRM, connection.api.events()).await;
    let events = match events {
        Some(Ok(events)) => events,
        Some(Err(error)) => return Err(failed(error.to_string())),
        None => return Err(failed("OpenCode did not open its event stream.".to_owned())),
    };
    let (out, mut waiting) = mpsc::unbounded_channel();
    let (sender, receiver) = mpsc::channel(256);
    tokio::spawn(async move {
        while let Some(sent) = waiting.recv().await {
            match sent {
                Sent::Event(event) => {
                    if sender.send(Ok(*event)).await.is_err() {
                        break;
                    }
                }
                Sent::Reached(tell) => {
                    let _ = tell.send(());
                }
            }
        }
    });
    let shared = Arc::new(Shared {
        session_id: input.provider_session_id.clone(),
        thread_id: input.thread_id.clone(),
        policy: input.runtime_policy.clone(),
        cwd,
        external: connection.external,
        connection: Mutex::new(Arc::new(connection)),
        opened: session.clone(),
        state: Mutex::new(State {
            out: Some(out),
            session,
            threads: IndexMap::new(),
            pending: IndexMap::new(),
            stream_failure: None,
            calls: IndexMap::new(),
            owners: HashMap::new(),
            announced: IndexMap::new(),
            clearing: HashMap::new(),
            staged: HashSet::new(),
            strays: IndexMap::new(),
            stranded_mcp: Vec::new(),
            shells: IndexMap::new(),
            known_shells: IndexMap::new(),
            replaying: HeldShells::default(),
        }),
        models: Models::default(),
        gates: Mutex::default(),
        ended: CancellationToken::new(),
        order: tokio::sync::Mutex::default(),
        shells_begun: tokio::sync::Notify::new(),
        reconnected: tokio::sync::Notify::new(),
        instance,
    });
    tokio::spawn(Arc::clone(&shared).follow(events));
    tokio::spawn(Arc::clone(&shared).follow_shells());
    Ok(OpenAdapterSession {
        runtime: Arc::new(Session { shared }),
        events: receiver,
    })
}

impl State {
    /// `setSessionStatus`: a repeat of the same state is not written.
    fn status(&mut self, out: &mut Out, status: &str, error: Option<&str>) {
        let same = serde_json::to_value(&self.session).is_ok_and(|session| {
            session["status"] == status && session["lastError"].as_str() == error
        });
        if same {
            return;
        }
        let patch = json!({ "status": status, "lastError": error, "updatedAt": out.now });
        if let Some(session) = patched(out.driver(), &self.session, patch) {
            self.session = session;
            out.push(AdapterEvent::SessionUpdated(Box::new(self.session.clone())));
        }
    }

    /// The thread's record with `patch`, sent on (`emitProviderThread`).
    fn thread(&mut self, out: &mut Out, native: &str, patch: Value) {
        let background = self.has_background(native);
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        thread.published = Some(background);
        if let Some(record) = patched(out.driver(), &thread.record, patch) {
            thread.record = record;
        }
        out.push(AdapterEvent::ThreadUpdated {
            thread: Box::new(thread.record.clone()),
            pending_background_work: Some(background),
            session_scoped: thread.session_scoped,
            retained_native_turn_ids: None,
        });
    }

    /// Whether `turn` is still the one the session runs.
    fn runs(&self, native: &str, turn: &ProviderTurnId) -> bool {
        let thread = self.threads.get(native);
        thread
            .and_then(|it| it.turn.as_ref())
            .is_some_and(|it| it.id == *turn)
    }

    /// `turn` of `native`, if that is still the one it runs.
    fn turn_mut(&mut self, native: &str, turn: &ProviderTurnId) -> Option<&mut Turn> {
        let running = self.threads.get_mut(native)?.turn.as_mut();
        running.filter(|it| it.id == *turn)
    }

    /// `markUnsettled`
    fn mark_unsettled(&mut self, native: &str) {
        let thread = self.threads.get_mut(native);
        if let Some(thread) = thread.filter(|it| it.child.is_none()) {
            thread.unsettled = true;
            thread.unsettled_started = thread.busy;
        }
    }

    fn finish(&mut self, out: &mut Out, native: &str, end: End) {
        self.finish_as(out, native, end, Disposition::Reusable);
    }

    fn finish_as(&mut self, out: &mut Out, native: &str, end: End, disposition: Disposition) {
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        let child = thread.child.is_some();
        let Some(mut turn) = thread.turn.take() else {
            return;
        };
        // What a subagent in the background asks outlasts the turn that shows it.
        let failed = matches!(end, End::Failed(_));
        let gone: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, pending)| {
                pending.session == native
                    || (pending.turn == turn.id
                        && (failed || !self.below_background(&pending.session)))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            if let Some(pending) = self.pending.shift_remove(&id)
                && !pending.answering
            {
                pending.settle(out, "cancelled");
            }
        }
        thread_stranded(&mut self.threads, native, &turn);
        turn.close_blocks(out, &end);
        let status = end.status();
        self.settle_calls_of(out, native, &turn.id, status);
        // What a subagent in the background asks is asked on.
        let kept: Vec<RuntimeRequestId> = { self.pending.values() }
            .filter(|it| it.turn == turn.id)
            .map(|it| it.id.clone())
            .collect();
        let kept = (!kept.is_empty()).then_some(kept);
        if child {
            let answer = turn.answer.take();
            turn.finish(out, end.clone(), disposition, kept);
            self.child_turn_ended(out, native, &end, answer);
            return;
        }
        let terminal = turn.finish(out, end, disposition, kept);
        let status = match disposition {
            Disposition::Reusable => "idle",
            Disposition::Broken => "error",
        };
        let patch = json!({ "status": status, "updatedAt": out.now });
        self.thread(out, native, patch);
        let running = self
            .threads
            .values()
            .any(|it| it.child.is_none() && it.turn.is_some());
        let status = if !self.pending.is_empty() {
            "waiting"
        } else if running {
            "running"
        } else {
            "ready"
        };
        self.status(out, status, None);
        if let Some(terminal) = terminal {
            out.push(terminal);
        }
    }

    /// Whether `native` is a thread that runs no turn.
    fn is_idle(&self, native: &str) -> bool {
        self.threads.get(native).is_some_and(|it| it.turn.is_none())
    }

    /// A question was answered, or withdrawn, and not from here.
    fn answered(&mut self, out: &mut Out, kind: &str, data: &Value) {
        let asked = match kind {
            "permission.replied" => &data["requestID"],
            _ => &data["id"],
        };
        let answered =
            kind == "form.replied" || (kind == "permission.replied" && data["reply"] != "reject");
        let mut waiting = self.pending.iter();
        let found = waiting.find(|(_, it)| !it.answering && asked == it.native.id());
        let Some(id) = found.map(|(id, _)| id.clone()) else {
            return;
        };
        if let Some(pending) = self.forget(out, &id) {
            pending.settle(out, if answered { "resolved" } else { "cancelled" });
        }
    }

    /// Something came into the inbox of `native`, or left it.
    fn inbox_changed(&mut self, out: &mut Out, native: &str, kind: &str, data: &Value, held: bool) {
        let Some(inbox) = data["inboxID"].as_str() else {
            return;
        };
        if kind == "session.inbox.enqueued" {
            let (item, payload) = (&data["item"], &data["item"]["payload"]);
            let Some(thread) = self.threads.get_mut(native) else {
                return;
            };
            // Talia's own prompts come while their turn runs, or after a turn
            // that failed to send one.
            let text = payload["text"].as_str().unwrap_or_default();
            if item["type"] != "user" {
                return;
            }
            match &mut thread.child {
                Some(child) if thread.turn.is_none() => {
                    child.prompt.get_or_insert_with(|| text.to_owned());
                }
                None if (held || thread.turn.is_none()) && !inbox.starts_with("msg_t3_") => {
                    let leads = !held && thread.reports.is_empty();
                    let text = text.to_owned();
                    thread
                        .external
                        .insert(inbox.to_owned(), External { text, leads });
                }
                _ => {}
            }
            return;
        }
        let delivered = kind == "session.inbox.delivered";
        if !delivered && kind != "session.inbox.cancelled" {
            return;
        }
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        let report = thread.reports.shift_remove(inbox);
        let external = thread.external.shift_remove(inbox);
        if self.steer_left(out, native, inbox, delivered) || !delivered {
            return;
        }
        let thread = self.threads.get_mut(native);
        let Some(turn) = thread.and_then(|it| it.turn.as_mut()) else {
            return;
        };
        if let Some(external) = external {
            turn.prompted(out, inbox, &external.text);
        } else if let Some(report) = report {
            turn.notified(out, inbox, &report.report);
        }
    }

    /// `forgetRequest`
    fn forget(&mut self, out: &mut Out, id: &str) -> Option<Pending> {
        let pending = self.pending.shift_remove(id)?;
        if self.pending.is_empty() {
            let waiting = serde_json::to_value(&self.session)
                .is_ok_and(|session| session["status"] == "waiting");
            if waiting {
                self.status(out, "running", None);
            }
        }
        Some(pending)
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update<T>(&self, change: impl FnOnce(&mut State, &mut Out) -> T) -> T {
        let mut state = self.lock();
        let mut out = Out::new(self.instance.driver.clone(), self.instance.host.env.now());
        let result = change(&mut state, &mut out);
        let events = out.into_events();
        if let Some(sender) = &state.out {
            for event in events {
                // Nobody listens any more: the session is being dropped.
                let _ = sender.send(Sent::Event(Box::new(event)));
            }
        }
        result
    }

    /// Waits until everything said so far can be read.
    async fn handed_on(&self) {
        let (tell, told) = oneshot::channel();
        let sent = match &self.lock().out {
            Some(out) => out.send(Sent::Reached(tell)).is_ok(),
            None => false,
        };
        if sent {
            let _ = told.await;
        }
    }

    fn gate(&self, native: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut gates = self.gates.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(gates.entry(native.to_owned()).or_default())
    }

    fn connection(&self) -> Arc<Connection> {
        let connection = self.connection.lock();
        Arc::clone(&connection.unwrap_or_else(PoisonError::into_inner))
    }

    /// The server as it is reached now: a request keeps the one it began with.
    fn api(&self) -> Api {
        self.connection().api.clone()
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.instance.driver
    }

    fn protocol(&self, detail: impl Into<String>) -> AdapterError {
        AdapterError::Protocol {
            driver: self.driver().clone(),
            detail: detail.into(),
            reason: None,
            payload: None,
            cause: None,
        }
    }

    /// Why history could not be read or changed: a refusal says why in its
    /// own words, anything else is `wrapped`.
    fn history_error(
        &self,
        error: HistoryError,
        wrapped: impl FnOnce(
            ProviderDriverKind,
            Option<Arc<dyn std::error::Error + Send + Sync>>,
        ) -> AdapterError,
    ) -> AdapterError {
        match error {
            HistoryError::Refused(detail) => self.protocol(detail),
            HistoryError::Adapter(error) => error,
            HistoryError::Failed(error) => wrapped(self.driver().clone(), cause(error)),
        }
    }

    /// Takes an event of the server (`handleEvent`).
    async fn handle(self: &Arc<Self>, event: &Value) {
        let _one = self.order.lock().await;
        let kind = event["type"].as_str().unwrap_or_default();
        let data = &event["data"];
        if kind == "model.updated" {
            self.models_changed(event["location"]["directory"].as_str());
            return;
        }
        if matches!(kind, "shell.created" | "shell.exited" | "shell.deleted") {
            self.shell_event(kind, data).await;
            return;
        }
        let Some(native) = session_of(event) else {
            return;
        };
        let (started, ended) = (kind == STARTED, execution_ended(kind));
        // The execution that clears a revert is no turn's.
        if let Some(waits) = self.lock().clearing.get_mut(native) {
            if ended {
                if let Some(waits) = waits.take() {
                    let _ = waits.send(());
                }
                return;
            }
            if started {
                return;
            }
        }
        if let Some(thread) = self.lock().threads.get_mut(native) {
            if started {
                thread.starts += 1;
                // Executions are serial: a second start proves that the one
                // given up lost its end.
                if thread.unsettled {
                    thread.unsettled = !thread.unsettled_started;
                    thread.unsettled_started = true;
                }
                thread.busy = true;
                if let Some(waits) = thread.command_start.take() {
                    let _ = waits.send(());
                }
            } else if ended {
                thread.busy = false;
            }
        }
        if kind == "session.created" {
            self.update(|state, _| state.session_created(data));
            return;
        }
        let held = self.lock().hold(native, event, ended);
        if !held {
            self.route(event, false).await;
        }
        if ended || started || kind.starts_with("session.inbox.") {
            self.update(|state, out| state.sync_roster(out, native));
        }
    }

    /// What an event means to the threads. `held`: it is one that a wake kept
    /// (`route`).
    async fn route(self: &Arc<Self>, event: &Value, held: bool) {
        let kind = event["type"].as_str().unwrap_or_default();
        let data = &event["data"];
        let Some(native) = session_of(event) else {
            return;
        };
        if execution_ended(kind)
            && !held
            && let Some(thread) = self.lock().threads.get_mut(native)
            && std::mem::take(&mut thread.unsettled)
        {
            return;
        }
        if kind == "session.inbox.enqueued"
            && let Some(thread) = self.lock().threads.get_mut(native)
            && let (None, Some(child)) = (&thread.turn, &mut thread.child)
            && child.queued.is_none()
        {
            child.queued = data["inboxID"].as_str().map(str::to_owned);
        }
        match kind {
            "permission.asked" => self.permission_asked(native, data),
            "form.created" => self.form_created(native, &data["form"]),
            "permission.replied" | "form.replied" | "form.cancelled" => {
                self.update(|state, out| state.answered(out, kind, data));
            }
            "rpc.opencode.goal.changed" => {
                self.goal_changed(native, &data["goal"]);
            }
            STARTED if self.lock().is_idle(native) => self.started(native),
            "session.inbox.enqueued" if data["item"]["type"] == "synthetic" => {
                if let Some(inbox) = data["inboxID"].as_str() {
                    self.reported(native, inbox, &data["item"]["payload"]).await;
                }
            }
            _ if kind.starts_with("session.inbox.") => {
                self.update(|state, out| state.inbox_changed(out, native, kind, data, held));
            }
            // One that leaves a shell running has said what it does.
            "session.tool.success" if self.shell_launched(native, data).await => {}
            _ => self.hear(native, kind, data, event["created"].as_i64().unwrap_or(0)),
        }
    }

    /// An execution of a session that has no turn began: a subagent's is its
    /// turn, any other is one nobody asked for.
    fn started(self: &Arc<Self>, native: &str) {
        let uuid = self.instance.host.env.uuids.v4();
        let offer = self.update(|state, out| {
            let (reports, stopped) = state.take_reports(native);
            if stopped {
                let thread = state.threads.get_mut(native);
                if let Some(child) = thread.and_then(|it| it.child.as_mut()) {
                    child.queued = None;
                }
                return Err(());
            }
            let child = state
                .threads
                .get(native)
                .is_some_and(|it| it.child.is_some());
            if child {
                self.start_child_turn(state, out, native);
                return Ok(None);
            }
            Ok(state.wake(native, reports, &uuid))
        });
        match offer {
            Ok(Some(offer)) => self.offer(offer),
            Ok(None) => {}
            // It would only read of what was stopped.
            Err(()) => {
                let (shared, native) = (Arc::clone(self), native.to_owned());
                tokio::spawn(async move { shared.interrupt_session(&native).await });
            }
        }
    }

    /// An event of a session's running turn.
    fn hear(self: &Arc<Self>, native: &str, kind: &str, data: &Value, created: i64) {
        let ended = execution_ended(kind);
        let mut doubted = false;
        let unruled = self.update(|state, out| {
            if kind == "session.model.selected"
                && data["model"].is_object()
                && let Some(thread) = state.threads.get_mut(native)
            {
                thread.model = Some(data["model"].clone());
            }
            if matches!(kind, "session.model.selected" | "session.step.started") {
                self.report_model(state, out, native, &data["model"]);
            }
            let turn = state.threads.get_mut(native)?.turn.as_mut()?;
            if kind == STARTED {
                turn.held_end = None;
            }
            if turn.awaiting_start {
                turn.awaiting_start = kind != STARTED;
                return None;
            }
            // An execution OpenCode began by itself can end before the prompt
            // has gone: the turn still has to send it.
            if turn.unsent && ended {
                return None;
            }
            if kind == "session.tool.success" {
                if state.image_launched(out, native, data) {
                    return None;
                }
                let turn = state.threads.get(native)?.turn.as_ref()?;
                let called = turn.called(data["id"].as_str()?);
                if called.is_some_and(|it| it.name == "execute") {
                    state.script_launched(out, native, &data["metadata"]);
                }
            }
            let turn = state.threads.get_mut(native)?.turn.as_mut()?;
            if let Some(end) = turn.event(out, kind, data, created) {
                doubted = state.end_execution(out, native, end);
            } else if kind == "session.compaction.ended" {
                let used = state.threads.get(native).is_some_and(|it| {
                    serde_json::to_value(&it.record)
                        .is_ok_and(|record| !record["contextUsage"].is_null())
                });
                if used {
                    let patch = json!({ "contextUsage": null, "updatedAt": out.now });
                    state.thread(out, native, patch);
                }
            } else if kind.starts_with("session.tool.") {
                return state.subagent_event(out, native, kind, data);
            }
            None
        });
        if doubted {
            self.refresh_goal(native);
        }
        // A session that was not announced keeps what rules it has.
        if let Some(child) = unruled {
            let shared = Arc::clone(self);
            tokio::spawn(async move {
                let policy = {
                    let state = shared.lock();
                    state.threads.get(&child).map(|it| it.policy.clone())
                };
                let Some(policy) = policy else {
                    return;
                };
                let write = shared.write_rules(&child, &policy);
                let written = timeout(&*shared.instance.host.env.clock, CONFIRM, write).await;
                if !matches!(written, Some(Ok(()))) {
                    tracing::warn!("could not write the rules of an OpenCode subagent");
                }
            });
        }
    }

    /// The tokens a model of a folder takes, if its list has been read.
    fn listed_window(&self, directory: &str, slug: &str) -> Option<i64> {
        self.models.listed(directory, slug)?.window
    }

    /// The model OpenCode says the session uses, on its thread.
    fn report_model(&self, state: &mut State, out: &mut Out, native: &str, model: &Value) {
        let Some(thread) = state.threads.get(native) else {
            return;
        };
        let reported = with_model(
            self.driver(),
            &self.instance.id,
            thread.record.clone(),
            Some(model),
        );
        if reported == thread.record {
            return;
        }
        let value = serde_json::to_value(&reported).unwrap_or_default();
        let patch = json!({ "nativeMetadata": value["nativeMetadata"], "updatedAt": out.now });
        state.thread(out, native, patch);
    }

    fn show(
        &self,
        state: &mut State,
        out: &mut Out,
        session: &str,
        native: Native,
        asked: Vec<Value>,
    ) {
        if state
            .pending
            .values()
            .any(|it| it.native.id() == native.id())
        {
            return;
        }
        // A subagent's question is the thread's at the top; the call it names
        // is its own.
        let tool = match &native {
            Native::Permission {
                source: Some(source),
                ..
            } => state
                .threads
                .get(session)
                .and_then(|it| it.turn.as_ref())
                .and_then(|turn| turn.tool_name(source))
                .map(str::to_owned),
            _ => None,
        };
        let Some(turn) = state.place_for(session) else {
            return;
        };
        let uuid = self.instance.host.env.uuids.v4();
        let shown = Pending::show(
            &turn,
            out,
            session,
            &self.session_id,
            native,
            asked,
            &uuid,
            tool.as_deref(),
        );
        if let Some(pending) = shown {
            state
                .pending
                .insert(pending.id.as_str().to_owned(), pending);
            state.status(out, "waiting", None);
        }
    }

    fn permission_asked(self: &Arc<Self>, session: &str, data: &Value) {
        let strings = |value: &Value| -> Vec<String> {
            let all = value.as_array().into_iter().flatten();
            all.filter_map(|it| it.as_str().map(str::to_owned))
                .collect()
        };
        let (Some(id), Some(action)) = (data["id"].as_str(), data["action"].as_str()) else {
            return;
        };
        let asked = Asked::Permission(id.to_owned());
        if !self.takes_questions(session, asked) {
            return;
        }
        let native = Native::Permission {
            id: id.to_owned(),
            source: data["source"]["id"].as_str().map(str::to_owned),
            action: action.to_owned(),
            resources: strings(&data["resources"]),
            save: strings(&data["save"]),
        };
        self.update(|state, out| self.show(state, out, session, native, Vec::new()));
    }

    /// `onAsked`: whether what the session asks belongs to the running turn.
    /// What an execution talia gave up asks is refused: OpenCode would wait for
    /// ever, and the next turn must not be asked about it.
    fn takes_questions(self: &Arc<Self>, session: &str, asked: Asked) -> bool {
        let stray = self.lock().strays.contains_key(session);
        if !stray {
            let state = self.lock();
            let known = state.threads.contains_key(session) || state.owners.contains_key(session);
            let Some(thread) = known
                .then(|| state.threads.get(state.root_of(session)))
                .flatten()
            else {
                return false;
            };
            let waits = thread.turn.as_ref().filter(|it| it.awaiting_start);
            let place = state.place_for(session);
            if let Some(place) = place
                && waits.is_none_or(|it| it.id != place.id)
            {
                return true;
            }
            if !thread.unsettled && waits.is_none() {
                return false;
            }
        }
        let shared = Arc::clone(self);
        let session = session.to_owned();
        tokio::spawn(async move { shared.refuse(&session, &asked).await });
        false
    }

    /// `stopStaleRequest`
    async fn refuse(&self, session: &str, asked: &Asked) {
        let session = encoded(session);
        let (method, path, body) = match asked {
            Asked::Permission(id) => (
                Method::POST,
                format!("/api/session/{session}/permission/{}/reply", encoded(id)),
                Some(json!({ "decision": "reject" })),
            ),
            Asked::Form(id) => (
                Method::DELETE,
                format!("/api/session/{session}/form/{}", encoded(id)),
                None,
            ),
        };
        let refuse = self.call(method, &path, body);
        let refused = timeout(&*self.instance.host.env.clock, CONFIRM, refuse).await;
        if !matches!(&refused, Some(Ok(_))) && !matches!(&refused, Some(Err(e)) if gone(e)) {
            tracing::warn!("could not refuse what OpenCode asked");
        }
    }

    fn form_created(self: &Arc<Self>, session: &str, form: &Value) {
        let Some(id) = form["id"].as_str() else {
            return;
        };
        if !self.takes_questions(session, Asked::Form(id.to_owned())) {
            return;
        }
        match rules::form_questions(form) {
            Ok(questions) => {
                let native = Native::Form {
                    id: id.to_owned(),
                    form: form.clone(),
                };
                self.update(|state, out| self.show(state, out, session, native, questions));
            }
            // A form that cannot be shown is declined, and its turn says so.
            Err(unsupported) => {
                tracing::warn!(%unsupported, "declined an OpenCode form");
                let shared = Arc::clone(self);
                let path = format!("/api/session/{}/form/{}", encoded(session), encoded(id));
                let session = session.to_owned();
                tokio::spawn(async move {
                    let cancel = shared.call(Method::DELETE, &path, None);
                    let cancelled =
                        timeout(&*shared.instance.host.env.clock, CONFIRM, cancel).await;
                    let message = if matches!(cancelled, Some(Ok(_))) {
                        format!(
                            "OpenCode asked for {unsupported}, which T3 Code can't show. The question was declined."
                        )
                    } else {
                        UNANSWERED.to_owned()
                    };
                    shared.update(|state, out| {
                        // Cancelling stops the session, whose end is still to come.
                        state.mark_unsettled(&session);
                        let end = End::failed(&message, FailureClass::ProviderError);
                        state.finish(out, &session, end);
                    });
                });
            }
        }
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Failure> {
        self.api().send(method, path, body.as_ref()).await
    }

    fn native_id(&self, thread: &ProviderThread) -> Result<String, AdapterError> {
        let value = serde_json::to_value(thread).unwrap_or_default();
        let id = value["nativeThreadRef"]["nativeId"].as_str();
        id.map(str::to_owned)
            .ok_or_else(|| self.protocol("The provider thread has no OpenCode session"))
    }

    /// The models of a folder, read once it lists any.
    async fn model(&self, directory: &str, slug: &str) -> Option<Model> {
        let clock = &*self.instance.host.env.clock;
        let api = self.api();
        self.models.model(&api, clock, directory, slug).await
    }

    /// `model.updated`: what was read may be the older list.
    fn models_changed(self: &Arc<Self>, directory: Option<&str>) {
        for directory in self.models.changed(directory) {
            let shared = Arc::clone(self);
            tokio::spawn(async move {
                let clock = &*shared.instance.host.env.clock;
                let api = shared.api();
                shared.models.refresh(&api, clock, &directory).await;
                // A turn that runs reports what its model takes by the newer list.
                shared.update(|state, _| {
                    for thread in state.threads.values_mut() {
                        if let Some(turn) = &mut thread.turn
                            && models::same_folder(&thread.directory, &directory)
                            && let Some(listed) = shared.models.listed(&directory, &turn.model)
                        {
                            turn.window = listed.window;
                        }
                    }
                });
            });
        }
    }

    /// The folder of the attachments, where it may be read without a question:
    /// not on a server somebody else runs, which may not share it, and not
    /// where nothing would ask before a file in it is changed.
    async fn readable(&self) -> Option<&std::path::Path> {
        if self.external {
            return None;
        }
        let api = self.api();
        let read = api.list("/api/permission/saved", None);
        let read = timeout(&*self.instance.host.env.clock, INVENTORY, read).await;
        let saved = read.and_then(Result::ok)?;
        (!rules::saved_for_changes(&saved)).then_some(&*self.instance.host.attachments_dir)
    }

    /// The rules of a thread's session under `policy` (`rulesFor`).
    async fn rules(
        &self,
        directory: &str,
        agent: &str,
        grants: &[Value],
        policy: &RuntimePolicy,
        app_thread: &str,
        registered: &[(String, String)],
    ) -> Vec<Value> {
        let plan = policy.interaction_mode == ProviderInteractionMode::Plan;
        let paths = if policy.runtime_mode == RuntimeMode::FullAccess && !plan {
            Vec::new()
        } else {
            let api = self.api();
            let read = api.list("/api/agent", Some(directory));
            let read = timeout(&*self.instance.host.env.clock, INVENTORY, read).await;
            let agents = read.and_then(Result::ok).unwrap_or_default();
            let wanted: &[&str] = if plan { &[agent, "plan"] } else { &[agent] };
            rules::agent_paths(&agents, wanted)
        };
        let server = rules::mcp_server_name(app_thread);
        let tools = ThreadId::try_from(app_thread.to_owned())
            .ok()
            .and_then(|thread| self.instance.host.mcp.read(&thread));
        let tools = tools.as_ref().map(|it| &it.tools);
        let servers = tools.map_or(&[][..], |it| &it.servers);
        let user = user_tools::registered_names(app_thread, servers);
        let stale: Vec<String> = registered
            .iter()
            .map(|(name, _)| name.clone())
            .filter(|name| !user.contains(name))
            .collect();
        let disabled = tools.map_or(&[][..], |it| &it.disabled_skills);
        let attachments = if policy.runtime_mode == RuntimeMode::FullAccess {
            None
        } else {
            self.readable().await
        };
        rules::session_rules(
            policy,
            attachments,
            &paths,
            grants,
            &server,
            &user,
            &stale,
            disabled,
        )
    }

    /// `writeRules`
    async fn write_rules(&self, native: &str, policy: &RuntimePolicy) -> Result<(), Failure> {
        let Some((directory, agent, grants, written, app_thread, registered)) = ({
            let state = self.lock();
            let root = state.threads.get(state.root_of(native));
            let app = root.map(|it| serde_json::to_value(&it.record).unwrap_or_default());
            let app = app.unwrap_or_default();
            let registered = root.map(|it| it.user_mcp.clone()).unwrap_or_default();
            state.threads.get(native).map(|thread| {
                (
                    thread.directory.clone(),
                    thread.agent.clone(),
                    thread.grants.clone(),
                    thread.rules.clone(),
                    app["appThreadId"].as_str().unwrap_or_default().to_owned(),
                    registered.clone(),
                )
            })
        }) else {
            return Ok(());
        };
        let rules = self
            .rules(
                &directory,
                &agent,
                &grants,
                policy,
                &app_thread,
                &registered,
            )
            .await;
        if written.as_ref() != Some(&rules) {
            let path = format!("/api/session/{}", encoded(native));
            let body = json!({ "permissions": rules });
            self.call(Method::PATCH, &path, Some(body)).await?;
        }
        if let Some(thread) = self.lock().threads.get_mut(native) {
            thread.rules = Some(rules);
            thread.policy = policy.clone();
        }
        Ok(())
    }

    /// A subagent that still runs gets the rules of the turn that begins: the
    /// mode may be tighter than the one it was made under. Best effort, as it
    /// outlives the turn.
    async fn write_subagent_rules(&self, root: &str, policy: &RuntimePolicy) {
        let running: Vec<String> = {
            let state = self.lock();
            let below = state.threads.iter().filter(|(_, thread)| {
                thread.busy && thread.child.as_ref().is_some_and(|it| it.root == root)
            });
            below.map(|(native, _)| native.clone()).collect()
        };
        for native in running {
            let write = self.write_rules(&native, policy);
            let written = timeout(&*self.instance.host.env.clock, CONFIRM, write).await;
            if !matches!(written, Some(Ok(()))) {
                tracing::warn!("could not write the rules of an OpenCode subagent");
            }
        }
    }

    /// Takes the session `info` describes as a thread of this process
    /// (`register`).
    fn register(
        &self,
        record: ProviderThread,
        info: &Value,
        directory: &str,
        policy: &RuntimePolicy,
    ) -> Result<ProviderThread, AdapterError> {
        let native = info["id"]
            .as_str()
            .ok_or_else(|| self.protocol("OpenCode named no session"))?;
        let model = info["model"].is_object().then(|| info["model"].clone());
        let record = with_model(self.driver(), &self.instance.id, record, model.as_ref());
        let mut state = self.lock();
        // A rewind that failed in a session of talia's that is gone: the next
        // prompt would commit it. Upstream forgets it with its process.
        if info["revert"].is_object() {
            state.staged.insert(native.to_owned());
        }
        let thread = state
            .threads
            .entry(native.to_owned())
            .or_insert_with(|| Thread::new(record.clone(), directory.to_owned(), policy.clone()));
        thread.record = record.clone();
        thread.model = model;
        directory.clone_into(&mut thread.directory);
        if let Some(agent) = info["agent"].as_str() {
            agent.clone_into(&mut thread.agent);
        }
        thread.rules = info["permissions"].as_array().cloned();
        Ok(record)
    }

    async fn ensure(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        let failed = |detail: String| AdapterError::EnsureThread {
            driver: self.driver().clone(),
            thread: input.thread_id.clone(),
            cause: cause(Refused(detail)),
        };
        if let Some(existing) = &input.existing
            && self.native_id(existing).is_ok()
        {
            return self
                .resume(ResumeThread {
                    provider_thread: existing.clone(),
                    thread_id: Some(input.thread_id.clone()),
                    model_selection: Some(input.model_selection.clone()),
                    runtime_policy: Some(input.runtime_policy.clone()),
                    imported_native_session: false,
                    restart_continuation_run: None,
                })
                .await;
        }
        let policy = &input.runtime_policy;
        let directory = policy.cwd.clone().unwrap_or_else(|| self.cwd.clone());
        let slug = input.model_selection.model.to_string();
        let listed = self.model(&directory, &slug).await;
        let variants = listed.as_ref().map(|it| it.variants.as_slice());
        let model = rules::model_ref(&input.model_selection, variants)
            .ok_or_else(|| failed(malformed(&slug)))?;
        let permissions = self
            .rules(
                &directory,
                "build",
                &[],
                policy,
                input.thread_id.as_str(),
                &[],
            )
            .await;
        // A session created with a title is never titled by OpenCode itself.
        let body = json!({
            "location": { "directory": directory },
            "model": model,
            "permissions": permissions,
        });
        let created = self.call(Method::POST, "/api/session", Some(body)).await;
        let created = created.map_err(|error| failed(error.to_string()))?;
        let info = created.get("data").unwrap_or(&created);
        let native = info["id"]
            .as_str()
            .ok_or_else(|| failed("OpenCode named no session".to_owned()))?;
        let now = self.instance.host.env.now();
        let mut fields = match &input.existing {
            Some(existing) => match serde_json::to_value(existing) {
                Ok(Value::Object(fields)) => fields,
                _ => Map::new(),
            },
            None => {
                let value = json!({
                    "id": derive::provider_thread(self.driver(), None, native),
                    "driver": self.driver(),
                    "providerInstanceId": self.instance.id,
                    "appThreadId": input.thread_id,
                    "ownerNodeId": null,
                    "firstRunOrdinal": null,
                    "lastRunOrdinal": null,
                    "handoffIds": [],
                    "forkedFrom": null,
                    "createdAt": now,
                });
                value.as_object().cloned().unwrap_or_default()
            }
        };
        let rest = json!({
            "providerSessionId": self.session_id,
            "nativeThreadRef": {"driver": self.driver(), "nativeId": native, "strength": "strong"},
            "nativeConversationHeadRef": null,
            "status": "idle",
            "updatedAt": now,
        });
        if let Value::Object(rest) = rest {
            fields.extend(rest);
        }
        let record = record(self.driver(), Value::Object(fields))?;
        let mut info = info.clone();
        info["permissions"] = Value::Array(permissions);
        self.register(record, &info, &directory, policy)
    }

    async fn resume(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let failed = |detail: String| AdapterError::ResumeThread {
            driver: self.driver().clone(),
            session: self.session_id.clone(),
            thread: input.provider_thread.id.clone(),
            cause: cause(Refused(detail)),
        };
        let native = self.native_id(&input.provider_thread)?;
        let path = format!("/api/session/{}", encoded(&native));
        let read = self.call(Method::GET, &path, None).await;
        let read = read.map_err(|error| failed(error.to_string()))?;
        let info = read.get("data").unwrap_or(&read);
        let loaded = self.lock().threads.get(&native).map(|it| it.policy.clone());
        let policy = input
            .runtime_policy
            .clone()
            .or(loaded)
            .unwrap_or_else(|| self.policy.clone());
        let there = info["location"]["directory"].as_str();
        let wanted = input.runtime_policy.as_ref().and_then(|it| it.cwd.clone());
        let directory = wanted
            .or_else(|| there.map(str::to_owned))
            .unwrap_or_else(|| self.cwd.clone());
        if let Some(selection) = &input.model_selection {
            // Read now, so that the turn has the model's window.
            self.model(&directory, selection.model.as_ref()).await;
        }
        let patch = json!({
            "providerSessionId": self.session_id,
            "status": "idle",
            "updatedAt": self.instance.host.env.now(),
        });
        let mut record = patched(self.driver(), &input.provider_thread, patch)
            .unwrap_or_else(|| input.provider_thread.clone());
        let kept = |it: &Thread| it.record.pending_background_tasks.clone();
        let listed = self.lock().threads.get(&native).map(kept);
        let known = listed.is_some();
        // The copy was read from the store, maybe before the message of this
        // turn took a mark off.
        if let Some(listed) = listed {
            record.pending_background_tasks = listed;
        }
        let record = self.register(record, info, &directory, &policy)?;
        if !known {
            self.stop_leftovers(&native).await;
            self.find_stranded(&native).await;
            self.recover(&native).await;
        }
        let unread = {
            let state = self.lock();
            let thread = state.threads.get(&native);
            thread.is_some_and(|it| it.unread_scripts.is_some())
        };
        if unread {
            self.recover_scripts(&native).await;
        }
        let asked = |error: Failure| failed(error.to_string());
        self.write_rules(&native, &policy).await.map_err(asked)?;
        let moved = input
            .runtime_policy
            .as_ref()
            .and_then(|it| it.cwd.as_deref());
        if let Some(cwd) = moved
            && there.is_some_and(|there| there != cwd)
        {
            let path = format!("/api/session/{}/move", encoded(&native));
            let body = json!({ "directory": cwd });
            self.call(Method::POST, &path, Some(body))
                .await
                .map_err(asked)?;
        }
        // What was found running is said before the run that starts next.
        self.handed_on().await;
        let loaded = self.lock().threads.get(&native).map(|it| it.record.clone());
        Ok(loaded.unwrap_or(record))
    }

    /// What OpenCode keeps of a session that talia has to read when it loads
    /// it: its goal, and whether it runs something beside its turns.
    async fn recover(&self, native: &str) {
        let probed = self.instance.probed_version().unwrap_or_default();
        if version::native_goals(&probed) {
            self.read_goal(native).await;
        }
        // After the goal, whose event no run hears yet.
        self.recover_shells(native).await;
        if version::precomputes(&probed) {
            let mut state = self.lock();
            let beside = state.has_background(native);
            if let Some(thread) = state.threads.get_mut(native) {
                if !beside {
                    thread.session_scoped = true;
                }
                thread.unread_scripts = Some(HashSet::new());
            }
        }
    }

    /// T3 no longer shows what was asked before it loaded the thread, so it is
    /// refused: OpenCode would wait for ever (`stopLeftoverRequests`).
    async fn stop_leftovers(&self, native: &str) {
        let session = encoded(native);
        let clock = &*self.instance.host.env.clock;
        let list = |kind: &str| format!("/api/session/{session}/{kind}");
        let (permissions, forms) = (list("permission"), list("form"));
        let api = self.api();
        let read = async { tokio::join!(api.list(&permissions, None), api.list(&forms, None)) };
        let Some((permissions_of, forms_of)) = timeout(clock, INVENTORY, read).await else {
            return;
        };
        let permissions_of = permissions_of.unwrap_or_default();
        let forms_of = forms_of.unwrap_or_default();
        if permissions_of.is_empty() && forms_of.is_empty() {
            return;
        }
        // Refusing them ends what asked, whose end is no new turn's.
        self.lock().mark_unsettled(native);
        for request in permissions_of {
            if let Some(id) = request["id"].as_str() {
                self.refuse(native, &Asked::Permission(id.to_owned())).await;
            }
        }
        for form in forms_of {
            if let Some(id) = form["id"].as_str() {
                self.refuse(native, &Asked::Form(id.to_owned())).await;
            }
        }
    }

    /// T3's own tools and what OpenCode is told of them (`prepareTurn`).
    async fn prepare(
        &self,
        native: &str,
        input: &StartTurn,
        variant: Option<&str>,
    ) -> Result<(), Failure> {
        let mcp = self.instance.host.mcp.read(&input.thread_id);
        let (directory, held) = {
            let state = self.lock();
            let thread = state.threads.get(native);
            (
                thread.map_or_else(|| self.cwd.clone(), |it| it.directory.clone()),
                thread.and_then(|it| it.mcp.clone()),
            )
        };
        let name = rules::mcp_server_name(input.thread_id.as_str());
        // A server somebody else runs may not reach T3's endpoint.
        let wanted = mcp.as_deref().filter(|_| !self.external).map(|session| {
            (
                name.clone(),
                directory.clone(),
                session.authorization.reveal().to_string(),
            )
        });
        if let Some(old) = &held
            && wanted.as_ref() != Some(old)
        {
            self.remove_mcp(&old.0, &old.1).await;
        }
        let mut available = false;
        if let (Some((name, directory, credential)), Some(session)) = (&wanted, mcp.as_deref()) {
            let path = format!(
                "/api/experimental/mcp/{}?location%5Bdirectory%5D={}",
                encoded(name),
                encoded(directory)
            );
            let body = json!({ "config": {
                "type": "remote",
                "url": session.endpoint,
                "headers": { "Authorization": credential },
                "oauth": false,
            }});
            let add = self.call(Method::PUT, &path, Some(body));
            let added = timeout(&*self.instance.host.env.clock, INVENTORY, add).await;
            available = matches!(added, Some(Ok(_)));
            if !available {
                tracing::warn!("could not add T3 Code's MCP server to OpenCode");
            }
            let probed = self.instance.probed_version().unwrap_or_default();
            if available && held != wanted && version::slow_tools(&probed) {
                self.instance.host.env.clock.sleep(TOOLS_SETTLE).await;
            }
        }
        if let Some(thread) = self.lock().threads.get_mut(native) {
            // One that could not be added again is still to be removed.
            thread.mcp = match available {
                true => wanted.clone(),
                false => held.filter(|held| wanted.as_ref() == Some(held)),
            };
        }
        let servers = mcp.as_deref().map_or(&[][..], |it| &it.tools.servers);
        let app_thread = input.thread_id.as_str();
        self.prepare_user_mcp(native, app_thread, &directory, servers)
            .await;
        let feedback = input
            .agent_feedback
            .clone()
            .unwrap_or_else(|| "off".to_owned());
        let model = input.model_selection.model.to_string();
        let runtime = runtime_instructions(Harness {
            name: "OpenCode",
            model: &model,
            effort: variant,
            feedback: if available { &feedback } else { "off" },
            linking: true,
            policy: Some(&input.runtime_policy),
        });
        let orchestration = mcp.as_deref().filter(|_| available).map(|session| {
            let has = |capability| session.capabilities.contains(&capability);
            crate::prompt::orchestration(
                has(talia_provider::McpCapability::Device),
                has(talia_provider::McpCapability::Preview),
                &session.missing_tools,
            )
        });
        // Without talia's tools there is still a person to ask.
        let orchestration = orchestration.or_else(|| Some(talia_agent_names::ASK_ANY.to_owned()));
        let wait = available.then(|| {
            let words = format!(
                "{BACKGROUND_WAIT} {}",
                talia_provider::USER_ACTION_INSTRUCTIONS
            );
            talia_agent_names::text(&words).into_owned()
        });
        let instructions = [Some(runtime), orchestration, wait]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let written = {
            let state = self.lock();
            let thread = state.threads.get(native);
            thread.and_then(|it| it.instructions.clone())
        };
        if written.as_deref() != Some(&instructions) {
            let path = format!(
                "/api/experimental/session/{}/instructions/entries/{INSTRUCTIONS_KEY}",
                encoded(native)
            );
            let body = json!({ "value": instructions });
            self.call(Method::PUT, &path, Some(body)).await?;
            if let Some(thread) = self.lock().threads.get_mut(native) {
                thread.instructions = Some(instructions);
            }
        }
        Ok(())
    }

    async fn start(self: &Arc<Self>, input: &StartTurn) -> Result<(), AdapterError> {
        let failed = |detail: String| AdapterError::TurnStart {
            driver: self.driver().clone(),
            thread: input.thread_id.clone(),
            provider_thread: input.provider_thread.id.clone(),
            run: input.run_id.clone(),
            refused_before_prompt: false,
            cause: cause(Refused(detail)),
        };
        let asked = |error: Failure| failed(error.to_string());
        // Before the session's gate, so that undo and fork do not wait too.
        self.heard_again().await?;
        let native = self.native_id(&input.provider_thread)?;
        let gate = self.gate(&native);
        let one = gate.lock().await;
        self.end_orphan(&native, input).await;
        let (directory, agent, current, unsettled) = {
            let state = self.lock();
            let Some(thread) = state.threads.get(&native) else {
                return Err(self.protocol(format!("OpenCode session {native} is not registered")));
            };
            if thread.turn.is_some() {
                return Err(AdapterError::Protocol {
                    driver: self.driver().clone(),
                    detail: format!("OpenCode session {native} already has an active turn"),
                    reason: Some("previous_turn_active"),
                    payload: None,
                    cause: None,
                });
            }
            (
                thread.directory.clone(),
                thread.agent.clone(),
                thread.model.clone(),
                thread.unsettled,
            )
        };
        if wakes::is_continuation(input) {
            return self.run_wake(&native, input, &directory).await;
        }
        if unsettled && self.still_running(&native).await.map_err(asked)? {
            let path = format!("/api/session/{}/interrupt", encoded(&native));
            let stop = self.call(Method::POST, &path, None);
            let _ = timeout(&*self.instance.host.env.clock, CONFIRM, stop).await;
            self.begin(&native, input, None, unsettled)?;
            self.update(|state, out| {
                let end = End::failed(STILL_STOPPING, FailureClass::ProviderError);
                state.finish(out, &native, end);
            });
            return Ok(());
        }
        let session = format!("/api/session/{}", encoded(&native));
        let slug = input.model_selection.model.to_string();
        let listed = self.model(&directory, &slug).await;
        let window = listed.as_ref().and_then(|it| it.window);
        let variants = listed.as_ref().map(|it| it.variants.as_slice());
        let Some(model) = rules::model_ref(&input.model_selection, variants) else {
            let message = malformed(&slug);
            self.begin(&native, input, window, unsettled)?;
            self.update(|state, out| {
                let end = End::failed(&message, FailureClass::ValidationError);
                state.finish(out, &native, end);
            });
            return Ok(());
        };
        // The plan agent keeps its own path rules, so it is switched to first.
        let wanted = match input.runtime_policy.interaction_mode {
            ProviderInteractionMode::Plan => "plan",
            _ => "build",
        };
        if wanted != agent {
            let body = json!({ "agent": wanted });
            let path = format!("{session}/agent");
            self.call(Method::POST, &path, Some(body))
                .await
                .map_err(asked)?;
            if let Some(thread) = self.lock().threads.get_mut(&native) {
                wanted.clone_into(&mut thread.agent);
            }
        }
        self.write_rules(&native, &input.runtime_policy)
            .await
            .map_err(asked)?;
        self.write_title(&session, input).await;
        self.write_subagent_rules(&native, &input.runtime_policy)
            .await;
        if !current
            .as_ref()
            .is_some_and(|current| rules::same_model(&model, current))
        {
            let path = format!("{session}/model");
            let body = json!({ "model": model });
            self.call(Method::POST, &path, Some(body))
                .await
                .map_err(asked)?;
            if let Some(thread) = self.lock().threads.get_mut(&native) {
                thread.model = Some(model.clone());
            }
        }
        // What was not read would run first.
        self.cancel_stranded(&native).await;
        // A rewind that failed would be committed by this prompt.
        let staged = self.lock().staged.contains(&native);
        if staged {
            self.clear_revert(&native).await.map_err(asked)?;
        }
        self.prepare(&native, input, model["variant"].as_str())
            .await
            .map_err(asked)?;
        let turn = {
            let _one = self.order.lock().await;
            let turn = self.begin(&native, input, window, unsettled)?;
            self.take_running_wake(&native).await;
            turn
        };
        // The prompt is sent with nothing held: a request that hangs must not
        // hold up the other threads, or the turn that ends this one.
        drop(one);
        let Err(error) = self.submit(&native, &turn, input, &directory).await else {
            return Ok(());
        };
        let tag = match &error {
            Failure::Refused { body, .. } => body["_tag"].as_str(),
            Failure::Unauthorized => Some("UnauthorizedError"),
            _ => None,
        };
        // Deleted by somebody else: it is forgotten, and the engine gives the
        // next turn a new session.
        if tag == Some("SessionNotFoundError") {
            tracing::warn!(session = %native, "the OpenCode session no longer exists");
            self.update(|state, out| {
                if state.runs(&native, &turn) {
                    let end = End::failed(GONE, FailureClass::ProviderError);
                    state.finish_as(out, &native, end, Disposition::Broken);
                    state.threads.shift_remove(&native);
                }
            });
            return Ok(());
        }
        let refused = tag.is_some_and(|tag| CLEAR_REJECTIONS.contains(&tag));
        let message = error.to_string();
        self.update(|state, out| {
            if !state.runs(&native, &turn) {
                return;
            }
            // It may have been taken: what it then ends is not the next turn.
            if !refused {
                state.mark_unsettled(&native);
            }
            let end = End::failed(&message, FailureClass::ProviderError);
            state.finish(out, &native, end);
        });
        Err(failed(message))
    }

    /// Whether OpenCode says the session runs something.
    async fn still_running(&self, native: &str) -> Result<bool, Failure> {
        let api = self.api();
        let read = api.get("/api/session/active");
        let read = timeout(&*self.instance.host.env.clock, ACTIVE_CHECK, read).await;
        let read = read.ok_or(Failure::Slow)??;
        let running = read["data"].get(native).is_some();
        if !running && let Some(thread) = self.lock().threads.get_mut(native) {
            thread.unsettled = false;
        }
        Ok(running)
    }

    /// Stops a turn of an earlier run that is still open here: a Stop can end a
    /// run before the server has read that its turn began, and the runs of a
    /// thread follow each other, so nobody waits for that turn. Upstream refuses
    /// the new turn then; here the thread goes on.
    async fn end_orphan(&self, native: &str, input: &StartTurn) {
        let of_another_run = |state: &State| {
            let turn = state.threads.get(native)?.turn.as_ref()?;
            let attempt = turn.record.get("runAttemptId").and_then(Value::as_str);
            (turn.thread == input.thread_id && attempt != Some(input.attempt_id.as_str()))
                .then(|| turn.id.clone())
        };
        let Some(id) = of_another_run(&self.lock()) else {
            return;
        };
        tracing::warn!(turn = %id, "OpenCode still had the turn of an earlier run; it is stopped");
        let path = format!("/api/session/{}/interrupt", encoded(native));
        let stop = self.call(Method::POST, &path, None);
        let _ = timeout(&*self.instance.host.env.clock, CONFIRM, stop).await;
        self.update(|state, out| {
            if of_another_run(state).as_ref() == Some(&id) {
                state.mark_unsettled(native);
                state.finish(out, native, End::Interrupted);
            }
        });
    }

    /// A root thread's generated title is left to OpenCode, which titles the
    /// session itself.
    async fn write_title(&self, session: &str, input: &StartTurn) {
        let app = serde_json::to_value(&input.app_thread).unwrap_or_default();
        let renamed = app["titleRenamed"] == true;
        if !renamed && app["lineage"]["parentThreadId"].is_null() {
            return;
        }
        let title = js::trim(app["title"].as_str().unwrap_or_default()).to_owned();
        if title.is_empty() {
            return;
        }
        let write = self.call(Method::PATCH, session, Some(json!({ "title": title })));
        let _ = timeout(&*self.instance.host.env.clock, CONFIRM, write).await;
    }

    /// `beginTurn`
    fn begin(
        &self,
        native: &str,
        input: &StartTurn,
        window: Option<i64>,
        awaiting_start: bool,
    ) -> Result<ProviderTurnId, AdapterError> {
        let attempt = format!("{native}:attempt:{}", input.attempt_id);
        let id = derive::provider_turn(self.driver(), &attempt);
        let plan = talia_prims::ids::plan(
            self.driver().as_str(),
            input.thread_id.as_str(),
            Some(input.run_id.as_str()),
            &self.instance.host.env.uuids.v4(),
        );
        let unheard = self.update(|state, out| {
            if state.stream_failure.is_some() {
                return state.stream_failure;
            }
            let started = out.now;
            let woken = wakes::is_continuation(input);
            let asked = if woken {
                wakes::wake_id(native, input)
            } else {
                prompt_id(native, input)
            };
            let record = json!({
                "id": id,
                "providerThreadId": input.provider_thread.id,
                "nodeId": input.root_node_id,
                "runAttemptId": input.attempt_id,
                "nativeTurnRef": out.native_ref(&asked, "weak"),
                "ordinal": input.provider_turn_ordinal,
                "status": "running",
                "startedAt": started,
                "completedAt": null,
            });
            let Value::Object(record) = record else {
                return None;
            };
            let thread = state.threads.get_mut(native)?;
            let place = Place::new(
                input.thread_id.clone(),
                Some(input.run_id.clone()),
                input.root_node_id.clone(),
                input.run_ordinal,
                thread.record.id.clone(),
                id.clone(),
                String::new(),
                Box::new(input.app_thread.clone()),
                input.model_selection.model.to_string(),
                input.provider_turn_ordinal,
            );
            let mcp = Arc::clone(&self.instance.host.mcp);
            let planned = input.provider_thread.id.clone();
            let mut turn = Turn::new(place, planned, record.clone(), window, mcp);
            if let Ok(plan) = PlanId::try_from(plan) {
                turn.set_plan(plan);
            }
            turn.unsent = !woken;
            turn.awaiting_start = awaiting_start;
            turn.send(out, record);
            thread.session_scoped = false;
            thread.turn = Some(turn);
            let value = serde_json::to_value(&thread.record).unwrap_or_default();
            let first = match value["firstRunOrdinal"].as_i64() {
                Some(first) => first,
                None => input.run_ordinal,
            };
            let patch = json!({
                "status": "active",
                "firstRunOrdinal": first,
                "lastRunOrdinal": input.run_ordinal,
                "updatedAt": started,
            });
            state.thread(out, native, patch);
            state.status(out, "running", None);
            None
        });
        match unheard {
            Some(why) => Err(self.unheard(why)),
            None => Ok(id),
        }
    }

    async fn interrupt(self: &Arc<Self>, input: &InterruptTurn) -> Result<(), AdapterError> {
        let failed = |detail: String| AdapterError::Interrupt {
            driver: self.driver().clone(),
            thread: input.provider_thread.id.clone(),
            turn: input.provider_turn_id.clone(),
            cause: cause(Refused(detail)),
        };
        let native = self.native_id(&input.provider_thread)?;
        // A person pressed Stop; talia's own interrupts leave it running.
        if input.request_runtime_restart {
            self.stop_background(&native).await;
        }
        // Whether the turn's prompt is unsent, and whether it waits between
        // two executions.
        let mark = |interrupted: bool| {
            let mut state = self.lock();
            let turn = state
                .threads
                .get_mut(&native)
                .and_then(|it| it.turn.as_mut());
            match turn {
                Some(turn) if turn.id == input.provider_turn_id => {
                    turn.interrupted = interrupted;
                    Some((turn.unsent, turn.held_end.is_some()))
                }
                _ => None,
            }
        };
        if mark(true).is_none() {
            return Ok(());
        }
        let path = format!("/api/session/{}/interrupt", encoded(&native));
        let ask = self.call(Method::POST, &path, None);
        let reply = match timeout(&*self.instance.host.env.clock, CONFIRM, ask).await {
            // The turn stays open: the user decides whether to force it.
            None => {
                if mark(true).is_none() {
                    return Ok(());
                }
                return Err(AdapterError::InterruptTimeout {
                    driver: self.driver().clone(),
                    thread: input.provider_thread.id.clone(),
                    turn: input.provider_turn_id.clone(),
                    timeout_ms: 10_000,
                });
            }
            Some(Err(error)) => {
                mark(false);
                return Err(failed(error.to_string()));
            }
            Some(Ok(reply)) => reply,
        };
        if reply["interrupted"] == true {
            // Its end may never be heard.
            if self.lock().stream_failure.is_some() {
                let _one = self.order.lock().await;
                self.update(|state, out| {
                    if state.runs(&native, &input.provider_turn_id) {
                        state.mark_unsettled(&native);
                        state.finish(out, &native, End::Interrupted);
                    }
                });
            }
            return Ok(());
        }
        // Nothing ran: the prompt never went, the turn waits for a steer to be
        // read, or it has ended since.
        match mark(true) {
            Some((_, true)) => {
                self.update(|state, out| {
                    state.mark_unsettled(&native);
                    state.finish(out, &native, End::Interrupted);
                });
                self.cancel_stranded(&native).await;
                Ok(())
            }
            Some((true, _)) => {
                self.update(|state, out| state.finish(out, &native, End::Interrupted));
                Ok(())
            }
            Some((false, _)) => {
                mark(false);
                Err(self.protocol(format!(
                    "OpenCode session {native} had nothing running to stop"
                )))
            }
            None => Ok(()),
        }
    }

    async fn respond(&self, input: &RequestResponse) -> Result<(), AdapterError> {
        let failed = |detail: String| AdapterError::RespondToRequest {
            driver: self.driver().clone(),
            request: input.request_id.clone(),
            cause: cause(Refused(detail)),
        };
        let decision = input
            .decision
            .as_ref()
            .and_then(|it| serde_json::to_value(it).ok())
            .and_then(|it| it.as_str().map(str::to_owned));
        let decision = decision.as_deref();
        let id = input.request_id.as_str();
        let missing = || self.protocol(format!("No pending OpenCode request {id}"));
        let (session, path, body, method, grants, note) = {
            let mut state = self.lock();
            let Some(pending) = state.pending.get_mut(id).filter(|it| !it.answering) else {
                return Err(missing());
            };
            let session = pending.session.clone();
            let base = format!("/api/session/{}", encoded(&session));
            let answered = match &pending.native {
                Native::Permission {
                    id: native,
                    action,
                    resources,
                    save,
                    source: _,
                } => {
                    let Some(decision) = decision else {
                        return Err(self.protocol(format!(
                            "OpenCode approval request {id} requires a decision"
                        )));
                    };
                    let session_wide = matches!(decision, "acceptForSession" | "acceptAlways");
                    let approves = session_wide || decision == "accept";
                    let mut body = json!({
                        "decision": if approves { "once" } else { "reject" },
                    });
                    let note = (decision == "decline").then(|| {
                        body["message"] = DECLINED.into();
                        let listed = if resources.is_empty() {
                            String::new()
                        } else {
                            format!(" ({})", resources.join(", "))
                        };
                        format!(
                            "The user declined the {action} request{listed}. Do not retry it; continue without it or ask the user how to proceed."
                        )
                    });
                    let grants: Vec<Value> = save
                        .iter()
                        .filter(|_| session_wide)
                        .map(|resource| {
                            json!({ "action": action, "resource": resource, "effect": "allow" })
                        })
                        .collect();
                    let path = format!("{base}/permission/{}/reply", encoded(native));
                    (path, Some(body), Method::POST, grants, note)
                }
                Native::Form { id: native, form } => {
                    let path = format!("{base}/form/{}", encoded(native));
                    match &input.answers {
                        Some(answers) if !matches!(decision, Some("decline" | "cancel")) => {
                            let body = json!({ "answer": rules::form_answer(form, answers) });
                            let path = format!("{path}/reply");
                            (path, Some(body), Method::POST, Vec::new(), None)
                        }
                        _ => (path, None, Method::DELETE, Vec::new(), None),
                    }
                }
            };
            pending.answering = true;
            let (path, body, method, grants, note) = answered;
            (session, path, body, method, grants, note)
        };
        if !grants.is_empty() {
            // Kept for the session that asked, under the thread's policy as it
            // is now.
            let gate = self.gate(&session);
            let _one = gate.lock().await;
            let policy = {
                let mut state = self.lock();
                let root = state.root_of(&session).to_owned();
                let policy = state.threads.get(&root).map(|it| it.policy.clone());
                if let Some(thread) = state.threads.get_mut(&session) {
                    for grant in grants {
                        if !thread.grants.contains(&grant) {
                            thread.grants.push(grant);
                        }
                    }
                }
                policy
            };
            if let Some(policy) = policy
                && let Err(error) = self.write_rules(&session, &policy).await
            {
                tracing::warn!(%error, "could not keep an OpenCode permission");
            }
        }
        let answered_form = path.contains("/form/");
        let clock = &*self.instance.host.env.clock;
        if let Some(note) = note {
            let path = format!("/api/session/{}/synthetic", encoded(&session));
            let body = json!({ "text": note, "delivery": "steer", "resume": false });
            let send = self.call(Method::POST, &path, Some(body));
            let _ = timeout(clock, CONFIRM, send).await;
        }
        // Once more when it fails (`deliver`).
        let delivered = async {
            for _ in 0..2 {
                match self.call(method.clone(), &path, body.clone()).await {
                    Ok(_) => return true,
                    // Gone already.
                    Err(error) if gone(&error) => return true,
                    Err(error) => tracing::warn!(%error, "could not answer OpenCode"),
                }
            }
            false
        };
        let delivered = timeout(clock, CONFIRM, delivered).await == Some(true);
        self.update(|state, out| {
            state.forget(out, id);
        });
        if delivered {
            return Ok(());
        }
        // OpenCode waits for ever on it, so its turn ends.
        let running = {
            let state = self.lock();
            state
                .threads
                .get(&session)
                .is_some_and(|it| it.turn.is_some())
        };
        if !running {
            return Ok(());
        }
        self.update(|state, out| {
            state.mark_unsettled(&session);
            let end = End::failed(UNANSWERED, FailureClass::ProviderError);
            state.finish(out, &session, end);
        });
        let path = format!("/api/session/{}/interrupt", encoded(&session));
        let stop = self.call(Method::POST, &path, None);
        let _ = timeout(clock, Duration::from_secs(2), stop).await;
        if method == Method::POST && answered_form {
            return Err(failed("The answer did not reach OpenCode.".to_owned()));
        }
        Ok(())
    }

    /// Forgets a thread that rests, with its subagents (`unloadThread`).
    async fn unload(&self, native: &str) {
        let added = {
            let mut state = self.lock();
            if !state.is_idle(native) || state.has_background(native) {
                return;
            }
            let added = state.threads.shift_remove(native);
            let below = { state.owners.iter() }.filter(|(_, top)| *top == native);
            let below: Vec<String> = below.map(|(child, _)| child.clone()).collect();
            for child in below {
                state.owners.remove(&child);
                state.threads.shift_remove(&child);
            }
            added
        };
        let Some(Thread { mcp, user_mcp, .. }) = added else {
            return;
        };
        if let Some((name, directory, _)) = mcp {
            self.remove_mcp(&name, &directory).await;
        }
        let gone = user_mcp.iter().map(|(name, at)| self.remove_mcp(name, at));
        let gone = futures_util::future::join_all(gone).await;
        let left = { user_mcp.into_iter().zip(gone) }.filter(|(_, gone)| !gone);
        let left = left.map(|(server, _)| server);
        self.lock().stranded_mcp.extend(left);
    }

    async fn close(&self) {
        let (running, added) = {
            let state = self.lock();
            let running: Vec<String> = state
                .threads
                .iter()
                .filter(|(_, thread)| thread.turn.is_some())
                .map(|(native, _)| native.clone())
                .collect();
            let added: Vec<(String, String)> = state
                .threads
                .values()
                .filter_map(|it| it.mcp.clone())
                .map(|(name, directory, _)| (name, directory))
                .chain(state.threads.values().flat_map(|it| it.user_mcp.clone()))
                .chain(state.stranded_mcp.iter().cloned())
                .collect();
            (running, added)
        };
        // A server that stays has to stop working for this session.
        if self.external {
            for native in running {
                let path = format!("/api/session/{}/interrupt", encoded(&native));
                let stop = self.call(Method::POST, &path, None);
                let _ = timeout(&*self.instance.host.env.clock, Duration::from_secs(1), stop).await;
            }
        }
        // Together, as each may take its five seconds.
        let gone = added.iter().map(|(name, at)| self.remove_mcp(name, at));
        futures_util::future::join_all(gone).await;
        self.ended.cancel();
        self.lock().out = None;
    }
}

/// `withReportedModel`
fn with_model(
    driver: &ProviderDriverKind,
    instance: &ProviderInstanceId,
    record: ProviderThread,
    model: Option<&Value>,
) -> ProviderThread {
    let Some(model) = model else {
        return record;
    };
    let (Some(provider), Some(id)) = (model["providerID"].as_str(), model["id"].as_str()) else {
        return record;
    };
    let options = match model["variant"].as_str() {
        Some(variant) => json!([{ "id": "variant", "value": variant }]),
        None => json!([]),
    };
    let selection = json!({
        "instanceId": instance,
        "model": format!("{provider}/{id}"),
        "options": options,
    });
    let value = serde_json::to_value(&record).unwrap_or_default();
    let mut metadata = value["nativeMetadata"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    metadata.insert("modelSelection".to_owned(), selection);
    let patch = json!({ "nativeMetadata": metadata });
    patched(driver, &record, patch).unwrap_or(record)
}

/// What the turn that ends did not read may still be in OpenCode's inbox.
fn thread_stranded(threads: &mut IndexMap<String, Thread>, native: &str, turn: &Turn) {
    if let Some(thread) = threads.get_mut(native) {
        thread.stranded.extend(turn.steers.keys().cloned());
    }
}

const STARTED: &str = "session.execution.started";

/// The session of OpenCode an event is of.
fn session_of(event: &Value) -> Option<&str> {
    let data = &event["data"];
    match event["type"].as_str()? {
        "form.created" => data["form"]["sessionID"].as_str(),
        _ => data["sessionID"].as_str(),
    }
}

fn execution_ended(kind: &str) -> bool {
    matches!(
        kind,
        "session.execution.succeeded"
            | "session.execution.failed"
            | "session.execution.interrupted"
    )
}

/// Whether what was answered is over already (`permissionGone`, `formGone`).
fn gone(error: &Failure) -> bool {
    matches!(error, Failure::Refused { status, body, .. }
        if *status == 404 || body["_tag"] == "FormAlreadySettledError")
}

fn encoded(part: &str) -> String {
    js::encode_uri_component(part).unwrap_or_default()
}

fn malformed(model: &str) -> String {
    format!("OpenCode model '{model}' must use provider/model format")
}

/// `turnPromptId`: a message id cannot cross sessions, and T3's ids repeat
/// across environments.
fn prompt_id(native: &str, input: &StartTurn) -> String {
    format!("msg_t3_turn_{native}:{}", input.attempt_id)
}

/// `commandOf`: `/name rest`.
fn command_of(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix('/')?;
    let end = rest.find(js::is_js_whitespace).unwrap_or(rest.len());
    let (name, after) = rest.split_at(end);
    (!name.is_empty()).then(|| (name, after.trim_start_matches(js::is_js_whitespace)))
}

struct Session {
    shared: Arc<Shared>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // The reader lets go, and with it the server is let go.
        self.shared.ended.cancel();
    }
}

#[async_trait]
impl SessionRuntime for Session {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.shared.instance.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        self.shared.driver()
    }

    fn provider_session(&self) -> &ProviderSession {
        &self.shared.opened
    }

    /// As it is now: a run that begins stores what this says.
    fn shown_session(&self) -> ProviderSession {
        self.shared.lock().session.clone()
    }

    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            compact: true,
            await_background_tasks: true,
            stop_task: true,
            unload_thread: true,
            ..SessionFeatures::default()
        }
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        let existing = input.existing.as_ref();
        let native = existing.and_then(|it| self.shared.native_id(it).ok());
        let gate = native.map(|native| self.shared.gate(&native));
        let _one = match &gate {
            Some(gate) => Some(gate.lock().await),
            None => None,
        };
        self.shared.ensure(input).await
    }

    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let native = self.shared.native_id(&input.provider_thread)?;
        let gate = self.shared.gate(&native);
        let _one = gate.lock().await;
        self.shared.resume(input).await
    }

    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.shared.start(&input).await
    }

    async fn compact_thread(&self, mut input: StartTurn) -> Result<(), AdapterError> {
        input.message.text = "/compact".to_owned();
        self.shared.start(&input).await
    }

    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        self.shared.steer(&input).await
    }

    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        self.shared.interrupt(&input).await
    }

    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        self.shared.respond(&input).await
    }

    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        let read = self.shared.read_snapshot(thread).await;
        read.map_err(|error| {
            self.shared
                .history_error(error, |driver, cause| AdapterError::ReadThreadSnapshot {
                    driver,
                    thread: thread.id.clone(),
                    cause,
                })
        })
    }

    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        let rolled = self.shared.roll_back(&input).await;
        rolled.map_err(|error| {
            let checkpoint = match &input.target {
                RollbackTarget::ThreadStart { checkpoint }
                | RollbackTarget::Turn { checkpoint, .. } => checkpoint.clone(),
            };
            self.shared
                .history_error(error, |driver, cause| AdapterError::RollbackThread {
                    driver,
                    thread: input.provider_thread.id.clone(),
                    checkpoint: Some(checkpoint),
                    cause,
                })
        })
    }

    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        let forked = self.shared.fork(&input).await;
        forked.map_err(|error| {
            self.shared
                .history_error(error, |driver, cause| AdapterError::ForkThread {
                    driver,
                    thread: input.source.id.clone(),
                    cause,
                })
        })
    }

    fn model_context_window(&self, selection: &ModelSelection) -> Option<u64> {
        let shared = &self.shared;
        if selection.instance_id != shared.instance.id {
            return None;
        }
        let window = shared.listed_window(&shared.cwd, selection.model.as_ref());
        window.and_then(|it| u64::try_from(it).ok())
    }

    async fn await_background_tasks(
        &self,
        input: AwaitTasks,
    ) -> Result<Result<Vec<String>, UnmatchedTasks>, AdapterError> {
        let Ok(native) = self.shared.native_id(&input.provider_thread) else {
            return Ok(Err(UnmatchedTasks::Unknown));
        };
        let _one = self.shared.order.lock().await;
        let matched = self
            .shared
            .update(|state, out| state.await_shells(out, &native, &input));
        Ok(if matched.is_empty() {
            Err(UnmatchedTasks::Unknown)
        } else {
            Ok(matched)
        })
    }

    async fn stop_task(&self, thread: &ProviderThread, task: String) -> Result<(), AdapterError> {
        let Ok(native) = self.shared.native_id(thread) else {
            return Ok(());
        };
        self.shared.stop_one(&native, &task).await
    }

    async fn unload_thread(
        &self,
        thread: &ProviderThread,
        _await_closed: bool,
    ) -> Result<(), AdapterError> {
        if let Ok(native) = self.shared.native_id(thread) {
            self.shared.unload(&native).await;
        }
        Ok(())
    }

    async fn has_background_work(&self, thread: Option<&ProviderThread>) -> bool {
        let state = self.shared.lock();
        match thread {
            None => state.has_any_background(),
            Some(thread) => {
                let native = self.shared.native_id(thread);
                native.is_ok_and(|native| state.has_background(&native))
            }
        }
    }

    async fn close(&self) {
        self.shared.close().await;
    }
}
