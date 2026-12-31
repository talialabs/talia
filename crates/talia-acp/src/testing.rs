//! A scripted agent in memory and a session with it, for the tests of this
//! crate and of the agents built on it. Feature `testing`.
//!
//! [`Agent`] is a [`Spawner`]: every process it starts answers the requests of
//! the handshake by itself and keeps what it heard, and the test plays the
//! rest. [`Session`] opens the adapter on it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude_cli::transport::{Connection, ExitStatus, ProcessControl};
use talia_claude_cli::{Command, Spawner};
use talia_kernel::Env;
use talia_kernel::testing::CountingUuids;
use talia_model::*;
use talia_prims::{ManualClock, SeededRandom};
use talia_provider::failure::{FailureInput, provider_failure};
use talia_provider::{
    AdapterError, AdapterEvent, ContinuationRequest, Continuations, EnsureThread, InterruptTurn,
    McpSessions, OpenAdapterSession, OpenSession, ProviderAdapter, ReportedEvents, RuntimePolicy,
    SessionRuntime, StartTurn, TerminalStatus, TurnMessage,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::error::AcpError;
use crate::flavor::{
    Flavor, Outliving, Rewrite, SessionNotice, Start, SubagentReport, SubagentStatus,
};
use crate::js::Object;
use crate::model::{CallStatus, ToolCall};
use crate::session::{AcpAdapter, Host, Instance};

/// Fails a test that waits for something which does not come.
pub async fn soon<T>(what: &str, work: impl Future<Output = T>) -> T {
    let done = tokio::time::timeout(Duration::from_secs(10), work).await;
    done.unwrap_or_else(|_| panic!("waited too long for {what}"))
}

/// Lets every task that can run do so.
pub async fn settle() {
    for _ in 0..256 {
        tokio::task::yield_now().await;
    }
}

/// How the agent answers a request by itself.
pub enum Reply {
    Result(Value),
    Error(i64, String),
    /// The test answers it, or nobody does.
    Later,
}

/// A message of the client.
#[derive(Debug, Clone)]
pub struct Heard {
    /// Which process of the agent; the first is 0.
    pub process: usize,
    pub message: Value,
}

impl Heard {
    #[must_use]
    pub fn method(&self) -> &str {
        self.message["method"].as_str().unwrap_or("")
    }

    #[must_use]
    pub fn params(&self) -> &Value {
        &self.message["params"]
    }
}

struct Process {
    env: std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    killed: CancellationToken,
    /// It has exited and something else holds its output.
    left: CancellationToken,
    /// It was asked to end.
    terminated: CancellationToken,
}

#[derive(Default)]
struct Log {
    /// With whether a test has taken it.
    heard: Vec<(Heard, bool)>,
    processes: Vec<Process>,
}

type Script = dyn Fn(&str, &Value) -> Reply + Send + Sync;

/// The scripted agent: all processes that were started.
#[derive(Clone)]
pub struct Agent {
    script: Arc<Script>,
    log: Arc<Mutex<Log>>,
    changed: Arc<Notify>,
    requests: Arc<AtomicUsize>,
    /// Its processes go on when they are asked to end.
    deaf: bool,
    /// What its processes wrote to stderr.
    stderr: &'static str,
}

/// An agent that can reopen, fork and close sessions, and names new ones
/// `native-1`, `native-2`, …. Prompts are left to the test.
pub fn usual() -> impl Fn(&str, &Value) -> Reply + Send + Sync {
    let sessions = AtomicUsize::new(0);
    move |method, _| match method {
        "initialize" => Reply::Result(json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": true,
                "sessionCapabilities": {"resume": {}, "fork": {}, "close": {}},
            },
        })),
        "session/new" | "session/fork" => {
            let number = sessions.fetch_add(1, Ordering::Relaxed) + 1;
            Reply::Result(json!({"sessionId": format!("native-{number}")}))
        }
        "session/prompt" => Reply::Later,
        _ => Reply::Result(json!({})),
    }
}

