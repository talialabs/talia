//! What this crate adds to the server.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_kernel::{
    Env, OrchestrationRegistry, Reads, ScriptTerminals, SettingsReader, TerminalActivity,
    WorktreeRestore,
};

use crate::lifecycle::{Cleanup, Settlement};
use crate::manager::{Config, Terminals};
use crate::port::Port;
use crate::rpc;
use crate::shell::Environment;

pub(crate) struct Services {
    pub terminals: Terminals,
    pub settings: Arc<dyn SettingsReader>,
    pub home: PathBuf,
    pub reads: Want<dyn Reads>,
    /// Without it no terminal opens in a worktree that is gone.
    pub worktrees: Want<dyn WorktreeRestore>,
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
    environment: Environment,
    options: Need<ServerOptions>,
    env: Need<Env>,
    settings: Need<dyn SettingsReader>,
    reads: Want<dyn Reads>,
    worktrees: Want<dyn WorktreeRestore>,
}

impl Needs {
    fn build(self) -> Services {
        let logs = self.options.get().state_dir.join("logs").join("terminals");
        let mut config = Config::new(logs, self.environment);
        config.server_version = crate::SERVER_VERSION.into();
        let home = config.home.clone();
        Services {
            terminals: Terminals::new(self.env.get().as_ref().clone(), config),
            settings: Arc::clone(self.settings.get()),
            home,
            reads: self.reads,
            worktrees: self.worktrees,
        }
    }
}

/// Terminals: shells in pseudo terminals and their scrollback.
pub struct TerminalFeature {
    /// The server's environment, which shells inherit.
    pub environment: Vec<(OsString, OsString)>,
}

impl Default for TerminalFeature {
    fn default() -> Self {
        Self {
            environment: std::env::vars_os().collect(),
        }
    }
}

impl Feature for TerminalFeature {
    fn name(&self) -> &'static str {
        "terminal"
    }

    fn register(&self, app: &mut Registry) {
        let needs = Needs {
            environment: self.environment.iter().cloned().collect(),
            options: app.needs(),
            env: app.needs(),
            settings: app.needs(),
            reads: app.wants(),
            worktrees: app.wants(),
        };
        let build: Box<dyn FnOnce() -> Services + Send> = Box::new(move || needs.build());
        let services = Shared(Arc::new(LazyLock::new(build)));
        rpc::register(app, &services);
        app.effect("terminal.cleanup", Arc::new(Cleanup(services.clone())));
        app.reactor(Arc::new(Settlement(services.clone())));
        app.provides::<dyn ScriptTerminals>(Arc::new(Port(services.clone())));
        app.provides::<dyn TerminalActivity>(Arc::new(Port(services.clone())));
        let stopped = services.clone();
        app.on_stop(move || {
            let services = stopped.clone();
            async move {
                services.get().terminals.shutdown().await;
                Ok(())
            }
        });
    }
}
