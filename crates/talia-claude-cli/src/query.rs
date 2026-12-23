//! A running session: the SDK's `query()` in streaming-input mode.
//!
//! [`Query`] sends prompts and control requests; [`Messages`] yields what the
//! CLI says, then, if it failed, one error, then ends. Dropping both closes the
//! session.

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::Stream;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::runtime::Handle as Runtime;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::command::{SDK_VERSION, build_command};
use crate::control::{InitializeResponse, InterruptReceipt, McpSetServers, initialize_request};
use crate::error::Error;
use crate::handlers::{
    CanUseTool, ElicitationHandler, ElicitationRequest, HandlerError, HookCallback, HookInput,
    SdkMcpServer, ToolPermissionRequest, UserDialogHandler, UserDialogRequest,
};
use crate::ids::Ids;
use crate::message::{Message, UserMessage};
use crate::options::{Options, PermissionMode};
use crate::transport::{ExitStatus, KILL_AFTER, ProcessControl, Spawner, TERMINATE_AFTER};

/// How long after the last result, with no `idle` from the CLI, stdin may close.
const RUN_END_CEILING: Duration = Duration::from_secs(600);
/// Unclaimed control responses kept, as the SDK keeps them.
const UNMATCHED_MAX: usize = 1024;
/// How long in-process MCP servers have to describe themselves before
/// `initialize` is sent without them.
const MANIFEST_DEADLINE: Duration = Duration::from_millis(250);
/// How long stdout may stay open after the CLI has exited.
const STDOUT_DRAIN: Duration = Duration::from_secs(2);

/// Requests meant for another machine's tools; never answered here.
const REMOTE_SUBTYPES: [&str; 4] = [
    "remote_tool_call",
    "remote_plumbing_call",
    "remote_tools_probe",
    "remote_tools_reannounce",
];

type McpServers = Vec<(String, Arc<dyn SdkMcpServer>)>;

enum Write {
    /// Opens the gate for the lines that were waiting for it.
    Initialize(String),
    /// Waits until `initialize` has been written.
    Gated(String),
    /// Answers to the CLI, written at once.
    Direct(String),
    Close,
}

#[derive(Default)]
struct RunState {
    /// The CLI's last `session_state_changed`.
    session_state: Option<String>,
    result_received: bool,
    run_ended: bool,
    ceiling_at: Option<Instant>,
}

struct Pending {
    answer: oneshot::Sender<Result<Value, Error>>,
    /// Only the answer to `initialize` may carry requests to redeliver.
    initialize: bool,
}

#[derive(Default)]
struct State {
    pending: HashMap<String, Pending>,
    unmatched: VecDeque<(String, Value)>,
    inbound: HashMap<String, (u64, CancellationToken)>,
    inbound_serial: u64,
    messages: Option<mpsc::UnboundedSender<Result<Message, Error>>>,
    /// The caller closed the query.
    closed: bool,
    /// The CLI's stdout has ended.
    gone: bool,
    /// No more prompts.
    input_ended: bool,
    /// No more requests either.
    stdin_closed: bool,
    wrote_prompt: bool,
    run: RunState,
}

struct Handlers {
    can_use_tool: Option<Arc<dyn CanUseTool>>,
    on_elicitation: Option<Arc<dyn ElicitationHandler>>,
    on_user_dialog: Option<Arc<dyn UserDialogHandler>>,
    hooks: HashMap<String, Arc<dyn HookCallback>>,
}

struct Core {
    runtime: Runtime,
    writer: mpsc::UnboundedSender<Write>,
    control: Arc<dyn ProcessControl>,
    ids: Arc<dyn Ids>,
    state: Mutex<State>,
    /// Bumped when the run state changes.
    changed: watch::Sender<u64>,
    initialization: watch::Sender<Option<Result<InitializeResponse, Error>>>,
    handlers: Handlers,
    mcp: Mutex<McpServers>,
    /// Whether the CLI may ask for something, which keeps stdin open.
    has_callbacks: bool,
    ceiling: Duration,
}

/// Closes the session when the last [`Query`] and [`Messages`] are gone.
struct Guard(Arc<Core>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// The handle of a session. Clones share it.
#[derive(Clone)]
pub struct Query {
    core: Arc<Core>,
    _guard: Arc<Guard>,
}

/// What the CLI says, in order.
pub struct Messages {
    receiver: mpsc::UnboundedReceiver<Result<Message, Error>>,
    _guard: Arc<Guard>,
}

impl Messages {
    /// The next message; `None` when the session is over.
    pub async fn next(&mut self) -> Option<Result<Message, Error>> {
        self.receiver.recv().await
    }
}

impl Stream for Messages {
    type Item = Result<Message, Error>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.receiver.poll_recv(context)
    }
}

