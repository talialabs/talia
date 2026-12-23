//! Puts the driver into the server's list. The driver itself needs what the
//! server knows only once every feature has registered, so it is built when the
//! first instance asks for its adapter.

use std::sync::{Arc, OnceLock};

use serde_json::Value;
use talia_agent_scope::AgentScopes;
use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_claude::ClaudeModels;
use talia_kernel::{
    Cause, CommandStops, DriverFactory, DriverList, Env, ImportedWork, ProviderStatus,
    RateLimitReports, Reads, SettingsReader, SettingsWriter, TextGenerator,
};
use talia_model::ProviderInstanceId;
use talia_provider::{Continuations, McpSessions, ProviderAdapter};

use crate::adapter::{CodexFactory, DRIVER};
use crate::host::{Host, StoppedCommands};
use crate::managed::{Logins, Managed, Programs};

/// Adds Codex to the [`DriverList`].
pub struct CodexFeature;

impl Feature for CodexFeature {
    fn name(&self) -> &'static str {
        "codex"
    }

    fn register(&self, app: &mut Registry) {
        let stopped = Arc::new(StoppedCommands::default());
        app.provides::<dyn CommandStops>(stopped.clone());
        let driver = Driver {
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            mcp: app.wants::<McpSessions>(),
            continuations: app.wants::<Continuations>(),
            rate_limits: app.wants::<dyn RateLimitReports>(),
            imported: app.wants::<dyn ImportedWork>(),
            programs: app.wants::<dyn Programs>(),
            logins: app.wants::<dyn Logins>(),
            settings: app.wants::<dyn SettingsReader>(),
            reads: app.wants::<dyn Reads>(),
            settings_writer: app.wants::<dyn SettingsWriter>(),
            scopes: app.wants::<AgentScopes>(),
            manifest: app.wants::<ClaudeModels>(),
            stopped_commands: stopped,
            factory: OnceLock::new(),
        };
        app.slot::<DriverList>().0.push(Arc::new(driver));
    }
}

struct Driver {
    env: Need<Env>,
    options: Need<ServerOptions>,
    mcp: Want<McpSessions>,
    continuations: Want<Continuations>,
    rate_limits: Want<dyn RateLimitReports>,
    imported: Want<dyn ImportedWork>,
    programs: Want<dyn Programs>,
    logins: Want<dyn Logins>,
    settings: Want<dyn SettingsReader>,
    reads: Want<dyn Reads>,
    settings_writer: Want<dyn SettingsWriter>,
    scopes: Want<AgentScopes>,
    manifest: Want<ClaudeModels>,
    stopped_commands: Arc<StoppedCommands>,
    factory: OnceLock<Arc<CodexFactory>>,
}

impl Driver {
    fn factory(&self) -> &Arc<CodexFactory> {
        self.factory.get_or_init(|| {
            let (programs, logins) = (self.programs.get(), self.logins.get());
            let managed = programs.zip(logins).map(|(programs, logins)| Managed {
                programs: Arc::clone(programs),
                logins: Arc::clone(logins),
            });
            Arc::new(
                CodexFactory::new(Host {
                    env: (**self.env.get()).clone(),
                    process_env: std::env::vars_os().collect(),
                    home: std::env::home_dir().unwrap_or_default(),
                    attachments_dir: self.options.get().state_dir.join("attachments"),
                    mcp: self.mcp.get().cloned().unwrap_or_default(),
                    continuations: self.continuations.get().cloned().unwrap_or_default(),
                    rate_limits: self.rate_limits.get().cloned(),
                    imported: self.imported.get().cloned(),
                    managed,
                    state_dir: self.options.get().state_dir.clone(),
                    settings: self.settings.get().cloned(),
                    reads: self.reads.get().cloned(),
                    settings_writer: self.settings_writer.get().cloned(),
                    spawn: Arc::new(talia_codex_client::spawn),
                    scopes: self
                        .scopes
                        .get()
                        .map(|it| (**it).clone())
                        .unwrap_or_default(),
                    manifest: self
                        .manifest
                        .get()
                        .map_or_else(|| Arc::new(ClaudeModels::bundled()), Arc::clone),
                })
                .with_stopped_commands(Arc::clone(&self.stopped_commands)),
            )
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
