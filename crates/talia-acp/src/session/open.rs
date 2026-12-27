//! Starting the agent, opening its sessions and setting them up.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_agent_scope::AgentScopes;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::Connection;
use talia_claude_cli::{Command, Spawner};
use talia_model::*;
use talia_provider::failure::{SignInRequired, UserFacing};
use talia_provider::{
    AdapterError, McpSession, NativeLog, OpenAdapterSession, OpenSession, RuntimePolicy,
};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use super::emit::{Names, record};
use super::requests::Grants;
use super::selection::read_modes;
use super::{AcpAdapter, Configured, Ear, Shared, State, Undo, timer, turns};
use crate::error::{AUTH_REQUIRED, AcpError, INVALID_PARAMS, exited};
use crate::flavor::Flavor;
use crate::policy::Policy;
use crate::runtime::{Launch, Runtime, model_option};
use crate::servers;

pub(super) async fn open(
    adapter: Arc<AcpAdapter>,
    input: OpenSession,
) -> Result<OpenAdapterSession, AdapterError> {
    let now = adapter.host.env.now();
    let cwd = match &input.runtime_policy.cwd {
        Some(cwd) => cwd.clone(),
        None => std::env::current_dir()
            .unwrap_or_default()
            .display()
            .to_string(),
    };
    let session: ProviderSession = record(
        &adapter.driver,
        json!({
            "id": input.provider_session_id,
            "driver": adapter.driver,
            "providerInstanceId": adapter.id,
            "status": "ready",
            "cwd": cwd,
            "model": input.model_selection.model,
            "capabilities": adapter.flavor.capabilities(),
            "createdAt": now,
            "updatedAt": now,
            "lastError": null,
        }),
    )?;
    let (out, mut waiting) = mpsc::unbounded_channel();
    // Upstream's queue has no limit; the forwarder gives the consumer its
    // bounded stream without making the agent's reader wait.
    let (sender, receiver) = mpsc::channel(256);
    tokio::spawn(async move {
        while let Some(event) = waiting.recv().await {
            if sender.send(event).await.is_err() {
                break;
            }
        }
    });
    let state = State {
        out: Some(out),
        names: Names {
            driver: adapter.driver.clone(),
            instance: adapter.id.clone(),
            scoped: input.item_identity_v2 || input.initial_native_thread_id.is_none(),
        },
        session: session.clone(),
        open: false,
        runtime: None,
        restart: false,
        launched: 0,
        active: None,
        loading: None,
        unprompted: None,
        lost: None,
        configured: None,
        configured_modes: HashMap::new(),
        policy: policy_of(&input.runtime_policy),
        turn: None,
        background: Default::default(),
        transcripts: Default::default(),
        carried: Vec::new(),
        carried_quiet: false,
        turn_over: CancellationToken::new(),
        usage: HashMap::new(),
        metadata: HashMap::new(),
        threads: HashMap::new(),
        plans: HashMap::new(),
        history: super::history::History::default(),
        told: HashMap::new(),
        foreground: None,
        work: super::work::Work::default(),
        skipped_servers: HashMap::new(),
        requests: IndexMap::new(),
        grants: Grants::default(),
        waited: Default::default(),
        elicitations: 0,
        offered_terminals: false,
        terminal_commands: IndexMap::new(),
        owners: HashMap::new(),
    };
    let shared = Arc::new(Shared {
        opened: session,
        cwd,
        state: Mutex::new(state),
        transitions: tokio::sync::Mutex::new(()),
        looking: tokio::sync::Mutex::new(()),
        draining: tokio::sync::Mutex::new(()),
        changed: Arc::new(Notify::new()),
        rewrite: Mutex::new(None),
        terminals: std::sync::OnceLock::new(),
        ended: CancellationToken::new(),
        native: NativeLog::current(),
        input,
        adapter,
    });
    // Also when the caller gives the opening up.
    let given_up = shared.ended.clone().drop_guard();
    tokio::spawn(timer(
        Arc::downgrade(&shared),
        Arc::clone(&shared.changed),
        shared.ended.clone(),
    ));
    let native = shared.input.initial_native_thread_id.clone();
    let started = async {
        shared.launch().await?;
        shared.begin(native.as_deref()).await?;
        let (selection, policy) = (&shared.input.model_selection, &shared.input.runtime_policy);
        shared.configure(selection, policy).await
    };
    if let Err(error) = started.await {
        shared.ended.cancel();
        if let Some(runtime) = shared.runtime() {
            runtime.kill();
        }
        shared.end_terminals(true).await;
        return Err(AdapterError::OpenSession {
            driver: shared.adapter.driver.clone(),
            session: shared.input.provider_session_id.clone(),
            requires_sign_in: shared.adapter.flavor.requires_sign_in(&error),
            cause: Some(shared.cause(error)),
        });
    }
    let runtime = shared.runtime();
    let opened = shared.update(|state, out, now| {
        if let Some(runtime) = &runtime {
            negotiate(
                &mut state.session.capabilities,
                runtime,
                &*shared.adapter.flavor,
            );
        }
        let opened = state.session.clone();
        state.open = true;
        // The agent may be gone again.
        state.report_phase(None, out, now);
        opened
    });
    given_up.disarm();
    Ok(OpenAdapterSession {
        runtime: Arc::new(turns::AcpSession::new(shared, opened)),
        events: receiver,
    })
}