/// Builds the `hooks` registration and the callbacks its ids stand for.
fn register_hooks(options: &Options) -> (Option<Value>, HashMap<String, Arc<dyn HookCallback>>) {
    let mut callbacks = HashMap::new();
    if options.hooks.is_empty() {
        return (None, callbacks);
    }
    let mut events = Map::new();
    for (event, matchers) in &options.hooks {
        if matchers.is_empty() {
            continue;
        }
        let matchers = matchers
            .iter()
            .map(|matcher| {
                let ids: Vec<Value> = matcher
                    .hooks
                    .iter()
                    .map(|hook| {
                        let id = format!("hook_{}", callbacks.len());
                        callbacks.insert(id.clone(), Arc::clone(hook));
                        Value::String(id)
                    })
                    .collect();
                let mut entry = Map::new();
                if let Some(matcher) = &matcher.matcher {
                    entry.insert("matcher".into(), matcher.clone().into());
                }
                entry.insert("hookCallbackIds".into(), Value::Array(ids));
                if let Some(timeout) = matcher.timeout {
                    entry.insert("timeout".into(), timeout.into());
                }
                Value::Object(entry)
            })
            .collect();
        events.insert(event.clone(), Value::Array(matchers));
    }
    (Some(Value::Object(events)), callbacks)
}

fn env_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

impl Query {
    /// Starts the CLI and sends `initialize`. Must be called inside a tokio
    /// runtime.
    pub fn start(
        options: Options,
        spawner: &dyn Spawner,
        ids: Arc<dyn Ids>,
    ) -> Result<(Self, Messages), Error> {
        let command = build_command(&options)?;
        let ceiling = command
            .env
            .get(std::ffi::OsStr::new("CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS"))
            .and_then(|value| value.to_str())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map_or(RUN_END_CEILING, Duration::from_millis);
        let connection = spawner.spawn(&command, options.on_stderr.clone())?;

        let (writer, writes) = mpsc::unbounded_channel();
        let (messages, receiver) = mpsc::unbounded_channel();
        let (hooks, callbacks) = register_hooks(&options);
        let core = Arc::new(Core {
            runtime: Runtime::current(),
            writer,
            control: connection.control,
            ids,
            state: Mutex::new(State {
                messages: Some(messages),
                ..State::default()
            }),
            changed: watch::Sender::new(0),
            initialization: watch::Sender::new(None),
            handlers: Handlers {
                can_use_tool: options.can_use_tool.clone(),
                on_elicitation: options.on_elicitation.clone(),
                on_user_dialog: options.on_user_dialog.clone(),
                hooks: callbacks,
            },
            mcp: Mutex::new(options.sdk_mcp_servers.clone()),
            has_callbacks: options.has_callbacks(),
            ceiling,
        });

        tokio::spawn(write_task(connection.stdin, writes));
        tokio::spawn(read_task(Arc::clone(&core), connection.stdout));
        start_initialize(&core, options, hooks);

        let guard = Arc::new(Guard(Arc::clone(&core)));
        Ok((
            Self {
                core,
                _guard: Arc::clone(&guard),
            },
            Messages {
                receiver,
                _guard: guard,
            },
        ))
    }

    /// Queues a prompt. It is written after `initialize`.
    pub fn send(&self, message: UserMessage) -> Result<(), Error> {
        let mut line = talia_json::stringify(message.as_value());
        line.push('\n');
        let mut state = self.core.state();
        if state.input_ended || state.gone {
            return Err(Error::Closed);
        }
        state.wrote_prompt = true;
        state.run.run_ended = false;
        state.run.result_received = false;
        state.run.ceiling_at = None;
        // Sent under the lock so that prompts keep the order of these updates.
        let sent = self.core.writer.send(Write::Gated(line));
        drop(state);
        self.core.notify();
        sent.map_err(|_| Error::Closed)
    }

    /// No more prompts. Stdin closes once the CLI can no longer need an answer
    /// from this client: at once without callbacks, otherwise when the run ends.
    pub fn end_input(&self) {
        let wait = {
            let mut state = self.core.state();
            if state.input_ended {
                return;
            }
            state.input_ended = true;
            state.wrote_prompt && self.core.has_callbacks
        };
        let core = Arc::clone(&self.core);
        self.core.runtime.spawn(async move {
            if wait {
                core.run_end().await;
            }
            core.close_stdin();
        });
    }

    /// Ends the session: stdin closes, then `SIGTERM` after two seconds and
    /// `SIGKILL` five seconds later if the CLI is still there. Pending requests
    /// fail and the message stream ends.
    pub fn close(&self) {
        self.core.close();
    }

    /// `SIGKILL` to the CLI and everything it started, for one that no longer
    /// answers.
    pub fn kill(&self) {
        self.core.control.kill();
    }

    /// Waits for the CLI to exit.
    pub async fn wait_exit(&self) -> ExitStatus {
        self.core.control.wait().await
    }

    /// [`ProcessControl::gone`](crate::transport::ProcessControl::gone).
    pub fn gone(&self) -> impl Future<Output = ()> + Send + use<> {
        self.core.control.gone()
    }

    /// The process id of the CLI, when there is a process.
    pub fn pid(&self) -> Option<u32> {
        self.core.control.pid()
    }

    /// The CLI's recent stderr.
    pub async fn stderr_tail(&self) -> String {
        self.core.control.stderr_tail().await
    }

    /// The answer to `initialize`.
    pub async fn initialization_result(&self) -> Result<InitializeResponse, Error> {
        let mut receiver = self.core.initialization.subscribe();
        let result = receiver
            .wait_for(Option::is_some)
            .await
            .map_err(|_| Error::Closed)?;
        result.clone().unwrap_or(Err(Error::Closed))
    }

