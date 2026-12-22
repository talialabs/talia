//! Puts the driver into the server's list. The driver itself needs what the
//! server knows only once every feature has registered, so it is built when the
//! first instance asks for its adapter.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use serde_json::Value;
use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_kernel::{
    Cause, ClaudeWorkflows, Dispatcher, DriverFactory, DriverList, Env, ImportedWork,
    RateLimitReports, Reads, Sessions, SettingsReader,
};
use talia_model::ProviderInstanceId;
use talia_prims::SystemRandom;
use talia_provider::{Continuations, McpSessions, ProviderAdapter};

use crate::adapter::{ClaudeFactory, DRIVER};
use crate::host::Host;
use crate::settings::Places;
use crate::stop_workflow::StopWorkflow;
use crate::workflow_files;

/// Adds Claude to the [`DriverList`].
pub struct ClaudeFeature;

impl Feature for ClaudeFeature {
    fn name(&self) -> &'static str {
        "claude"
    }

    fn register(&self, app: &mut Registry) {
        let driver = Driver {
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            imported: app.wants::<dyn ImportedWork>(),
            rate_limits: app.wants::<dyn RateLimitReports>(),
            settings: app.wants::<dyn SettingsReader>(),
            factory: OnceLock::new(),
        };
        app.slot::<DriverList>().0.push(Arc::new(driver));
        let home = std::env::home_dir().unwrap_or_default();
        app.unary("orchestration.getWorkflowScript", move |request| {
            workflow_files::script(home.clone(), request)
        });
        let stop = StopWorkflow {
            reads: app.needs::<dyn Reads>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            sessions: app.wants::<dyn Sessions>(),
        };
        app.provides::<dyn ClaudeWorkflows>(Arc::new(stop.clone()));
        app.unary("orchestration.stopWorkflow", move |request| {
            stop.clone().answer(request)
        });
    }
}

struct Driver {
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    continuations: Want<Continuations>,
    imported: Want<dyn ImportedWork>,
    rate_limits: Want<dyn RateLimitReports>,
    settings: Want<dyn SettingsReader>,
    factory: OnceLock<ClaudeFactory>,
}

impl Driver {
    fn factory(&self) -> &ClaudeFactory {
        self.factory.get_or_init(|| {
            let places = Places {
                home: std::env::home_dir().unwrap_or_default(),
                managed: PathBuf::from("/etc/claude-code"),
            };
            let host = Host::new(
                (**self.env.get()).clone(),
                Arc::new(SystemRandom),
                places,
                self.options.get().state_dir.join("attachments"),
                self.mcp.get().cloned().unwrap_or_default(),
                self.continuations.get().cloned().unwrap_or_default(),
            );
            ClaudeFactory::new(Host {
                imported: self.imported.get().cloned(),
                rate_limits: self.rate_limits.get().cloned(),
                settings: self.settings.get().cloned(),
                ..host
            })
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
}