impl Agent {
    pub fn new(script: impl Fn(&str, &Value) -> Reply + Send + Sync + 'static) -> Self {
        Self {
            script: Arc::new(script),
            log: Arc::default(),
            changed: Arc::default(),
            requests: Arc::default(),
            deaf: false,
            stderr: "",
        }
    }

    /// The same agent, which writes this to stderr.
    #[must_use]
    pub fn writing(self, stderr: &'static str) -> Self {
        Self { stderr, ..self }
    }

    /// The same agent, ignoring `SIGTERM`.
    #[must_use]
    pub fn ignoring_terminate(self) -> Self {
        Self { deaf: true, ..self }
    }

    /// Whether the process was asked to end.
    #[must_use]
    pub fn is_terminated(&self, process: usize) -> bool {
        self.log().processes[process].terminated.is_cancelled()
    }

    fn log(&self) -> MutexGuard<'_, Log> {
        self.log.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn wait_for<T>(&self, what: &str, mut found: impl FnMut(&mut Log) -> Option<T>) -> T {
        soon(what, async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if let Some(found) = found(&mut self.log()) {
                    return found;
                }
                changed.await;
            }
        })
        .await
    }

    /// The next message of this method that no call has returned yet.
    pub async fn heard(&self, method: &str) -> Heard {
        self.wait_for(method, |log| {
            let mut entries = log.heard.iter_mut();
            let entry = entries.find(|(heard, taken)| !taken && heard.method() == method)?;
            entry.1 = true;
            Some(entry.0.clone())
        })
        .await
    }

    /// The methods of all messages so far, in the order of arrival.
    #[must_use]
    pub fn methods(&self) -> Vec<String> {
        let log = self.log();
        let methods = log.heard.iter().map(|(heard, _)| heard.method());
        methods
            .filter(|method| !method.is_empty())
            .map(str::to_owned)
            .collect()
    }

    #[must_use]
    pub fn count(&self, method: &str) -> usize {
        self.methods().iter().filter(|it| *it == method).count()
    }

    /// Writes bytes as they are on a process's output.
    pub fn send_raw(&self, process: usize, bytes: Vec<u8>) {
        let _ = self.log().processes[process].out.send(bytes);
    }

    pub fn send(&self, process: usize, message: &Value) {
        self.send_raw(process, format!("{message}\n").into_bytes());
    }

    pub fn reply(&self, to: &Heard, result: Value) {
        let id = &to.message["id"];
        self.send(
            to.process,
            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
        );
    }

    pub fn update(&self, process: usize, session: &str, update: Value) {
        let params = json!({"sessionId": session, "update": update});
        let message = json!({"jsonrpc": "2.0", "method": "session/update", "params": params});
        self.send(process, &message);
    }

    /// Asks the client something and returns its answer.
    pub async fn ask(&self, process: usize, method: &str, params: Value) -> Value {
        let number = self.requests.fetch_add(1, Ordering::Relaxed) + 1;
        let id = json!(format!("ask-{number}"));
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send(process, &request);
        self.answer(&id).await
    }

    async fn answer(&self, id: &Value) -> Value {
        self.wait_for("the answer to a request of the agent", |log| {
            let mut messages = log.heard.iter().map(|(heard, _)| &heard.message);
            let answer = messages.find(|it| it.get("method").is_none() && &it["id"] == id);
            answer.cloned()
        })
        .await
    }

    #[must_use]
    pub fn is_killed(&self, process: usize) -> bool {
        self.log().processes[process].killed.is_cancelled()
    }

    pub async fn killed(&self, process: usize) {
        let killed = self.log().processes[process].killed.clone();
        soon("the agent to be killed", killed.cancelled()).await;
    }

    /// The process ends by itself.
    pub fn die(&self, process: usize) {
        self.log().processes[process].killed.cancel();
    }

    /// The process exits, but what it started goes on holding its output.
    pub fn exit_leaving_output_open(&self, process: usize) {
        self.log().processes[process].left.cancel();
    }

    /// A variable the process was started with.
    #[must_use]
    pub fn environment(&self, process: usize, name: &str) -> Option<String> {
        let log = self.log();
        let value = log.processes[process].env.get(std::ffi::OsStr::new(name))?;
        value.to_str().map(str::to_owned)
    }

    /// How many processes were started.
    #[must_use]
    pub fn processes(&self) -> usize {
        self.log().processes.len()
    }
}

