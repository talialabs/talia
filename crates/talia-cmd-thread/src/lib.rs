//! The thread commands: upstream's `dispatchThreadCreate`,
//! `dispatchThreadVisit`, `dispatchThreadMutation`, the delete case of
//! `dispatchOnce` and `dispatchCreatedThreadRecord` (`Orchestrator.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{EnvironmentCapabilities, Feature, Registry, Want};
use talia_kernel::{
    CommandHandler, ContextHandoffs, Decide, DispatchError, OrchestrationRegistry, ProjectFolders,
    Sessions, SettingsReader, ThreadShells,
};
use talia_model::{ClientCommand, Command, InternalCommand};
use talia_provider::{AdapterCatalog, BackgroundCompactions};

mod archive;
mod checks;
mod continuation;
mod create;
mod delete;
mod group;
mod guest;
mod helpers;
mod limits;
mod model;
mod moves;
mod mutation;
mod opens;
mod presented;
mod record;
mod tools;
mod updates;
mod visit;
mod work;

/// What the thread commands ask other crates for. Each may be missing.
#[derive(Clone)]
pub struct Services {
    /// Whether thread groups are on. Missing reads as upstream's default, off.
    pub settings: Want<dyn SettingsReader>,
    /// Needed to change a thread's model or provider.
    pub adapters: Want<dyn AdapterCatalog>,
    /// Also needed for that: what becomes of the session (`talia-cmd-fork`).
    pub handoffs: Want<dyn ContextHandoffs>,
    /// Live agent processes. Without it no session is busy.
    pub sessions: Want<dyn Sessions>,
    /// Who of a group sleeps, for a thread that joins it. Without it none does.
    pub shells: Want<dyn ThreadShells>,
    /// Background compactions, for the session a settled delegate keeps.
    pub compactions: Want<BackgroundCompactions>,
}

impl Services {
    /// No service at all, for tests.
    pub fn none() -> Self {
        Self {
            settings: Want::absent(),
            adapters: Want::absent(),
            handoffs: Want::absent(),
            sessions: Want::absent(),
            shells: Want::absent(),
            compactions: Want::absent(),
        }
    }
}

/// The handler of every thread command.
pub struct ThreadCommands {
    services: Services,
    /// Needed to move a thread's workspace.
    projects: Want<dyn ProjectFolders>,
}

impl ThreadCommands {
    pub const TYPES: &'static [&'static str] = &[
        "thread.create",
        "thread.visit",
        "thread.metadata.update",
        "thread.model-selection.set",
        "provider.switch",
        "thread.runtime-mode.set",
        "thread.interaction-mode.set",
        "thread.archive",
        "thread.unarchive",
        "thread.settle",
        "thread.unsettle",
        "thread.snooze",
        "thread.unsnooze",
        "thread.auto-settle.set",
        "thread.pin",
        "thread.unpin",
        "thread.pin.reorder",
        "thread.active.reorder",
        "thread.mark-unread",
        "thread.tag.set",
        "thread.group.set",
        "thread.tool-overrides.set",
        "thread.title.regeneration.complete",
        "thread.delete",
        "thread.created.record",
        "thread.workspace.move",
        "thread.guest-share.open",
        "thread.guest-share.redeem",
        "thread.guest-share.close",
        "thread.guest-message.submit",
        "thread.guest-message.dismiss",
    ];

    pub fn new(services: Services) -> Self {
        Self {
            services,
            projects: Want::absent(),
        }
    }

    /// Where `thread.workspace.move` looks the destination up.
    #[must_use]
    pub fn with_projects(mut self, projects: Want<dyn ProjectFolders>) -> Self {
        self.projects = projects;
        self
    }
}

#[async_trait]
impl CommandHandler for ThreadCommands {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        if guest::is_guest_command(command) {
            return guest::decide(cx, command).await;
        }
        if let Command::Internal(internal) = command
            && let InternalCommand::ThreadWorkspaceMove { .. } = internal.as_ref()
        {
            let projects = self.projects.get();
            return moves::decide(&self.services, projects, cx, command, internal).await;
        }
        let Command::Client(client) = command else {
            return Err(helpers::unbuilt(cx, command));
        };
        match client.as_ref() {
            ClientCommand::ThreadCreate(create) => {
                create::create(&self.services, cx, command, create).await
            }
            ClientCommand::ThreadVisit(visit) => visit::visit(cx, command, visit).await,
            ClientCommand::ThreadArchive(_) | ClientCommand::ThreadUnarchive(_) => {
                archive::with_side_chats(&self.services, cx, command, client).await
            }
            ClientCommand::ThreadDelete(delete) => delete::delete(cx, command, delete).await,
            ClientCommand::ThreadCreatedRecord(record) => record::record(cx, command, record).await,
            ClientCommand::ThreadMetadataUpdate(update) => {
                continuation::mutate(&self.services, cx, command, client, update).await
            }
            ClientCommand::ThreadModelSelectionSet(_)
            | ClientCommand::ProviderSwitch(_)
            | ClientCommand::ThreadRuntimeModeSet(_)
            | ClientCommand::ThreadInteractionModeSet(_)
            | ClientCommand::ThreadSettle(_)
            | ClientCommand::ThreadUnsettle(_)
            | ClientCommand::ThreadSnooze(_)
            | ClientCommand::ThreadUnsnooze(_)
            | ClientCommand::ThreadAutoSettleSet(_)
            | ClientCommand::ThreadPin(_)
            | ClientCommand::ThreadUnpin(_)
            | ClientCommand::ThreadPinReorder(_)
            | ClientCommand::ThreadActiveReorder(_)
            | ClientCommand::ThreadMarkUnread(_)
            | ClientCommand::ThreadTagSet(_)
            | ClientCommand::ThreadGroupSet(_)
            | ClientCommand::ThreadToolOverridesSet(_)
            | ClientCommand::ThreadTitleRegenerationComplete(_) => {
                let origin = mutation::Origin::Client;
                mutation::mutate(&self.services, cx, command, client, origin).await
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
            handoffs: app.wants::<dyn ContextHandoffs>(),
            sessions: app.wants::<dyn Sessions>(),
            shells: app.wants::<dyn ThreadShells>(),
            compactions: app.wants(),
        };
        let projects = app.wants::<dyn ProjectFolders>();
        let handler = Arc::new(ThreadCommands::new(services).with_projects(projects));
        for kind in ThreadCommands::TYPES {
            app.command(kind, handler.clone());
        }
        app.slot::<EnvironmentCapabilities>().announce(&[
            "threadSettlement",
            "threadSnooze",
            "threadPinning",
            "threadPinReorder",
            "threadActiveReorder",
            "threadAutoSettleOptOut",
            "threadVisitedTracking",
            "threadGroups",
        ]);
    }
}
