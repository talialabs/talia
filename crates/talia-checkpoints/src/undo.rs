//! What a rewind with files does to the repositories that a thread reaches besides
//! its own folder, and that have checkpoints of their own
//! (`CheckpointRollbackService.ts:380-440`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use talia_app::Want;
use talia_contracts::{
    OrchestrationV2AppThreadRollbackUnrestored as Unrestored,
    OrchestrationV2CheckpointStatus as Status, TrimmedNonEmptyString,
};
use talia_kernel::{Cause, Reads, RecordFilter, ThreadRepositories, ThreadTaskFolder};
use talia_model::*;

use crate::repositories::Whereabouts;
use crate::request::is_linked;
use crate::restore::{RestoreError, RestoreFailure, RestoreTarget};
use crate::rollback::RollbackError;
use crate::service::{Checkpoints, folder};

/// `repositoryRewindCheckpoint`: the checkpoint a repository goes back to when
/// its thread goes back to run `ordinal`. A repository has checkpoints only of
/// the runs that changed it, so that can be the baseline of a later run. `None`
/// when no later run changed it, or nobody knows how it was before.
pub(crate) fn rewind_checkpoint<'a>(
    recorded: &[&'a Checkpoint],
    ordinal: u64,
) -> Option<&'a Checkpoint> {
    let first = recorded
        .iter()
        .filter(|it| it.status == Status::Ready && it.ordinal_within_scope >= ordinal)
        .min_by_key(|it| it.ordinal_within_scope)?;
    // The checkpoint of a later run holds what that run changed.
    if first.ordinal_within_scope != ordinal && first.run_id.is_some() {
        return None;
    }
    // A run between them whose snapshot failed can have changed it too.
    let unrecorded = recorded.iter().any(|it| {
        it.run_id.is_some()
            && matches!(it.status, Status::Error | Status::Missing)
            && it.ordinal_within_scope > ordinal
            && it.ordinal_within_scope < first.ordinal_within_scope
    });
    (!unrecorded).then_some(first)
}

/// The task folder a thread works in.
pub(crate) async fn task_folder(
    repositories: &Want<dyn ThreadRepositories>,
    thread: &Thread,
) -> Result<Option<ThreadTaskFolder>, Cause> {
    match (repositories.get(), &thread.worktree_path) {
        (Some(repositories), Some(worktree)) => repositories.task_folder(worktree).await,
        _ => Ok(None),
    }
}

/// Whether there is something to go back to although the thread's own folder has
/// no checkpoint: a project folder that is only linked is no repository, but
/// the repositories in its task folder are.
pub(crate) fn restores_repositories(
    task: Option<&ThreadTaskFolder>,
    records: &ThreadRecords,
    ordinal: u64,
) -> bool {
    let mut scopes = records.checkpoint_scopes.iter();
    task.is_some_and(is_linked)
        && scopes.any(|scope| {
            let recorded = of_scope(&records.checkpoints, &scope.id);
            scope.repository_path.is_some() && rewind_checkpoint(&recorded, ordinal).is_some()
        })
}

fn of_scope<'a>(checkpoints: &'a [Checkpoint], scope: &CheckpointScopeId) -> Vec<&'a Checkpoint> {
    let own = checkpoints.iter().filter(|it| it.scope_id == *scope);
    own.collect()
}

/// Whether a discarded run changed the repository, or can have: its snapshot
/// failed. A baseline alone is what somebody else did before the run.
fn changed_after(recorded: &[&Checkpoint], ordinal: u64) -> bool {
    changes_after(recorded, ordinal).next().is_some()
}

fn changes_after<'a>(
    recorded: &[&'a Checkpoint],
    ordinal: u64,
) -> impl Iterator<Item = &'a Checkpoint> {
    recorded.iter().copied().filter(move |it| {
        it.ordinal_within_scope > ordinal && it.status != Status::Stale && it.run_id.is_some()
    })
}

