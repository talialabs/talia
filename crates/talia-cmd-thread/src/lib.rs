//! The thread commands: upstream's `dispatchThreadCreate`,
//! `dispatchThreadVisit`, `dispatchThreadMutation`, the delete case of
//! `dispatchOnce` and `dispatchCreatedThreadRecord` (`Orchestrator.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{Feature, Registry, Want};
use talia_kernel::{
    CommandHandler, Decide, DispatchError, OrchestrationRegistry, Sessions, SettingsReader,
};
use talia_model::{ClientCommand, Command};
use talia_provider::AdapterCatalog;

mod create;
mod helpers;

/// What the thread commands ask other crates for. Each may be missing.
#[derive(Clone)]
pub struct Services {
    /// Whether thread groups are on. Missing reads as upstream's default, off.
    pub settings: Want<dyn SettingsReader>,
    /// Needed to change a thread's model or provider.
    pub adapters: Want<dyn AdapterCatalog>,
    /// Live agent processes. Without it no session is busy.
    pub sessions: Want<dyn Sessions>,
}

impl Services {
    /// No service at all, for tests.
    pub fn none() -> Self {
        Self {
            settings: Want::absent(),
            adapters: Want::absent(),
            sessions: Want::absent(),
        }
    }
}

/// The handler of every thread command.
pub struct ThreadCommands {
    services: Services,
}

impl ThreadCommands {
    pub const TYPES: &'static [&'static str] = &["thread.create"];

    pub fn new(services: Services) -> Self {
        Self { services }
    }
}

#[async_trait]
impl CommandHandler for ThreadCommands {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let Command::Client(client) = command else {
            return Err(helpers::unbuilt(cx, command));
        };
        match client.as_ref() {
            ClientCommand::ThreadCreate(create) => {
                create::create(&self.services, cx, command, create).await
            }
            _ => Err(helpers::unbuilt(cx, command)),
        }
    }
}

pub struct CmdThread;

impl Feature for CmdThread {
    fn name(&self) -> &'static str {
        "cmd-thread"
    }

    fn register(&self, app: &mut Registry) {
        let services = Services {
            settings: app.wants::<dyn SettingsReader>(),
            adapters: app.wants::<dyn AdapterCatalog>(),
            sessions: app.wants::<dyn Sessions>(),
        };
        let handler = Arc::new(ThreadCommands::new(services));
        for kind in ThreadCommands::TYPES {
            app.command(kind, handler.clone());
        }
    }
}