/// `negotiatedCapabilities`: what this agent said it can do.
fn negotiate(can: &mut ProviderCapabilities, runtime: &Runtime, flavor: &dyn Flavor) {
    let initialized = runtime.initialized();
    let loads = initialized["agentCapabilities"]["loadSession"] == true;
    can.sessions.supports_model_switch_in_session = flavor.model_option_arrives_late()
        || model_option(&runtime.config_options()).is_some()
        || runtime.models().is_some();
    can.threads.can_read_thread_snapshot = loads;
    can.threads.can_fork_thread = runtime.session_can("fork");
    can.threads.can_fork_from_turn = can.threads.can_fork_thread
        && flavor
            .turn_fork()
            .is_some_and(|fork| fork.supported(&initialized));
    can.turns.supports_active_steering |= flavor.steers_with_prompt(&initialized);
    can.tools.supports_mcp_tools = true;
    can.checkpointing.provider_can_read_conversation_snapshot = loads;
}

pub(super) fn policy_of(policy: &RuntimePolicy) -> Policy {
    let mode = serde_json::to_value(policy.runtime_mode).unwrap_or_default();
    let workspace = policy.workspace.as_ref();
    Policy {
        runtime_mode: mode.as_str().unwrap_or_default().to_owned(),
        cwd: policy.cwd.clone(),
        approval_policy: policy.approval_policy.clone(),
        sandbox_policy: policy.sandbox_policy.clone(),
        extra_roots: workspace
            .map(|it| it.extra_roots.clone())
            .unwrap_or_default(),
    }
}

impl Shared {
    /// An error of the agent in words for the user, when there are any.
    pub(super) fn cause(&self, error: AcpError) -> Arc<dyn std::error::Error + Send + Sync> {
        // A refusal of the model is told as it is (`AcpModelSelectionError`).
        let refused = match &error {
            AcpError::Request {
                code: INVALID_PARAMS,
                message,
                ..
            } if message.starts_with("The agent did not accept the model ") => {
                Some(message.clone())
            }
            _ => None,
        };
        if let AcpError::Refused(text) = error {
            return Arc::new(UserFacing(text));
        }
        if let Some(text) = refused.or_else(|| self.adapter.flavor.failure(&error)) {
            return Arc::new(UserFacing(text));
        }
        match error {
            AcpError::Request {
                code: AUTH_REQUIRED,
                ..
            } => Arc::new(SignInRequired(Arc::new(error))),
            AcpError::Exited { how, stderr } => Arc::new(exited(&how, stderr)),
            error => Arc::new(error),
        }
    }

