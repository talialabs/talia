//! The sign-ins Settings → Tools, a thread's card and the gateway ask for
//! (`McpSignIn.ts`): `mcpGateway.signIn.*`, `mcpGateway.signOut`,
//! `provider.mcpSignIn.*` for the servers this one signs in itself, and what the
//! gateway asks of them. No token passes through here (`oauth/` holds them).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry, RpcError, RpcRequest, ServerOptions, Want};
use talia_contracts::{
    McpServerTransport, McpStartupFailureDefinedBy as DefinedBy,
    OrchestrationV2RuntimeRequestResponseCapability as ResponseCapability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
};
use talia_contracts_rpc::{
    McpGatewayServerInput, McpGatewaySignInCompleteInput, McpGatewaySignInStartResult,
    McpGatewaySignOutInput, McpGatewayUnavailableReason, ProviderMcpSignInCompleteInput,
    ProviderMcpSignInCompleteResult, ProviderMcpSignInError, ProviderMcpSignInStartInput,
    ProviderMcpSignInStartResult, SignInUrl,
};
use talia_kernel::{
    Dispatcher, Env, KeepIf, KeyedLocks, OrchestrationRegistry as _, OwnTurns, Reads, RecordFilter,
    ReleaseReason, Sessions, SettingsReader, SettingsWriter,
};
use talia_model::{
    ProjectId, ProviderSessionId, ProviderThread, ProviderThreadId, RecordField, ServerSettings,
    ThreadId,
};
use talia_prims::{Random, SystemRandom};
use talia_provider::{McpServer, McpSessions, Secret};

use crate::agent_tools;
use crate::gateway::{self, Gateway, McpGatewayRoutes as _};
use crate::gateway_list::{self, GatewayList};
use crate::notices::{self, Notices};
use crate::oauth::{Failure, Host, OAuth};
use crate::outbound;
use crate::sign_ins::{McpSignIns, ServerChange};

mod save;

/// One server of one thread's agent, as a thread's card names it.
type Asked = (ThreadId, ProviderThreadId, String);

/// Signing in to the user's MCP servers, beside [`crate::McpFeature`]: the
/// calls of Settings → Tools, what the gateway asks, and the card in a thread.
pub struct McpSignInFeature {
    /// Where the values of a sign-in come from: PKCE's verifier and the state.
    pub random: Arc<dyn Random>,
}

impl Default for McpSignInFeature {
    fn default() -> Self {
        Self {
            random: Arc::new(SystemRandom),
        }
    }
}

impl Feature for McpSignInFeature {
    fn name(&self) -> &'static str {
        "mcp-sign-ins"
    }

    fn register(&self, app: &mut Registry) {
        let (env, options) = (app.needs::<Env>(), app.needs::<ServerOptions>());
        let host = move || Host {
            clock: Arc::clone(&env.get().clock),
            state_dir: options.get().state_dir.clone(),
        };
        let oauth = Arc::new(OAuth::new(host, Arc::clone(&self.random)));
        let sign_ins = Arc::new(SignIns {
            oauth: Arc::clone(&oauth),
            notices: Notices {
                reads: app.needs::<dyn Reads>(),
                settings: app.wants::<dyn SettingsReader>(),
                dispatcher: app.wants::<dyn Dispatcher>(),
            },
            gateway: app.needs::<Gateway>(),
            list: app.needs::<GatewayList>(),
            mcp: app.needs::<McpSessions>(),
            env: app.needs::<Env>(),
            settings: app.wants::<dyn SettingsReader>(),
            writer: app.wants::<dyn SettingsWriter>(),
            sessions: app.wants::<dyn Sessions>(),
            reads: app.needs::<dyn Reads>(),
            starting: KeyedLocks::default(),
            started: Mutex::default(),
            starts: AtomicU64::new(0),
        });
        app.command(notices::COMMAND, Arc::new(notices::Record));
        let own = Arc::clone(&sign_ins);
        app.unary("mcpGateway.signIn.start", move |request: RpcRequest| {
            start_rpc(Arc::clone(&own), request)
        });
        let own = Arc::clone(&sign_ins);
        app.unary("mcpGateway.signIn.complete", move |request: RpcRequest| {
            complete_rpc(Arc::clone(&own), request)
        });
        let own = Arc::clone(&sign_ins);
        app.unary("mcpGateway.signOut", move |request: RpcRequest| {
            sign_out_rpc(Arc::clone(&own), request)
        });
        let own = Arc::clone(&sign_ins);
        app.unary("provider.mcpSignIn.start", move |request: RpcRequest| {
            thread_start_rpc(Arc::clone(&own), request)
        });
        let own = Arc::clone(&sign_ins);
        app.unary("provider.mcpSignIn.complete", move |request: RpcRequest| {
            thread_complete_rpc(Arc::clone(&own), request)
        });
        app.provides::<dyn McpSignIns>(sign_ins);
        app.on_stop(move || {
            let oauth = Arc::clone(&oauth);
            async move {
                oauth.stop().await;
                Ok(())
            }
        });
    }
}

