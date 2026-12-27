//! Opening a session, its `muse serve`, and the native session of its thread
//! (`openSession`, `launchHost`, `request` and `register` of `adapter.ts`).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_model::*;
use talia_provider::{AdapterError, McpCapability, NativeLog, OpenAdapterSession, OpenSession};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use super::{Inbox, Shared, State, patched, pump, record, runtime};
use crate::adapter::{Instance, capabilities};
use crate::msp::{Command, Connection, MspError, REQUEST_TIMEOUT};
use crate::protocol;
use crate::serve::{self, Serve};

const STARTUP: Duration = Duration::from_secs(20);

/// `museCanonicalPath`: the path as the disk spells it, which Muse validates.
pub(super) async fn canonical(path: &str) -> String {
    match tokio::fs::canonicalize(path).await {
        Ok(real) => real.display().to_string(),
        Err(_) => path.to_owned(),
    }
}

/// A `muse serve`, greeted, and whether it takes MCP servers of a session.
async fn start(
    instance: &Instance,
    thread: &ThreadId,
    environment: &serve::EnvOfSession,
    cwd: &str,
    runtime_mode: &str,
    epoch: u64,
    inbox: mpsc::UnboundedSender<Inbox>,
) -> Result<(Connection, bool), MspError> {
    let serve = Serve {
        runtime_mode: Some(runtime_mode),
        ..Serve::default()
    };
    let args = serve.args();
    let launched = instance.host.scopes.wrap(talia_agent_scope::Launch {
        command: &instance.settings.binary_path,
        args: &args,
        name: "muse",
        thread: Some(thread.as_str()),
        env: environment,
        survives_restart: false,
        shared: false,
    });
    let launched = launched.await;
    let connection = Connection::spawn(
        &Command {
            program: &launched.command,
            args: &launched.args,
            env: environment,
            cwd: Some(Path::new(cwd)),
        },
        Arc::clone(&instance.host.env.clock),
        Arc::clone(&instance.host.env.uuids),
        move |event| {
            let _ = inbox.send(Inbox::Muse { epoch, event });
        },
    )?;
    if let Some(unit) = launched.unit {
        instance.host.scopes.stop_after(unit, connection.gone());
    }
    match connection
        .initialize(serve.initialize_params(), STARTUP)
        .await
    {
        Ok(greeted) => {
            let mcp = greeted
                .granted_capabilities
                .iter()
                .any(|it| it == "sessionMcp");
            Ok((connection, mcp))
        }
        Err(error) => {
            connection.close().await;
            Err(error)
        }
    }
}

