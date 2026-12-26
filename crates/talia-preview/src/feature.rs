//! What this crate adds to the server.

use std::ffi::OsString;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::routing::{get, post};
use talia_agent_scope::AgentScopes;
use talia_app::{EnvironmentCapabilities, Feature, Need, Phase, Registry, ServerOptions, Want};
use talia_auth::SessionCheck;
use talia_kernel::{
    EffectError, EffectHandler, Env, OrchestrationRegistry as _, PendingEffect, SettingsReader,
};
use talia_mcp::ToolError;
use talia_prims::{Clock, UuidSource};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

use crate::app_socket::Came;
use crate::browser::{Config, ServerBrowser};
use crate::chrome::install::{Archives, Online};
use crate::desktop::Desktop;
use crate::open_route;
use crate::render::{LIVE_PATH, LivePages, Renderer};
use crate::sessions::Sessions;
use crate::tools::broker::Broker;
use crate::{app_socket, chrome, rpc, stream, tools, tunnel};

const STREAM: &str = "/api/preview-stream/ws";
const DOWNLOAD: &str = "/api/preview-stream/download";
const UPLOAD: &str = "/api/preview-stream/upload";

pub(crate) struct Services {
    pub sessions: Arc<Sessions>,
    pub browser: Arc<ServerBrowser>,
    /// The tabs the app on this computer draws.
    pub desktop: Arc<Desktop>,
    pub auth: Arc<dyn SessionCheck>,
    pub clock: Arc<dyn Clock>,
    pub uuids: Arc<dyn UuidSource>,
    /// Cancelled when the server stops.
    pub stopping: CancellationToken,
    /// Takes agents' calls to the browser.
    pub broker: Broker,
    pub state_dir: PathBuf,
    pub settings: Arc<dyn SettingsReader>,
    /// The port this server listens on.
    pub port: u16,
    /// Where the browser on this machine reaches this server.
    pub near: String,
    environment_id: OnceCell<String>,
}

impl Services {
    /// The id of this server's environment, read once.
    pub async fn environment_id(&self) -> Result<String, ToolError> {
        let read = self.environment_id.get_or_try_init(|| async {
            let (folder, uuids) = (self.state_dir.clone(), Arc::clone(&self.uuids));
            let read = move || talia_auth::environment_id(&folder, uuids.as_ref());
            let internal = |error: String| ToolError::Internal(error);
            tokio::task::spawn_blocking(read)
                .await
                .map_err(|error| internal(error.to_string()))?
                .map_err(|error| internal(error.to_string()))
        });
        read.await.cloned()
    }
}

/// Made at its first use: features get their services only after all have
/// registered.
#[derive(Clone)]
pub(crate) struct Shared(Arc<LazyLock<Services, Box<dyn FnOnce() -> Services + Send>>>);

impl Shared {
    pub fn get(&self) -> &Services {
        &self.0
    }
}

struct Needs {
    environment: Vec<(OsString, OsString)>,
    archives: Arc<dyn Archives>,
    options: Need<ServerOptions>,
    env: Need<Env>,
    auth: Need<dyn SessionCheck>,
    settings: Need<dyn SettingsReader>,
    scopes: Want<AgentScopes>,
}

impl Needs {
    fn build(self) -> Services {
        let env = self.env.get();
        let options = self.options.get();
        let sessions = Arc::new(Sessions::new(
            Arc::clone(&env.clock),
            Arc::clone(&env.uuids),
        ));
        let config = Config {
            base_dir: options.base_dir.clone(),
            state_dir: options.state_dir.clone(),
            environment: self.environment,
            scopes: AgentScopes::of(&self.scopes),
        };
        let desktop = Desktop::new(Arc::clone(&env.clock));
        let browser = ServerBrowser::new(
            config,
            Arc::clone(&sessions),
            Arc::clone(&desktop),
            Arc::clone(&env.clock),
            Arc::clone(&env.uuids),
            self.archives,
        );
        let broker = Broker::new(
            Arc::clone(&browser) as _,
            Arc::clone(&env.clock),
            env.uuids.v4(),
        );
        Services {
            sessions,
            browser,
            desktop,
            auth: Arc::clone(self.auth.get()),
            clock: Arc::clone(&env.clock),
            uuids: Arc::clone(&env.uuids),
            stopping: CancellationToken::new(),
            broker,
            state_dir: options.state_dir.clone(),
            settings: Arc::clone(self.settings.get()),
            port: options.port,
            near: near(options.host.as_deref(), options.port),
            environment_id: OnceCell::new(),
        }
    }
}

