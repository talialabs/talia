//! Stop and answers: `run.interrupt` (`Orchestrator.ts:16265-16746`, and the
//! delegation part of its `case`, `19031-19049`).
//!
//! See `docs/design/as-built/talia-cmd-control.md`.

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{Feature, Registry, Want};
use talia_kernel::{
    CommandHandler, Decide, DelegationHooks, DispatchError, EffectRequest, OrchestrationRegistry,
    Sessions,
};
use talia_model::{ClientCommand, Command};

mod background;
mod hold;
mod interrupt;
mod settle;
mod support;

/// What these commands ask other crates for.
#[derive(Clone)]
pub struct Services {
    /// Live agent processes. Without it every run is one whose process is gone.
    pub sessions: Want<dyn Sessions>,
    /// Without it no thread has delegated tasks.
    pub delegation: Want<dyn DelegationHooks>,
}

/// The handler of the control commands.
pub struct Control {
    services: Services,
}

impl Control {
    pub fn new(services: Services) -> Self {
        Self { services }
    }
}

#[async_trait]
impl CommandHandler for Control {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let services = &self.services;
        let (interrupt, settled_is_fine) = match command {
            Command::Client(client) => match client.as_ref() {
                ClientCommand::RunInterrupt(interrupt) => (interrupt, false),
                _ => return Err(unbuilt(cx, command)),
            },
            Command::InterruptEvenIfSettled(interrupt) => (interrupt.as_ref(), true),
            Command::Internal(_) => return Err(unbuilt(cx, command)),
        };
        interrupt::run_interrupt(services, cx, command, interrupt, settled_is_fine).await?;
        if support::value(&interrupt.hold_queue) == Some(&true) {
            let reason = support::value(&interrupt.reason).cloned();
            cx.effect(
                command,
                "delegated-tasks.stop",
                EffectRequest::DelegatedTasksStop { reason },
            );
        }
        Ok(())
    }
}

/// A command this handler was not registered for.
fn unbuilt(cx: &Decide<'_>, command: &Command) -> DispatchError {
    let why = format!("{} is not available on this server yet", command.kind());
    cx.reject(command, why)
}

pub struct CmdControl;

impl Feature for CmdControl {
    fn name(&self) -> &'static str {
        "cmd-control"
    }

    fn register(&self, app: &mut Registry) {
        let services = Services {
            sessions: app.wants::<dyn Sessions>(),
            delegation: app.wants::<dyn DelegationHooks>(),
        };
        app.command("run.interrupt", Arc::new(Control::new(services)));
    }
}
