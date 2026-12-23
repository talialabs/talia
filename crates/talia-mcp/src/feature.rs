//! Connects the crate to the server.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::Request;
use axum::http::Method;
use axum::routing::any;
use futures_util::StreamExt;
use talia_app::{
    ConfigParts, EnvironmentCapabilities, Feature, FixedConfig, Phase, Refusals, Registry,
    RpcRequest, ServerOptions, Want,
};
use talia_auth::LinkSessions;
use talia_kernel::{
    AgentFeedback, Dispatcher, Env, McpCredentials, OrchestrationRegistry as _, ProjectFolders,
    ProviderSnapshots, Reads, SecretReader, SecretRefs, SettingsReader,
};
use talia_milestones::Hub;
use talia_prims::{Random, SystemRandom};
use talia_provider::{AdapterCatalog, McpSessions};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::agent_tools;
use crate::apps;
use crate::credentials::{Credentials, Deps};
use crate::exposure::Loaded;
use crate::gateway::{Gateway, McpGatewayRoutes};
use crate::gateway_list::{self, GatewayList};
use crate::http::Endpoint;
use crate::icons::Icons;
use crate::login_shell;
use crate::outbound::Outbound;
use crate::relay::Relay;
use crate::secrets::{self, Secrets};
use crate::sign_ins::McpSignIns;
use crate::tool::Tools;
use crate::tool_list::{self, ToolList};
use crate::webhooks::{self, Webhooks};

/// The version upstream's MCP server says it has: the server's own.
const SERVER_VERSION: &str = "0.1.17";

/// Agents' credentials and the endpoint they use.
pub struct McpFeature {
    /// Where tokens come from.
    pub random: Arc<dyn Random>,
    /// The server's environment variables, for `${NAME}` in the user's MCP
    /// servers.
    pub variables: fn(&str) -> Option<String>,
    /// The shell asked for the variables the environment does not have.
    pub login_shell: fn() -> Option<PathBuf>,
}

impl Default for McpFeature {
    fn default() -> Self {
        Self {
            random: Arc::new(SystemRandom),
            variables: |name| std::env::var(name).ok(),
            login_shell: login_shell::login_shell,
        }
    }
}

impl Feature for McpFeature {
    fn name(&self) -> &'static str {
        "mcp"
    }

    fn register(&self, app: &mut Registry) {
        let env = app.needs::<Env>();
        let settings = app.wants::<dyn SettingsReader>();
        let sessions = Arc::new(McpSessions::default());
        app.slot::<Tools>();
        let gateway = Arc::new(Gateway::new(app.wants::<dyn McpSignIns>()));
        let credentials = Arc::new(Credentials::new(
            Deps {
                env: env.clone(),
                options: app.needs::<ServerOptions>(),
                reads: app.needs::<dyn Reads>(),
                catalog: app.needs::<dyn AdapterCatalog>(),
                settings: settings.clone(),
                projects: app.wants::<dyn ProjectFolders>(),
                random: Arc::clone(&self.random),
                variables: self.variables,
                login_shell: self.login_shell,
                tools: app.needs::<Tools>(),
                gateway: Arc::clone(&gateway),
            },
            Arc::clone(&sessions),
        ));
        watch_settings(
            app,
            settings.clone(),
            Arc::clone(&sessions),
            Arc::clone(&gateway),
        );
        register_relay(app, Arc::clone(&gateway), Arc::clone(&credentials));
        let gateway_for_sign_ins = Arc::clone(&gateway);
        app.provides::<dyn McpGatewayRoutes>(gateway);
        let list = register_gateway(app, self.variables, self.login_shell);
        app.provides::<GatewayList>(list);
        app.provides::<Gateway>(gateway_for_sign_ins);
        register_tool_list(app);
        app.provides::<McpSessions>(sessions);
        app.provides::<dyn McpCredentials>(credentials.clone());
        register_secrets(app, &self.random);
        crate::preview_themes::register(app);
        apps::register(app);

        let stop = CancellationToken::new();
        let endpoint = Arc::new(Endpoint {
            env,
            settings,
            tools: app.needs::<Tools>(),
            credentials,
            feedback: app.wants::<dyn AgentFeedback>(),
            links: app.wants::<dyn LinkSessions>(),
            sessions: Arc::default(),
            loaded: Loaded::default(),
            list_changed: broadcast::Sender::new(16),
            server_version: SERVER_VERSION,
            hub: app.wants::<Hub>(),
            webhooks: Arc::new(Webhooks::new(
                (self.variables)(webhooks::ALLOWED_HOSTS).as_deref(),
                Arc::clone(&self.random),
                stop.clone(),
            )),
            stop: stop.clone(),
        });
        // Any method: the endpoint answers the ones it does not have itself.
        let handler = any(move |request: Request| {
            let endpoint = Arc::clone(&endpoint);
            async move { endpoint.handle(request).await }
        });
        app.http(Method::POST, "/mcp", handler);
        // Others link here only when it keeps an agent of theirs to the modes it
        // has there, and its work within the link (`tools/access.rs`), and
        // follows a task here by its run only when a wait keeps to that run.
        let kept = ["mcpModeLimitHeader", "linkFence", "runScopedThreadWait"];
        app.slot::<EnvironmentCapabilities>().announce(&kept);
        app.slot::<EnvironmentCapabilities>()
            .announce(&["htmlPreviewTheme"]);
        app.on_stop(move || {
            stop.cancel();
            async { Ok(()) }
        });
    }
}