struct SignIns {
    oauth: Arc<OAuth>,
    notices: Notices,
    gateway: Need<Gateway>,
    list: Need<GatewayList>,
    mcp: Need<McpSessions>,
    env: Need<Env>,
    settings: Want<dyn SettingsReader>,
    writer: Want<dyn SettingsWriter>,
    sessions: Want<dyn Sessions>,
    reads: Need<dyn Reads>,
    /// One start at a time for a server of a thread.
    starting: KeyedLocks<Asked>,
    /// The sign-ins a thread's card started. Each start has a new number, so a
    /// completion clears only its own, never a newer one's.
    started: Mutex<HashMap<Asked, u64>>,
    starts: AtomicU64,
}

#[async_trait]
impl McpSignIns for SignIns {
    async fn holds_token(&self, server: &McpServer) -> bool {
        self.oauth.holds_token(server).await
    }

    async fn offers_sign_in(&self, server: &McpServer) -> bool {
        self.oauth.offers_sign_in(server).await
    }

    fn unanswered(&self, server: &McpServer) {
        self.oauth.forget_discovery(server);
    }

    async fn access_token(&self, server: &McpServer, refused: Option<&Secret>) -> Option<Secret> {
        self.oauth.access_token(server, refused).await
    }

    async fn sign_in_required(&self, thread_id: &ThreadId, server: &str, handshake: bool) {
        self.mcp.get().set_gateway_sign_in(thread_id, server, true);
        // Startup failures live in Settings. Only a failed call mid-turn needs
        // a card in the chat.
        if !handshake {
            self.notices.announce(thread_id, server, false).await;
        }
    }

    async fn signed_in(&self, thread_id: &ThreadId, server: &str) {
        self.mcp.get().set_gateway_sign_in(thread_id, server, false);
    }

    async fn before_server_saved(&self, change: &ServerChange<'_>) -> Result<(), String> {
        self.clear_left_over(change).await
    }

    async fn server_saved(&self, change: &ServerChange<'_>) -> Result<(), String> {
        self.leave_old_address(change).await
    }

    async fn announce_saved(&self, change: &ServerChange<'_>) {
        self.announce_new(change).await;
    }
}

/// As the RPC sends a `ProviderMcpSignInError`.
fn refused(server: &str, detail: impl Into<String>) -> RpcError {
    let error = ProviderMcpSignInError {
        tag: Default::default(),
        server: server.to_owned(),
        detail: detail.into(),
    };
    match serde_json::to_value(error) {
        Ok(value) => RpcError::Fail(value),
        Err(error) => RpcError::Die(error.to_string()),
    }
}

fn answer(value: impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|error| RpcError::Die(error.to_string()))
}

fn payload<T: serde::de::DeserializeOwned>(request: RpcRequest) -> Result<T, RpcError> {
    serde_json::from_value(request.payload)
        .map_err(|_| RpcError::Die("Invalid MCP sign-in request.".to_owned()))
}

async fn start_rpc(sign_ins: Arc<SignIns>, request: RpcRequest) -> Result<Value, RpcError> {
    let input: McpGatewayServerInput = payload(request)?;
    let name = input.server.as_str();
    let server = sign_ins.signable(name, input.project_id.as_ref()).await?;
    let url = (sign_ins.oauth.start(&server).await)
        .map_err(|failure: Failure| refused(name, failure.detail))?;
    let authorization_url = url
        .try_into()
        .map_err(|_| refused(name, format!("Couldn't start the sign-in to {name}.")))?;
    answer(McpGatewaySignInStartResult { authorization_url })
}

