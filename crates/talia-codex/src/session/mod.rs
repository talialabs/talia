//! One session: `openSession` of `CodexAdapter.ts`. It owns one app-server,
//! which serves every thread of the session.
//!
//! [`Shared`] holds the state behind one lock. Every change of it goes through
//! [`Shared::update`], which sends the events in the order they arose and then
//! does what they ask for.

mod again;
mod apps;
mod context;
mod failure;
mod fork;
mod goals;
mod requests;
mod rollback;
mod runtime;
mod sign_in;
mod stop;
mod suggest;
mod threads;
mod turns;
mod unload;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_agent_scope::Launch;
use talia_codex_client::{Client, Handler, codes};
use talia_contracts::McpStartupFailureSignIn;
use talia_kernel::RecordFilter;
use talia_model::*;
use talia_prims::clock::timeout;
use talia_provider::{
    AdapterError, AdapterEvent, ContinuationDelivery, ContinuationRequest, NativeLog,
    OpenAdapterSession, OpenSession,
};
use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

use self::failure::cause;
use self::requests::Waiting;
use crate::adapter::{Adapter, DRIVER, capabilities, driver, protocol};
use crate::events::{Action, Events, Step, record};
use crate::login::Login;
use crate::params::{Compaction, Config};

/// The version of the server upstream is pinned to.
const SERVER_VERSION: &str = "0.1.17";
const FIVE_SECONDS: Duration = Duration::from_secs(5);
const TEN_SECONDS: Duration = Duration::from_secs(10);
/// `MAX_THREAD_GOAL_OBJECTIVE_CHARS`
const LONGEST_OBJECTIVE: usize = 4_000;
const INITIALIZE: Duration = Duration::from_secs(30);
/// An app-server that needs longer for an answer is given up.
const DEADLINE: Duration = Duration::from_secs(2 * 60);

