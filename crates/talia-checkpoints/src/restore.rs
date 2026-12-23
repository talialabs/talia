//! Putting a folder back to a checkpoint, and dropping the refs of discarded
//! ones (`CheckpointService.restore`, `deleteStaleRefs`).

use std::path::{Path, PathBuf};

use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_git::{
    begun_ref, ignored_ref, made_anew_ref, pre_rewind_ref, rewound_ref, turn_start_ref,
};
use talia_model::*;
use tokio_util::sync::CancellationToken;

use crate::saved::{Attempt, Saved, delete_refs, drop_snapshots, put, put_all_back};
use crate::service::{Checkpoints, folder};
use crate::undo::name_of;

#[derive(Debug, thiserror::Error)]
#[error("Failed to restore checkpoint {checkpoint_id} for scope {scope_id}.")]
pub struct RestoreError {
    pub scope_id: CheckpointScopeId,
    pub checkpoint_id: CheckpointId,
    /// The name of the repository, unless it is the thread's own folder.
    pub repository: Option<String>,
    pub source: RestoreFailure,
}

#[derive(Debug, thiserror::Error)]
pub enum RestoreFailure {
    #[error("Checkpoint status is {}.", .0.as_str())]
    NotReady(Status),
    #[error("Checkpoint ref is unavailable.")]
    RefGone,
    /// Nothing was touched.
    #[error("The files could not be saved first.")]
    NotSaved(#[source] Box<talia_git::Error>),
    /// An earlier attempt was cut off, and this changed since. This one touched
    /// nothing. Another for the same request does not go on either, and one for a
    /// new request does.
    #[error("{} changed since the rewind was interrupted.", all_changed(.0))]
    ChangedSince(Vec<Changed>),
    /// These files changed after the folder was saved, so the undo would lose that.
    /// Everything was put back.
    #[error("{} changed during the rewind.", .0.join(", "))]
    ChangedDuring(Vec<String>),
    /// Everything was put back.
    #[error("The submodule {name} could not be restored.")]
    Submodule {
        name: String,
        source: Box<talia_git::Error>,
    },
    /// Folders are partly restored. How they were before is only in these refs.
    #[error("{} could not be put back.", names(.kept))]
    NotPutBack {
        kept: Vec<KeptSnapshot>,
        source: Box<RestoreFailure>,
    },
    #[error(transparent)]
    Git(Box<talia_git::Error>),
}

impl From<talia_git::Error> for RestoreFailure {
    fn from(error: talia_git::Error) -> Self {
        Self::Git(Box::new(error))
    }
}

/// What changed in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changed {
    /// As in [`RestoreError`].
    pub repository: Option<String>,
    /// None when nobody knows: the attempt ended before it had saved this folder.
    pub files: Vec<String>,
}

fn all_changed(changed: &[Changed]) -> String {
    let changed = changed.iter().map(|it| match it.files.is_empty() {
        true => format!("{:?}", it.repository),
        false => it.files.join(", "),
    });
    changed.collect::<Vec<_>>().join(", ")
}

/// How a folder was before a rewind that left it neither so nor restored. Its
/// submodules have a ref of the same name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptSnapshot {
    pub before: String,
    /// As in [`RestoreError`].
    pub repository: Option<String>,
    /// The files that somebody changed during the rewind. They are left so, and
    /// all others are put back.
    pub changed: Vec<String>,
}

/// Where the snapshots are, for a sentence.
pub(crate) fn names(kept: &[KeptSnapshot]) -> String {
    let names = kept.iter().map(|it| match &it.repository {
        None => it.before.clone(),
        Some(name) => format!("{} in {name}", it.before),
    });
    names.collect::<Vec<_>>().join(" and ")
}

/// A folder, and the checkpoint it goes back to.
#[derive(Clone, Copy)]
pub struct RestoreTarget<'a> {
    pub scope: &'a CheckpointScope,
    pub checkpoint: &'a Checkpoint,
    /// Folders in it that have checkpoints of their own, and are not changed with
    /// it.
    pub exclude_paths: &'a [String],
}