async fn complete_rpc(sign_ins: Arc<SignIns>, request: RpcRequest) -> Result<Value, RpcError> {
    let input: McpGatewaySignInCompleteInput = payload(request)?;
    let name = input.server.as_str();
    if input.callback_url.encode_utf16().count() > 16_384 {
        return Err(RpcError::Die("Invalid MCP sign-in request.".to_owned()));
    }
    let server = sign_ins.signable(name, input.project_id.as_ref()).await?;
    (sign_ins.oauth.complete(&server, &input.callback_url).await)
        .map_err(|failure| refused(name, failure.detail))?;
    sign_ins.cleared(name, input.project_id.as_ref()).await;
    sign_ins.connect(name).await;
    answer(ProviderMcpSignInCompleteResult {
        signed_in_at: sign_ins.env.get().now().to_string(),
    })
}

async fn thread_start_rpc(sign_ins: Arc<SignIns>, request: RpcRequest) -> Result<Value, RpcError> {
    let input: ProviderMcpSignInStartInput = payload(request)?;
    let asked = (
        input.thread_id,
        input.provider_thread_id,
        input.server.to_string(),
    );
    let authorization_url = sign_ins.start_for(asked).await?;
    answer(ProviderMcpSignInStartResult {
        authorization_url: Some(authorization_url),
        signed_in_at: None,
    })
}

async fn thread_complete_rpc(
    sign_ins: Arc<SignIns>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let input: ProviderMcpSignInCompleteInput = payload(request)?;
    if input.callback_url.encode_utf16().count() > 16_384 {
        return Err(RpcError::Die("Invalid MCP sign-in request.".to_owned()));
    }
    let asked = (
        input.thread_id,
        input.provider_thread_id,
        input.server.to_string(),
    );
    sign_ins.complete_for(asked, &input.callback_url).await?;
    answer(ProviderMcpSignInCompleteResult {
        signed_in_at: sign_ins.env.get().now().to_string(),
    })
}

async fn sign_out_rpc(sign_ins: Arc<SignIns>, request: RpcRequest) -> Result<Value, RpcError> {
    let input: McpGatewaySignOutInput = payload(request)?;
    sign_ins.sign_out(&input).await?;
    Ok(Value::Null)
}

/// The transport of the environment's server of this name, or the project's
/// own.
fn configured_transport<'a>(
    settings: &'a ServerSettings,
    project: Option<&str>,
    name: &str,
) -> Option<&'a McpServerTransport> {
    match project {
        None => (settings.mcp_servers.iter())
            .find(|(key, _)| key.as_str() == name)
            .map(|(_, server)| &server.transport),
        Some(id) => {
            let project = settings.project_settings_overrides.get(id)?;
            let mut servers = project.mcp_servers.iter().flatten();
            let (_, entry) = servers.find(|(key, _)| key.as_str() == name)?;
            entry.transport.as_ref()
        }
    }
}

impl SignIns {
    fn started(&self) -> MutexGuard<'_, HashMap<Asked, u64>> {
        self.started.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn provider_thread(&self, asked: &Asked) -> Option<ProviderThread> {
        let fields = [RecordField::ProviderThreads];
        let reads = self.reads.get();
        let records = reads.thread_records(&asked.0, &fields, RecordFilter::default());
        let threads = records.await.ok()?.provider_threads;
        threads.into_iter().find(|thread| thread.id == asked.1)
    }

    /// The server, when this one signs it in for the gateway rather than the
    /// agent (`gatewayTarget`): Labs on now, and the card's provider thread on
    /// the provider instance the gateway routed for.
    async fn gateway_target(&self, asked: &Asked) -> Option<McpServer> {
        let settings = self.settings.get()?.current();
        if !settings.mcp_gateway_enabled {
            return None;
        }
        let provider_thread = self.provider_thread(asked).await?;
        let (thread_id, name) = (&asked.0, asked.2.as_str());
        let instance = &provider_thread.provider_instance_id;
        let routed = self.gateway.get().sign_in_target(thread_id, instance, name);
        let thread = self.reads.get().find_thread(thread_id).await.ok()??;
        let switches = thread.tool_overrides.as_ref().and_then(Option::as_ref);
        let project = thread.project_id.as_str();
        let allows =
            |server: &McpServer| gateway::still_allows(&settings, project, switches, server);
        // A route holds the server as it was configured when the session was
        // prepared. One added since has none yet, and one configured
        // differently since gives way to the server as it is now.
        let server = match routed.filter(|routed| allows(routed)) {
            Some(routed) => routed,
            None => {
                let now = gateway::candidate(&settings, project, switches, name)?;
                if !allows(&now) {
                    return None;
                }
                let now = self.list.get().expanded(vec![now]).await.pop()?;
                now.expanded
            }
        };
        let McpServerTransport::McpHttpTransport(http) = &server.transport else {
            return None;
        };
        outbound::destination(&http.url)?;
        Some(server)
    }

