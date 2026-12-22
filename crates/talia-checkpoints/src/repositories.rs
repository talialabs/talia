//! Checkpoints of the repositories a thread reaches besides its own folder:
//! tracked ones and submodules (`CheckpointService.repositoryScopes`,
//! `captureRepository`). Each has a scope of its own under the thread's.
//!
//! A project can have dozens that a turn never touches, so one without
//! uncommitted work costs a `git status`, and a turn that leaves a repository as
//! it was records nothing of it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{MutexGuard, PoisonError};

use futures_util::{StreamExt as _, stream};
use talia_contracts::{
    NonBlankString, OrchestrationV2CheckpointScopeKind as ScopeKind,
    OrchestrationV2CheckpointStatus as Status, TrimmedNonEmptyString,
};
use talia_git::{Capture, gitmodules_paths, resolve_path, turn_start_ref};
use talia_kernel::ThreadRepository;
use talia_model::*;
use tokio::task::spawn_blocking;

use crate::records::Place;
use crate::service::{BASELINE_BUDGET, CheckpointError, Checkpoints, RunCapture, folder};

/// One thread must not take every slot for git (`REPOSITORY_SCOPE_CONCURRENCY`).
pub(crate) const AT_ONCE: usize = 6;

/// Where a thread works, which decides what it reaches.
#[derive(Clone, Copy)]
pub(crate) struct Whereabouts<'a> {
    pub project_id: &'a ProjectId,
    pub worktree_path: Option<&'a str>,
}

impl<'a> Whereabouts<'a> {
    pub fn of(thread: &'a Thread) -> Self {
        Self {
            project_id: &thread.project_id,
            worktree_path: thread.worktree_path.as_deref(),
        }
    }
}

/// What this process knows of a repository as of a run. Unknown after a
/// restart.
#[derive(Clone)]
pub(crate) struct RepositoryState {
    ordinal: u64,
    /// The commit that the folder matched exactly. Its snapshot is only made
    /// when a turn changes something. `None`: the ref of the ordinal has it.
    clean_head: Option<String>,
    /// Epoch seconds.
    seen_at: u64,
}

/// The repositories a thread reached when a run started. One that is not among
/// them came during the run, and nobody knows it as it was before: there was
/// none. Unknown after a restart.
pub(crate) struct AtStart {
    ordinal: u64,
    scopes: HashSet<CheckpointScopeId>,
}

/// Per scope the folders of other scopes below its own, relative.
pub(crate) type Nested = HashMap<CheckpointScopeId, Vec<String>>;

/// The records of a repository that a run changed.
pub(crate) struct RepositoryCapture {
    /// `None` when it is recorded already.
    pub baseline: Option<Checkpoint>,
    pub checkpoint: Checkpoint,
}

/// `captureRepository`
#[derive(Clone, Copy)]
pub(crate) struct CapturedRun<'a> {
    pub run: &'a Run,
    pub node_id: &'a NodeId,
    pub captured_at: Timestamp,
}