impl RestoreTarget<'_> {
    pub(crate) fn failed(&self, source: impl Into<RestoreFailure>) -> RestoreError {
        let ordinal = self.checkpoint.ordinal_within_scope;
        RestoreError::new(self.scope, ordinal, source.into())
    }
}

impl RestoreError {
    pub(crate) fn new(scope: &CheckpointScope, ordinal: u64, source: RestoreFailure) -> Self {
        Self {
            scope_id: scope.id.clone(),
            checkpoint_id: derive::checkpoint(&scope.id, &ordinal.to_string()),
            repository: repository_name(scope),
            source,
        }
    }
}

/// `None` for the thread's own folder.
pub(crate) fn repository_name(scope: &CheckpointScope) -> Option<String> {
    scope.repository_path.as_ref()?;
    name_of(scope).map(|name| name.to_string())
}

/// See [`Checkpoints::unfinished`].
pub(crate) struct Unfinished {
    /// It has put the files back.
    pub is_done: bool,
    /// The folder is not the one any more in which it did.
    pub is_made_anew: bool,
    /// The refs of how the folder was before rewinds that did not end.
    pub snapshots: Vec<String>,
    /// The rewinds that were under way, and those that are done, as their marks
    /// name them.
    pub begun: Vec<String>,
    pub done: Vec<String>,
}

impl Checkpoints {
    /// Puts files and index back to a checkpoint. A restore that fails or is
    /// cancelled puts back the contents from before it, in submodules too. What
    /// was staged is not staged any more in either case: a checkpoint does not
    /// know it. Do not drop the future, which puts nothing back: cancel it.
    ///
    /// Once it has succeeded, it does nothing for the same `request` again: the
    /// server can stop before the effect has ended, and the person work in the
    /// folder until it runs again. The mark of that goes with the next rewind.
    ///
    /// Gives the submodules that went back with it, unless it was done before. Of
    /// several folders that can be so for some.
    pub async fn restore(
        &self,
        request: &str,
        scope: &CheckpointScope,
        checkpoint: &Checkpoint,
        exclude_paths: &[String],
    ) -> Result<Option<Vec<PathBuf>>, RestoreError> {
        let target = RestoreTarget {
            scope,
            checkpoint,
            exclude_paths,
        };
        self.restore_all(request, &[target]).await
    }

