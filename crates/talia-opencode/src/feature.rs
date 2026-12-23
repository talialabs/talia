//! Puts the driver into the server's list, stops at the start what a crash
//! left, and ends the shared servers at the end. The driver itself needs what
//! the server knows only once every feature has registered, so it is built when
//! first asked for.

use std::sync::{Arc, OnceLock};

use serde_json::Value;
use talia_agent_scope::AgentScopes;
use talia_app::{Feature, Need, Phase, Registry, ServerOptions, Want};
use talia_kernel::{
    Cause, DriverFactory, DriverList, Env, ProviderSnapshots, ProviderStatus, SettingsReader,
    TextGenerator,
};
use talia_model::ProviderInstanceId;
use talia_provider::{Continuations, McpSessions, ProviderAdapter};

use crate::adapter::{DRIVER, OpenCodeFactory};
use crate::host::Host;

/// Adds OpenCode to the [`DriverList`].
pub struct OpenCodeFeature;

impl Feature for OpenCodeFeature {
    fn name(&self) -> &'static str {
        "opencode"
    }

    fn register(&self, app: &mut Registry) {
        let driver = Arc::new(Driver {
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            scopes: app.wants::<AgentScopes>(),
            settings: app.wants::<dyn SettingsReader>(),
            snapshots: app.wants::<dyn ProviderSnapshots>(),
            factory: OnceLock::new(),
        });
        app.slot::<DriverList>().0.push(driver.clone());
        let started = Arc::clone(&driver);
        app.on_start(Phase::Recover, move |_| {
            let driver = Arc::clone(&started);
            async move {
                // Stopping an orphan takes up to two seconds; nothing waits.
                tokio::spawn(async move { driver.factory().reap().await });
                Ok(())
            }
        });
        app.on_stop(move || {
            let driver = Arc::clone(&driver);
            async move {
                if let Some(factory) = driver.factory.get() {
                    factory.shut_down().await;
                }
                Ok(())
            }
        });
    }
}

struct Driver {
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    continuations: Want<Continuations>,
    scopes: Want<AgentScopes>,
    settings: Want<dyn SettingsReader>,
    snapshots: Want<dyn ProviderSnapshots>,
    factory: OnceLock<Arc<OpenCodeFactory>>,
}

impl Driver {
    fn factory(&self) -> &Arc<OpenCodeFactory> {
        self.factory.get_or_init(|| {
            let options = self.options.get();
            let settings = self.settings.clone();
            Arc::new(OpenCodeFactory::new(Host {
                env: (**self.env.get()).clone(),
                process_env: std::env::vars_os().collect(),
                home: std::env::home_dir().unwrap_or_default(),
                cwd: options.cwd.clone(),
                state_dir: options.state_dir.clone(),
                attachments_dir: options.state_dir.join("attachments"),
                mcp: self.mcp.get().cloned().unwrap_or_default(),
                continuations: self.continuations.get().cloned().unwrap_or_default(),
                scopes: AgentScopes::of(&self.scopes),
                background_compaction: Arc::new(move || {
                    let settings = settings.get();
                    settings
                        .is_some_and(|settings| settings.current().background_compaction_enabled)
                }),
                snapshots: self.snapshots.clone(),
            }))
        })
    }
}

impl DriverFactory for Driver {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        self.factory().adapter(instance, config)
    }

    fn status(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        self.factory().status(instance, config)
    }

    fn text_generator(&self) -> Option<Arc<dyn TextGenerator>> {
        Some(Arc::clone(self.factory()) as Arc<dyn TextGenerator>)
    }
}
