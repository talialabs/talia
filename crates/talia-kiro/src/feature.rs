//! Puts the driver into the server's list.

use std::sync::{Arc, OnceLock};

use serde_json::Value;
use talia_acp::session::{AcpAdapter, Host, Instance as Adapter};
use talia_acp_registry::spawner::Marked;
use talia_agent_scope::AgentScopes;
use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_claude_cli::process_env;
use talia_kernel::{Cause, DriverFactory, DriverList, Env, ProviderStatus};
use talia_model::ProviderInstanceId;
use talia_prims::SystemRandom;
use talia_provider::{Continuations, McpSessions, ProviderAdapter};

use crate::DRIVER;
use crate::flavor::Kiro;
use crate::settings::Instance;
use crate::status::{Defaults, Status};

/// Adds Kiro to the [`DriverList`].
pub struct KiroFeature;

impl Feature for KiroFeature {
    fn name(&self) -> &'static str {
        DRIVER
    }

    fn register(&self, app: &mut Registry) {
        talia_acp::remember_program();
        let driver = Driver {
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            scopes: app.wants::<AgentScopes>(),
            host: OnceLock::new(),
            defaults: Arc::default(),
        };
        app.slot::<DriverList>().0.push(Arc::new(driver));
    }
}

struct Driver {
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    continuations: Want<Continuations>,
    scopes: Want<AgentScopes>,
    host: OnceLock<Host>,
    defaults: Arc<Defaults>,
}

impl Driver {
    fn host(&self) -> &Host {
        self.host.get_or_init(|| Host {
            env: (**self.env.get()).clone(),
            random: Arc::new(SystemRandom),
            spawner: Arc::new(Marked::new(Arc::clone(&self.env.get().uuids))),
            attachments_dir: self.options.get().state_dir.join("attachments"),
            mcp: self.mcp.get().cloned().unwrap_or_default(),
            continuations: self.continuations.get().cloned().unwrap_or_default(),
            scopes: AgentScopes::of(&self.scopes),
        })
    }

    fn read(config: &Value) -> Result<Arc<Instance>, Cause> {
        let home = std::env::home_dir().unwrap_or_default();
        let instance =
            Instance::read(config, &process_env(), &home).map_err(talia_kernel::cause)?;
        Ok(Arc::new(instance))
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
        let host = self.host().clone();
        let flavor = Kiro {
            id: instance.to_string(),
            instance: Self::read(config)?,
            defaults: Arc::clone(&self.defaults),
            clock: Arc::clone(&host.env.clock),
        };
        Ok(Arc::new(Adapter(AcpAdapter::new(
            instance.clone(),
            Arc::new(flavor),
            host,
        ))))
    }

    fn status(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        let own = Self::read(config)?;
        let host = self.host();
        Ok(Some(Arc::new(Status {
            id: instance.to_string(),
            instance: own,
            defaults: Arc::clone(&self.defaults),
            spawner: Arc::clone(&host.spawner),
            clock: Arc::clone(&host.env.clock),
            cwd: self.options.get().cwd.to_string_lossy().into_owned(),
        })))
    }
}