struct Control {
    killed: CancellationToken,
    left: CancellationToken,
    terminated: CancellationToken,
    deaf: bool,
    stderr: &'static str,
}

#[async_trait]
impl ProcessControl for Control {
    fn pid(&self) -> Option<u32> {
        None
    }

    fn terminate(&self) {
        self.terminated.cancel();
        if !self.deaf {
            self.killed.cancel();
        }
    }

    fn kill(&self) {
        self.killed.cancel();
    }

    async fn wait(&self) -> ExitStatus {
        tokio::select! {
            () = self.killed.cancelled() => {}
            () = self.left.cancelled() => {}
        }
        ExitStatus {
            code: None,
            signal: Some(9),
        }
    }

    fn gone(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        let (killed, left) = (self.killed.clone(), self.left.clone());
        Box::pin(async move {
            tokio::select! {
                () = killed.cancelled() => {}
                () = left.cancelled() => {}
            }
        })
    }

    async fn stderr_tail(&self) -> String {
        self.stderr.to_owned()
    }
}

impl Spawner for Agent {
    fn spawn(
        &self,
        command: &Command,
        _stderr: Option<Arc<dyn talia_claude_cli::handlers::StderrHandler>>,
    ) -> Result<Connection, talia_claude_cli::error::Error> {
        let (stdin, heard) = tokio::io::duplex(1 << 16);
        let (stdout, mut written) = tokio::io::duplex(1 << 16);
        let killed = CancellationToken::new();
        let left = CancellationToken::new();
        let terminated = CancellationToken::new();
        let (out, mut bytes) = mpsc::unbounded_channel::<Vec<u8>>();
        let process = {
            let mut log = self.log();
            log.processes.push(Process {
                env: command.env.clone(),
                out: out.clone(),
                killed: killed.clone(),
                left: left.clone(),
                terminated: terminated.clone(),
            });
            log.processes.len() - 1
        };
        let (end, held) = (killed.clone(), left.clone());
        tokio::spawn(async move {
            loop {
                let next = tokio::select! {
                    () = end.cancelled() => None,
                    next = bytes.recv() => next,
                };
                let Some(next) = next else { break };
                tokio::select! {
                    () = end.cancelled() => break,
                    written = written.write_all(&next) => if written.is_err() { break },
                }
            }
            if held.is_cancelled() {
                // The pipe stays open for as long as the test runs.
                std::future::pending::<()>().await;
            }
        });
        let (agent, end) = (self.clone(), killed.clone());
        tokio::spawn(async move {
            let mut lines = BufReader::new(heard).lines();
            loop {
                let line = tokio::select! {
                    () = end.cancelled() => break,
                    line = lines.next_line() => line,
                };
                let Ok(Some(line)) = line else { break };
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let request = message.get("method").and_then(Value::as_str);
                let answer = request
                    .zip(message.get("id"))
                    .map(|(method, id)| ((agent.script)(method, &message["params"]), id.clone()));
                let heard = Heard { process, message };
                agent.log().heard.push((heard, false));
                agent.changed.notify_waiters();
                let answer = match answer {
                    Some((Reply::Result(result), id)) => {
                        json!({"jsonrpc": "2.0", "id": id, "result": result})
                    }
                    Some((Reply::Error(code, message), id)) => {
                        let error = json!({"code": code, "message": message});
                        json!({"jsonrpc": "2.0", "id": id, "error": error})
                    }
                    _ => continue,
                };
                let _ = out.send(format!("{answer}\n").into_bytes());
            }
            end.cancel();
        });
        Ok(Connection {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            control: Arc::new(Control {
                killed,
                left,
                terminated,
                deaf: self.deaf,
                stderr: self.stderr,
            }),
        })
    }
}