    /// [`Self::restore`] for several folders: all or none. Nothing is touched
    /// before the files of all of them are saved.
    pub async fn restore_all(
        &self,
        request: &str,
        targets: &[RestoreTarget<'_>],
    ) -> Result<Option<Vec<PathBuf>>, RestoreError> {
        for target in targets {
            let status = target.checkpoint.status;
            if status != Status::Ready {
                return Err(target.failed(RestoreFailure::NotReady(status)));
            }
        }
        // In one order, because another rewind can take several too. Nobody gets
        // the same one twice.
        let mut in_order: Vec<_> = targets.iter().map(|it| it.scope).collect();
        in_order.sort_by_key(|scope| scope.cwd.as_str());
        in_order.dedup_by_key(|scope| scope.cwd.as_str());
        let mut writers = Vec::new();
        for scope in in_order {
            writers.push(self.writer(scope).await);
        }
        let git = self.git();
        let mut attempts = Vec::new();
        for target in targets {
            let attempt = self.attempt(request, *target).await;
            attempts.push(attempt.map_err(|error| target.failed(error))?);
        }
        // The marks come after the last folder. So one that is done need not have
        // them in all if the server stopped meanwhile, but in none before.
        let is_done = attempts.iter().any(|it| it.is_done);
        let (attempts, done): (Vec<_>, Vec<_>) = attempts
            .into_iter()
            .partition(|it| !is_done || it.is_made_anew);
        for folder in &done {
            folder.finish(git).await;
        }
        if attempts.is_empty() {
            return Ok(None);
        }
        for Attempt { target, .. } in &attempts {
            let name = &target.checkpoint.r#ref;
            let is_there = git.has_checkpoint_ref(folder(target.scope), name).await;
            if !is_there.map_err(|error| target.failed(error))? {
                return Err(target.failed(RestoreFailure::RefGone));
            }
        }
        let saved = self.save_all(attempts).await?;
        let mut restored = Vec::new();
        for (at, folder) in saved.iter().enumerate() {
            let (stopped, touched) = match folder.changed_during(git).await {
                Ok(()) => match put(git, folder).await {
                    Ok(files) => {
                        restored.push(files);
                        continue;
                    }
                    Err(stopped) => (stopped, at + 1),
                },
                Err(stopped) => (stopped, at),
            };
            let source = put_all_back(git, &saved, touched, stopped).await;
            return Err(folder.attempt.target.failed(source));
        }
        // From here on also when the restore was cancelled.
        let git = &git.with_cancel(CancellationToken::new());
        for folder in &saved {
            folder.attempt.mark_done(git).await;
        }
        let mut submodules = Vec::new();
        for (saved, mut files) in saved.iter().zip(restored) {
            submodules.append(&mut files.submodules);
            let cwd = folder(saved.attempt.target.scope);
            git.remove_exposed(cwd, files).await;
        }
        for folder in &saved {
            let refs: Vec<_> = { folder.attempt.left.iter() }
                .chain(folder.refs())
                .cloned()
                .collect();
            delete_refs(git, folder, &refs).await;
        }
        Ok(done.is_empty().then_some(submodules))
    }

    /// Saves the files of all folders before one goes back, or of none.
    async fn save_all<'a>(
        &self,
        attempts: Vec<Attempt<'a>>,
    ) -> Result<Vec<Saved<'a>>, RestoreError> {
        let git = self.git();
        let was_cut_off = attempts.iter().any(|it| it.has_begun || it.is_made_anew);
        let mut saved: Vec<Saved<'_>> = Vec::new();
        let saving = async {
            for attempt in attempts {
                let target = attempt.target;
                let folder = Saved::of(git, attempt).await;
                saved.push(folder.map_err(|failure| target.failed(failure))?);
                // At once: an attempt that ends here knows this folder.
                if let Some(folder) = saved.last().filter(|_| !was_cut_off) {
                    let begun = folder.begin(git).await;
                    begun.map_err(|error| target.failed(error))?;
                }
            }
            if !was_cut_off {
                return Ok(());
            }
            let mut since = Vec::new();
            for folder in &saved {
                let target = &folder.attempt.target;
                let changed = folder.changed_since(git).await;
                if let Some(files) = changed.map_err(|error| target.failed(error))? {
                    let repository = repository_name(target.scope);
                    since.push((target, Changed { repository, files }));
                }
            }
            if let Some((target, _)) = since.first() {
                let since = since.iter().map(|(_, changed)| changed.clone()).collect();
                return Err(target.failed(RestoreFailure::ChangedSince(since)));
            }
            for folder in saved.iter().filter(|it| !it.attempt.has_begun) {
                let begun = folder.begin(git).await;
                begun.map_err(|error| folder.attempt.target.failed(error))?;
            }
            Ok(())
        };
        match saving.await {
            Ok(()) => Ok(saved),
            Err(error) => {
                drop_snapshots(git, &saved).await;
                Err(error)
            }
        }
    }

    /// Makes [`Self::restore`] put the files back again for the same request, only in
    /// this folder, which is made anew: the mark outlives it. That folder can be
    /// gone, so git looks in `repository`, of which it is a worktree.
    pub async fn forget_restore(
        &self,
        request: &str,
        scope: &CheckpointScope,
        repository: &Path,
    ) -> Result<(), talia_git::Error> {
        let name = self.ref_of(scope, 0);
        let (done, begun) = (rewound_ref(&name, request), begun_ref(&name, request));
        let anew = made_anew_ref(&name, request);
        let _writer = self.writer(scope).await;
        let git = self.git();
        // Nor is it half restored, or not known what was in it.
        if !git.rename_checkpoint_ref(repository, &done, &anew).await? {
            git.rename_checkpoint_ref(repository, &begun, &anew).await?;
        }
        let gone = [begun, ignored_ref(&name, request)];
        git.delete_checkpoint_refs(repository, &gone).await
    }

    /// What the rewind `request` did in the folder before.
    pub(crate) async fn unfinished(
        &self,
        request: &str,
        scope: &CheckpointScope,
    ) -> Result<Unfinished, talia_git::Error> {
        let name = self.ref_of(scope, 0);
        let first = pre_rewind_ref(&name);
        let refs = { self.git().list_checkpoint_refs(folder(scope), &first) }.await?;
        let marks = |kind: &str| {
            let start = format!("{first}{kind}");
            let of_kind = refs.iter().filter_map(|name| name.strip_prefix(&start));
            of_kind.map(str::to_owned).collect()
        };
        Ok(Unfinished {
            is_done: refs.contains(&rewound_ref(&name, request)),
            is_made_anew: refs.contains(&made_anew_ref(&name, request)),
            begun: marks("-begun-"),
            done: marks("-done-"),
            snapshots: { refs.iter() }
                .filter(|name| snapshot_number(&first, name).is_some())
                .cloned()
                .collect(),
        })
    }

    async fn attempt<'a>(
        &self,
        request: &str,
        target: RestoreTarget<'a>,
    ) -> Result<Attempt<'a>, talia_git::Error> {
        let name = self.ref_of(target.scope, 0);
        let first = pre_rewind_ref(&name);
        let left = {
            self.git()
                .list_checkpoint_refs(folder(target.scope), &first)
        }
        .await?;
        // One that an earlier rewind left is the only copy of how the folder was
        // then, and not how it is now. Upstream puts that one back when this one
        // fails too, and what was done since is lost.
        let last = left.iter().filter_map(|name| snapshot_number(&first, name));
        let before = match last.max() {
            Some(number) => {
                tracing::info!(cwd = %target.scope.cwd, ?left, "an earlier rewind left how the folder was then");
                format!("{first}-{}", number + 1)
            }
            None => first,
        };
        let done = rewound_ref(&name, request);
        let anew = made_anew_ref(&name, request);
        let begun = begun_ref(&name, request);
        Ok(Attempt {
            target,
            before,
            is_done: left.contains(&done),
            is_made_anew: left.contains(&anew),
            has_begun: left.contains(&begun),
            done,
            anew,
            begun,
            ignored: ignored_ref(&name, request),
            left,
        })
    }

    /// The refs of checkpoints that a rewind discarded.
    pub async fn delete_stale_refs(
        &self,
        scope: &CheckpointScope,
        checkpoints: &[Checkpoint],
    ) -> Result<(), talia_git::Error> {
        let refs = checkpoints.iter().flat_map(|checkpoint| {
            let name = checkpoint.r#ref.to_string();
            let start = (checkpoint.ordinal_within_scope > 1).then(|| turn_start_ref(&name));
            [Some(name), start].into_iter().flatten()
        });
        let mut refs: Vec<_> = refs.collect();
        if self.is_imported(scope) {
            // The others are still those of the server it came from.
            let name = self.ref_of(scope, 0);
            let own = name.strip_suffix('0').unwrap_or(&name);
            refs.retain(|name| name.starts_with(own));
        }
        let _writer = self.writer(scope).await;
        let git = self.git();
        git.delete_checkpoint_refs(folder(scope), &refs).await
    }
}

/// The number in the name of a folder's snapshot from before a rewind.
fn snapshot_number(first: &str, name: &str) -> Option<u64> {
    match name.strip_prefix(first)?.strip_prefix('-') {
        Some(number) => number.parse().ok(),
        None => Some(1),
    }
}