/// A scope leaves a folder that has a scope of its own to that one
/// (`nestedScopePaths`). A submodule stays: the commit its repository pins is
/// a change of that repository.
fn nested(scopes: Vec<(CheckpointScopeId, PathBuf)>) -> Nested {
    let resolved: Vec<_> = scopes
        .into_iter()
        .map(|(id, cwd)| {
            let real = std::fs::canonicalize(&cwd);
            (id, real.unwrap_or_else(|_| resolve_path(&cwd, "")))
        })
        .collect();
    let mut nested = Nested::new();
    for (id, outer) in &resolved {
        let mut inside: Vec<String> = Vec::new();
        for (_, inner) in &resolved {
            if let Ok(below) = inner.strip_prefix(outer) {
                let below = below.to_string_lossy().into_owned();
                if !below.is_empty() && !inside.contains(&below) {
                    inside.push(below);
                }
            }
        }
        if inside.is_empty() {
            continue;
        }
        let modules = std::fs::read(outer.join(".gitmodules")).unwrap_or_default();
        let modules = gitmodules_paths(&String::from_utf8_lossy(&modules));
        let modules: HashSet<String> = modules.into_iter().collect();
        // Git does not go into these, and refuses a path inside a submodule.
        let covered = |path: &str| {
            let others = inside.iter().chain(&modules);
            others.into_iter().any(|other| {
                path.strip_prefix(other.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        };
        let excluded: Vec<_> = inside
            .iter()
            .filter(|path| !modules.contains(*path) && !covered(path))
            .cloned()
            .collect();
        if !excluded.is_empty() {
            nested.insert(id.clone(), excluded);
        }
    }
    nested
}

/// Its id depends only on the thread and the project's checkout, so every run
/// names the same scope.
fn scope_of(root: &CheckpointScope, repository: ThreadRepository) -> Option<CheckpointScope> {
    let name = format!("repository:{}", repository.repository_path);
    Some(CheckpointScope {
        id: derive::checkpoint_scope(&root.thread_id, &name),
        thread_id: root.thread_id.clone(),
        run_id: root.run_id.clone(),
        node_id: root.node_id.clone(),
        parent_scope_id: Some(root.id.clone()),
        provider_thread_id: root.provider_thread_id.clone(),
        kind: ScopeKind::Manual,
        ordinal_within_parent: 1,
        advances_app_run_count: false,
        cwd: NonBlankString::new(repository.path).ok()?,
        label: TrimmedNonEmptyString::new(repository.name).ok(),
        repository_path: Some(NonBlankString::new(repository.repository_path).ok()?),
        created_at: root.created_at,
    })
}

impl Checkpoints {
    /// One scope for each repository the thread reaches now, below `root`.
    /// `None` when they cannot be read: an undo must not guess
    /// (`repositoryScopesIfReadable`).
    pub(crate) async fn repository_scopes_if_readable(
        &self,
        root: &CheckpointScope,
        thread: Whereabouts<'_>,
    ) -> Option<Vec<CheckpointScope>> {
        let Some(repositories) = &self.repositories else {
            return Some(Vec::new());
        };
        let found = repositories.of_thread(thread.project_id, thread.worktree_path);
        match found.await {
            Ok(found) => Some(
                found
                    .into_iter()
                    .filter_map(|it| scope_of(root, it))
                    .collect(),
            ),
            Err(error) => {
                tracing::warn!(thread = %root.thread_id, %error, "could not look for the repositories of a thread");
                None
            }
        }
    }

    /// Empty when they cannot be read: the thread then has checkpoints of its
    /// own folder alone.
    pub(crate) async fn repository_scopes(
        &self,
        root: &CheckpointScope,
        thread: Whereabouts<'_>,
    ) -> Vec<CheckpointScope> {
        let scopes = self.repository_scopes_if_readable(root, thread).await;
        scopes.unwrap_or_default()
    }

    /// `nestedScopePaths`
    pub(crate) async fn nested_scope_paths(
        &self,
        scopes: impl IntoIterator<Item = &CheckpointScope>,
    ) -> Nested {
        let scopes: Vec<_> = scopes
            .into_iter()
            .map(|scope| (scope.id.clone(), folder(scope).to_owned()))
            .collect();
        // It only panics when it is aborted, with the server.
        spawn_blocking(move || nested(scopes))
            .await
            .unwrap_or_default()
    }

    fn known(&self, scope: &CheckpointScopeId, ordinal: u64) -> Option<RepositoryState> {
        let states = self.folders.repositories.lock();
        let states = states.unwrap_or_else(PoisonError::into_inner);
        let state = states.get(scope)?;
        (state.ordinal == ordinal).then(|| state.clone())
    }

    fn note(&self, scope: &CheckpointScopeId, ordinal: u64, clean_head: Option<String>) {
        let states = self.folders.repositories.lock();
        let mut states = states.unwrap_or_else(PoisonError::into_inner);
        let state = RepositoryState {
            ordinal,
            clean_head,
            seen_at: u64::try_from(self.env.clock.now_millis() / 1000).unwrap_or(0),
        };
        states.insert(scope.clone(), state);
    }

    fn at_start(&self) -> MutexGuard<'_, HashMap<ThreadId, AtStart>> {
        let at_start = self.folders.at_start.lock();
        at_start.unwrap_or_else(PoisonError::into_inner)
    }

    /// Those of `found` that were there when the run after `ordinal` started. A
    /// steered run starts again, and what came in between has no baseline:
    /// upstream takes one then, and an undo would put back the middle of the run.
    pub(crate) fn there_at_start(
        &self,
        thread: &ThreadId,
        ordinal: u64,
        found: Vec<CheckpointScope>,
    ) -> Vec<CheckpointScope> {
        let mut at_start = self.at_start();
        match at_start.get(thread) {
            Some(first) if first.ordinal == ordinal => {
                let there = found.into_iter();
                there.filter(|it| first.scopes.contains(&it.id)).collect()
            }
            _ => {
                let scopes = found.iter().map(|it| it.id.clone()).collect();
                at_start.insert(thread.clone(), AtStart { ordinal, scopes });
                found
            }
        }
    }

    fn came_during_run(&self, scope: &CheckpointScope, before: u64) -> bool {
        let at_start = self.at_start();
        let first = at_start.get(&scope.thread_id);
        first.is_some_and(|it| it.ordinal == before && !it.scopes.contains(&scope.id))
    }

    /// Also what an undo makes untrue.
    pub(crate) fn forget(&self, scope: &CheckpointScopeId) {
        let states = self.folders.repositories.lock();
        let mut states = states.unwrap_or_else(PoisonError::into_inner);
        states.remove(scope);
    }

    /// A repository without uncommitted work is only noted. One with some is
    /// snapshotted before the turn can change it (`noteRepositoryBaseline`).
    async fn note_baseline(
        &self,
        scope: &CheckpointScope,
        ordinal: u64,
        excluded: &[String],
    ) -> talia_git::Result<()> {
        let _writer = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Ok(()),
            writer = self.writer(scope) => writer,
        };
        // Mostly the state that its last run ended with.
        if self.known(&scope.id, ordinal).is_some() {
            return Ok(());
        }
        let cwd = folder(scope);
        let clean_head = self.git.resolve_clean_head(cwd).await?;
        if clean_head.is_none() {
            let baseline = self.ref_of(scope, ordinal);
            if !self.git.has_checkpoint_ref(cwd, &baseline).await? {
                let capture = Capture {
                    cwd: cwd.to_owned(),
                    checkpoint_ref: baseline,
                    exclude_paths: excluded.to_vec(),
                    ..Capture::default()
                };
                self.git.capture_checkpoint(&capture).await?;
            }
        }
        self.note(&scope.id, ordinal, clean_head);
        Ok(())
    }

    /// All within the budget of one, so that many repositories delay a turn no
    /// longer than one (`captureRepositoryBaselines`).
    pub(crate) async fn repository_baselines(
        &self,
        scopes: &[CheckpointScope],
        ordinal: u64,
        nested: &Nested,
    ) {
        let stop = self.cancel.child_token();
        let limited = self.with_cancel(stop.clone());
        let all = scopes.iter().map(|scope| {
            let limited = &limited;
            async move {
                let excluded = nested.get(&scope.id).map_or(&[][..], Vec::as_slice);
                match limited.note_baseline(scope, ordinal, excluded).await {
                    Ok(()) | Err(talia_git::Error::Unsupported { .. }) => {}
                    Err(error) if error.is_cancelled() => {}
                    Err(error) => {
                        tracing::warn!(scope = %scope.id, %error, "no baseline of a repository");
                    }
                }
            }
        });
        let all: Vec<_> = all.map(Box::pin).collect();
        let mut all = std::pin::pin!(stream::iter(all).buffer_unordered(AT_ONCE).collect::<()>());
        tokio::select! {
            biased;
            () = all.as_mut() => return,
            () = self.env.clock.sleep(BASELINE_BUDGET) => stop.cancel(),
        }
        tracing::warn!(
            repositories = scopes.len(),
            "the baselines of a thread's repositories ran out of time; the rest start without one"
        );
        // Until the commands have ended.
        all.await;
    }

    /// What a run changed in a repository, or `None` when it left it as it was
    /// (`captureRepository`).
    pub(crate) async fn capture_repository(
        &self,
        scope: &CheckpointScope,
        run: CapturedRun<'_>,
        baseline_recorded: bool,
        excluded: &[String],
    ) -> Result<Option<RepositoryCapture>, CheckpointError> {
        let ordinal = run.run.ordinal;
        let before = ordinal.saturating_sub(1);
        let captures_before = self.captures_so_far(scope.cwd.as_str());
        let (changed, clean_head) = self.look(scope, before).await?;
        if !changed {
            self.note(&scope.id, ordinal, clean_head);
            return Ok(None);
        }
        let place = Place {
            scope,
            ordinal: before,
            run_id: None,
            node_id: run.node_id,
            app_run_ordinal: None,
            captured_at: run.run.requested_at,
        };
        let baseline = if baseline_recorded {
            None
        } else {
            Some(self.baseline_record(place, false).await?)
        };
        let capture = RunCapture {
            place: Place {
                ordinal,
                run_id: Some(&run.run.id),
                captured_at: run.captured_at,
                ..place
            },
            force_missing: false,
            captures_before,
            exclude_paths: excluded,
            clean_head: clean_head.as_deref(),
        };
        let captured = self.capture_summarized(capture).await?;
        let checkpoint = captured.checkpoint;
        if checkpoint.status != Status::Ready {
            self.forget(&scope.id);
            return Ok(Some(RepositoryCapture {
                baseline,
                checkpoint,
            }));
        }
        if let Some(before) = &captured.same_as {
            let name = checkpoint.r#ref.as_str();
            let _writer = self.writer(scope).await;
            or_nothing(self.git.reuse_checkpoint(folder(scope), name, before).await)?;
        }
        self.note(&scope.id, ordinal, clean_head);
        // A pull, or a commit of what was there already, moves the snapshot and
        // lists no file.
        let is_nothing = !captured.summary_failed
            && checkpoint.files.is_empty()
            && baseline
                .as_ref()
                .is_none_or(|it| it.status == Status::Ready);
        Ok((!is_nothing).then_some(RepositoryCapture {
            baseline,
            checkpoint,
        }))
    }

    /// Whether the folder may differ from how the run found it, and the commit
    /// it matches now. Makes the baseline that was only noted.
    async fn look(
        &self,
        scope: &CheckpointScope,
        before: u64,
    ) -> Result<(bool, Option<String>), CheckpointError> {
        let cwd = folder(scope);
        let _writer = self.writer(scope).await;
        let clean_head = or_nothing(self.git.resolve_clean_head(cwd).await)?.flatten();
        let known = self.known(&scope.id, before);
        let clean_at_start = known.as_ref().and_then(|state| state.clean_head.clone());
        if clean_head.is_some() && clean_at_start == clean_head {
            return Ok((false, clean_head));
        }
        let baseline = self.ref_of(scope, before);
        if or_nothing(self.git.has_checkpoint_ref(cwd, &baseline).await)?.unwrap_or(false) {
            return Ok((true, clean_head));
        }
        match (known, clean_at_start) {
            (Some(known), Some(head)) => {
                let made =
                    self.git
                        .capture_head_checkpoint(cwd, &baseline, &head, Some(known.seen_at));
                or_nothing(made.await)?;
            }
            // Upstream says nothing of it, and an undo to before this run would
            // leave it, or put it back to a later run, without a word. Recorded
            // without a baseline it is named instead.
            _ if self.came_during_run(scope, before) => {}
            // How the run found it is unknown and nothing is uncommitted:
            // nothing to show.
            _ if clean_head.is_some() => return Ok((false, clean_head)),
            _ => {}
        }
        Ok((true, clean_head))
    }

    /// Drops the snapshots of these runs in every repository the thread reaches.
    /// The next runs take the same ordinals, and one left behind would pass for
    /// a baseline. Most have no record (`discardRepositorySnapshots`).
    ///
    /// Those of `left` keep what the runs changed, so the next run starts from
    /// that: compared with the last run that is left it would be its work.
    pub(crate) async fn discard_repository_snapshots(
        &self,
        root: &CheckpointScope,
        thread: Whereabouts<'_>,
        ordinals: &[u64],
        left: &[CheckpointScope],
    ) {
        // The next run can have the number of a discarded one.
        self.at_start().remove(&root.thread_id);
        let Some(next) = ordinals.iter().min() else {
            return;
        };
        let scopes = self.repository_scopes(root, thread).await;
        let nested = if left.is_empty() {
            Nested::new()
        } else {
            let all = std::iter::once(root).chain(&scopes);
            self.nested_scope_paths(all).await
        };
        let nested = &nested;
        let all = scopes.iter().map(|scope| async move {
            let _writer = self.writer(scope).await;
            self.forget(&scope.id);
            let refs = ordinals.iter().flat_map(|ordinal| {
                let name = self.ref_of(scope, *ordinal);
                [turn_start_ref(&name), name]
            });
            let refs: Vec<_> = refs.collect();
            let deleted = self.git.delete_checkpoint_refs(folder(scope), &refs).await;
            if let Err(error) = deleted {
                tracing::warn!(scope = %scope.id, %error, "stale snapshots of a repository stay");
            }
            if left.iter().any(|it| it.id == scope.id) {
                let start = Capture {
                    cwd: folder(scope).to_owned(),
                    checkpoint_ref: turn_start_ref(&self.ref_of(scope, *next)),
                    exclude_paths: nested.get(&scope.id).cloned().unwrap_or_default(),
                    ..Capture::default()
                };
                let made = self.snapshot(scope.cwd.as_str(), start, false).await;
                if let Err(error) = made {
                    tracing::warn!(scope = %scope.id, %error, "the next run shows what a repository was left with");
                }
            }
        });
        let all: Vec<_> = all.map(Box::pin).collect();
        stream::iter(all)
            .buffer_unordered(AT_ONCE)
            .collect::<()>()
            .await;
    }
}

/// Only a cancelled command is an error here.
fn or_nothing<T>(done: talia_git::Result<T>) -> Result<Option<T>, CheckpointError> {
    match done {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_cancelled() => Err(CheckpointError::Cancelled),
        Err(_) => Ok(None),
    }
}

/// The scope that is recorded, unless the folder was renamed or moved
/// since: a recorded one keeps the run that first used it. True when it has to
/// be written.
pub(crate) fn recorded_scope(
    prepared: CheckpointScope,
    recorded: Option<&CheckpointScope>,
) -> (CheckpointScope, bool) {
    match recorded {
        None => (prepared, true),
        Some(it) if it.cwd == prepared.cwd && it.label == prepared.label => (it.clone(), false),
        Some(it) => {
            let scope = CheckpointScope {
                run_id: it.run_id.clone(),
                node_id: it.node_id.clone(),
                created_at: it.created_at,
                ..prepared
            };
            (scope, true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_with_a_scope_of_their_own_are_left_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for name in ["repo/sub/deep", "repo/clone/inner", "beside"] {
            std::fs::create_dir_all(at(name)).unwrap();
        }
        std::fs::write(at("repo/.gitmodules"), "[submodule \"s\"]\n\tpath = sub\n").unwrap();
        std::os::unix::fs::symlink(at("repo/clone"), at("link")).unwrap();
        let names = [
            "repo",
            "repo/sub",
            "repo/sub/deep",
            "link",
            "repo/clone/inner",
            "beside",
        ];
        let scopes = names.map(|name| (CheckpointScopeId::new(name).unwrap(), at(name)));
        let found = nested(scopes.into());
        let of = |name: &str| found.get(&CheckpointScopeId::new(name).unwrap()).cloned();
        assert_eq!(of("repo"), Some(vec!["clone".to_owned()]));
        assert_eq!(of("repo/sub"), Some(vec!["deep".to_owned()]));
        assert_eq!(of("link"), Some(vec!["inner".to_owned()]));
        assert_eq!(found.len(), 3);
    }
}