    /// Sends any control request and returns the response body, `null` if the
    /// CLI sent none. Dropping the future forgets the request without telling
    /// the CLI.
    pub async fn request(&self, request: Value) -> Result<Value, Error> {
        self.core.start_request(request, false)?.answer().await
    }

    /// [`Self::request`] with a time limit. Like upstream, running out of time
    /// does not cancel the request in the CLI.
    pub async fn request_with_timeout(
        &self,
        request: Value,
        limit: Duration,
    ) -> Result<Value, Error> {
        tokio::time::timeout(limit, self.request(request))
            .await
            .unwrap_or(Err(Error::Timeout))
    }

    /// [`Self::request`] that sends `control_cancel_request` when `cancel`
    /// fires.
    pub async fn request_cancellable(
        &self,
        request: Value,
        cancel: CancellationToken,
    ) -> Result<Value, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let pending = self.core.start_request(request, false)?;
        let id = pending.id.clone();
        tokio::select! {
            answer = pending.answer() => answer,
            () = cancel.cancelled() => {
                let cancel = json!({"type": "control_cancel_request", "request_id": id});
                let _ = self.core.writer.send(Write::Gated(line_of(&cancel)));
                Err(Error::Cancelled)
            }
        }
    }

    async fn done(&self, request: Value) -> Result<(), Error> {
        self.request(request).await.map(drop)
    }

    /// Stops the running turn. `cancel_queued` also drops queued prompts. The
    /// receipt is absent from CLIs that do not send one.
    pub async fn interrupt(&self, cancel_queued: bool) -> Result<Option<InterruptReceipt>, Error> {
        let mut request = json!({"subtype": "interrupt"});
        if cancel_queued {
            request["cancel_queued"] = true.into();
        }
        let response = self.request(request).await?;
        Ok(response
            .get("still_queued")
            .is_some_and(Value::is_array)
            .then(|| serde_json::from_value(response).unwrap_or_default()))
    }

    pub async fn set_permission_mode(&self, mode: PermissionMode) -> Result<(), Error> {
        self.done(json!({"subtype": "set_permission_mode", "mode": mode.as_str()}))
            .await
    }

    /// `None` returns to the default model.
    pub async fn set_model(&self, model: Option<&str>) -> Result<(), Error> {
        let mut request = json!({"subtype": "set_model"});
        if let Some(model) = model {
            request["model"] = model.into();
        }
        self.done(request).await
    }

    /// `None` returns to the default budget; `Some(0)` turns thinking off.
    pub async fn set_max_thinking_tokens(
        &self,
        tokens: Option<u64>,
        display: Option<&str>,
    ) -> Result<(), Error> {
        let mut request =
            json!({"subtype": "set_max_thinking_tokens", "max_thinking_tokens": tokens});
        if let Some(display) = display {
            request["thinking_display"] = display.into();
        }
        self.done(request).await
    }

    /// Merges settings into the session; a `null` value clears a key.
    pub async fn apply_flag_settings(&self, settings: Value) -> Result<(), Error> {
        self.done(json!({"subtype": "apply_flag_settings", "settings": settings}))
            .await
    }

    pub async fn get_settings(&self) -> Result<Value, Error> {
        self.request(json!({"subtype": "get_settings"})).await
    }

    pub async fn get_context_usage(&self, detail: Option<&str>) -> Result<Value, Error> {
        let mut request = json!({"subtype": "get_context_usage"});
        if let Some(detail) = detail {
            request["detail"] = detail.into();
        }
        self.request(request).await
    }

    pub async fn get_usage(&self, skip_behaviors: bool) -> Result<Value, Error> {
        let mut request = json!({"subtype": "get_usage"});
        if skip_behaviors {
            request["skip_behaviors"] = true.into();
        }
        self.request(request).await
    }

    pub async fn stop_task(&self, task_id: &str) -> Result<(), Error> {
        self.done(json!({"subtype": "stop_task", "task_id": task_id}))
            .await
    }

    /// Moves the foreground task of a tool call, or every one, to the
    /// background. `false` when there was none.
    pub async fn background_tasks(&self, tool_use_id: Option<&str>) -> Result<bool, Error> {
        let mut request = json!({"subtype": "background_tasks"});
        if let Some(id) = tool_use_id {
            request["tool_use_id"] = id.into();
        }
        let response = self.request(request).await?;
        Ok(response
            .get("backgrounded")
            .and_then(Value::as_bool)
            .unwrap_or(true))
    }

    pub async fn get_task_output(&self, task_id: &str) -> Result<Value, Error> {
        self.request(json!({"subtype": "get_task_output", "task_id": task_id}))
            .await
    }

    /// Removes a queued prompt. `false` when it was no longer queued.
    pub async fn cancel_async_message(&self, message_uuid: &str) -> Result<bool, Error> {
        let response = self
            .request(json!({"subtype": "cancel_async_message", "message_uuid": message_uuid}))
            .await?;
        Ok(response.get("cancelled").and_then(Value::as_bool) == Some(true))
    }

    /// Replaces the servers added at run time: `servers` are process, http and
    /// sse configurations, `sdk_servers` live in this process.
    pub async fn set_mcp_servers(
        &self,
        servers: Vec<(String, Value)>,
        sdk_servers: McpServers,
    ) -> Result<McpSetServers, Error> {
        let mut all = Map::new();
        all.extend(servers);
        for (name, _) in &sdk_servers {
            all.insert(name.clone(), json!({"type": "sdk", "name": name}));
        }
        *self.core.mcp() = sdk_servers;
        let response = self
            .request(json!({"subtype": "mcp_set_servers", "servers": all}))
            .await?;
        serde_json::from_value(response).map_err(|error| Error::Response {
            subtype: "mcp_set_servers",
            message: error.to_string(),
        })
    }

    /// The state of every MCP server.
    pub async fn mcp_server_status(&self) -> Result<Vec<Value>, Error> {
        let response = self.request(json!({"subtype": "mcp_status"})).await?;
        match response.get("mcpServers") {
            Some(Value::Array(servers)) => Ok(servers.clone()),
            _ => Err(Error::Response {
                subtype: "mcp_status",
                message: "mcpServers is not a list".to_owned(),
            }),
        }
    }

    pub async fn reconnect_mcp_server(&self, name: &str) -> Result<(), Error> {
        self.done(json!({"subtype": "mcp_reconnect", "serverName": name}))
            .await
    }

    pub async fn toggle_mcp_server(&self, name: &str, enabled: bool) -> Result<(), Error> {
        self.done(json!({"subtype": "mcp_toggle", "serverName": name, "enabled": enabled}))
            .await
    }

    pub async fn read_mcp_resource(&self, server: &str, uri: &str) -> Result<Value, Error> {
        self.request(json!({"subtype": "mcp_read_resource", "serverName": server, "uri": uri}))
            .await
    }

    /// Calls an MCP tool without the model, as upstream does for tool UIs.
    pub async fn mcp_call(&self, tool: &str, arguments: Value) -> Result<Value, Error> {
        self.request(json!({
            "subtype": "mcp_call",
            "tool": tool,
            "arguments": arguments,
            "result_not_for_model": true,
        }))
        .await
    }

    pub async fn mcp_authenticate(&self, server: &str) -> Result<Value, Error> {
        self.request(json!({"subtype": "mcp_authenticate", "serverName": server}))
            .await
    }

    pub async fn mcp_oauth_callback_url(
        &self,
        server: &str,
        callback_url: &str,
    ) -> Result<Value, Error> {
        self.request(json!({
            "subtype": "mcp_oauth_callback_url",
            "serverName": server,
            "callbackUrl": callback_url,
        }))
        .await
    }

    pub async fn rename_session(&self, title: &str) -> Result<(), Error> {
        self.done(json!({"subtype": "rename_session", "title": title, "source": "host"}))
            .await
    }

    pub async fn list_permission_rules(&self) -> Result<Value, Error> {
        self.request(json!({"subtype": "list_permission_rules"}))
            .await
    }

    pub async fn reload_skills(&self) -> Result<Value, Error> {
        self.request(json!({"subtype": "reload_skills"})).await
    }

    /// Sends a message an in-process MCP server starts itself, such as
    /// `notifications/tools/list_changed`.
    pub fn send_mcp_message(&self, server: &str, message: Value) -> Result<(), Error> {
        if self.core.state().stdin_closed {
            return Err(Error::Closed);
        }
        let line = json!({
            "type": "control_request",
            "request_id": self.core.ids.uuid(),
            "request": {"subtype": "mcp_message", "server_name": server, "message": message},
        });
        self.core
            .writer
            .send(Write::Gated(line_of(&line)))
            .map_err(|_| Error::Closed)
    }
}