    /// Whether the agent may work under `policy`, by what is known of it now.
    /// One that may not does not go on running either.
    pub(super) async fn permitted(&self, policy: &RuntimePolicy) -> Result<(), AcpError> {
        let (live, offered) = {
            let state = self.lock();
            (state.runtime.clone(), state.offered_terminals)
        };
        let Some(live) = live else {
            return Ok(());
        };
        let flavor = &self.adapter.flavor;
        let asks = offered && !live.is_v2();
        let Some(why) = flavor.policy_refusal(policy, &live.initialized(), asks) else {
            return Ok(());
        };
        self.lock().restart = true;
        live.kill();
        live.gone().await;
        self.end_terminals(false).await;
        Err(AcpError::Refused(why))
    }

    /// Starts the agent's process.
    pub(super) async fn launch(self: &Arc<Self>) -> Result<(), AcpError> {
        let flavor = &self.adapter.flavor;
        let host = &self.adapter.host;
        let mut start = flavor.start(&self.input, &self.cwd).await?;
        let _keep = start.keep;
        let terminals = flavor.client_terminals(&start.command).await;
        let offered = terminals.is_some();
        if let Some(options) = terminals {
            self.offer_terminals(options);
            start.client_capabilities["terminal"] = json!(true);
        }
        let session = host.mcp.read(&self.input.thread_id);
        let program = servers::program();
        if let (Some(session), Some(program)) = (&session, &program) {
            for (name, value) in servers::environment(session, program) {
                talia_claude::settings::set(&mut start.command.env, name, value);
            }
        }
        let (mcp_servers, bridges) = self.mcp_servers(session, program).await?;
        let workspace = self.input.runtime_policy.workspace.as_ref();
        let own = start.command.clone();
        let launched = host.scopes.wrap(talia_agent_scope::Launch {
            command: &start.command.program,
            args: &start.command.args,
            name: "acp",
            thread: Some(self.input.thread_id.as_str()),
            env: &start.command.env,
            survives_restart: false,
            shared: false,
        });
        let launched = launched.await;
        (start.command.program, start.command.args) = (launched.command, launched.args);
        let spawner = InScope {
            spawner: &*host.spawner,
            log: &self.native,
            scopes: &host.scopes,
            unit: launched.unit,
        };
        let launch = Launch {
            command: start.command,
            client_info: start.client_info,
            client_capabilities: start.client_capabilities,
            auth_method: start.auth_method,
            authenticate_eagerly: start.authenticate_eagerly,
            prefer_resume: flavor.prefer_resume(),
            cwd: self.cwd.clone(),
            mcp_servers,
            additional_directories: workspace
                .map(|it| it.extra_roots.clone())
                .unwrap_or_default(),
        };
        let ear = Arc::new(Ear(Arc::downgrade(self), own));
        let clock = Arc::clone(&host.env.clock);
        *self.rewrite.lock().unwrap_or_else(PoisonError::into_inner) = flavor.rewrite();
        let startup = flavor.startup(&launch.command);
        // Before the process is there: what it starts is its own.
        let launched = clock.now_millis();
        let runtime = Runtime::start(&spawner, launch, clock, ear).await?;
        let greeting = runtime.initialized();
        let asks = offered && !runtime.is_v2();
        let policy = &self.input.runtime_policy;
        if let Some(why) = flavor.policy_refusal(policy, &greeting, asks) {
            runtime.kill();
            runtime.gone().await;
            return Err(AcpError::Refused(why));
        }
        if !flavor.accepts_http_mcp() {
            runtime.require_advertised_http_mcp();
        }
        runtime.bridge_mcp(bridges, flavor.mcp_over_http());
        let follows = flavor.follows_work_state() && runtime.initialized()["protocolVersion"] == 2;
        if let Some(startup) = startup {
            runtime.hold_first_prompt(startup);
        }
        {
            let mut state = self.lock();
            // Looked at under the lock `end` cancels under: it either finds
            // the process or has said so here.
            if !self.ended.is_cancelled() {
                state.runtime = Some(runtime);
                state.offered_terminals = asks;
                state.restart = false;
                state.launched = launched;
                state.active = None;
                state.unprompted = None;
                state.configured = None;
                state.told.clear();
                state.foreground = None;
                state.work = super::work::Work::new(follows);
                return Ok(());
            }
        }
        // The session was closed during the handshake.
        runtime.kill();
        runtime.gone().await;
        Err(AcpError::Ended)
    }

