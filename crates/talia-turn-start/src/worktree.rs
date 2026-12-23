//! A thread whose worktree is gone gets it back before its turn starts
//! (`ProviderTurnStartService.ts:1347-1482`).

use std::path::Path;
use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2ConversationMessageRole as Role,
    OrchestrationV2CreationSource as Source,
};
use talia_kernel::{FolderLease, WorktreeLocked};
use talia_model::*;
use talia_rules::{idle_compaction_of, is_compaction_command};

use crate::failure::Class;
use crate::settle::{Ending, at_rest};
use crate::starter::{Halt, Start, WORKSPACE_MISSING};

/// A `/compact` that someone asked for.
fn is_asked_compaction(message: &Message) -> bool {
    let by_server = message.created_by == Actor::Agent && message.creation_source == Source::Server;
    let marked = message.idle_compaction.flatten();
    let (text, attachments) = (&message.text, &message.attachments);
    message.role == Role::User
        && is_compaction_command(text, attachments)
        && idle_compaction_of(text, attachments, marked, by_server).is_none()
}

impl Start {
    /// Halts with [`Halt::NeedsSetUp`] when the project's setup has to run there
    /// first.
    pub async fn restore_worktree(
        self: &Arc<Self>,
        message: &Message,
        lease: Option<&Arc<FolderLease>>,
    ) -> Result<(), Halt> {
        let Some(worktrees) = self.services.worktrees.get() else {
            return Ok(());
        };
        let (thread, provider_thread) = (self.thread(), &self.provider_thread);
        // Compacting only rewrites the conversation: a worktree that was removed
        // after its work landed stays removed.
        if is_asked_compaction(message) && worktrees.removed(thread).await.is_some() {
            let text = "This thread's worktree was removed. Send a message to recreate it before compacting.";
            let title = "Cannot compact without the thread's worktree";
            let mut ending =
                Ending::message("removed-worktree-compaction", title, text, provider_thread);
            ending.failed(Class::ValidationError, text);
            ending.started = true;
            ending.provider_thread = Some(at_rest(provider_thread, self.env().now()));
            return Err(self.settle(ending).await);
        }
        let restored = match lease {
            Some(lease) => worktrees.restore_held(thread, Arc::clone(lease)).await,
            None => worktrees.restore(thread).await,
        };
        if let Err(error) = restored {
            if self.will_retry {
                return Err(Halt::Failed(error));
            }
            // Git can refuse, say while the project folder has the branch.
            let path = thread.worktree_path.as_ref().map(ToString::to_string);
            // Of a locked one the message says more than that the folder is gone.
            let missing = path.filter(|path| {
                !error.is::<WorktreeLocked>() && matches!(Path::new(path).try_exists(), Ok(false))
            });
            let (signal, title) = (
                "worktree-recreate-failure",
                "Couldn't recreate thread workspace",
            );
            tracing::warn!(%error, thread = %thread.id, "could not recreate a worktree");
            let ending = match missing {
                Some(path) => {
                    let text = format!(
                        "This thread's workspace folder no longer exists or is not a directory: {path}"
                    );
                    Ending::message(signal, title, &text, provider_thread).code(WORKSPACE_MISSING)
                }
                None => Ending::message(signal, title, &error.to_string(), provider_thread),
            };
            return Err(self.settle(ending).await);
        }
        if worktrees.needs_set_up(thread).await {
            return Err(Halt::NeedsSetUp(Arc::clone(self)));
        }
        Ok(())
    }

    /// Runs the setup of a worktree that was made again. The caller must have
    /// given the folder back: the script's terminal waits for it.
    pub async fn set_up_worktree(&self) -> Result<(), Halt> {
        let Some(worktrees) = self.services.worktrees.get() else {
            return Ok(());
        };
        let Err(error) = worktrees.set_up(self.thread()).await else {
            return Ok(());
        };
        let title = "Couldn't set up restored workspace";
        let text = error.to_string();
        let thread = &self.provider_thread;
        let ending = Ending::message("worktree-setup-failure", title, &text, thread);
        Err(self.settle(ending).await)
    }
}