fn line_of(value: &Value) -> String {
    let mut line = talia_json::stringify(value);
    line.push('\n');
    line
}

/// A control request that has been queued for writing.
struct PendingRequest {
    core: Arc<Core>,
    id: String,
    receiver: oneshot::Receiver<Result<Value, Error>>,
}

impl PendingRequest {
    async fn answer(mut self) -> Result<Value, Error> {
        let envelope = (&mut self.receiver).await.unwrap_or(Err(Error::Closed))?;
        if envelope.get("subtype").and_then(Value::as_str) == Some("success") {
            Ok(envelope.get("response").cloned().unwrap_or(Value::Null))
        } else {
            let message = envelope
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Control request failed");
            Err(Error::Control(message.to_owned()))
        }
    }
}

impl Drop for PendingRequest {
    fn drop(&mut self) {
        self.core.state().pending.remove(&self.id);
    }
}

impl Core {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mcp(&self) -> MutexGuard<'_, McpServers> {
        self.mcp.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mcp_server(&self, name: &str) -> Option<Arc<dyn SdkMcpServer>> {
        self.mcp()
            .iter()
            .find(|(server, _)| server == name)
            .map(|(_, server)| Arc::clone(server))
    }

    fn notify(&self) {
        self.changed.send_modify(|version| *version += 1);
    }

