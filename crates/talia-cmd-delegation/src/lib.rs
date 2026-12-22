//! Delegated tasks: an agent hands work to a child thread, and hears of its
//! result. See `docs/design/as-built/talia-cmd-delegation.md`.

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{Feature, Registry, Want};
use talia_kernel::{CommandHandler, Decide, DispatchError, OrchestrationRegistry};
use talia_model::{ClientCommand, Command};
use talia_provider::AdapterCatalog;

mod progress;
mod records;
mod request;
mod result;
mod support;

/// What delegated tasks ask other crates for.
#[derive(Clone)]
pub struct Services {
    /// Without it nothing can be delegated: a child runs on an agent.
    pub adapters: Want<dyn AdapterCatalog>,
}

/// The handler of the commands on delegated tasks.
pub struct Delegation {
    services: Services,
}

impl Delegation {
    pub fn new(services: Services) -> Self {
        Self { services }
    }
}

#[async_trait]
impl CommandHandler for Delegation {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        if let Command::Client(client) = command {
            match client.as_ref() {
                ClientCommand::DelegatedTaskRequest(sent) => {
                    return request::request(&self.services, cx, command, sent).await;
                }
                _ => {}
            }
        }
        let why = format!("{} is not available on this server yet", command.kind());
        Err(cx.reject(command, why))
    }
}

pub struct CmdDelegation;

impl Feature for CmdDelegation {
    fn name(&self) -> &'static str {
        "cmd-delegation"
    }

    fn register(&self, app: &mut Registry) {
        let services = Services {
            adapters: app.wants::<dyn AdapterCatalog>(),
        };
        let delegation = Arc::new(Delegation::new(services));
        app.command("delegated_task.request", delegation);
    }
}