    /// Why a server this one does not sign in cannot be signed in from a
    /// thread: no agent here has a sign-in of its own yet (upstream's
    /// `resolve`).
    async fn not_by_the_agent(&self, asked: &Asked) -> RpcError {
        let session = self.provider_thread(asked).await;
        let session = session.and_then(|thread| thread.provider_session_id);
        let live = match (session, self.sessions.get()) {
            (Some(session), Some(sessions)) => sessions.get(&session).await.is_some(),
            _ => false,
        };
        let detail = match live {
            true => "This agent can't sign MCP servers in from T3 Code.",
            false => "The agent session has ended. Send a message, then sign in again.",
        };
        refused(&asked.2, detail)
    }

    /// `provider.mcpSignIn.start`: the page to approve on.
    async fn start_for(&self, asked: Asked) -> Result<SignInUrl, RpcError> {
        let _one = self.starting.lock(asked.clone()).await;
        let Some(server) = self.gateway_target(&asked).await else {
            return Err(self.not_by_the_agent(&asked).await);
        };
        let name = asked.2.clone();
        let url =
            (self.oauth.start(&server).await).map_err(|failure| refused(&name, failure.detail))?;
        let url = url
            .try_into()
            .map_err(|_| refused(&name, format!("Couldn't start the sign-in to {name}.")))?;
        let number = self.starts.fetch_add(1, Ordering::Relaxed);
        self.started().insert(asked, number);
        Ok(url)
    }

    /// `provider.mcpSignIn.complete`.
    async fn complete_for(&self, asked: Asked, callback_url: &str) -> Result<(), RpcError> {
        let name = asked.2.as_str();
        let again = || refused(name, format!("Start the sign-in to {name} again."));
        let attempt = self.started().get(&asked).copied().ok_or_else(again)?;
        let forget = || {
            let mut started = self.started();
            if started.get(&asked) == Some(&attempt) {
                started.remove(&asked);
            }
        };
        // Labs, the provider instance and the server must all still route
        // through here.
        let Some(server) = self.gateway_target(&asked).await else {
            forget();
            return Err(again());
        };
        (self.oauth.complete(&server, callback_url).await)
            .map_err(|failure| refused(name, failure.detail))?;
        forget();
        self.mcp.get().clear_startup_failures(|failure| {
            failure.name == name
                && failure.sign_in.as_ref().is_some_and(|sign_in| {
                    sign_in.thread_id == asked.0 && sign_in.provider_thread_id == asked.1
                })
        });
        self.shown_again(name).await;
        // The agent has no way to connect it in the running session, so an idle
        // one reopens.
        let session = self.provider_thread(&asked).await;
        if let Some(session) = session.and_then(|thread| thread.provider_session_id) {
            self.reopen(&asked.0, session, name).await;
        }
        Ok(())
    }

    /// A server that may be signed in to right now (`gatewayServer`).
    async fn signable(
        &self,
        name: &str,
        project: Option<&ProjectId>,
    ) -> Result<McpServer, RpcError> {
        let project_id = project.map(ProjectId::as_str);
        let not_configured = || {
            let whose = match project {
                None => "environment",
                Some(_) => "project",
            };
            refused(name, format!("{name} isn't one of this {whose}'s servers."))
        };
        let Some(reader) = self.settings.get() else {
            return Err(not_configured());
        };
        let settings = reader.current();
        let configured = self.list.get().configured(&settings, project_id).await;
        let Some(server) = (configured.into_iter())
            .map(|server| server.expanded)
            .find(|server| server.name == name)
        else {
            return Err(not_configured());
        };
        let switched_on = agent_tools::resolve(&settings, project_id, None);
        let on = switched_on.servers.iter().any(|other| other.name == name);
        match gateway_list::unavailable(&server, on, settings.mcp_gateway_enabled) {
            None => Ok(server),
            Some(McpGatewayUnavailableReason::LabsOff) => Err(refused(
                name,
                "Turn on Labs → MCP gateway to sign servers in here.",
            )),
            Some(_) => Err(refused(
                name,
                format!("T3 Code can't sign {name} in for the gateway."),
            )),
        }
    }