    /// Opens the session the adapter is for: the one it had, or a new one. One
    /// that cannot be reopened is not tried for good: a new one is opened in a
    /// new process, and the thread's next resume fails so that its history is
    /// handed over.
    async fn begin(self: &Arc<Self>, native: Option<&str>) -> Result<(), AcpError> {
        let Some(native) = native else {
            return self.activate(None).await.map(drop);
        };
        let Err(error) = self.activate(Some(native)).await else {
            return Ok(());
        };
        tracing::warn!(%error, "an ACP session could not be reopened; a new one starts");
        let old = self.lock().runtime.take();
        if let Some(old) = old {
            old.kill();
            old.gone().await;
        }
        self.end_terminals(false).await;
        self.launch().await?;
        self.activate(None).await?;
        let mut state = self.lock();
        state.lost = Some((native.to_owned(), error));
        state.names.scoped = true;
        Ok(())
    }

    /// What the agent is told of the thread's MCP servers, and what stands in
    /// for those it cannot reach over HTTP.
    async fn mcp_servers(
        &self,
        session: Option<Arc<McpSession>>,
        program: Option<String>,
    ) -> Result<(Vec<Value>, Vec<Value>), AcpError> {
        let flavor = &self.adapter.flavor;
        let loaded_already = flavor.loaded_mcp_servers().await;
        let given = servers::Given {
            exposure: flavor.tool_exposure(),
            // After the look at what the agent loads.
            own: flavor.own_mcp_server(),
            loaded_already,
            path: std::env::var("PATH").ok(),
            program,
        };
        tokio::task::spawn_blocking(move || {
            let session = session.as_deref();
            (
                servers::list(session, &given),
                servers::bridges(session, &given),
            )
        })
        .await
        .map_err(|_| AcpError::Ended)
    }

    /// Opens a native session, or a new one, and makes it the active one.
    pub(super) async fn activate(&self, native: Option<&str>) -> Result<String, AcpError> {
        let runtime = self.runtime().ok_or(AcpError::Ended)?;
        if let Some(native) = native {
            let lost = self.lock().lost.take_if(|(id, _)| id == native);
            if let Some((_, error)) = lost {
                return Err(error);
            }
            let flavor = &self.adapter.flavor;
            if let Some(error) = flavor.reopen_refusal(native, &self.cwd).await {
                return Err(error);
            }
        }
        {
            let mut state = self.lock();
            state.active = None;
            state.configured = None;
            state.history.clear();
            state.loading = native.map(str::to_owned);
        }
        let meta = self.adapter.flavor.session_meta(&runtime.initialized());
        if native.is_some() {
            self.update(|state, out, now| state.report_phase(Some("resume"), out, now));
        }
        let shown = Undo::new(|| self.update(|state, out, now| state.report_phase(None, out, now)));
        let opened = runtime.open(native, meta).await;
        {
            let mut state = self.lock();
            state.loading = None;
            // Only now: an opening that is given up leaves no session behind.
            state.active = opened.as_ref().ok().cloned();
            if let Ok(native) = &opened {
                state.belongs(native, &self.input.thread_id);
            }
            if native.is_some() && runtime.reopen_method() == Some("session/resume") {
                state.unprompted = opened.as_ref().ok().cloned();
            }
        }
        drop(shown);
        if opened.is_ok() {
            self.adapter.flavor.opened(&runtime);
        }
        opened
    }