    fn start_request(
        self: &Arc<Self>,
        request: Value,
        initialize: bool,
    ) -> Result<PendingRequest, Error> {
        let id = self.ids.request_id();
        let line = line_of(&json!({
            "request_id": id,
            "type": "control_request",
            "request": request,
        }));
        let (answer, receiver) = oneshot::channel();
        {
            let mut state = self.state();
            if state.closed || state.gone || state.stdin_closed {
                return Err(Error::Closed);
            }
            if let Some(at) = state.unmatched.iter().position(|(other, _)| *other == id)
                && let Some((_, envelope)) = state.unmatched.remove(at)
            {
                let _ = answer.send(Ok(envelope));
            } else {
                state
                    .pending
                    .insert(id.clone(), Pending { answer, initialize });
            }
            let write = if initialize {
                Write::Initialize(line)
            } else {
                Write::Gated(line)
            };
            self.writer.send(write).map_err(|_| Error::Closed)?;
        }
        Ok(PendingRequest {
            core: Arc::clone(self),
            id,
            receiver,
        })
    }

    fn deliver_response(self: &Arc<Self>, envelope: Value) {
        let Some(id) = envelope.get("request_id").and_then(Value::as_str) else {
            return;
        };
        let id = id.to_owned();
        let redeliver = {
            let mut state = self.state();
            match state.pending.remove(&id) {
                Some(pending) => {
                    let redeliver: Vec<Value> = if pending.initialize {
                        [
                            "pending_permission_requests",
                            "pending_user_dialog_requests",
                        ]
                        .iter()
                        .filter_map(|key| envelope.get(*key).and_then(Value::as_array))
                        .flatten()
                        .cloned()
                        .collect()
                    } else {
                        Vec::new()
                    };
                    let _ = pending.answer.send(Ok(envelope));
                    redeliver
                }
                None => {
                    state.unmatched.retain(|(other, _)| *other != id);
                    if state.unmatched.len() >= UNMATCHED_MAX {
                        state.unmatched.pop_front();
                    }
                    state.unmatched.push_back((id, envelope));
                    Vec::new()
                }
            }
        };
        for request in redeliver {
            self.handle_control_request(request);
        }
    }

    fn handle_control_request(self: &Arc<Self>, mut message: Value) {
        let Some(id) = message.get("request_id").and_then(Value::as_str) else {
            return;
        };
        let id = id.to_owned();
        let request = message
            .get_mut("request")
            .map(Value::take)
            .unwrap_or_default();
        let cancel = CancellationToken::new();
        let serial = {
            let mut state = self.state();
            if state.closed || state.inbound.contains_key(&id) {
                return;
            }
            state.inbound_serial += 1;
            let serial = state.inbound_serial;
            state.inbound.insert(id.clone(), (serial, cancel.clone()));
            serial
        };
        let core = Arc::clone(self);
        tokio::spawn(async move {
            let outcome = core.answer(&id, request, cancel).await;
            let closed = {
                let mut state = core.state();
                if state.inbound.get(&id).is_some_and(|(s, _)| *s == serial) {
                    state.inbound.remove(&id);
                }
                state.closed
            };
            if closed {
                return;
            }
            let response = match outcome {
                Ok(None) => return,
                Ok(Some(body)) => {
                    let mut response = Map::new();
                    response.insert("subtype".into(), "success".into());
                    response.insert("request_id".into(), id.into());
                    if let Some(body) = body.0 {
                        response.insert("response".into(), body);
                    }
                    response
                }
                Err(error) => {
                    let mut response = Map::new();
                    response.insert("subtype".into(), "error".into());
                    response.insert("request_id".into(), id.into());
                    response.insert("error".into(), error.0.into());
                    response
                }
            };
            let line = line_of(&json!({"type": "control_response", "response": response}));
            let _ = core.writer.send(Write::Direct(line));
        });
    }