/// An agent without peculiarities, but for those a test asks for.
#[derive(Clone, Default)]
pub struct Plain {
    /// What is started; without one a program that nobody has.
    pub command: Option<Command>,
    pub restarts_after_interrupt: bool,
    pub steers_with_prompt: bool,
    pub cancels_resumed_work: bool,
    pub follows_work_state: bool,
    /// Speaks after a turn, and says in `_plain/notice` whether it works.
    pub wakes_after_turn: bool,
    pub subagents_outlive_turns: bool,
    /// What the agent's records say of its subagents.
    pub outliving: Vec<Outliving>,
    /// Native sessions that may not be reopened.
    pub refused: Vec<String>,
    pub compacts_by_command: bool,
    pub mcp_over_http: bool,
    pub tool_exposure: Option<&'static str>,
    /// Called just before each prompt is sent.
    pub before_prompt: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct Hook(Arc<dyn Fn() + Send + Sync>);

impl Rewrite for Hook {
    fn update(&mut self, _params: &mut Object) -> bool {
        true
    }

    fn prompted(&mut self) {
        (self.0)();
    }
}

#[async_trait]
impl Flavor for Plain {
    fn driver(&self) -> &'static str {
        "plain"
    }

    fn harness(&self) -> &'static str {
        "Plain"
    }

    fn follows_work_state(&self) -> bool {
        self.follows_work_state
    }

    fn compacts_by_command(&self) -> bool {
        self.compacts_by_command
    }

    fn wakes_after_turn(&self) -> bool {
        self.wakes_after_turn
    }

    fn subagents_outlive_turns(&self) -> bool {
        self.subagents_outlive_turns
    }

    fn session_notice(&self, method: &str, params: &Value) -> Option<(String, SessionNotice)> {
        let notice = match params["notice"].as_str()? {
            "compacted" => SessionNotice::Compacted,
            "working" => SessionNotice::Working,
            "idle" => SessionNotice::Idle,
            _ => return None,
        };
        let session = params["sessionId"].as_str()?.to_owned();
        (method == "_plain/notice").then_some((session, notice))
    }

    fn mcp_over_http(&self) -> bool {
        self.mcp_over_http
    }

    fn retry_notice(&self, method: &str, params: &Value) -> Option<(String, ProviderFailure)> {
        let (Some(session), Some(detail)) =
            (params["sessionId"].as_str(), params["detail"].as_str())
        else {
            return None;
        };
        let failure = provider_failure(FailureInput {
            message: Some(detail),
            retryable: Some(true),
            ..FailureInput::default()
        });
        (method == "_plain/retrying").then(|| (session.to_owned(), failure))
    }

    fn tool_exposure(&self) -> Option<&'static str> {
        self.tool_exposure
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let text = include_str!("../tests/fixtures/capabilities.json");
        serde_json::from_str(text).expect("the capabilities read")
    }

    async fn start(&self, _session: &OpenSession, cwd: &str) -> Result<Start, AcpError> {
        Ok(Start {
            keep: None,
            command: self.command.clone().unwrap_or_else(|| Command {
                program: "plain".to_owned(),
                args: Vec::new(),
                env: Default::default(),
                cwd: Some(cwd.into()),
            }),
            auth_method: None,
            authenticate_eagerly: false,
            client_info: json!({"name": "test", "version": "0"}),
            client_capabilities: json!({}),
        })
    }

    fn prefer_resume(&self) -> bool {
        true
    }

    async fn reopen_refusal(&self, native: &str, _cwd: &str) -> Option<AcpError> {
        let refused = self.refused.iter().any(|it| it == native);
        refused.then(|| AcpError::request(-32602, "The session belongs to another workspace."))
    }

    fn cancels_resumed_work(&self) -> bool {
        self.cancels_resumed_work
    }

    async fn outliving_subagents(&self, _native: &str) -> Vec<Outliving> {
        self.outliving.clone()
    }

    /// A call titled "Tool" is named by its metadata.
    fn normalize_call(&self, mut call: ToolCall) -> ToolCall {
        let name = call.data.get("meta").and_then(|meta| meta["tool"].as_str());
        if let Some(name) = name
            && call.title.as_deref() == Some("Tool")
        {
            call.title = Some(name.to_owned());
        }
        call
    }

    /// A call whose input names a session of a subagent is that subagent.
    fn subagent(&self, call: &ToolCall) -> Option<SubagentReport> {
        let input = call.data.get("rawInput")?;
        let session = input.get("subagentSession")?.as_str()?;
        Some(SubagentReport {
            task: call.id.clone(),
            prompt: "Read".to_owned(),
            title: None,
            model: None,
            status: match call.status {
                Some(CallStatus::Completed) => SubagentStatus::Completed,
                _ => SubagentStatus::Running,
            },
            session: Some(session.to_owned()),
            result: None,
        })
    }

    fn steers_with_prompt(&self, _initialized: &Value) -> bool {
        self.steers_with_prompt
    }

    fn restarts_after_interrupt(&self) -> bool {
        self.restarts_after_interrupt
    }

    fn rewrite(&self) -> Option<Box<dyn Rewrite>> {
        let hook = self.before_prompt.clone()?;
        Some(Box::new(Hook(hook)))
    }
}