/// The address of a server that listens on `host` for who is on its machine.
fn near(host: Option<&str>, port: u16) -> String {
    let host = host.unwrap_or_default();
    let host = match host.parse::<IpAddr>() {
        Ok(address) if address.is_unspecified() => "127.0.0.1".to_owned(),
        Ok(IpAddr::V6(address)) => format!("[{address}]"),
        Err(_) if host.is_empty() => "127.0.0.1".to_owned(),
        _ => host.to_owned(),
    };
    format!("http://{host}:{port}")
}

/// `preview.cleanup`: a deleted thread's tabs are closed.
struct Cleanup(Shared);

#[async_trait]
impl EffectHandler for Cleanup {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _will_retry: bool,
        _cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        self.0.get().sessions.close(effect.thread_id.as_str(), None);
        Ok(())
    }
}

/// The preview: the browser tab beside a conversation.
pub struct PreviewFeature {
    /// The server's environment, which the browser starts with.
    pub environment: Vec<(OsString, OsString)>,
    /// Where the browser is downloaded from at its first use.
    pub archives: Arc<dyn Archives>,
}

impl Default for PreviewFeature {
    fn default() -> Self {
        Self {
            environment: chrome::environment(),
            archives: Arc::new(Online::default()),
        }
    }
}

impl Feature for PreviewFeature {
    fn name(&self) -> &'static str {
        "preview"
    }

    fn register(&self, app: &mut Registry) {
        let needs = Needs {
            environment: self.environment.clone(),
            archives: Arc::clone(&self.archives),
            options: app.needs(),
            env: app.needs(),
            auth: app.needs(),
            settings: app.needs(),
            scopes: app.wants(),
        };
        let build: Box<dyn FnOnce() -> Services + Send> = Box::new(move || needs.build());
        let services = Shared(Arc::new(LazyLock::new(build)));
        rpc::register(app, &services);
        tools::register(app, &services);
        let renderer = Arc::new(Renderer::new(services.clone()));
        let live = LivePages::new(services.clone(), renderer);
        let running = live.clone();
        app.http(
            Method::GET,
            LIVE_PATH,
            get(move |request: Request| {
                let live = live.clone();
                async move { live.serve(request).await }
            }),
        );
        let watched = services.clone();
        app.http(
            Method::GET,
            STREAM,
            get(move |request: Request| {
                let services = watched.clone();
                async move { stream::serve(services.get(), request).await }
            }),
        );
        let fetching = services.clone();
        app.http(
            Method::GET,
            DOWNLOAD,
            get(move |request: Request| {
                let services = fetching.clone();
                async move { stream::download(services.get(), request).await }
            }),
        );
        let sending = services.clone();
        app.http(
            Method::POST,
            UPLOAD,
            post(move |request: Request| {
                let services = sending.clone();
                async move { stream::upload(services.get(), request).await }
            }),
        );
        // Upstream says so of this path, which its `GET /api/preview-stream/*` takes.
        app.http(
            Method::GET,
            UPLOAD,
            get(|| async { (StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed") }),
        );
        let opening = services.clone();
        app.http(
            Method::POST,
            open_route::PATH,
            post(move |request: Request| {
                let services = opening.clone();
                async move { open_route::serve(services.get(), request).await }
            }),
        );
        let tunnelling = services.clone();
        app.http(
            Method::GET,
            tunnel::PATH,
            get(move |request: Request| {
                let services = tunnelling.clone();
                async move { tunnel::serve(services.get(), request).await }
            }),
        );
        let drawing = services.clone();
        app.http(
            Method::GET,
            app_socket::PATH,
            get(move |request: Request| {
                let services = drawing.clone();
                async move {
                    app_socket::serve(services.get(), Came::ThroughThePort, request).await
                }
            }),
        );
        app.effect("preview.cleanup", Arc::new(Cleanup(services.clone())));
        // The web app opens server tabs only where this is said.
        // And the switch of the tunnel only where this is.
        app.slot::<EnvironmentCapabilities>()
            .announce(&["serverBrowser", "previewTunnelSetting"]);
        let started = services.clone();
        app.on_start(Phase::Configure, move |_| {
            let services = started.clone();
            async move {
                let browser = &services.get().browser;
                browser.warn_of_a_blocked_sandbox();
                browser.start();
                app_socket::listen(&services);
                Ok(())
            }
        });
        let stopped = services.clone();
        app.on_stop(move || {
            let services = stopped.clone();
            let running = running.clone();
            async move {
                let services = services.get();
                services.stopping.cancel();
                running.ended().await;
                services.browser.shutdown().await;
                Ok(())
            }
        });
    }
}
