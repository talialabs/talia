//! Delegated tasks: an agent hands work to a child thread, and hears of its
//! result. See `docs/design/as-built/talia-cmd-delegation.md`.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use talia_app::{Feature, Need, Phase, Registry, Want};
use talia_kernel::{
    CommandHandler, Decide, DelegatedTasks, DelegationHooks, DispatchError, Dispatcher, Env,
    EventSink, LinkedEnvironments, OrchestrationRegistry, ProjectFolders, ProviderSnapshots, Reads,
    RemoteTasks, RunPreparations, Sessions, SettingsReader, ThreadShells, WorktreeLaunches,
};
use talia_model::{ClientCommand, Command};
use talia_provider::{AdapterCatalog, BackgroundCompactions};

mod complete;
mod disposal;
mod followup;
mod hooks;
mod offer;
mod plan;
mod progress;
mod questions;
mod records;
mod recover;
mod release;
mod remote;
mod request;
mod result;
mod settle;
mod share;
mod stop;
mod support;
mod tools;
mod wake;

pub use questions::Questions;
pub use result::ITEM_TYPES as REPLY_ITEM_TYPES;

/// What a finished run said, its stop reason included (`subagentResultForRun`
/// without earlier runs), for a workflow's agent step. `records` needs the
/// run's `messages`, `turn_items` of [`REPLY_ITEM_TYPES`] and `provider_turns`.
#[must_use]
pub fn reply_of_run(records: &talia_model::ThreadRecords, run: &talia_model::Run) -> String {
    result::result_of(records, run, &[]).text
}

/// What delegated tasks ask other crates for.
#[derive(Clone)]
pub struct Services {
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub sink: Need<dyn EventSink>,
    pub dispatcher: Need<dyn Dispatcher>,
    /// Without it nothing can be delegated: a child runs on an agent.
    pub adapters: Want<dyn AdapterCatalog>,
    /// Live agent processes. Without it no session has background work.
    pub sessions: Want<dyn Sessions>,
    /// Without it every agent is enabled.
    pub settings: Want<dyn SettingsReader>,
    /// Without these two the agents' tools answer nothing.
    pub shells: Want<dyn ThreadShells>,
    pub providers: Want<dyn ProviderSnapshots>,
    /// Without these two no task gets a worktree of its own.
    pub worktrees: Want<dyn WorktreeLaunches>,
    pub preparations: Want<dyn RunPreparations>,
    /// Without these two no task goes to a linked environment.
    pub linked: Want<dyn LinkedEnvironments>,
    pub remote_tasks: Want<dyn RemoteTasks>,
    /// Which repository a project has. Without it a task that goes to a linked
    /// environment has to name the project there.
    pub projects: Want<dyn ProjectFolders>,
    /// Without it no finished child keeps its session for a follow-up.
    pub compactions: Want<BackgroundCompactions>,
}

struct Shared {
    services: Services,
    offers: offer::Offers,
    rosters: Mutex<hooks::Rosters>,
}

/// The delegated tasks of every thread. Clones share them.
#[derive(Clone)]
pub struct Delegation(Arc<Shared>);

impl Delegation {
    pub fn new(services: Services) -> Self {
        Self(Arc::new(Shared {
            services,
            offers: offer::Offers::default(),
            rosters: Mutex::default(),
        }))
    }

    fn services(&self) -> &Services {
        &self.0.services
    }

    fn offers(&self) -> &offer::Offers {
        &self.0.offers
    }

    fn rosters(&self) -> &Mutex<hooks::Rosters> {
        &self.0.rosters
    }

    fn records(&self) -> support::Records<'_> {
        support::Records {
            env: self.services().env.get(),
            reads: self.services().reads.get(),
        }
    }
}

#[async_trait]
impl CommandHandler for Delegation {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        use wake::Resolution;
        if let Command::Internal(sent) = command {
            return remote::decide(cx, command, sent).await;
        }
        if let Command::Client(client) = command {
            match client.as_ref() {
                ClientCommand::DelegatedTaskRequest(sent) => {
                    return request::request(self.services(), cx, command, sent).await;
                }
                ClientCommand::DelegatedTaskWakePolicy(sent) => {
                    return wake::wake_policy(cx, command, sent).await;
                }
                ClientCommand::DelegatedTaskCompletionDeliveryAcknowledge(sent) => {
                    let resolution = Resolution::Acknowledge(sent);
                    return wake::resolve(cx, command, &sent.task_id, resolution).await;
                }
                ClientCommand::DelegatedTaskCompletionDeliveryDispose(sent) => {
                    return wake::resolve(cx, command, &sent.task_id, Resolution::Dispose).await;
                }
                ClientCommand::NotificationDeliveryAccept(sent) => {
                    return wake::accept(cx, command, &sent.message_id).await;
                }
                _ => {}
            }
        }
        let why = format!("{} is not available on this server yet", command.kind());
        Err(cx.reject(command, why))
    }
}

const COMMANDS: [&str; 9] = [
    "delegated_task.request",
    "delegated_task.remote.request",
    "delegated_task.remote.start",
    "delegated_task.remote.complete",
    "delegated_task.remote.stop",
    "delegated_task.wake-policy",
    "delegated_task.completion-delivery.acknowledge",
    "delegated_task.completion-delivery.dispose",
    "notification.delivery.accept",
];

pub struct CmdDelegation;

impl Feature for CmdDelegation {
    fn name(&self) -> &'static str {
        "cmd-delegation"
    }

    fn register(&self, app: &mut Registry) {
        let delegation = Delegation::new(Services {
            env: app.needs::<Env>(),
            reads: app.needs::<dyn Reads>(),
            sink: app.needs::<dyn EventSink>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            adapters: app.wants::<dyn AdapterCatalog>(),
            sessions: app.wants::<dyn Sessions>(),
            settings: app.wants::<dyn SettingsReader>(),
            shells: app.wants::<dyn ThreadShells>(),
            providers: app.wants::<dyn ProviderSnapshots>(),
            worktrees: app.wants::<dyn WorktreeLaunches>(),
            preparations: app.wants::<dyn RunPreparations>(),
            linked: app.wants::<dyn LinkedEnvironments>(),
            remote_tasks: app.wants::<dyn RemoteTasks>(),
            projects: app.wants::<dyn ProjectFolders>(),
            compactions: app.wants(),
        });
        for command in COMMANDS {
            app.command(command, Arc::new(delegation.clone()));
        }
        app.effect("delegated-tasks.stop", Arc::new(delegation.clone()));
        app.reactor(Arc::new(delegation.clone()));
        app.reactor(Arc::new(Questions::new(delegation.clone())));
        app.provides::<dyn DelegationHooks>(Arc::new(delegation.clone()));
        app.provides::<dyn DelegatedTasks>(Arc::new(delegation.clone()));
        // After the queue's: Stop can drop an unread steer without another event of
        // its run that would tell the parent.
        let recovered = delegation.clone();
        app.on_start(Phase::RecoverDelegatedTasks, move |_stop| {
            let recovered = recovered.clone();
            async move {
                recovered.recover().await;
                Ok(())
            }
        });
        app.on_start(Phase::StartWorkers, move |stop| {
            let sender = delegation.clone().send_offers();
            tokio::spawn(async move { stop.run_until_cancelled(sender).await });
            async { Ok(()) }
        });
    }
}