fn read<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("a test record reads")
}

fn selection() -> ModelSelection {
    read(json!({"instanceId": "plain", "model": "default"}))
}

/// What a session is opened with. `mode` is the thread's permission level and
/// `native` the session it had before.
#[must_use]
pub fn open_input(mode: &str, native: Option<&str>) -> OpenSession {
    OpenSession {
        thread_id: read(json!("thread-1")),
        provider_session_id: read(json!("session-1")),
        model_selection: selection(),
        runtime_policy: RuntimePolicy {
            runtime_mode: read(json!(mode)),
            interaction_mode: ProviderInteractionMode::Default,
            cwd: Some("/work".to_owned()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        },
        allow_prompt_suggestions: false,
        background_compaction: false,
        resume_from: None,
        initial_native_thread_id: native.map(str::to_owned),
        item_identity_v2: false,
    }
}

static ADAPTERS: AtomicUsize = AtomicUsize::new(0);

/// The adapter of `flavor` on the scripted agent.
#[must_use]
pub fn adapter(flavor: Arc<dyn Flavor>, agent: &Agent, clock: &ManualClock) -> Instance {
    let continuations = Arc::new(Continuations::default());
    adapter_asking(flavor, agent, clock, continuations, Arc::default())
}

/// The same, with a place where the turns it asks for are left.
fn adapter_asking(
    flavor: Arc<dyn Flavor>,
    agent: &Agent,
    clock: &ManualClock,
    continuations: Arc<Continuations>,
    mcp: Arc<McpSessions>,
) -> Instance {
    let host = Host {
        env: Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        },
        // Its own for each: by such an id a command's processes are found when
        // it is ended, and tests run beside each other.
        random: Arc::new(SeededRandom::from_text(&format!(
            "{} {}",
            std::process::id(),
            ADAPTERS.fetch_add(1, Ordering::Relaxed)
        ))),
        spawner: Arc::new(agent.clone()),
        attachments_dir: "/nowhere".into(),
        mcp,
        continuations,
        scopes: Default::default(),
    };
    Instance(AcpAdapter::new(read(json!("plain")), flavor, host))
}

/// A thread as it is stored for a native session.
#[must_use]
pub fn stored_thread(native: &str) -> ProviderThread {
    talia_contracts::stored::as_written(|| {
        read(json!({
            "id": "provider-thread-1",
            "driver": "plain",
            "providerInstanceId": "plain",
            "providerSessionId": "session-1",
            "appThreadId": "thread-1",
            "ownerNodeId": null,
            "nativeThreadRef": {"driver": "plain", "nativeId": native, "strength": "strong"},
            "nativeConversationHeadRef": null,
            "status": "idle",
            "firstRunOrdinal": 1,
            "lastRunOrdinal": 1,
            "handoffIds": [],
            "forkedFrom": null,
            "contextUsage": null,
            "nativeMetadata": null,
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-01T00:00:00.000Z",
        }))
    })
}