pub(crate) async fn open(
    instance: Arc<Instance>,
    input: OpenSession,
) -> Result<OpenAdapterSession, AdapterError> {
    let driver = instance.driver.clone();
    let refused = |detail: &str| AdapterError::Protocol {
        driver: instance.driver.clone(),
        detail: detail.to_owned(),
        reason: None,
        payload: None,
        cause: None,
    };
    if !instance.settings.enabled {
        return Err(refused("Muse Code is disabled"));
    }
    if json!(input.runtime_policy.interaction_mode) == "plan" {
        return Err(refused("Muse Code does not support dedicated Plan mode"));
    }
    let requested = input
        .runtime_policy
        .cwd
        .clone()
        .unwrap_or_else(|| instance.host.cwd.display().to_string());
    let cwd = canonical(&requested).await;
    let mut environment = instance.env.clone();
    for (name, value) in &input.runtime_policy.environment {
        environment.insert(name.into(), value.reveal().into());
    }
    environment.insert(
        "T3CODE_THREAD_ID".into(),
        input.thread_id.to_string().into(),
    );
    let runtime_mode = json!(input.runtime_policy.runtime_mode);
    let runtime_mode = runtime_mode.as_str().unwrap_or_default().to_owned();
    let (inbox, received) = mpsc::unbounded_channel();
    let (connection, session_mcp) = start(
        &instance,
        &input.thread_id,
        &environment,
        &cwd,
        &runtime_mode,
        1,
        inbox.clone(),
    )
    .await
    .map_err(|error| AdapterError::OpenSession {
        driver: driver.clone(),
        session: input.provider_session_id.clone(),
        requires_sign_in: false,
        cause: Some(talia_kernel::cause(error)),
    })?;
    let now = instance.host.env.now();
    let session: ProviderSession = record(
        &driver,
        json!({
            "id": input.provider_session_id,
            "driver": driver,
            "providerInstanceId": instance.id,
            "status": "ready",
            "cwd": cwd,
            "model": input.model_selection.model,
            "capabilities": capabilities(),
            "createdAt": now,
            "updatedAt": now,
            "lastError": null,
        }),
    )?;
    let (out, mut waiting) = mpsc::unbounded_channel();
    // Upstream's queue has no limit; the forwarder gives the consumer its
    // bounded stream without making the pump wait.
    let (sender, receiver) = mpsc::channel(256);
    tokio::spawn(async move {
        while let Some(event) = waiting.recv().await {
            if sender.send(event).await.is_err() {
                break;
            }
        }
    });
    let shown = Arc::new(StdMutex::new(session.clone()));
    let wake = Arc::new(StdMutex::new(None));
    let state = State {
        driver,
        instance: instance.id.clone(),
        env: instance.host.env.clone(),
        thread_id: input.thread_id.clone(),
        session_id: input.provider_session_id.clone(),
        runtime_mode: runtime_mode.clone(),
        out: Some(out),
        inbox,
        session: session.clone(),
        shown: Arc::clone(&shown),
        thread: None,
        native_session: None,
        epoch: 1,
        closed: false,
        broken: false,
        relaunchable: false,
        session_mcp,
        has_t3_mcp: false,
        has_browser: false,
        active: None,
        turns: HashMap::new(),
        last_turn: None,
        usage: None,
        ended: HashMap::new(),
        pending: IndexMap::new(),
        next_request: 0,
        finished: HashSet::new(),
        observed: IndexMap::new(),
        children: HashMap::new(),
        titles: HashMap::new(),
        finished_background: Vec::new(),
        wake: Arc::clone(&wake),
    };
    let shared = Arc::new(Shared {
        thread_id: input.thread_id,
        session_id: input.provider_session_id,
        model: input.model_selection,
        cwd,
        runtime_mode,
        initial_native: input.initial_native_thread_id,
        environment,
        connection: StdMutex::new(Arc::new(connection)),
        state: Mutex::new(state),
        commands: Mutex::new(()),
        shown,
        wake,
        ended: CancellationToken::new(),
        native: NativeLog::current(),
        instance,
    });
    pump::spawn(Arc::clone(&shared), received);
    Ok(OpenAdapterSession {
        runtime: Arc::new(runtime::Session::new(shared, session)),
        events: receiver,
    })
}

impl Shared {
    /// The session every request after the first speaks of.
    async fn params(&self, params: Value) -> Map<String, Value> {
        let mut all = Map::new();
        if let Some(session) = &self.state.lock().await.native_session {
            all.insert("sessionId".to_owned(), session.clone().into());
        }
        if let Value::Object(params) = params {
            all.extend(params);
        }
        all
    }

    /// A request that changes the session. One that is not answered in time
    /// ends the host, since what it did is not known.
    async fn send(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        command_id: Option<String>,
        attempts: u32,
    ) -> Result<Value, MspError> {
        let params = self.params(params).await;
        let sent = self
            .connection()
            .command(method, params, command_id, attempts, REQUEST_TIMEOUT)
            .await;
        self.timed_out(method, sent).await
    }

    async fn timed_out(
        self: &Arc<Self>,
        method: &str,
        sent: Result<Value, MspError>,
    ) -> Result<Value, MspError> {
        if sent == Err(MspError::Timeout) {
            let mut state = self.state.lock().await;
            self.fail_host(&mut state, &format!("Muse {method} timed out"));
        }
        sent
    }

    fn refusal(&self, method: &str, error: &MspError) -> AdapterError {
        let detail = match error {
            MspError::Timeout => format!("Muse {method} timed out; its host was closed"),
            other => {
                let message = other.to_string();
                if message.is_empty() {
                    format!("Muse {method} failed")
                } else {
                    format!("Muse {method} failed: {message}")
                }
            }
        };
        self.protocol(detail)
    }

    /// `request` with a command. Never call it with the state locked.
    pub(super) async fn command(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        command_id: Option<String>,
        attempts: u32,
    ) -> Result<Value, AdapterError> {
        self.send(method, params, command_id, attempts)
            .await
            .map_err(|error| self.refusal(method, &error))
    }

