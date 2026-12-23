//! Puts the driver into the server's list. The driver itself needs what the
//! server knows only once every feature has registered, so it is built when
//! first asked for.

use std::sync::{Arc, OnceLock};

use serde_json::Value;
use talia_agent_scope::AgentScopes;
use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_kernel::{
    Cause, DriverFactory, DriverList, Env, ProviderStatus, SettingsReader, TextGenerator,
};
use talia_model::ProviderInstanceId;
use talia_provider::{Continuations, McpSessions, ProviderAdapter};

use crate::adapter::{DRIVER, PiFactory};
use crate::host::Host;

/// Adds Pi to the [`DriverList`].
pub struct PiFeature;

impl Feature for PiFeature {
    fn name(&self) -> &'static str {
        "pi"
    }

    fn register(&self, app: &mut Registry) {
        let driver = Arc::new(Driver {
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            scopes: app.wants::<AgentScopes>(),
            settings: app.wants::<dyn SettingsReader>(),
            factory: OnceLock::new(),
        });
        app.slot::<DriverList>().0.push(driver);
    }
}

struct Driver {
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    settings: Want<dyn SettingsReader>,
    continuations: Want<Continuations>,
    scopes: Want<AgentScopes>,
    factory: OnceLock<Arc<PiFactory>>,
}

impl Driver {
    fn factory(&self) -> &Arc<PiFactory> {
        self.factory.get_or_init(|| {
            let options = self.options.get();
            Arc::new(PiFactory::new(Host {
                env: (**self.env.get()).clone(),
                process_env: std::env::vars_os().collect(),
                home: std::env::home_dir().unwrap_or_default(),
                cwd: options.cwd.clone(),
                state_dir: options.state_dir.clone(),
                attachments_dir: options.state_dir.join("attachments"),
                mcp: self.mcp.get().cloned().unwrap_or_default(),
                settings: self.settings.get().cloned(),
                continuations: self.continuations.get().cloned().unwrap_or_default(),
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