/// An open session on the scripted agent.
pub struct Session {
    pub agent: Agent,
    pub clock: ManualClock,
    pub runtime: Arc<dyn SessionRuntime>,
    pub thread: ProviderThread,
    /// The turn that last began.
    pub turn: Option<ProviderTurnId>,
    /// What the server's own tools answered, as the MCP endpoint keeps it.
    pub mcp: Arc<McpSessions>,
    events: ReportedEvents,
    wakes: UnboundedReceiver<ContinuationRequest>,
    turns: i64,
    input: OpenSession,
}

impl Session {
    /// Opens a session with a thread of its own, or with the stored thread of
    /// `input.initial_native_thread_id`, which the caller then resumes.
    pub async fn open(
        agent: &Agent,
        flavor: impl Flavor + 'static,
        input: OpenSession,
    ) -> Result<Self, AdapterError> {
        Self::open_with(agent, flavor, input, Arc::default()).await
    }

    /// The same, where `mcp` says how a thread reaches the server's tools.
    pub async fn open_with(
        agent: &Agent,
        flavor: impl Flavor + 'static,
        input: OpenSession,
        mcp: Arc<McpSessions>,
    ) -> Result<Self, AdapterError> {
        let clock = ManualClock::default();
        let continuations = Arc::new(Continuations::default());
        let wakes = continuations.requests().expect("nobody has them yet");
        let flavor = Arc::new(flavor);
        let adapter = adapter_asking(flavor, agent, &clock, continuations, Arc::clone(&mcp));
        let opened: OpenAdapterSession =
            soon("the session", adapter.open_session(input.clone())).await?;
        let thread = match &input.initial_native_thread_id {
            Some(native) => stored_thread(native),
            None => {
                let ensure = opened.runtime.ensure_thread(EnsureThread {
                    thread_id: input.thread_id.clone(),
                    title: None,
                    model_selection: input.model_selection.clone(),
                    runtime_policy: input.runtime_policy.clone(),
                    provider_session_id: Some(input.provider_session_id.clone()),
                    existing: None,
                    force_new: false,
                });
                soon("the thread", ensure).await?
            }
        };
        Ok(Self {
            agent: agent.clone(),
            clock,
            runtime: opened.runtime,
            thread,
            turn: None,
            mcp,
            events: opened.events,
            wakes,
            turns: 0,
            input,
        })
    }

    /// The next turn of the thread.
    pub fn next_turn(&mut self, text: &str) -> StartTurn {
        self.turns += 1;
        let ordinal = self.turns;
        let id = |kind: &str| json!(format!("{kind}-{ordinal}"));
        let app_thread: Thread = talia_contracts::stored::as_written(|| {
            read(json!({
                "id": "thread-1", "createdBy": "user", "creationSource": "web",
                "projectId": "project-1", "title": "A test",
                "providerInstanceId": "plain", "modelSelection": selection(),
                "runtimeMode": self.input.runtime_policy.runtime_mode,
                "interactionMode": "default", "branch": null, "worktreePath": null,
                "activeProviderThreadId": self.thread.id,
                "lineage": {
                    "parentThreadId": null, "relationshipToParent": null,
                    "rootThreadId": "thread-1",
                },
                "forkedFrom": null, "createdAt": self.thread.created_at,
                "updatedAt": self.thread.created_at, "archivedAt": null,
                "settledOverride": null, "settledAt": null, "lastVisitedAt": null,
                "deletedAt": null,
            }))
        });
        StartTurn {
            thread_id: app_thread.id.clone(),
            app_thread,
            run_id: read(id("run")),
            run_ordinal: ordinal,
            native_thread_has_turns: None,
            provider_turn_ordinal: ordinal,
            restart_continuation_of: None,
            resume: false,
            attempt_id: read(id("attempt")),
            root_node_id: read(id("node")),
            provider_thread: self.thread.clone(),
            message: self.message(text, &format!("message-{ordinal}")),
            inline_context_length: None,
            model_selection: selection(),
            runtime_policy: self.input.runtime_policy.clone(),
            app_context: Vec::new(),
            agent_feedback: None,
        }
    }