    /// `request` that only reads.
    pub(super) async fn read(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> Result<Value, AdapterError> {
        let params = Value::Object(self.params(params).await);
        let sent = self
            .connection()
            .request_within(method, params, REQUEST_TIMEOUT)
            .await;
        self.timed_out(method, sent)
            .await
            .map_err(|error| self.refusal(method, &error))
    }

    /// A new `muse serve` in the place of one that failed while idle.
    async fn relaunch(self: &Arc<Self>) -> Result<(), AdapterError> {
        tracing::warn!("Relaunching the Muse host after a failure");
        let (epoch, inbox) = {
            let mut state = self.state.lock().await;
            state.epoch += 1;
            (state.epoch, state.inbox.clone())
        };
        let starting = start(
            &self.instance,
            &self.thread_id,
            &self.environment,
            &self.cwd,
            &self.runtime_mode,
            epoch,
            inbox,
        );
        let (connection, session_mcp) = self
            .native
            .clone()
            .during(starting)
            .await
            .map_err(|error| self.protocol(error.to_string()))?;
        let mut state = self.state.lock().await;
        // It was closed meanwhile, and nobody would end this Muse.
        if state.closed {
            drop(state);
            connection.close().await;
            return Err(self.protocol("Muse host is unavailable; reopen the session"));
        }
        *self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(connection);
        state.session_mcp = session_mcp;
        state.broken = false;
        state.relaunchable = false;
        state.thread = None;
        state.native_session = None;
        state.session_status("ready", None);
        Ok(())
    }

    /// `register`. The caller holds `commands`.
    pub(super) async fn register(
        self: &Arc<Self>,
        thread_id: &ThreadId,
        model: &ModelSelection,
        runtime_mode: &str,
        existing: Option<&ProviderThread>,
    ) -> Result<ProviderThread, AdapterError> {
        let (broken, gone) = {
            let state = self.state.lock().await;
            (
                state.broken,
                state.closed || (state.broken && !state.relaunchable),
            )
        };
        if gone {
            return Err(self.protocol("Muse host is unavailable; reopen the session"));
        }
        if broken {
            self.relaunch().await?;
        }
        let requested = {
            let state = self.state.lock().await;
            if state.active.is_some() {
                return Err(self.protocol("Cannot change Muse sessions during an active turn"));
            }
            if existing.is_some_and(|it| {
                it.driver != *self.driver() || it.provider_instance_id != self.instance.id
            }) {
                return Err(self.protocol("Muse thread belongs to another provider instance"));
            }
            let requested = match existing {
                Some(existing) => existing
                    .native_thread_ref
                    .as_ref()
                    .and_then(|it| it.native_id.as_ref())
                    .map(|id| id.as_str().to_owned()),
                None => self.initial_native.clone(),
            }
            .filter(|id| !id.is_empty());
            if let Some(thread) = &state.thread {
                let same = requested.is_none() || requested == state.native_session;
                if same && thread.app_thread_id.as_ref() == Some(thread_id) {
                    return Ok(thread.clone());
                }
                return Err(self.protocol("Open a new host to attach another Muse session"));
            }
            requested
        };
        match self
            .attach(thread_id, model, runtime_mode, existing, requested)
            .await
        {
            Ok(thread) => Ok(thread),
            Err((error, missing)) => {
                if !missing {
                    let detail = match &error {
                        AdapterError::Protocol { detail, .. } => detail.clone(),
                        other => other.to_string(),
                    };
                    let mut state = self.state.lock().await;
                    self.fail_host(&mut state, &detail);
                }
                Err(error)
            }
        }
    }

    /// Starts the native session, or goes on with `requested`. The second part
    /// of an error says that Muse no longer has the session.
    async fn attach(
        self: &Arc<Self>,
        thread_id: &ThreadId,
        model: &ModelSelection,
        runtime_mode: &str,
        existing: Option<&ProviderThread>,
        requested: Option<String>,
    ) -> Result<ProviderThread, (AdapterError, bool)> {
        let native = requested
            .clone()
            .unwrap_or_else(|| self.connection().mint_command_id());
        let session_mcp = {
            let mut state = self.state.lock().await;
            state.native_session = Some(native.clone());
            state.session_mcp
        };
        let mcp = self.instance.host.mcp.read(thread_id);
        if mcp.is_some() && !session_mcp {
            let error =
                self.protocol("Update Muse Code to a version that supports session MCP servers");
            return Err((error, false));
        }
        let mut params = Map::new();
        if requested.is_some() {
            params.insert("excludeItems".to_owned(), true.into());
        } else {
            params.insert("workspaceRoot".to_owned(), self.cwd.clone().into());
        }
        if let Some(mcp) = &mcp {
            // Muse's default fails a run when the server cannot be reached.
            params.insert(
                "config".to_owned(),
                json!({ "mcpServers": { (talia_provider::MCP_SERVER): {
                    "transport": "streamableHttp",
                    "mode": "optional",
                    "url": mcp.endpoint,
                    "headers": { "Authorization": mcp.authorization.reveal() },
                } } }),
            );
        }
        if requested.is_none() {
            if let Some(start) =
                crate::catalog::resolve_model(&self.instance.models(), &model.model)
            {
                params.insert("modelId".to_owned(), start.into());
            }
            params.insert("providerId".to_owned(), "meta".into());
            params.insert(
                "approvalMode".to_owned(),
                serve::approval_mode(runtime_mode).into(),
            );
        }
        params.insert(
            "permissionProfile".to_owned(),
            serve::permission_profile(runtime_mode).into(),
        );
        let method = if requested.is_some() {
            self.state.lock().await.startup_phase(Some("resume"));
            "session/resume"
        } else {
            "session/start"
        };
        let sent = self.send(method, Value::Object(params), None, 1).await;
        self.state.lock().await.startup_phase(None);
        let value = sent.map_err(|error| {
            let missing = requested.is_some()
                && matches!(&error, MspError::Refused { kind, .. }
                    if kind == "sessionNotFound" || kind == "notFound");
            (self.refusal(method, &error), missing)
        })?;
        let invalid = |detail: &str| (self.protocol(detail), false);
        let result: protocol::SessionResult =
            protocol::decode(&value).map_err(|_| invalid("Invalid Muse protocol response"))?;
        if result.session.session_id != native {
            return Err(invalid("Muse returned a different session identity"));
        }
        if result
            .history
            .and_then(|it| it.none_reason)
            .is_some_and(|reason| reason == "projectionUnavailable")
        {
            return Err(invalid(
                "Muse cannot stream this session because its live view is unavailable",
            ));
        }
        if requested.is_some() {
            let mode = json!({ "mode": serve::approval_mode(runtime_mode) });
            self.command("session/setApprovalMode", mode, None, 1)
                .await
                .map_err(|error| (error, false))?;
        }
        let mut state = self.state.lock().await;
        let now = state.now();
        let native_ref = state.native_ref(&native);
        let thread = match existing {
            Some(existing) => patched(
                self.driver(),
                existing,
                json!({
                    "providerSessionId": self.session_id,
                    "nativeThreadRef": native_ref,
                    "status": "idle",
                    "updatedAt": now,
                }),
            )
            .ok_or_else(|| invalid("Failed to build a provider record"))?,
            None => record(
                self.driver(),
                json!({
                    "id": talia_model::derive::provider_thread(
                        self.driver(),
                        Some(&self.instance.id),
                        &native,
                    ),
                    "driver": self.driver(),
                    "providerInstanceId": self.instance.id,
                    "providerSessionId": self.session_id,
                    "appThreadId": thread_id,
                    "ownerNodeId": null,
                    "nativeThreadRef": native_ref,
                    "nativeConversationHeadRef": null,
                    "status": "idle",
                    "firstRunOrdinal": null,
                    "lastRunOrdinal": null,
                    "handoffIds": [],
                    "forkedFrom": null,
                    "createdAt": now,
                    "updatedAt": now,
                }),
            )
            .map_err(|error| (error, false))?,
        };
        state.thread = Some(thread.clone());
        state.has_t3_mcp = mcp.is_some();
        state.has_browser = mcp
            .as_ref()
            .is_some_and(|it| it.capabilities.contains(&McpCapability::Preview));
        let used = result
            .session
            .model_id
            .unwrap_or_else(|| model.model.to_string());
        state.set_model(&used);
        state.emit(talia_provider::AdapterEvent::ThreadUpdated {
            thread: Box::new(thread.clone()),
            pending_background_work: None,
            session_scoped: false,
            retained_native_turn_ids: None,
        });
        Ok(thread)
    }
}