/// Why something Codex was asked for did not happen.
#[derive(Debug, thiserror::Error)]
enum Failed {
    #[error(transparent)]
    Codex(#[from] talia_codex_client::Error),
    #[error(transparent)]
    Adapter(Box<AdapterError>),
    #[error(transparent)]
    Home(#[from] crate::home::HomeError),
    /// Found here, or in what Codex answered.
    #[error("{0}")]
    Refused(String),
    #[error(
        "The goal objective is {0} characters; Codex supports at most {LONGEST_OBJECTIVE}. Shorten it and send /goal again. The current goal was not changed."
    )]
    GoalTooLong(usize),
    #[error("Codex app-server was retired and accepts no new work.")]
    Retired,
    #[error("Codex app-server did not answer {0} within 2 minutes.")]
    Unresponsive(&'static str),
    #[error("Codex app-server did not answer initialize within 30 seconds.")]
    Initialize,
    #[error("Codex app-server did not answer {0} within 10 seconds.")]
    Late(&'static str),
}

impl From<AdapterError> for Failed {
    fn from(error: AdapterError) -> Self {
        Self::Adapter(Box::new(error))
    }
}

impl Failed {
    /// What Codex said when it refused.
    fn refusal(&self) -> Option<&talia_codex_client::RequestError> {
        match self {
            Self::Codex(error) => error.as_request(),
            _ => None,
        }
    }

    fn is_unknown_method(&self) -> bool {
        { self.refusal() }.is_some_and(|error| error.code == codes::METHOD_NOT_FOUND)
    }

    /// Unloading a thread ends what ran in it.
    fn is_thread_not_found(&self) -> bool {
        self.refusal().is_some_and(|error| {
            error.code == codes::INVALID_REQUEST && error.message.starts_with("thread not found:")
        })
    }
}

struct State {
    events: Events,
    /// `None` once the session is closed.
    out: Option<mpsc::UnboundedSender<Result<AdapterEvent, AdapterError>>>,
    /// The app-server is being given up.
    retired: bool,
    /// The titles Codex knows its threads by.
    titles: HashMap<String, String>,
    /// The resumes at work.
    resumes: usize,
    /// Titles that wait for them: Codex drops one that comes meanwhile.
    waiting_titles: HashMap<String, String>,
    /// The notes each thread was sent last.
    context: HashMap<String, Map<String, Value>>,
    /// Native threads whose compaction may have dropped those notes.
    compacted: HashSet<String>,
    loads: HashMap<String, threads::Load>,
    /// Native threads whose agent called talia's tools by their old names.
    old_names: HashSet<String>,
    /// The user knows that a server of theirs has talia's name.
    told_name_taken: bool,
    /// The folders in which old names of talia's tools were looked for.
    searched: HashSet<Option<String>>,
    /// Native threads Codex keeps in its archive, or has nothing of to archive.
    archived: HashSet<String>,
    /// Who waits for a person.
    requests: HashMap<RuntimeRequestId, Waiting>,
    /// What a person allowed for the rest of the session, by native thread and
    /// for the mode it was allowed in.
    allowed: HashMap<String, (RuntimeMode, requests::Allowed)>,
    /// Native threads Codex is unloading; cancelled when it has.
    closings: HashMap<String, CancellationToken>,
}

struct Shared {
    adapter: Arc<Adapter>,
    /// Keeps the program that the server installed, if this is one.
    _program: Arc<dyn std::any::Any + Send + Sync>,
    client: Client,
    session: ProviderSession,
    session_id: ProviderSessionId,
    background_compaction: bool,
    /// The login as it was when the session was opened.
    login: Arc<Login>,
    state: Mutex<State>,
    /// The timer has to look again.
    changed: Arc<Notify>,
    /// Counts the changes of the state, for whoever waits for one.
    revision: watch::Sender<u64>,
    ended: CancellationToken,
    /// What this version of Codex can do.
    version: std::sync::OnceLock<Version>,
    /// The MCP sign-ins Codex is waiting on.
    sign_ins: Mutex<SignIns>,
}

/// By the name of the server.
type SignIns = HashMap<String, Arc<sign_in::Pending>>;

pub(crate) async fn open(
    adapter: Arc<Adapter>,
    input: &OpenSession,
) -> Result<OpenAdapterSession, AdapterError> {
    let session_id = input.provider_session_id.clone();
    let failed = |error: Failed| AdapterError::OpenSession {
        driver: driver(),
        session: session_id.clone(),
        requires_sign_in: false,
        cause: Some(cause(error)),
    };
    let now = adapter.host.env.now();
    let cwd = match &input.runtime_policy.cwd {
        Some(cwd) => cwd.clone(),
        None => std::env::current_dir()
            .unwrap_or_default()
            .display()
            .to_string(),
    };
    let session: ProviderSession = built(json!({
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
    let ready = adapter.host.ready(&adapter.id, &adapter.instance).await;
    let ready = ready.map_err(|detail| failed(Failed::Refused(detail)))?;
    let instance = &ready.instance;
    instance.prepare().await.map_err(|it| failed(it.into()))?;
    let marker = adapter.host.env.uuids.v4();
    let mut command = instance.app_server(cwd.into(), marker);
    let scopes = &adapter.host.scopes;
    // One app-server serves several threads, so it goes on when one of its tools
    // was killed for its memory.
    let launched = scopes.wrap(Launch {
        command: &command.program,
        args: &command.args,
        name: "codex",
        thread: Some(input.thread_id.as_str()),
        env: &command.env,
        survives_restart: false,
        shared: true,
    });
    let launched = launched.await;
    (command.program, command.args) = (launched.command, launched.args);
    let mut connection = (adapter.host.spawn)(&command).map_err(|error| failed(error.into()))?;
    let native = NativeLog::current();
    native.environment(&command.env);
    connection.stdin = native.writer("codex.app-server", connection.stdin);
    connection.stdout = native.reader("codex.app-server", connection.stdout);
    if let Some(unit) = launched.unit {
        scopes.stop_after(unit, connection.control.gone());
    }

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
    let mut events = Events::new(
        Arc::clone(&adapter.host.env.uuids),
        adapter.instance.zone(),
        session.clone(),
    );
    events.stopped_commands = Arc::clone(&adapter.stopped_commands);
    let shared = Arc::new_cyclic(|weak| Shared {
        _program: ready.held,
        client: Client::open(connection, Arc::new(Listener(Weak::clone(weak)))),
        session,
        session_id: input.provider_session_id.clone(),
        background_compaction: input.background_compaction,
        login: adapter.logins.current(),
        state: Mutex::new(State {
            events,
            out: Some(out),
            retired: false,
            titles: HashMap::new(),
            resumes: 0,
            waiting_titles: HashMap::new(),
            context: HashMap::new(),
            compacted: HashSet::new(),
            loads: HashMap::new(),
            old_names: HashSet::new(),
            told_name_taken: false,
            searched: HashSet::new(),
            archived: HashSet::new(),
            requests: HashMap::new(),
            allowed: HashMap::new(),
            closings: HashMap::new(),
        }),
        changed: Arc::new(Notify::new()),
        revision: watch::Sender::new(0),
        ended: CancellationToken::new(),
        version: std::sync::OnceLock::new(),
        sign_ins: Mutex::default(),
        adapter,
    });
    // From here on the process ends with the session.
    let runtime = runtime::CodexSession::new(Arc::clone(&shared));
    tokio::spawn(timer(
        Arc::downgrade(&shared),
        Arc::clone(&shared.changed),
        shared.ended.clone(),
    ));
    shared.initialize().await.map_err(failed)?;
    Ok(OpenAdapterSession {
        runtime: Arc::new(runtime),
        events: receiver,
    })
}

/// A record of the contract from its JSON.
fn built<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, AdapterError> {
    record(value).map_err(|error| AdapterError::Protocol {
        driver: driver(),
        detail: "Failed to build a provider record".to_owned(),
        reason: None,
        payload: None,
        cause: Some(Arc::new(error)),
    })
}

/// Lets time pass for the event translation: text it holds back, and retries
/// that take too long.
async fn timer(shared: Weak<Shared>, changed: Arc<Notify>, ended: CancellationToken) {
    loop {
        let sleep = {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let due = shared.lock().events.next_wakeup();
            let clock = &shared.adapter.host.env.clock;
            due.map(|due| {
                let wait = due - clock.now_millis();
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

/// What the app-server calls. It does not keep the session alive.
struct Listener(Weak<Shared>);

#[async_trait]
impl Handler for Listener {
    async fn notification(&self, method: &str, params: Value) {
        if let Some(shared) = self.0.upgrade() {
            if method == "mcpServer/oauthLogin/completed" {
                shared.sign_in_completed(&params);
            }
            let before = shared.turns_before(method, &params).await;
            if method == "turn/completed" {
                shared.goal_may_wait(&params).await;
            }
            let thread = params["threadId"].as_str().unwrap_or_default();
            shared.update(|state, now| {
                let step = state.events.notification(method, &params, before, now);
                if method == "thread/closed" {
                    state.closed(thread);
                }
                step
            });
            shared.keep_context(method, thread, &params);
        }
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
    ) -> Result<Value, talia_codex_client::Error> {
        let Some(shared) = self.0.upgrade() else {
            return Err(
                talia_codex_client::RequestError::internal("The session is closed.").into(),
            );
        };
        shared.asked(method, &params).await
    }

    async fn terminated(&self, error: &talia_codex_client::Error) {
        if let Some(shared) = self.0.upgrade() {
            shared.retire(cause(error.clone()));
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the state, sends the events of it and does its actions.
    fn update(self: &Arc<Self>, change: impl FnOnce(&mut State, Timestamp) -> Step) {
        let actions = {
            let mut state = self.lock();
            let now = self.adapter.host.env.now();
            let step = change(&mut state, now);
            for event in step.events {
                state.emit(event);
            }
            step.actions
        };
        self.changed.notify_one();
        self.revision.send_modify(|revision| *revision += 1);
        for action in actions {
            self.act(action);
        }
    }

    /// Waits until the state is as wanted; `false` when that took too long.
    async fn until(&self, limit: Duration, wanted: impl Fn(&State) -> bool) -> bool {
        let clock = &self.adapter.host.env.clock;
        timeout(&**clock, limit, self.becomes(wanted))
            .await
            .is_some()
    }

    /// Waits until the state is as wanted or the session is over.
    async fn while_open(&self, wanted: impl Fn(&State) -> bool) {
        tokio::select! {
            () = self.ended.cancelled() => {}
            () = self.becomes(wanted) => {}
        }
    }

    async fn becomes(&self, wanted: impl Fn(&State) -> bool) {
        let mut revision = self.revision.subscribe();
        while !wanted(&self.lock()) {
            if revision.changed().await.is_err() {
                return;
            }
        }
    }

    fn act(self: &Arc<Self>, action: Action) {
        match action {
            Action::Wake {
                thread,
                provider_thread,
                detail,
                notification,
            } => self.adapter.host.continuations.offer(ContinuationRequest {
                delivery: ContinuationDelivery::MessageText,
                thread_id: thread,
                provider_thread_id: provider_thread,
                driver: self.adapter.driver.clone(),
                detail: Some(detail),
                notification,
                current: Arc::new(|| true),
                retire: Arc::new(|| {}),
            }),
            Action::TryAgain {
                native_thread,
                input,
                permit,
            } => {
                tokio::spawn(Arc::clone(self).try_again(native_thread, input, permit));
            }
            Action::SettleCommands {
                native_thread,
                turn,
            } => {
                let shared = Arc::clone(self);
                tokio::spawn(async move { shared.settle_commands(&native_thread, &turn).await });
            }
            Action::ReadLimits { revision } => {
                let shared = Arc::clone(self);
                tokio::spawn(async move {
                    let read = shared
                        .ask("account/rateLimits/read", Some(Value::Null))
                        .await
                        .inspect_err(|error| tracing::warn!(%error, "Codex named no limits"));
                    let limits = read.ok().map(|mut read| {
                        match read
                            .pointer_mut("/rateLimitsByLimitId/codex")
                            .map(Value::take)
                        {
                            Some(limits) if !limits.is_null() => limits,
                            _ => read["rateLimits"].take(),
                        }
                    });
                    shared.update(|state, now| {
                        state.events.limits_read(revision, limits.as_ref(), now)
                    });
                });
            }
            Action::Limits(windows) => {
                // A running app-server can still report the allowance of the
                // login before.
                let current = self.adapter.logins.is_current(&self.login, None);
                if current && let Some(reports) = &self.adapter.host.rate_limits {
                    reports.rate_limit(&self.adapter.id, &Value::Array(windows));
                }
            }
            Action::Interrupt {
                native_thread,
                turn,
            } => {
                let shared = Arc::clone(self);
                tokio::spawn(async move {
                    let params = json!({ "threadId": native_thread, "turnId": turn });
                    if let Err(error) = shared.ask("turn/interrupt", Some(params)).await {
                        tracing::warn!(%error, "Codex did not interrupt a turn that was given up");
                    }
                });
            }
            Action::PauseGoal {
                native_thread,
                waits_for_wake,
            } => {
                let shared = Arc::clone(self);
                tokio::spawn(async move { shared.pause_goal(native_thread, waits_for_wake).await });
            }
            Action::StopGoalTurn {
                native_thread,
                turn,
                how,
            } => {
                let shared = Arc::clone(self);
                tokio::spawn(
                    async move { shared.stop_goal_turn(&native_thread, &turn, how).await },
                );
            }
            Action::Suggest(suggestion) => {
                let shared = Arc::clone(self);
                tokio::spawn(async move { shared.suggest(*suggestion).await });
            }
            Action::CaptureApp {
                turn,
                item,
                thread,
                native_thread,
                server,
                tool,
                uri,
            } => {
                let capture = apps::Capture {
                    turn,
                    item,
                    thread,
                    native_thread,
                    server,
                    tool,
                    uri,
                };
                tokio::spawn(Arc::clone(self).capture_app(capture));
            }
            Action::ReadModel { native_thread } => {
                let shared = Arc::clone(self);
                tokio::spawn(async move {
                    let clock = Arc::clone(&shared.adapter.host.env.clock);
                    let read = shared.model_of(&native_thread);
                    if let Some(Ok(read)) = timeout(&*clock, FIVE_SECONDS, read).await {
                        shared.update(|state, now| {
                            state.events.model_read(&native_thread, &read, now)
                        });
                    }
                });
            }
            Action::McpServer {
                thread,
                name,
                failed,
                provider_thread,
            } => {
                let Adapter { id, host, .. } = &*self.adapter;
                match failed {
                    None => host.mcp.started(&thread, id, &name),
                    Some(needs_sign_in) => {
                        let needs_sign_in =
                            needs_sign_in || host.mcp.gateway_sign_in_required(&thread, &name);
                        let sign_in = needs_sign_in.then(|| McpStartupFailureSignIn {
                            thread_id: thread.clone(),
                            provider_thread_id: provider_thread,
                        });
                        host.mcp.failed_to_start(&thread, id, &name, sign_in);
                    }
                }
            }
        }
    }

    /// What a subagent runs on, for one that was started without a word of it.
    async fn model_of(&self, native: &str) -> Result<Value, talia_codex_client::Error> {
        let params = json!({ "threadId": native, "includeTurns": false });
        if let Ok(answer) = self.client.request("thread/read", Some(params)).await {
            let thread = &answer["thread"];
            let model = thread["model"].as_str().unwrap_or_default();
            if thread["id"] == native && !model.trim().is_empty() {
                let mut read = json!({ "thread": thread, "model": model });
                if let Some(effort) = thread.get("reasoningEffort") {
                    read["reasoningEffort"] = effort.clone();
                }
                return Ok(read);
            }
        }
        let params = json!({ "threadId": native, "excludeTurns": true });
        self.client.request("thread/resume", Some(params)).await
    }

    /// `readLatestProviderTurnOrdinal`: how many turns an agent had that Codex
    /// speaks of for the first time since this session began.
    async fn turns_before(&self, method: &str, params: &Value) -> i64 {
        let unknown = self.lock().events.unknown_agent(method, params);
        let (Some((thread, provider_thread)), Some(reads)) = (unknown, &self.adapter.host.reads)
        else {
            return 0;
        };
        let filter = RecordFilter {
            provider_turn_thread_ids: Some(vec![provider_thread.clone()]),
            latest_provider_turn_only: true,
            ..RecordFilter::default()
        };
        let fields = [RecordField::ProviderTurns];
        match reads.thread_records(&thread, &fields, filter).await {
            Ok(records) => {
                let turns = records.provider_turns.iter();
                let own = turns.filter(|turn| turn.provider_thread_id == provider_thread);
                let latest = own.map(|turn| turn.ordinal).max();
                latest.and_then(|it| i64::try_from(it).ok()).unwrap_or(0)
            }
            Err(error) => {
                tracing::warn!(%error, "cannot read the turns of a subagent");
                0
            }
        }
    }

    /// `retireAppServer`: the end of the stream makes the server open a new
    /// session for the next turn.
    fn retire(&self, why: talia_kernel::Cause) {
        let mut state = self.lock();
        state.retired = true;
        if let Some(out) = state.out.take() {
            let _ = out.send(Err(AdapterError::EventStream {
                driver: driver(),
                session: self.session_id.clone(),
                detached_thread: None,
                raised_by_server: false,
                cause: Some(why),
            }));
        }
        state.requests.clear();
        drop(state);
        self.revision.send_modify(|revision| *revision += 1);
    }

    /// `rejectIfRetired`.
    fn check_retired(&self) -> Result<(), Failed> {
        if self.lock().retired {
            return Err(Failed::Retired);
        }
        Ok(())
    }

    /// A request with the deadline of the app-server. Whether Codex did what it
    /// does not answer for is unknown, so it fails and the app-server goes.
    async fn request(&self, method: &'static str, params: Value) -> Result<Value, Failed> {
        let clock = &self.adapter.host.env.clock;
        let answer = self.client.request(method, Some(params));
        match timeout(&**clock, DEADLINE, answer).await {
            Some(answer) => Ok(answer?),
            None => {
                self.retire(cause(Failed::Unresponsive(method)));
                Err(Failed::Unresponsive(method))
            }
        }
    }

    /// A request that may take ten seconds and changes nothing else.
    async fn ask(&self, method: &'static str, params: Option<Value>) -> Result<Value, Failed> {
        let clock = &self.adapter.host.env.clock;
        let answer = self.client.request(method, params);
        match timeout(&**clock, TEN_SECONDS, answer).await {
            Some(answer) => Ok(answer?),
            None => Err(Failed::Late(method)),
        }
    }

    async fn initialize(&self) -> Result<(), Failed> {
        let clock = &self.adapter.host.env.clock;
        let mut params = initialize_params();
        // `CODEX_CLIENT_CAPABILITIES`
        params["capabilities"] = json!({
            "experimentalApi": true,
            "optOutNotificationMethods": ["turn/diff/updated"],
            "extensions": {
                "io.modelcontextprotocol/ui": { "mimeTypes": ["text/html;profile=mcp-app"] },
            },
        });
        let answer = self.client.request("initialize", Some(params));
        let Some(answer) = timeout(&**clock, INITIALIZE, answer).await else {
            return Err(Failed::Initialize);
        };
        let agent = match answer {
            Ok(answer) => answer["userAgent"].as_str().unwrap_or_default().to_owned(),
            Err(error)
                if error.as_request().is_some_and(|error| {
                    error.code == codes::INVALID_REQUEST && error.message == "Already initialized"
                }) =>
            {
                String::new()
            }
            Err(error) => return Err(error.into()),
        };
        let _ = self.version.set(Version::of(&agent));
        self.client.notify("initialized", None)?;
        Ok(())
    }

    fn compaction(&self) -> Compaction {
        // The user can change it while the session goes on.
        let settings = self.adapter.host.settings.as_ref();
        let background = settings.map(|it| it.current().background_compaction_enabled);
        Compaction {
            background: background.unwrap_or(self.background_compaction),
            late: self.version().takes_threshold,
        }
    }

    fn version(&self) -> Version {
        self.version.get().copied().unwrap_or_default()
    }

    /// `config/read`. `None` when Codex cannot say.
    async fn config(&self, cwd: Option<&str>, always_cwd: bool) -> Result<Option<Config>, Failed> {
        let mut params = json!({ "includeLayers": false });
        if cwd.is_some() || always_cwd {
            params["cwd"] = json!(cwd);
        }
        match self.request("config/read", params).await {
            Ok(answer) => Ok(Some(Config::read(&answer))),
            Err(error @ Failed::Unresponsive(_)) => Err(error),
            Err(error) => {
                tracing::debug!(%error, "Codex did not read its config");
                Ok(None)
            }
        }
    }

    /// Ends the stream of events. The app-server is closed by the caller.
    fn end(&self) {
        self.ended.cancel();
        let mut state = self.lock();
        state.out = None;
        state.retired = true;
        // Dropping who waits ends the waits.
        state.requests.clear();
        drop(state);
        self.revision.send_modify(|revision| *revision += 1);
    }
}

/// How this server introduces itself to an app-server that runs no threads:
/// `buildCodexInitializeParams`.
pub fn initialize_params() -> Value {
    json!({
        "clientInfo": {
            "name": "T3 Code",
            "title": "T3 Code",
            "version": SERVER_VERSION,
        },
        "capabilities": { "experimentalApi": true },
    })
}

/// What Codex can do since one version or another. One that does not say its
/// version can do none of it.
#[derive(Clone, Copy, Debug, Default)]
struct Version {
    /// `supportsCompactionThreshold`: 0.163 and later. Its first prereleases
    /// still take only a boolean.
    takes_threshold: bool,
    /// `supportsRestartSteerReceipts`: 0.166 and later.
    tells_read_steers: bool,
    /// `compactionKeepsAdditionalContext`: 0.171 and later.
    keeps_context: bool,
}

impl Version {
    fn of(user_agent: &str) -> Self {
        regex!(VERSION, r"/(\d+)\.(\d+)\.\d+(-\S+)?");
        let Some(version) = VERSION.captures(user_agent) else {
            return Self::default();
        };
        let number = |index| {
            let number = version.get(index).map(|it| it.as_str().parse::<u64>());
            number.and_then(Result::ok).unwrap_or(0)
        };
        let (major, minor) = (number(1), number(2));
        let since = |first| major > 0 || minor >= first;
        Self {
            takes_threshold: since(164) || (since(163) && version.get(3).is_none()),
            tells_read_steers: since(166),
            keeps_context: since(171),
        }
    }
}

impl State {
    fn emit(&self, event: AdapterEvent) {
        if let Some(out) = &self.out {
            // Nobody listens any more: the session is being dropped.
            let _ = out.send(Ok(event));
        }
    }
}

/// The id Codex knows a thread by (`getNativeThreadId`).
pub(crate) fn native_id(thread: &ProviderThread) -> Option<&str> {
    let native = thread.native_thread_ref.as_ref()?;
    native.native_id.as_ref().map(|id| id.as_str())
}

fn required_native_id(thread: &ProviderThread) -> Result<&str, AdapterError> {
    native_id(thread).ok_or_else(|| {
        protocol(format!(
            "Provider thread {} is missing a native Codex thread id.",
            thread.id
        ))
    })
}