    #[must_use]
    pub fn message(&self, text: &str, id: &str) -> TurnMessage {
        TurnMessage {
            message_id: read(json!(id)),
            text: text.to_owned(),
            attachments: Vec::new(),
            created_by: "user".to_owned(),
            creation_source: "web".to_owned(),
            scheduled_task_id: None,
            sender_thread_id: None,
            carried_steers: Vec::new(),
        }
    }

    /// The next turn the agent asks for by itself.
    pub async fn wake(&mut self) -> ContinuationRequest {
        let asked = soon("a turn to be asked for", self.wakes.recv()).await;
        asked.expect("the adapter is there")
    }

    /// Whether a turn was asked for and not yet taken with [`Self::wake`].
    pub async fn was_woken(&mut self) -> bool {
        settle().await;
        !self.wakes.is_empty()
    }

    /// Starts `input` as the turn that was asked for, which sends no prompt.
    pub async fn start_woken(&mut self, mut input: StartTurn) {
        "agent".clone_into(&mut input.message.created_by);
        "provider".clone_into(&mut input.message.creation_source);
        soon("the turn to start", self.runtime.start_turn(input))
            .await
            .expect("the turn starts");
    }

    /// Starts a turn and returns the agent's view of its prompt.
    pub async fn start(&mut self, input: StartTurn) -> Heard {
        soon("the turn to start", self.runtime.start_turn(input))
            .await
            .expect("the turn starts");
        let prompt = self.agent.heard("session/prompt").await;
        let began = self.until(|event| matches!(event, AdapterEvent::TurnUpdated { .. }));
        if let Some(AdapterEvent::TurnUpdated { turn, .. }) = began.await.pop() {
            self.turn = Some(turn.id);
        }
        prompt
    }

    pub async fn event(&mut self) -> AdapterEvent {
        let event = soon("an event", self.events.recv()).await;
        event.expect("the stream is open").expect("no failure")
    }

    /// The events up to and with the first that `wanted` accepts.
    pub async fn until(&mut self, wanted: impl Fn(&AdapterEvent) -> bool) -> Vec<AdapterEvent> {
        let mut events = Vec::new();
        loop {
            let event = self.event().await;
            let done = wanted(&event);
            events.push(event);
            if done {
                return events;
            }
        }
    }

    /// The events that are there once every task has run.
    pub async fn rest(&mut self) -> Vec<AdapterEvent> {
        settle().await;
        let mut events = Vec::new();
        while let Ok(Ok(event)) = self.events.try_recv() {
            events.push(event);
        }
        events
    }

    /// How the running turn ends.
    pub async fn terminal(&mut self) -> TerminalStatus {
        let wanted = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
        match self.until(wanted).await.pop() {
            Some(AdapterEvent::TurnTerminal { status, .. }) => status,
            _ => unreachable!("the last event is the one wanted"),
        }
    }

    /// Stop, as a task of its own: the test plays the agent meanwhile.
    pub fn stop(&self) -> tokio::task::JoinHandle<Result<(), AdapterError>> {
        self.interrupt(true)
    }

    /// What a message that takes the turn's place does first.
    pub fn replace(&self) -> tokio::task::JoinHandle<Result<(), AdapterError>> {
        self.interrupt(false)
    }

    fn interrupt(&self, restart: bool) -> tokio::task::JoinHandle<Result<(), AdapterError>> {
        let runtime = Arc::clone(&self.runtime);
        let input = InterruptTurn {
            provider_thread: self.thread.clone(),
            provider_turn_id: self.turn.clone().expect("a turn has begun"),
            request_runtime_restart: restart,
        };
        tokio::spawn(async move { runtime.interrupt_turn(input).await })
    }
}
