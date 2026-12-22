//! What this crate adds to the server.

use std::ffi::OsString;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use axum::extract::Request;
use axum::http::Method;
use axum::routing::get;
use talia_app::{EnvironmentCapabilities, Feature, Need, Phase, Registry, ServerOptions};
use talia_auth::SessionCheck;
use talia_kernel::{EffectError, EffectHandler, Env, OrchestrationRegistry as _, PendingEffect};
use talia_prims::{Clock, UuidSource};
use tokio_util::sync::CancellationToken;

use crate::browser::{Config, ServerBrowser};
use crate::sessions::Sessions;
use crate::{chrome, rpc, stream};

const STREAM: &str = "/api/preview-stream/ws";

pub(crate) struct Services {
    pub sessions: Arc<Sessions>,
    pub browser: Arc<ServerBrowser>,
    pub auth: Arc<dyn SessionCheck>,
    pub clock: Arc<dyn Clock>,
    pub uuids: Arc<dyn UuidSource>,
    /// Cancelled when the server stops.
    pub stopping: CancellationToken,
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
    options: Need<ServerOptions>,
    env: Need<Env>,
    auth: Need<dyn SessionCheck>,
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
        };
        let browser = ServerBrowser::new(
            config,
            Arc::clone(&sessions),
            Arc::clone(&env.clock),
            Arc::clone(&env.uuids),
        );
        Services {
            sessions,
            browser,
            auth: Arc::clone(self.auth.get()),
            clock: Arc::clone(&env.clock),
            uuids: Arc::clone(&env.uuids),
            stopping: CancellationToken::new(),
        }
    }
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
}

impl Default for PreviewFeature {
    fn default() -> Self {
        Self {
            environment: chrome::environment(),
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
            options: app.needs(),
            env: app.needs(),
            auth: app.needs(),
        };
        let build: Box<dyn FnOnce() -> Services + Send> = Box::new(move || needs.build());
        let services = Shared(Arc::new(LazyLock::new(build)));
        rpc::register(app, &services);
        let watched = services.clone();
        app.http(
            Method::GET,
            STREAM,
            get(move |request: Request| {
                let services = watched.clone();
                async move { stream::serve(services.get(), request).await }
            }),
        );
        app.effect("preview.cleanup", Arc::new(Cleanup(services.clone())));
        // The web app opens server tabs only where this is said.
        app.slot::<EnvironmentCapabilities>()
            .announce(&["serverBrowser"]);
        let started = services.clone();
        app.on_start(Phase::Configure, move |_| {
            let services = started.clone();
            async move {
                services.get().browser.start();
                Ok(())
            }
        });
        let stopped = services.clone();
        app.on_stop(move || {
            let services = stopped.clone();
            async move {
                let services = services.get();
                services.stopping.cancel();
                services.browser.shutdown().await;
                Ok(())
            }
        });
    }
}