    /// Answers one request of the CLI. `Ok(None)` stays silent.
    async fn answer(
        &self,
        request_id: &str,
        request: Value,
        cancel: CancellationToken,
    ) -> Result<Option<Body>, HandlerError> {
        fn parse<T: serde::de::DeserializeOwned>(request: &Value) -> Result<T, HandlerError> {
            T::deserialize(request).map_err(|error| HandlerError(error.to_string()))
        }
        let text = |key: &str| request.get(key).and_then(Value::as_str);
        let fail = |message: String| Err(HandlerError(message));
        let subtype = text("subtype").unwrap_or("undefined");
        if REMOTE_SUBTYPES.contains(&subtype) {
            return Ok(None);
        }
        match subtype {
            "can_use_tool" => {
                let Some(handler) = &self.handlers.can_use_tool else {
                    return fail("canUseTool callback is not provided.".to_owned());
                };
                let mut permission: ToolPermissionRequest = parse(&request)?;
                permission.request_id = request_id.to_owned();
                let tool_use_id = permission.tool_use_id.clone();
                let result = handler.can_use_tool(permission, cancel).await?;
                Ok(result.map(|result| Body(Some(result.into_value(&tool_use_id)))))
            }
            "hook_callback" => {
                let id = text("callback_id").unwrap_or("undefined");
                let Some(hook) = self.handlers.hooks.get(id) else {
                    return fail(format!("No hook callback found for ID: {id}"));
                };
                let input = HookInput {
                    raw: request.get("input").cloned().unwrap_or(Value::Null),
                };
                let tool_use_id = text("tool_use_id").map(str::to_owned);
                Ok(Some(Body(hook.call(input, tool_use_id, cancel).await?)))
            }
            "mcp_message" => {
                let name = text("server_name").unwrap_or("undefined");
                let Some(server) = self.mcp_server(name) else {
                    return fail(format!("SDK MCP server not found: {name}"));
                };
                let message = request.get("message").cloned().unwrap_or(Value::Null);
                let is_request = message.get("method").is_some()
                    && message.get("id").is_some_and(|id| !id.is_null());
                let reply = if is_request {
                    server.handle(message).await?
                } else {
                    // A notification has no reply, so a failure has no reader.
                    let _ = server.handle(message).await;
                    json!({"jsonrpc": "2.0", "result": {}, "id": 0})
                };
                Ok(Some(Body(Some(json!({"mcp_response": reply})))))
            }
            "elicitation" => {
                let Some(handler) = &self.handlers.on_elicitation else {
                    return Ok(Some(Body(Some(json!({"action": "decline"})))));
                };
                let elicitation: ElicitationRequest = parse(&request)?;
                let result = handler
                    .elicit(elicitation, request_id.to_owned(), cancel)
                    .await?;
                Ok(result.map(|result| Body(Some(result.into_value()))))
            }
            "request_user_dialog" => {
                let Some(handler) = &self.handlers.on_user_dialog else {
                    return Ok(None);
                };
                let dialog: UserDialogRequest = parse(&request)?;
                let result = handler.show(dialog, request_id.to_owned(), cancel).await?;
                Ok(result.map(|result| Body(Some(result.into_value()))))
            }
            "oauth_token_refresh" => fail("getOAuthToken callback is not provided.".to_owned()),
            "host_auth_token_refresh" => {
                fail("getHostAuthToken callback is not provided.".to_owned())
            }
            "remote_control_work_secret" => {
                fail("refreshWorkSecret callback is not provided.".to_owned())
            }
            other => fail(format!("Unsupported control request subtype: {other}")),
        }
    }

    fn end_run(&self, state: &mut State) {
        if !state.run.run_ended {
            state.run.run_ended = true;
            state.run.ceiling_at = None;
        }
    }

    fn arm_ceiling(&self, state: &mut State) {
        state.run.ceiling_at = None;
        if !state.run.run_ended && !state.closed && !self.ceiling.is_zero() {
            state.run.ceiling_at = Some(Instant::now() + self.ceiling);
        }
    }

    /// Waits until the CLI has finished what the prompts started.
    async fn run_end(&self) {
        let mut changed = self.changed.subscribe();
        loop {
            let deadline = {
                let state = self.state();
                if state.closed || state.gone || state.run.run_ended {
                    return;
                }
                state.run.ceiling_at
            };
            match deadline {
                Some(at) => tokio::select! {
                    _ = changed.changed() => {}
                    () = tokio::time::sleep_until(at) => {
                        let mut state = self.state();
                        if state.run.ceiling_at == Some(at) {
                            self.end_run(&mut state);
                        }
                    }
                },
                None => {
                    if changed.changed().await.is_err() {
                        return;
                    }
                }
            }
        }
    }

    fn close_stdin(&self) {
        self.state().stdin_closed = true;
        let _ = self.writer.send(Write::Close);
    }

    fn close(&self) {
        {
            let mut state = self.state();
            if state.closed {
                return;
            }
            state.closed = true;
            state.input_ended = true;
            for (_, (_, cancel)) in state.inbound.drain() {
                cancel.cancel();
            }
            for (_, pending) in state.pending.drain() {
                let _ = pending.answer.send(Err(Error::Closed));
            }
            state.unmatched.clear();
            state.messages = None;
        }
        self.initialization.send_if_modified(|result| {
            let unset = result.is_none();
            if unset {
                *result = Some(Err(Error::Closed));
            }
            unset
        });
        self.notify();
        self.close_stdin();
        let control = Arc::clone(&self.control);
        self.runtime.spawn(async move {
            if tokio::time::timeout(TERMINATE_AFTER, control.wait())
                .await
                .is_err()
            {
                control.terminate();
                if tokio::time::timeout(KILL_AFTER, control.wait())
                    .await
                    .is_err()
                {
                    control.kill();
                }
            }
        });
    }
}

/// The body of a success response; `None` leaves `response` out.
struct Body(Option<Value>);

async fn write_task(
    mut stdin: Box<dyn AsyncWrite + Send + Unpin>,
    mut writes: mpsc::UnboundedReceiver<Write>,
) {
    let mut held: Vec<String> = Vec::new();
    let mut initialized = false;
    while let Some(write) = writes.recv().await {
        let lines = match write {
            Write::Initialize(line) => {
                initialized = true;
                let mut lines = vec![line];
                lines.append(&mut held);
                lines
            }
            Write::Gated(line) if initialized => vec![line],
            Write::Gated(line) => {
                held.push(line);
                continue;
            }
            Write::Direct(line) => vec![line],
            Write::Close => break,
        };
        for line in lines {
            // A broken pipe shows up as the CLI's exit.
            if stdin.write_all(line.as_bytes()).await.is_ok() {
                let _ = stdin.flush().await;
            }
        }
    }
    let _ = stdin.shutdown().await;
}