/// The servers as Settings → Tools lists them.
fn register_gateway(
    app: &mut Registry,
    variables: fn(&str) -> Option<String>,
    login_shell: fn() -> Option<PathBuf>,
) -> Arc<GatewayList> {
    let list = Arc::new(GatewayList {
        env: app.needs::<Env>(),
        settings: app.wants::<dyn SettingsReader>(),
        sign_ins: app.wants::<dyn McpSignIns>(),
        variables,
        login_shell,
        outbound: Outbound::default(),
        icons: Icons::default(),
    });
    let icons = Arc::clone(&list);
    let listed = Arc::clone(&list);
    app.unary("mcpGateway.servers", move |request: RpcRequest| {
        gateway_list::rpc(Arc::clone(&listed), request)
    });
    app.unary("mcpGateway.serverIcons", move |request: RpcRequest| {
        gateway_list::icons_rpc(Arc::clone(&icons), request)
    });
    list
}

/// The addresses agents reach the servers the user is signed in to at.
fn register_relay(app: &mut Registry, gateway: Arc<Gateway>, credentials: Arc<Credentials>) {
    let relay = Arc::new(Relay {
        env: app.needs::<Env>(),
        gateway,
        credentials,
        reads: app.needs::<dyn Reads>(),
        settings: app.wants::<dyn SettingsReader>(),
        sign_ins: app.wants::<dyn McpSignIns>(),
        outbound: Outbound::default(),
        refusals: Refusals::new("The gateway refused requests without a credential."),
    });
    // Any method: the gateway refuses the ones it does not have itself.
    for path in ["/mcp/up/", "/mcp/up/{*name}"] {
        let relay = Arc::clone(&relay);
        let handler = any(move |request: Request| {
            let relay = Arc::clone(&relay);
            async move { relay.handle(request).await }
        });
        app.http(Method::POST, path, handler);
    }
}

/// The servers and skills of a thread or project.
fn register_tool_list(app: &mut Registry) {
    let list = Arc::new(ToolList {
        reads: app.needs::<dyn Reads>(),
        settings: app.wants::<dyn SettingsReader>(),
        projects: app.wants::<dyn ProjectFolders>(),
        providers: app.wants::<dyn ProviderSnapshots>(),
    });
    app.unary("tools.list", move |request: RpcRequest| {
        tool_list::rpc(Arc::clone(&list), request)
    });
}

/// Forgets which servers did not start when the user changes them.
fn watch_settings(
    app: &mut Registry,
    settings: Want<dyn SettingsReader>,
    sessions: Arc<McpSessions>,
    gateway: Arc<Gateway>,
) {
    app.on_start(Phase::Background, move |stop: CancellationToken| {
        let sessions = Arc::clone(&sessions);
        let gateway = Arc::clone(&gateway);
        if let Some(reader) = settings.get().cloned() {
            let mut changes = reader.changes();
            let mut before = reader.current();
            tokio::spawn(stop.run_until_cancelled_owned(async move {
                while changes.next().await.is_some() {
                    gateway.policy_changed();
                    let now = reader.current();
                    sessions.clear_startup_failures(|failure| {
                        agent_tools::settles(&before, &now, failure)
                    });
                    before = now;
                }
            }));
        }
        async { Ok(()) }
    });
}

/// The values of `request_secret`: the card's command, what the web app sends
/// back, and the sweep of what nobody used.
fn register_secrets(app: &mut Registry, random: &Arc<dyn Random>) {
    let secrets = Arc::new(Secrets::new(
        app.needs::<Env>(),
        app.needs::<ServerOptions>(),
        app.needs::<dyn Reads>(),
        app.wants::<dyn Dispatcher>(),
        app.wants::<dyn SecretReader>(),
        Arc::clone(random),
    ));
    app.provides::<Secrets>(Arc::clone(&secrets));
    app.provides::<dyn SecretRefs>(Arc::clone(&secrets) as Arc<dyn SecretRefs>);
    app.command(secrets::COMMAND, Arc::new(secrets::Card));
    let own = Arc::clone(&secrets);
    app.unary("secrets.answerRequest", move |request: RpcRequest| {
        secrets::answer_rpc(Arc::clone(&own), request)
    });
    let own = Arc::clone(&secrets);
    app.unary("secrets.storePasted", move |request: RpcRequest| {
        secrets::pasted_rpc(Arc::clone(&own), request)
    });
    let flags = FixedConfig::flags(&["pastedSecretFiles"]);
    app.slot::<ConfigParts>().0.push(Arc::new(flags));
    app.on_start(Phase::Background, move |stop| {
        let secrets = Arc::clone(&secrets);
        tokio::spawn(async move { secrets.sweep_until(stop).await });
        async { Ok(()) }
    });
}
