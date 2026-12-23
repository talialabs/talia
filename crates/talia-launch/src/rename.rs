//! The branch of a launch gets the name a model found for it
//! (`ThreadLaunchService.ts:1074-1187`).

use std::collections::HashSet;

use serde_json::json;
use talia_contracts::{
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemSystemNotice as Notice,
    lit,
};
use talia_kernel::{Cause, Write, cause};
use talia_model::*;
use tokio::task::JoinError;
use tokio_util::task::AbortOnDropHandle;

use crate::error::Underlying;
use crate::launch::Launcher;
use crate::names::NameRequest;
use crate::prepare::Preparation;

/// The answer of the model. Dropping it stops the model.
pub(crate) type Name = AbortOnDropHandle<Result<String, Cause>>;

impl Launcher {
    /// Asks for a name. `None` when the launch has no message to name the branch
    /// from. `worktree` is the one the thread gets, once it is there.
    pub(crate) async fn name_branch(
        &self,
        preparation: &Preparation,
        worktree: Option<&str>,
    ) -> Option<Name> {
        let names = self.services().names.get()?.clone();
        let message = { preparation.message.as_ref() }.filter(|_| preparation.again.is_none())?;
        let cwd = match worktree {
            Some(worktree) => worktree.to_owned(),
            // The preparation itself says what is wrong with the project.
            None => self.project_folder(&preparation.project_id).await.ok()??,
        };
        let request = NameRequest {
            project_id: preparation.project_id.clone(),
            cwd,
            message: message.text.clone(),
            attachments: message.attachments.iter().map(|it| json!(it)).collect(),
        };
        let name = tokio::spawn(async move { names.name(request).await });
        Some(AbortOnDropHandle::new(name))
    }

    /// Renames the branch once its name is there, and tells every thread that
    /// works on it. A failure leaves the old name and a notice in the thread.
    /// Until the rename has begun, `stop` ends it.
    pub(crate) async fn rename_branch(
        &self,
        preparation: &Preparation,
        worktree: &str,
        branch: &str,
        name: Option<Name>,
        stop: impl Future<Output = ()>,
    ) -> Option<String> {
        let name = tokio::select! {
            biased;
            () = stop => return None,
            name = name? => name,
        };
        let renamed = async {
            let wanted = name.map_err(|error: JoinError| cause(error))??;
            let worktrees = { self.services().worktrees.get() }
                .ok_or_else(|| cause("Worktrees are not available on this server yet."))?;
            worktrees.rename_branch(worktree, branch, &wanted).await
        };
        match renamed.await {
            Ok(renamed) => {
                self.tell_threads(preparation, worktree, branch, &renamed)
                    .await;
                Some(renamed)
            }
            Err(error) => {
                let (command_id, thread_id) = (&preparation.command_id, &preparation.thread_id);
                tracing::warn!(%command_id, %thread_id, branch, %error, "Thread worktree branch rename failed");
                self.note_failure(preparation, branch, &error).await;
                None
            }
        }
    }

    async fn tell_threads(
        &self,
        preparation: &Preparation,
        worktree: &str,
        branch: &str,
        renamed: &str,
    ) {
        let own = &preparation.thread_id;
        let command_id = format!("{}:branch-rename", preparation.command_id);
        let update = |thread: &ThreadId, worktree: &str, command_id: String| {
            json!({
                "type": "thread.metadata.update",
                "commandId": command_id,
                "threadId": thread,
                "branch": renamed,
                "expectedBranch": branch,
                "expectedWorktreePath": worktree,
            })
        };
        let mut command = update(own, worktree, command_id.clone());
        command["worktreePath"] = json!(worktree);
        if let Err(error) = self.dispatch(command).await {
            tracing::warn!(thread_id = %own, %error, "Parent thread worktree branch update failed");
        }
        let mut shared = vec![worktree.to_owned()];
        if matches!(preparation.strategy, WorkspaceStrategy::ExistingWorktree(_))
            && let Some(worktrees) = self.services().worktrees.get()
        {
            shared.extend(worktrees.checkouts_renamed_with(worktree).await);
        }
        // A thread may be made from one of these while they are told.
        let mut told = HashSet::from([own.clone()]);
        loop {
            let sharing = match self.threads_on(&shared, branch, &told).await {
                Ok(sharing) => sharing,
                Err(error) => {
                    tracing::warn!(%error, "could not read which threads share a worktree");
                    return;
                }
            };
            if sharing.is_empty() {
                return;
            }
            for (thread, path) in sharing {
                let command = update(&thread, &path, format!("{command_id}:{thread}"));
                if let Err(error) = self.dispatch(command).await {
                    tracing::warn!(thread_id = %thread, %error, "Shared thread worktree branch update failed");
                }
                told.insert(thread);
            }
        }
    }

    /// The threads in these worktrees that still show the old branch, each
    /// with its own.
    async fn threads_on(
        &self,
        worktrees: &[String],
        branch: &str,
        told: &HashSet<ThreadId>,
    ) -> Result<Vec<(ThreadId, String)>, Underlying> {
        let reads = self.services().reads.get();
        let failed = |error| Underlying::Port(cause(error));
        let users = reads.folder_users().await.map_err(failed)?;
        let mut sharing = Vec::new();
        for user in users {
            let Some(path) = user.worktree_path else {
                continue;
            };
            if !worktrees.contains(&path) || told.contains(&user.thread_id) {
                continue;
            }
            let thread = reads.find_thread(&user.thread_id).await.map_err(failed)?;
            if thread.is_some_and(|it| it.branch.as_deref() == Some(branch)) {
                sharing.push((user.thread_id, path));
            }
        }
        Ok(sharing)
    }

    /// `recordBranchRenameFailure`
    async fn note_failure(&self, preparation: &Preparation, branch: &str, error: &Cause) {
        let Some(run_id) = &preparation.run_id else {
            return;
        };
        let env = self.services().env.get();
        let (now, thread_id) = (env.now(), &preparation.thread_id);
        let notice = Notice {
            id: derive::run_signal_turn_item(run_id, "branch-rename"),
            thread_id: thread_id.clone(),
            run_id: Some(run_id.clone()),
            node_id: None,
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            // The sink puts it after the items the run has.
            ordinal: 0,
            status: ItemStatus::Completed,
            title: Some("Branch not renamed".to_owned()),
            started_at: Some(now),
            completed_at: Some(now),
            updated_at: now,
            r#type: lit::SystemNotice,
            message: format!("Could not rename the worktree branch, so it stays {branch}. {error}"),
            level: None,
            mcp_sign_in: None,
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
        };
        let body = EventBody::TurnItemUpdated(Box::new(TurnItem::SystemNotice(Box::new(notice))));
        let event = EventDraft::new(thread_id.clone(), now, body).run(run_id.clone());
        let write = Write {
            events: vec![event.with_id(env.event_id())],
            ..Write::default()
        };
        if let Err(error) = self.services().sink.get().write(write).await {
            tracing::warn!(%thread_id, %error, "Could not record the branch rename failure");
        }
    }
}
