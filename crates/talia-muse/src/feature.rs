//! Puts the driver into the server's list. The driver itself needs what the
//! server knows only once every feature has registered, so it is built when
//! first asked for.

use std::sync::{Arc, OnceLock};

use serde_json::Value;
use talia_agent_scope::AgentScopes;
use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_kernel::{
    Cause, DriverFactory, DriverList, Env, ProviderSnapshots, ProviderStatus, RateLimitReports,
    TextGenerator,
};
use talia_model::ProviderInstanceId;
use talia_provider::{Continuations, McpSessions, ProviderAdapter};

use crate::adapter::{DRIVER, MuseFactory};
use crate::host::Host;

/// Adds Muse Code to the [`DriverList`].
pub struct MuseFeature;

impl Feature for MuseFeature {
    fn name(&self) -> &'static str {
        "muse"
    }

    fn register(&self, app: &mut Registry) {
        let driver = Arc::new(Driver {
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            rate_limits: app.wants::<dyn RateLimitReports>(),
            snapshots: app.wants::<dyn ProviderSnapshots>(),
            scopes: app.wants::<AgentScopes>(),
            factory: OnceLock::new(),
        });
        app.slot::<DriverList>().0.push(driver);
    }
}

struct Driver {
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    continuations: Want<Continuations>,
    rate_limits: Want<dyn RateLimitReports>,
    snapshots: Want<dyn ProviderSnapshots>,
    scopes: Want<AgentScopes>,
    factory: OnceLock<Arc<MuseFactory>>,
}

impl Driver {
    fn factory(&self) -> &Arc<MuseFactory> {
        self.factory.get_or_init(|| {
            let options = self.options.get();
            Arc::new(MuseFactory::new(Host {
                env: (**self.env.get()).clone(),
                process_env: std::env::vars_os().collect(),
                home: std::env::home_dir().unwrap_or_default(),
                cwd: options.cwd.clone(),
                attachments_dir: options.state_dir.join("attachments"),
                mcp: self.mcp.get().cloned().unwrap_or_default(),
                continuations: self.continuations.get().cloned().unwrap_or_default(),
                rate_limits: self.rate_limits.get().cloned(),
                snapshots: self.snapshots.get().cloned(),
                scopes: AgentScopes::of(&self.scopes),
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