    /// Takes back what a missing sign-in left behind: the startup failures and
    /// the turned off card.
    async fn cleared(&self, name: &str, project: Option<&ProjectId>) {
        self.mcp.get().clear_startup_failures(|failure| {
            failure.name == name
                && match project {
                    None => failure.defined_by == DefinedBy::Settings,
                    Some(id) => {
                        failure.defined_by == DefinedBy::Project
                            && failure.project_id.as_ref() == Some(id)
                    }
                }
        });
        self.shown_again(name).await;
    }

    /// A server signed in to shows its card again the next time.
    async fn shown_again(&self, name: &str) {
        let (Some(reader), Some(writer)) = (self.settings.get(), self.writer.get()) else {
            return;
        };
        let dismissed = &reader.current().dismissed_mcp_sign_ins;
        if dismissed.iter().any(|other| other == name) {
            let kept: Vec<&String> = dismissed.iter().filter(|other| *other != name).collect();
            let patch = json!({ "dismissedMcpSignIns": kept });
            if let Err(error) = writer.update(patch).await {
                tracing::warn!(%error, "could not show an MCP server's sign-in card again");
            }
        }
    }

    /// Live sessions that are offered the server connect it now. Each is best
    /// effort: one that can't still picks the sign-in up when it next opens.
    async fn connect(&self, name: &str) {
        for thread_id in self.gateway.get().threads_offering(name) {
            let fields = [RecordField::ProviderThreads];
            let reads = self.reads.get();
            let records = reads.thread_records(&thread_id, &fields, RecordFilter::default());
            let Ok(records) = records.await else {
                continue;
            };
            for thread in records.provider_threads {
                let Some(session) = thread.provider_session_id else {
                    continue;
                };
                // Only a session whose server this grant serves: a project's
                // same-named server at another address or client is left alone.
                let instance = &thread.provider_instance_id;
                let candidate = self
                    .gateway
                    .get()
                    .sign_in_target(&thread_id, instance, name);
                let Some(candidate) = candidate else {
                    continue;
                };
                if self.oauth.holds_token(&candidate).await {
                    self.reopen(&thread_id, session, name).await;
                }
            }
        }
    }

    /// A live process keeps the config it opened with, so an idle one closes
    /// and the next message reopens it through the gateway. A busy one picks
    /// the sign-in up when it next opens.
    async fn reopen(&self, thread_id: &ThreadId, session: ProviderSessionId, server: &str) {
        let Some(sessions) = self.sessions.get() else {
            return;
        };
        if !sessions.is_live(&session).await {
            return;
        }
        let detail = format!("Signed in to {server}; reopening through T3's MCP gateway.");
        let own = OwnTurns {
            provider_thread_ids: Vec::new(),
            through_run_ordinal: 0,
        };
        let keep = keep_if_unfinished(
            Arc::clone(sessions),
            Arc::clone(self.reads.get()),
            thread_id.clone(),
            session.clone(),
        );
        let reason = ReleaseReason::ManualShutdown;
        let released = sessions
            .release_unless_busy(&session, reason, Some(detail), own, Some(keep))
            .await;
        match released {
            Ok(true) => {}
            Ok(false) => {
                tracing::info!(%thread_id, "a busy session takes its MCP sign-in up later");
            }
            Err(error) => {
                tracing::warn!(%thread_id, %error, "could not reopen a session after an MCP sign-in");
            }
        }
    }