    /// Sets model, options and mode of the active session
    /// (`configureSession`).
    pub(super) async fn configure(
        &self,
        selection: &ModelSelection,
        policy: &RuntimePolicy,
    ) -> Result<(), AcpError> {
        let runtime = self.runtime().ok_or(AcpError::Ended)?;
        let flavor = &self.adapter.flavor;
        self.lock().configured = None;
        let rejected = |error: AcpError| match error.code() {
            Some(INVALID_PARAMS) => AcpError::request(
                INVALID_PARAMS,
                format!(
                    "The agent did not accept the model \"{}\". Choose another model for this provider, then retry.",
                    selection.model
                ),
            ),
            _ => error,
        };
        flavor
            .select_model(&runtime, selection)
            .await
            .map_err(rejected)?;
        let modes_allowed = flavor.mode_choices_allowed(policy);
        let mut picked_mode = None;
        for option in selection.options.iter().flat_map(|options| options.iter()) {
            let option = serde_json::to_value(option).unwrap_or_default();
            let (Some(id), Some(value)) = (option["id"].as_str(), option.get("value")) else {
                continue;
            };
            if flavor.owns_option(id) {
                continue;
            }
            let value = &offered_value(value);
            let live = runtime.config_options();
            let live = live.iter().find(|live| live["id"] == id);
            if id == SESSION_MODE_OPTION && live.is_none() {
                picked_mode = value.as_str().map(str::to_owned);
            }
            // An option of another model is left as the agent has it.
            let fits = live.is_some_and(|live| {
                let own = !modes_allowed
                    && matches!(
                        live["category"].as_str(),
                        Some("mode" | "collaboration_mode")
                    );
                let offered = value
                    .as_str()
                    .is_none_or(|value| crate::runtime::offers(live, value));
                !own && offered
            });
            if !fits {
                continue;
            }
            match runtime.set_config_option(id, value).await {
                Err(error) if error.code() == Some(INVALID_PARAMS) => {
                    tracing::warn!(id, %error, "an ACP agent rejected an option");
                }
                set => set?,
            }
        }
        for (id, value) in flavor.session_config(policy) {
            let live = runtime.config_options();
            let fits = live.iter().any(|option| {
                option["id"] == id
                    && option["type"] == "select"
                    && option["currentValue"] != value
                    && crate::runtime::offers(option, value)
            });
            if fits {
                runtime.set_config_option(id, &json!(value)).await?;
            }
        }
        flavor.apply_mode(&runtime, policy).await?;
        if let Some(mode) = picked_mode
            && modes_allowed
            && runtime.modes().contains(&mode)
        {
            runtime.set_mode(&mode).await?;
        }
        if policy.interaction_mode == ProviderInteractionMode::Plan
            && let Some(mode) = runtime.modes().iter().find(|mode| is_plan_mode(mode))
        {
            runtime.set_mode(mode).await?;
        }
        let modes = read_modes(&runtime);
        let mut state = self.lock();
        state.configured_modes = modes;
        state.configured = Some(Configured {
            selection: selection.clone(),
            interaction: policy.interaction_mode,
            runtime_mode: policy.runtime_mode,
        });
        Ok(())
    }
}

/// The id of the option that lists an agent's session modes
/// (`ACP_SESSION_MODE_OPTION_ID`).
pub(super) const SESSION_MODE_OPTION: &str = "_t3/session-mode";

/// The value the agent means by the id the app has for it: an empty value has
/// an id of its own (`ACP_EMPTY_OPTION_VALUE`).
fn offered_value(value: &Value) -> Value {
    const EMPTY: &str = "_t3/empty";
    let literal = format!("{:_<257}", format!("{EMPTY}/"));
    match value.as_str() {
        Some(EMPTY) => json!(""),
        Some(text) if text == literal => json!(EMPTY),
        _ => value.clone(),
    }
}

/// Some agents name their modes by address (`…/session-modes#plan`).
fn is_plan_mode(id: &str) -> bool {
    let name = id.rsplit('#').next().unwrap_or(id);
    matches!(name, "plan" | "architect")
}

/// Starts the agent and has its scope end after it, also when the handshake
/// fails.
struct InScope<'a> {
    spawner: &'a dyn Spawner,
    log: &'a NativeLog,
    scopes: &'a AgentScopes,
    unit: Option<String>,
}

impl Spawner for InScope<'_> {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, talia_claude_cli::error::Error> {
        self.log.environment(&command.env);
        let agent = self.spawner.spawn(command, stderr)?;
        if let Some(unit) = &self.unit {
            self.scopes.stop_after(unit.clone(), agent.control.gone());
        }
        Ok(talia_claude::recorded(agent, self.log, "acp.json-rpc"))
    }
}
