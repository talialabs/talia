//! Puts the driver into the server's list. The driver itself needs what the
//! server knows only once every feature has registered, so it is built when the
//! first instance asks for its adapter.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use serde_json::Value;
use talia_agent_scope::AgentScopes;
use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_kernel::{
    Cause, ClaudeWorkflows, Dispatcher, DriverFactory, DriverList, Env, ImportedWork,
    ProviderSnapshots, RateLimitReports, Reads, Sessions, SettingsReader,
};
use talia_model::ProviderInstanceId;
use talia_prims::SystemRandom;
use talia_provider::{Continuations, McpSessions, ProviderAdapter};

use crate::adapter::{ClaudeFactory, DRIVER};
use crate::host::Host;
use crate::models::{ClaudeModels, Place};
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
        let models = models(app);
        app.provides::<ClaudeModels>(Arc::clone(&models));
        let driver = Driver {
            models,
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            imported: app.wants::<dyn ImportedWork>(),
            rate_limits: app.wants::<dyn RateLimitReports>(),
            snapshots: app.wants::<dyn ProviderSnapshots>(),
            settings: app.wants::<dyn SettingsReader>(),
            scopes: app.wants::<AgentScopes>(),
            reads: app.wants::<dyn Reads>(),
            sessions: app.wants::<dyn Sessions>(),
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

/// The models on offer, for the sessions and for whoever checks the CLIs. The
/// manifest is kept in the state folder.
fn models(app: &mut Registry) -> Arc<ClaudeModels> {
    let options = app.needs::<ServerOptions>();
    let env = app.needs::<Env>();
    let settings = app.wants::<dyn SettingsReader>();
    Arc::new(ClaudeModels::downloading(move || {
        let settings = settings.clone();
        Place {
            cache: Some(options.get().state_dir.join("model-manifest.json")),
            clock: Arc::clone(&env.get().clock),
            checks: Box::new(move || {
                let settings = settings.get();
                settings.is_some_and(|settings| settings.current().enable_provider_update_checks)
            }),
        }
    }))
}

struct Driver {
    models: Arc<ClaudeModels>,
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    continuations: Want<Continuations>,
    imported: Want<dyn ImportedWork>,
    rate_limits: Want<dyn RateLimitReports>,
    snapshots: Want<dyn ProviderSnapshots>,
    settings: Want<dyn SettingsReader>,
    scopes: Want<AgentScopes>,
    reads: Want<dyn Reads>,
    sessions: Want<dyn Sessions>,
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
                snapshots: self.snapshots.get().cloned(),
                settings: self.settings.get().cloned(),
                scopes: self
                    .scopes
                    .get()
                    .map(|it| (**it).clone())
                    .unwrap_or_default(),
                reads: self.reads.get().cloned(),
                sessions: self.sessions.get().cloned(),
                models: Arc::clone(&self.models),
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