fn start_initialize(core: &Arc<Core>, options: Options, hooks: Option<Value>) {
    let capture = !core.mcp().is_empty()
        && !std::env::var("CLAUDE_AGENT_SDK_DISABLE_MCP_MANIFESTS")
            .is_ok_and(|value| env_truthy(&value));
    let core = Arc::clone(core);
    let finish = |core: Arc<Core>, pending: Result<PendingRequest, Error>| async move {
        let result = match pending {
            Ok(pending) => pending.answer().await.map(|raw| InitializeResponse { raw }),
            Err(error) => Err(error),
        };
        core.initialization.send_if_modified(|slot| {
            let unset = slot.is_none();
            if unset {
                *slot = Some(result);
            }
            unset
        });
    };
    if capture {
        tokio::spawn(async move {
            let manifests = capture_manifests(&core).await;
            let request = initialize_request(&options, hooks, manifests);
            let pending = core.start_request(request, true);
            finish(core, pending).await;
        });
    } else {
        // Queued before `start` returns, so it is the first line written.
        let request = initialize_request(&options, hooks, None);
        let pending = core.start_request(request, true);
        tokio::spawn(finish(core, pending));
    }
}

/// Handshakes with each in-process server so that the CLI need not.
async fn capture_manifests(core: &Core) -> Option<Value> {
    let servers: McpServers = core.mcp().clone();
    let captured: Mutex<HashMap<String, Value>> = Mutex::new(HashMap::new());
    let captures = servers.iter().map(|(name, server)| {
        let captured = &captured;
        async move {
            if let Some(manifest) = capture_manifest(server.as_ref()).await {
                captured
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(name.clone(), manifest);
            }
        }
    });
    let _ = tokio::time::timeout(MANIFEST_DEADLINE, futures_util::future::join_all(captures)).await;
    let mut captured = captured
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    let manifests: Map<String, Value> = servers
        .iter()
        .filter_map(|(name, _)| Some((name.clone(), captured.remove(name)?)))
        .collect();
    (!manifests.is_empty()).then(|| Value::Object(manifests))
}

async fn capture_manifest(server: &dyn SdkMcpServer) -> Option<Value> {
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": "sdk-manifest-capture:initialize",
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {
                "name": "claude-code",
                "title": "Claude Code",
                "description": "Anthropic's agentic coding tool",
                "websiteUrl": "https://claude.com/claude-code",
                "version": SDK_VERSION,
            },
        },
    });
    let initialized = server
        .handle(initialize)
        .await
        .ok()?
        .get_mut("result")?
        .take();
    let _ = server
        .handle(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .await;
    let has_tools = initialized
        .get("capabilities")
        .and_then(|capabilities| capabilities.get("tools"))
        .is_some_and(|tools| !tools.is_null());
    let mut tools = None;
    if has_tools {
        let list = json!({
            "jsonrpc": "2.0",
            "id": "sdk-manifest-capture:tools-list",
            "method": "tools/list",
        });
        let result = server.handle(list).await.ok()?.get_mut("result")?.take();
        if result.get("nextCursor").is_none() {
            tools = Some(result);
        }
    }
    let mut manifest = Map::new();
    manifest.insert("initializeResult".into(), initialized);
    if let Some(tools) = tools {
        manifest.insert("toolsListResult".into(), tools);
    }
    Some(Value::Object(manifest))
}

/// What the stream has said about why the CLI might fail.
#[derive(Default)]
struct FailureText {
    last: Option<String>,
    startup_reason: Option<String>,
    before_model_less: Option<String>,
    model_less: bool,
}

impl FailureText {
    fn take_result(&mut self, message: &Value) {
        let text = |key: &str| message.get(key).and_then(Value::as_str);
        let is_error = message.get("is_error").and_then(Value::as_bool) == Some(true);
        let success = text("subtype") == Some("success");
        let error = if !is_error {
            None
        } else if success {
            text("result").map(str::to_owned)
        } else {
            message
                .get("errors")
                .and_then(Value::as_array)
                .map(|errors| {
                    errors
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|error| !error.is_empty())
                        .collect::<Vec<_>>()
                        .join("; ")
                })
        };
        self.last = error.filter(|error| !error.is_empty());
        self.startup_reason = is_error
            .then(|| text("startup_failure_reason").map(str::to_owned))
            .flatten();
        self.model_less = success
            && !is_error
            && message.get("num_turns").and_then(Value::as_u64) == Some(0)
            && text("result") == Some("");
        if !self.model_less {
            self.before_model_less.clone_from(&self.last);
        }
    }

    fn message(&self) -> Option<&String> {
        self.last.as_ref().or(if self.model_less {
            self.before_model_less.as_ref()
        } else {
            None
        })
    }
}

