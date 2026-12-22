//! Connects the crate to the server.

use std::sync::Arc;

use axum::extract::Request;
use axum::http::Method;
use axum::routing::any;
use futures_util::StreamExt;
use talia_app::{
    ConfigParts, EnvironmentCapabilities, Feature, FixedConfig, Phase, Registry, RpcRequest,
    ServerOptions, Want,
};
use talia_auth::LinkSessions;
use talia_kernel::{
    Dispatcher, Env, McpCredentials, OrchestrationRegistry as _, ProjectFolders, Reads,
    SettingsReader,
};
use talia_prims::{Random, SystemRandom};
use talia_provider::{AdapterCatalog, McpSessions};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::agent_tools;
use crate::credentials::{Credentials, Deps};
use crate::exposure::Loaded;
use crate::http::Endpoint;
use crate::secrets::{self, Secrets};
use crate::tool::Tools;

/// The version upstream's MCP server says it has: the server's own.
const SERVER_VERSION: &str = "0.1.17";

/// Agents' credentials and the endpoint they use.
pub struct McpFeature {
    /// Where tokens come from.
    pub random: Arc<dyn Random>,
    /// The server's environment variables, for `${NAME}` in the user's MCP
    /// servers.
    pub variables: fn(&str) -> Option<String>,
}

impl Default for McpFeature {
    fn default() -> Self {
        Self {
            random: Arc::new(SystemRandom),
            variables: |name| std::env::var(name).ok(),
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
                tools: app.needs::<Tools>(),
            },
            Arc::clone(&sessions),
        ));
        watch_settings(app, settings.clone(), Arc::clone(&sessions));
        app.provides::<McpSessions>(sessions);
        app.provides::<dyn McpCredentials>(credentials.clone());
        register_secrets(app, &self.random);

        let stop = CancellationToken::new();
        let endpoint = Arc::new(Endpoint {
            env,
            settings,
            tools: app.needs::<Tools>(),
            credentials,
            links: app.wants::<dyn LinkSessions>(),
            sessions: Arc::default(),
            loaded: Loaded::default(),
            list_changed: broadcast::Sender::new(16),
            server_version: SERVER_VERSION,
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
        app.on_stop(move || {
            stop.cancel();
            async { Ok(()) }
        });
    }
}

/// Forgets which servers did not start when the user changes them.
fn watch_settings(
    app: &mut Registry,
    settings: Want<dyn SettingsReader>,
    sessions: Arc<McpSessions>,
) {
    app.on_start(Phase::Background, move |stop: CancellationToken| {
        let sessions = Arc::clone(&sessions);
        if let Some(reader) = settings.get().cloned() {
            let mut changes = reader.changes();
            let mut before = reader.current();
            tokio::spawn(stop.run_until_cancelled_owned(async move {
                while changes.next().await.is_some() {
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
        Arc::clone(random),
    ));
    app.provides::<Secrets>(Arc::clone(&secrets));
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