/// What a rewind with files does to the folders of its thread. Its own goes back,
/// with its submodules, and so do the repositories of its task folder: all or
/// none. Elsewhere nobody keeps the others free meanwhile, so another thread can
/// work there. Each repository that a discarded run changed and that does not go
/// back is named to the person.
#[derive(Clone)]
pub struct Folders {
    /// With the folders in each that have checkpoints of their own.
    targets: Vec<(CheckpointScope, Checkpoint, Vec<String>)>,
    /// The repositories that discarded runs changed.
    changed: Vec<CheckpointScope>,
    /// Those with a record of a later run, also of one that an earlier undo
    /// discarded, and the first run that changed it among those discarded now.
    later: Vec<(CheckpointScope, Option<u64>)>,
    ordinal: u64,
}

impl Folders {
    /// Chosen before the agent's conversation goes back, so that a rewind with
    /// nothing to go back to is refused. That is as upstream has it, and as
    /// `RollbackCommands` accepted it.
    pub async fn choose(
        checkpoints: &Checkpoints,
        reads: &dyn Reads,
        thread: &Thread,
        (root, checkpoint): (&CheckpointScope, &Checkpoint),
        ordinal: u64,
        task: Option<&ThreadTaskFolder>,
    ) -> Result<Self, RollbackError> {
        let reached = Whereabouts::of(thread);
        let reached = match task {
            // Unknown repositories are not none: they are not left out then.
            Some(_) => {
                checkpoints
                    .repository_scopes_if_readable(root, reached)
                    .await
            }
            .ok_or(RollbackError::RepositoriesUnreadable)?,
            None => checkpoints.repository_scopes(root, reached).await,
        };
        let fields = [RecordField::Checkpoints, RecordField::CheckpointScopes];
        let read = reads.thread_records(&thread.id, &fields, RecordFilter::default());
        let records = read.await?;
        let is_ready = checkpoint.status == Status::Ready;
        let recorded = |scope: &CheckpointScope| of_scope(&records.checkpoints, &scope.id);
        if !is_ready
            && !{ reached.iter() }
                .any(|scope| rewind_checkpoint(&recorded(scope), ordinal).is_some())
        {
            return Err(RollbackError::InvalidTarget);
        }
        // Also those that the thread does not reach any more.
        let changed = records.checkpoint_scopes.iter().filter(|scope| {
            scope.repository_path.is_some() && changed_after(&recorded(scope), ordinal)
        });
        let changed = changed.cloned().collect();
        let later = records.checkpoint_scopes.iter().filter_map(|scope| {
            scope.repository_path.as_ref()?;
            let recorded = recorded(scope);
            { recorded.iter() }.find(|it| it.ordinal_within_scope > ordinal)?;
            let changes = changes_after(&recorded, ordinal);
            let first = changes.map(|it| it.ordinal_within_scope).min();
            Some((scope.clone(), first))
        });
        let later = later.collect();
        let all = std::iter::once(root).chain(&reached);
        let mut nested = checkpoints.nested_scope_paths(all).await;
        let mut targets = Vec::new();
        if is_ready {
            targets.push((root, checkpoint));
        }
        // A project folder can be in its own task folder, by another name.
        let mut folders: HashSet<_> = { targets.iter() }
            .map(|(scope, _)| real(folder(scope)))
            .collect();
        for scope in reached.iter().filter(|_| task.is_some()) {
            let recorded = recorded(scope);
            // Upstream takes back one that only the runs before changed too:
            // then what somebody did there by hand since is lost.
            let is_changed = changed_after(&recorded, ordinal);
            let target = rewind_checkpoint(&recorded, ordinal).filter(|_| is_changed);
            let Some(checkpoint) = target else {
                continue;
            };
            // Without it the repository stays as it is, and the others go back.
            let git = checkpoints.git();
            let is_there = git.has_checkpoint_ref(folder(scope), &checkpoint.r#ref);
            let is_there = is_there.await.map_err(|error| {
                RestoreError::new(scope, checkpoint.ordinal_within_scope, error.into())
            })?;
            if is_there && folders.insert(real(folder(scope))) {
                targets.push((scope, checkpoint));
            }
        }
        let targets = targets.into_iter().map(|(scope, checkpoint)| {
            let exclude_paths = nested.remove(&scope.id).unwrap_or_default();
            (scope.clone(), checkpoint.clone(), exclude_paths)
        });
        Ok(Self {
            targets: targets.collect(),
            changed,
            later,
            ordinal,
        })
    }

    /// Puts the folders back. Gives what the client is told of the repositories
    /// that stay as they are.
    pub async fn restore(
        &self,
        checkpoints: &Checkpoints,
        request_id: &CommandId,
    ) -> Result<Option<Unrestored>, RestoreError> {
        for (scope, first_change) in &self.later {
            let kept = checkpoints.keep_state(scope, self.ordinal, *first_change);
            kept.await.map_err(|error| {
                let source = RestoreFailure::NotSaved(Box::new(error));
                RestoreError::new(scope, self.ordinal, source)
            })?;
        }
        let targets: Vec<_> = { self.targets.iter() }
            .map(|(scope, checkpoint, exclude_paths)| RestoreTarget {
                scope,
                checkpoint,
                exclude_paths,
            })
            .collect();
        let restored = checkpoints.restore_all(request_id.as_str(), &targets);
        let restored = restored.await?;
        // The thread's own, which takes its submodules along.
        let own = { targets.iter() }.find(|it| it.scope.repository_path.is_none());
        let mut left = Vec::new();
        for changed in &self.changed {
            let cwd = real(folder(changed));
            let is_target = { targets.iter() }
                .any(|it| it.scope.id == changed.id || real(folder(it.scope)) == cwd);
            let went_back = is_target
                || match own {
                    Some(own) => {
                        went_along(checkpoints, own.checkpoint, restored.as_deref(), changed).await
                    }
                    None => false,
                };
            if !went_back {
                left.push(changed);
            }
        }
        for scope in &left {
            tracing::info!(
                thread_id = %scope.thread_id,
                cwd = %scope.cwd,
                "a rewind leaves a repository as it is"
            );
        }
        let names: Vec<_> = left.into_iter().filter_map(name_of).collect();
        Ok((!names.is_empty()).then(|| Unrestored {
            request_id: request_id.clone(),
            repositories: names,
        }))
    }
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// Whether the repository is a submodule that went back with the thread's folder.
async fn went_along(
    checkpoints: &Checkpoints,
    checkpoint: &Checkpoint,
    restored: Option<&[PathBuf]>,
    scope: &CheckpointScope,
) -> bool {
    let cwd = folder(scope);
    let Some(restored) = restored else {
        // By an earlier attempt, which took those that have the checkpoint.
        let git = checkpoints.git();
        return { git.has_checkpoint_ref(cwd, &checkpoint.r#ref).await }.unwrap_or(false);
    };
    let cwd = real(cwd);
    restored.iter().any(|submodule| real(submodule) == cwd)
}

pub(crate) fn name_of(scope: &CheckpointScope) -> Option<TrimmedNonEmptyString> {
    scope.label.clone().or_else(|| {
        let name = Path::new(scope.cwd.as_str()).file_name()?;
        TrimmedNonEmptyString::new(name.to_string_lossy()).ok()
    })
}

/// `rollbackUnrestored`, on the thread.
pub(crate) fn unrestored_event(
    thread: &Thread,
    unrestored: Unrestored,
    now: Timestamp,
) -> EventDraft {
    let updated = Thread {
        rollback_unrestored: Some(Some(unrestored)),
        updated_at: now,
        ..thread.clone()
    };
    let updated = EventBody::ThreadMetadataUpdated(Box::new(updated));
    let updated = EventDraft::new(thread.id.clone(), now, updated);
    updated.instance(thread.provider_instance_id.clone())
}