impl Core {
    /// Follows the run and the failure text; `false` keeps the line to itself.
    fn track(&self, message: &Value, failure: &mut FailureText) -> bool {
        let text = |key: &str| message.get(key).and_then(Value::as_str);
        let kind = text("type").unwrap_or("");
        let subtype = text("subtype").unwrap_or("");
        let system = kind == "system";
        if (system
            && matches!(
                subtype,
                "post_turn_summary" | "task_summary" | "session_metadata"
            ))
            || matches!(kind, "active_goal" | "autocompact_state")
        {
            return true;
        }
        let mut deliver = true;
        if kind == "result" {
            failure.take_result(message);
            let mut state = self.state();
            state.run.result_received = true;
            if state
                .run
                .session_state
                .as_deref()
                .is_none_or(|s| s == "idle")
                || !self.has_callbacks
            {
                self.end_run(&mut state);
            } else {
                self.arm_ceiling(&mut state);
            }
        } else if system && subtype == "session_state_changed" {
            let session = text("state").map(str::to_owned);
            let mut state = self.state();
            if session.as_deref() == Some("idle") {
                if state.run.result_received {
                    self.end_run(&mut state);
                }
            } else {
                state.run.run_ended = false;
                if session.as_deref() == Some("requires_action") {
                    state.run.ceiling_at = None;
                } else if state.run.result_received {
                    self.arm_ceiling(&mut state);
                }
            }
            state.run.session_state = session;
            deliver = message.get("sdk_host_only").and_then(Value::as_bool) != Some(true);
        } else if !(system && subtype == "session_writes_lost") {
            failure.last = None;
            failure.startup_reason = None;
            if system && subtype == "init" {
                failure.model_less = false;
            } else if !system || subtype == "compact_boundary" {
                failure.before_model_less = None;
                failure.model_less = false;
            }
            if matches!(kind, "assistant" | "stream_event")
                && message.get("parent_tool_use_id") == Some(&Value::Null)
            {
                let mut state = self.state();
                state.run.run_ended = false;
                state.run.ceiling_at = None;
            }
            return true;
        } else {
            return true;
        }
        self.notify();
        deliver
    }

    fn handle_line(self: &Arc<Self>, line: &[u8], failure: &mut FailureText) {
        let text = String::from_utf8_lossy(line);
        if text.trim().is_empty() {
            return;
        }
        // The CLI, or something it runs, may print what is not JSON.
        let Ok(mut value) = talia_json::parse(&text) else {
            return;
        };
        match value.get("type").and_then(Value::as_str) {
            Some("control_response") => {
                if let Some(response) = value.get_mut("response") {
                    self.deliver_response(response.take());
                }
            }
            Some("control_request") => self.handle_control_request(value),
            Some("control_cancel_request") => {
                if let Some(id) = value.get("request_id").and_then(Value::as_str)
                    && let Some((_, cancel)) = self.state().inbound.remove(id)
                {
                    cancel.cancel();
                }
            }
            Some("keep_alive" | "transcript_mirror") => {}
            _ => {
                if self.track(&value, failure)
                    && let Some(messages) = &self.state().messages
                {
                    let _ = messages.send(Ok(Message::new(value)));
                }
            }
        }
    }

    /// Stdout has ended and the CLI has exited.
    fn finish(&self, error: Option<Error>) {
        {
            let mut state = self.state();
            state.gone = true;
            state.input_ended = true;
            if state.closed {
                return;
            }
            for (_, pending) in state.pending.drain() {
                let _ = pending
                    .answer
                    .send(Err(error.clone().unwrap_or(Error::Closed)));
            }
            for (_, (_, cancel)) in state.inbound.drain() {
                cancel.cancel();
            }
            if let Some(messages) = state.messages.take()
                && let Some(error) = error.clone()
            {
                let _ = messages.send(Err(error));
            }
        }
        self.initialization.send_if_modified(|result| {
            let unset = result.is_none();
            if unset {
                *result = Some(Err(error.clone().unwrap_or(Error::Closed)));
            }
            unset
        });
        self.notify();
        self.close_stdin();
    }
}

async fn read_task(core: Arc<Core>, stdout: Box<dyn AsyncRead + Send + Unpin>) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    let mut failure = FailureText::default();
    let control = Arc::clone(&core.control);
    let mut exit = control.wait();
    let mut exited: Option<(ExitStatus, Instant)> = None;
    loop {
        let deadline = exited.map(|(_, deadline)| deadline);
        tokio::select! {
            biased;
            read = reader.read_until(b'\n', &mut line) => {
                let ended = !matches!(read, Ok(length) if length > 0);
                if !line.is_empty() {
                    core.handle_line(&line, &mut failure);
                    line.clear();
                }
                if ended {
                    break;
                }
            }
            status = &mut exit, if exited.is_none() => {
                exited = Some((status, Instant::now() + STDOUT_DRAIN));
            }
            () = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => break,
        }
    }
    let status = match exited {
        Some((status, _)) => status,
        None => exit.await,
    };
    let error = if status.success() {
        None
    } else {
        let stderr = control.stderr_tail().await;
        Some(match failure.message() {
            Some(message) => Error::ErrorResult {
                message: message.clone(),
                startup_failure_reason: failure.startup_reason.clone(),
                status,
                stderr,
            },
            None => Error::Exited { status, stderr },
        })
    };
    core.finish(error);
}