    async fn sign_out(&self, input: &McpGatewaySignOutInput) -> Result<(), RpcError> {
        let name = input.server.as_str();
        let Some(reader) = self.settings.get() else {
            return Err(refused(
                name,
                "This environment's sign-ins aren't available.",
            ));
        };
        let settings = reader.current();
        // Labs off doesn't block it: every sign-in needs a way out.
        let project = match &input.removing_from {
            Some(removing) => removing.as_ref(),
            None => input.project_id.as_ref(),
        };
        let project = project.map(ProjectId::as_str);
        let Some(transport) = configured_transport(&settings, project, name) else {
            return Err(refused(name, format!("{name} isn't configured here.")));
        };
        if input.removing_from.is_some()
            && self
                .used_elsewhere(&settings, name, transport, project)
                .await
        {
            return Ok(());
        }
        let server = McpServer {
            name: name.to_owned(),
            transport: transport.clone(),
        };
        let Some(server) = self.list.get().expanded(vec![server]).await.pop() else {
            return Err(refused(name, format!("Couldn't resolve {name}.")));
        };
        let server = server.expanded;
        // Open relays end, so each routed agent's next call finds no sign-in
        // and asks for one.
        let (gateway, changed) = (Arc::clone(self.gateway.get()), name.to_owned());
        (self.oauth)
            .sign_out(&server, move || gateway.server_changed(&changed))
            .await
            .map_err(|failure| refused(name, failure.detail))
    }

    /// Whether another config of this name uses the grant of the one being
    /// removed from `excluded` (`None`: from the environment). Grants are
    /// shared by name and expanded address.
    async fn used_elsewhere(
        &self,
        settings: &ServerSettings,
        name: &str,
        transport: &McpServerTransport,
        excluded: Option<&str>,
    ) -> bool {
        let http = |transport: &McpServerTransport| {
            matches!(transport, McpServerTransport::McpHttpTransport(_))
        };
        let mut projects: Vec<&str> = (settings.project_settings_overrides.keys())
            .map(|id| id.as_str())
            .filter(|id| Some(*id) != excluded)
            .collect();
        projects.sort_unstable();
        let mut others: Vec<&McpServerTransport> = (projects.into_iter())
            .filter_map(|id| configured_transport(settings, Some(id), name))
            .filter(|own| http(own))
            .collect();
        if excluded.is_some() {
            let environment = configured_transport(settings, None, name);
            others.extend(environment.filter(|own| http(own)));
        }
        if others.is_empty() || !http(transport) {
            return false;
        }
        let servers = std::iter::once(transport)
            .chain(others)
            .map(|transport| McpServer {
                name: name.to_owned(),
                transport: transport.clone(),
            })
            .collect();
        let mut expanded = self.list.get().expanded(servers).await.into_iter();
        let url = |server: &McpServer| match &server.transport {
            McpServerTransport::McpHttpTransport(http) => Some(http.url.to_string()),
            McpServerTransport::McpStdioTransport(_) => None,
        };
        let Some(target) = expanded.next().map(|server| url(&server.expanded)) else {
            return false;
        };
        for other in expanded {
            // Only one that can use the grant: the same client and
            // registration mode, not just the address.
            if url(&other.expanded) == target && self.oauth.holds_token(&other.expanded).await {
                return true;
            }
        }
        false
    }
}

/// True while closing the session's process would kill something: background
/// tasks, live requests and other threads' work outlive a turn.
fn keep_if_unfinished(
    sessions: Arc<dyn Sessions>,
    reads: Arc<dyn Reads>,
    thread_id: ThreadId,
    session: ProviderSessionId,
) -> KeepIf {
    Arc::new(move || {
        let (sessions, reads) = (Arc::clone(&sessions), Arc::clone(&reads));
        let (thread_id, session) = (thread_id.clone(), session.clone());
        Box::pin(async move {
            for other in sessions.threads_sharing(&session, &thread_id).await {
                let fields = [RecordField::Runs];
                let records = reads.thread_records(&other, &fields, RecordFilter::default());
                // A thread that cannot be read may still be working.
                let Ok(records) = records.await else {
                    return true;
                };
                if records.runs.iter().any(talia_rules::is_active_run) {
                    return true;
                }
            }
            let fields = [RecordField::RuntimeRequests, RecordField::ProviderThreads];
            let records = reads.thread_records(&thread_id, &fields, RecordFilter::default());
            let Ok(records) = records.await else {
                return true;
            };
            let asked = records.runtime_requests.iter().any(|request| {
                request.status == RequestStatus::Pending
                    && matches!(
                        &request.response_capability,
                        ResponseCapability::Live(live) if live.provider_session_id == session
                    )
            });
            asked
                || records.provider_threads.iter().any(|thread| {
                    thread.provider_session_id.as_ref() == Some(&session)
                        && !thread.pending_background_tasks.is_empty()
                })
        })
    })
}
