//! Snapshots of folders as git refs (`CheckpointService.ts`).

use std::collections::HashMap;
use std::path::Path;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use talia_contracts::{
    OrchestrationV2CheckpointFileSummary as FileSummary,
    OrchestrationV2CheckpointScopeKind as ScopeKind, OrchestrationV2CheckpointStatus as Status,
    TrimmedNonEmptyString,
};
use talia_git::{
    Capture, CheckpointDiff, CheckpointRange, DiffFormat, GitDriver, is_git_import, parse_numstat,
    turn_start_ref,
};
use talia_kernel::{
    BaselineInput, Cause, CheckpointScopes, Env, ImportedWork, KeyedLocks, RootScopeInput,
    ThreadRepositories, cause,
};
use talia_model::*;
use talia_prims::Clock;
use tokio::sync::OwnedMutexGuard;
use tokio_util::sync::CancellationToken;

use crate::records::{Place, checkpoint, imported_ref_of, ref_of, root_scope};
use crate::repositories::{AtStart, RepositoryState, Whereabouts};
use crate::staging::Preparations;

/// The turn waits for its baseline, so a folder too slow for this starts
/// without one (`BASELINE_CAPTURE_BUDGET`). It bounds the copy and each
/// snapshot, not the wait for the folder's lock: that lets another capture
/// finish the same ref.
pub(crate) const BASELINE_BUDGET: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error(transparent)]
    Git(#[from] talia_git::Error),
    #[error("The snapshot was not done within 5 seconds.")]
    OutOfTime,
}

impl SnapshotError {
    fn is_timeout(&self) -> bool {
        matches!(
            self,
            Self::OutOfTime | Self::Git(talia_git::Error::Timeout { .. })
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CheckpointError {
    #[error("Failed to prepare root checkpoint scope for run {run_id}.")]
    RootScope { run_id: RunId, source: Cause },
    #[error("Failed to capture checkpoint baseline {ordinal} for scope {scope_id}.")]
    Baseline {
        scope_id: CheckpointScopeId,
        ordinal: u64,
        source: SnapshotError,
    },
    /// Not a failure of git: that is recorded as the checkpoint's status.
    #[error("The capture was cancelled.")]
    Cancelled,
}

/// What this process remembers of a folder's captures.
#[derive(Clone, Copy, Default)]
struct FolderState {
    /// Captures in a row that ran out of time.
    timeouts: u32,
    /// How many captures ended here. Never goes back, so that a waiter can tell
    /// whether one ended while it waited.
    ended: u64,
    /// Whether the last of them was a capture after a turn that timed out.
    last_timed_out: bool,
    /// Whether git was already given minutes for the objects since the last capture
    /// that succeeded.
    was_prepared: bool,
}

#[derive(Default)]
pub(crate) struct Folders {
    /// One git writer per folder: threads can share one.
    locks: KeyedLocks<String>,
    states: Mutex<HashMap<String, FolderState>>,
    pub(crate) repositories: Mutex<HashMap<CheckpointScopeId, RepositoryState>>,
    pub(crate) at_start: Mutex<HashMap<ThreadId, AtStart>>,
    preparations: Preparations,
}

/// Clones share the locks and what is known of the folders.
#[derive(Clone)]
pub struct Checkpoints {
    pub(crate) git: GitDriver,
    pub(crate) env: Env,
    pub(crate) folders: Arc<Folders>,
    pub(crate) cancel: CancellationToken,
    imported: Option<Arc<dyn ImportedWork>>,
    pub(crate) repositories: Option<Arc<dyn ThreadRepositories>>,
}

/// What [`Checkpoints::capture`] snapshots.
#[derive(Clone, Copy)]
pub struct RunCapture<'a> {
    pub place: Place<'a>,
    /// Records a missing checkpoint without touching git: a side chat shares
    /// the folder of its parent.
    pub force_missing: bool,
    /// [`Checkpoints::captures_so_far`] from before an earlier wait for the
    /// folder.
    pub captures_before: u64,
    /// Folders below that have checkpoints of their own.
    pub exclude_paths: &'a [String],
    /// The commit that a folder without uncommitted work matches: it needs no
    /// staging then.
    pub clean_head: Option<&'a str>,
}

/// [`Checkpoints::capture_summarized`]
pub(crate) struct Summarized {
    pub checkpoint: Checkpoint,
    /// The list of files is empty because git could not say.
    pub summary_failed: bool,
    /// The commit of the checkpoint before, when this one equals it.
    pub same_as: Option<String>,
}

enum Probe {
    Repository,
    Not(Status),
}

impl Checkpoints {
    pub fn new(git: GitDriver, env: Env) -> Self {
        Self {
            git,
            env,
            folders: Arc::default(),
            cancel: CancellationToken::new(),
            imported: None,
            repositories: None,
        }
    }

    /// Takes checkpoints of the thread's other repositories too.
    #[must_use]
    pub fn with_repositories(mut self, found: Option<Arc<dyn ThreadRepositories>>) -> Self {
        self.repositories = found;
        self
    }

    /// Knows the threads that another server goes on with.
    #[must_use]
    pub fn with_imported(mut self, imported: Option<Arc<dyn ImportedWork>>) -> Self {
        self.imported = imported;
        self
    }

    /// Whether another server names its checkpoints [`ref_of`] this scope.
    pub(crate) fn is_imported(&self, scope: &CheckpointScope) -> bool {
        let imported = self.imported.as_ref();
        imported.is_some_and(|imported| imported.has_thread(&scope.thread_id))
    }

    /// The name of a checkpoint that this server makes.
    pub(crate) fn ref_of(&self, scope: &CheckpointScope, ordinal: u64) -> String {
        if self.is_imported(scope) {
            imported_ref_of(&scope.id, ordinal)
        } else {
            ref_of(&scope.id, ordinal)
        }
    }

    pub(crate) fn git(&self) -> &GitDriver {
        &self.git
    }

    pub(crate) fn clock(&self) -> &dyn Clock {
        self.env.clock.as_ref()
    }

    pub(crate) async fn prepare(&self, cwd: &str) {
        self.git.prepare_checkpoint(Path::new(cwd)).await;
    }

    /// Held while git writes: threads can share a folder.
    pub(crate) async fn writer(&self, scope: &CheckpointScope) -> OwnedMutexGuard<()> {
        self.folders.locks.lock(scope.cwd.to_string()).await
    }

    /// A handle whose git commands stop when `cancel` fires.
    pub fn with_cancel(&self, cancel: CancellationToken) -> Self {
        Self {
            git: self.git.with_cancel(cancel.clone()),
            cancel,
            ..self.clone()
        }
    }

    fn state(&self, cwd: &str) -> FolderState {
        let states = self.folders.states.lock();
        let states = states.unwrap_or_else(PoisonError::into_inner);
        states.get(cwd).copied().unwrap_or_default()
    }

    /// How many captures have ended in a folder, for a caller that waits for
    /// its lock before [`Checkpoints::capture`] does.
    pub fn captures_so_far(&self, cwd: &str) -> u64 {
        self.state(cwd).ended
    }

    fn note_capture(&self, cwd: &str, timed_out: bool, baseline: bool) {
        self.change_state(cwd, |state| {
            state.timeouts = if timed_out { state.timeouts + 1 } else { 0 };
            state.ended += 1;
            // A baseline out of its short budget does not say that a capture would
            // time out too.
            state.last_timed_out = timed_out && !baseline;
        });
    }

    fn change_state(&self, cwd: &str, change: impl FnOnce(&mut FolderState)) {
        let states = self.folders.states.lock();
        let mut states = states.unwrap_or_else(PoisonError::into_inner);
        change(states.entry(cwd.to_owned()).or_default());
    }

    pub(crate) fn preparations(&self) -> &Preparations {
        &self.folders.preparations
    }

    /// Whether the objects of a folder may be prepared, which counts as done then.
    pub(crate) fn may_prepare(&self, cwd: &str) -> bool {
        let mut was_prepared = false;
        self.change_state(cwd, |state| {
            was_prepared = std::mem::replace(&mut state.was_prepared, true);
        });
        !was_prepared
    }

    /// The next turn tries a baseline again.
    pub(crate) fn is_prepared(&self, cwd: &str) {
        self.change_state(cwd, |state| state.timeouts = 0);
    }

    pub(crate) fn was_not_prepared(&self, cwd: &str) {
        self.change_state(cwd, |state| state.was_prepared = false);
    }

    /// Runs `work`, whose git commands `stop` ends, within the budget of a
    /// baseline. Waits until the commands have ended.
    async fn within_budget<T>(
        &self,
        stop: CancellationToken,
        work: impl Future<Output = talia_git::Result<T>>,
    ) -> Result<T, SnapshotError> {
        let mut work = pin!(work);
        let budget = self.env.clock.sleep(BASELINE_BUDGET);
        tokio::select! {
            biased;
            done = work.as_mut() => return Ok(done?),
            () = budget => stop.cancel(),
        }
        match work.await {
            Err(error) if error.is_cancelled() && !self.cancel.is_cancelled() => {
                Err(SnapshotError::OutOfTime)
            }
            done => Ok(done?),
        }
    }

    /// `captureWorkspaceCheckpoint`. The caller holds the folder's lock.
    async fn snapshot(
        &self,
        cwd: &str,
        capture: Capture,
        baseline: bool,
    ) -> Result<Option<CheckpointRange>, SnapshotError> {
        let mut slow = None;
        let done = if baseline {
            let stop = self.cancel.child_token();
            let git = self.git.with_cancel(stop.clone());
            self.within_budget(stop, git.capture_checkpoint(&capture))
                .await
        } else {
            let captured = self.git.capture_or_tell(&capture, &mut slow).await;
            captured.map_err(Into::into)
        };
        match &done {
            Err(SnapshotError::Git(error)) if error.is_cancelled() => {}
            Err(error) => self.note_capture(cwd, error.is_timeout(), baseline),
            Ok(_) => {
                self.note_capture(cwd, false, baseline);
                self.was_not_prepared(cwd);
            }
        }
        if let Some(slow) = slow {
            self.prepare_objects(cwd, slow);
        }
        done
    }

    /// A probe that fails is a fault, not proof that there is no repository.
    async fn probe(&self, scope: &CheckpointScope) -> Result<Probe, CheckpointError> {
        match self.git.detect_repository(folder(scope)).await {
            Ok(Some(_)) => Ok(Probe::Repository),
            Ok(None) => Ok(Probe::Not(Status::Missing)),
            Err(error) => {
                let error = not_cancelled(error)?;
                tracing::warn!(scope = %scope.id, %error, "could not look for a repository");
                Ok(Probe::Not(Status::Error))
            }
        }
    }

    /// Two captures in a row that timed out, or git still stages the folder:
    /// another only delays the turn.
    fn skips_baseline(&self, scope: &CheckpointScope, ordinal: u64) -> bool {
        if self.preparations().runs_in(scope.cwd.as_str()) {
            return true;
        }
        let skips = self.state(scope.cwd.as_str()).timeouts >= 2;
        if skips {
            tracing::warn!(scope = %scope.id, ordinal, "no baseline: the captures of this folder time out");
        }
        skips
    }

    /// `captureScopeBaseline`
    async fn scope_baseline(
        &self,
        scope: &CheckpointScope,
        ordinal: u64,
        source_ordinal: Option<u64>,
        exclude_paths: &[String],
    ) -> Result<(), SnapshotError> {
        // With no ref to copy, this needs no lock: waiting for another thread's
        // capture only to skip would hold this turn for as long.
        if source_ordinal.is_none() && self.skips_baseline(scope, ordinal) {
            return Ok(());
        }
        let cwd = folder(scope);
        let _writer = self.writer(scope).await;
        if self.git.detect_repository(cwd).await?.is_none() {
            return Ok(());
        }
        let baseline = self.ref_of(scope, ordinal);
        let mut held = self.git.has_checkpoint_ref(cwd, &baseline).await?;
        if let (false, Some(source)) = (held, source_ordinal) {
            held = self
                .copy_ref(cwd, &self.ref_of(scope, source), &baseline)
                .await?;
        }
        let mut wanted = Vec::new();
        // A run's own start, which can hold edits another thread made since the
        // last checkpoint. A steered run starts again: the first start stays,
        // so that its earlier edits are in the diff. It goes before the
        // baseline, so that a restart after a baseline made here finds it.
        if ordinal > 0 {
            let start = turn_start_ref(&self.ref_of(scope, ordinal + 1));
            if !self.git.has_checkpoint_ref(cwd, &start).await? {
                wanted.push(start);
            }
        }
        if !held {
            wanted.push(baseline);
        }
        if wanted.is_empty() || self.skips_baseline(scope, ordinal) {
            return Ok(());
        }
        for checkpoint_ref in wanted {
            let capture = Capture {
                cwd: cwd.to_owned(),
                checkpoint_ref,
                exclude_paths: exclude_paths.to_vec(),
                ..Capture::default()
            };
            match self.snapshot(scope.cwd.as_str(), capture, true).await {
                Err(SnapshotError::Git(talia_git::Error::Unsupported { .. })) | Ok(_) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// False also when the copy failed: then the folder is snapshotted instead.
    async fn copy_ref(&self, cwd: &Path, from: &str, to: &str) -> Result<bool, SnapshotError> {
        let stop = self.cancel.child_token();
        let git = self.git.with_cancel(stop.clone());
        let copy = git.copy_checkpoint_ref(cwd, from, to);
        match self.within_budget(stop, copy).await {
            Err(SnapshotError::Git(error)) if error.is_cancelled() => Err(error.into()),
            copied => Ok(copied.unwrap_or(false)),
        }
    }

    /// The record of a baseline that was captured when the run started, or that
    /// is missing (`materializeBaselineCheckpoint`).
    pub async fn baseline_record(
        &self,
        place: Place<'_>,
        force_missing: bool,
    ) -> Result<Checkpoint, CheckpointError> {
        let scope = place.scope;
        let _writer = self.writer(scope).await;
        let probe = if force_missing {
            Probe::Not(Status::Missing)
        } else {
            self.probe(scope).await?
        };
        let status = match probe {
            Probe::Not(status) => status,
            Probe::Repository => {
                let name = self.ref_of(scope, place.ordinal);
                match self.git.has_checkpoint_ref(folder(scope), &name).await {
                    Ok(true) => Status::Ready,
                    Ok(false) => Status::Missing,
                    Err(error) => {
                        let error = not_cancelled(error)?;
                        tracing::warn!(scope = %scope.id, name, %error, "could not look up a baseline");
                        Status::Error
                    }
                }
            }
        };
        let name = self.ref_of(scope, place.ordinal);
        Ok(checkpoint(place, name, status, Vec::new()))
    }

    /// Snapshots the folder after a run and lists what the run changed. What
    /// goes wrong with git is the record's status.
    pub async fn capture(&self, input: RunCapture<'_>) -> Result<Checkpoint, CheckpointError> {
        Ok(self.capture_summarized(input).await?.checkpoint)
    }

    /// `captureSummarized`
    pub(crate) async fn capture_summarized(
        &self,
        input: RunCapture<'_>,
    ) -> Result<Summarized, CheckpointError> {
        let RunCapture { place, .. } = input;
        let scope = place.scope;
        let checkpoint_ref = self.ref_of(scope, place.ordinal);
        let record = |status, files: Option<Vec<FileSummary>>| {
            let summary_failed = files.is_none();
            let files = files.unwrap_or_default();
            Ok(Summarized {
                checkpoint: checkpoint(place, checkpoint_ref.clone(), status, files),
                summary_failed,
                same_as: None,
            })
        };
        let no_files = || Some(Vec::new());
        let _writer = self.writer(scope).await;
        if input.force_missing {
            return record(Status::Missing, no_files());
        }
        if let Probe::Not(status) = self.probe(scope).await? {
            return record(status, no_files());
        }
        // Threads that share a folder wait for each other. One that waited out
        // the timeout of another would only time out again, and so would one of
        // a folder that git still stages (`skipRepeatedCapture`).
        let state = self.state(scope.cwd.as_str());
        let just_timed_out = state.last_timed_out && state.ended > input.captures_before;
        if input.clean_head.is_none()
            && (just_timed_out || self.preparations().runs_in(scope.cwd.as_str()))
        {
            tracing::warn!(scope = %scope.id, checkpoint_ref, "no checkpoint: capturing this folder takes too long");
            return record(Status::Error, no_files());
        }
        let previous = place.ordinal.checked_sub(1);
        let previous = previous.map(|ordinal| self.ref_of(scope, ordinal));
        let captured = match input.clean_head {
            Some(head) => {
                let cwd = folder(scope);
                let made = self
                    .git
                    .capture_head_checkpoint(cwd, &checkpoint_ref, head, None);
                made.await.map(|()| None).map_err(Into::into)
            }
            None => {
                let own_start = place.ordinal > 1 && scope.kind == ScopeKind::RootRun;
                let capture = Capture {
                    cwd: folder(scope).to_owned(),
                    checkpoint_ref: checkpoint_ref.clone(),
                    previous_checkpoint_ref: previous.clone(),
                    turn_start_ref: own_start.then(|| turn_start_ref(&checkpoint_ref)),
                    exclude_paths: input.exclude_paths.to_vec(),
                };
                self.snapshot(scope.cwd.as_str(), capture, false).await
            }
        };
        let range = match captured {
            Ok(range) => range,
            Err(SnapshotError::Git(talia_git::Error::Unsupported { .. })) => {
                return record(Status::Missing, no_files());
            }
            Err(SnapshotError::Git(error)) if error.is_cancelled() => {
                return Err(CheckpointError::Cancelled);
            }
            Err(error) => {
                tracing::warn!(scope = %scope.id, checkpoint_ref, %error, "no checkpoint: the snapshot failed");
                return record(Status::Error, no_files());
            }
        };
        let same_as = range
            .as_ref()
            .filter(|it| it.unchanged && !it.start_head.is_empty() && it.start_head == it.end_head);
        if let Some(range) = same_as {
            let same_as = Some(range.from.clone());
            let captured = record(Status::Ready, no_files())?;
            return Ok(Summarized {
                same_as,
                ..captured
            });
        }
        let Some(previous) = previous else {
            return record(Status::Ready, no_files());
        };
        let has_previous = match (&range, input.clean_head) {
            (Some(range), _) => !range.unchanged,
            (None, None) => false,
            // A snapshot of a commit did not look at the one before it.
            (None, Some(_)) => self.has_previous(scope, &previous).await?,
        };
        if !has_previous {
            return record(Status::Ready, no_files());
        }
        let diff = CheckpointDiff {
            cwd: folder(scope).to_owned(),
            from_ref: previous,
            to_ref: checkpoint_ref.clone(),
            format: DiffFormat::Numstat,
            range,
            // One from before a folder below got a scope of its own has its
            // files too.
            exclude_paths: input.exclude_paths.to_vec(),
            ..CheckpointDiff::default()
        };
        record(Status::Ready, self.changed_files(scope, &diff).await?)
    }

    async fn has_previous(
        &self,
        scope: &CheckpointScope,
        name: &str,
    ) -> Result<bool, CheckpointError> {
        match self.git.has_checkpoint_ref(folder(scope), name).await {
            Ok(has) => Ok(has),
            Err(error) => {
                let error = not_cancelled(error)?;
                tracing::warn!(scope = %scope.id, name, %error, "could not look up the checkpoint before");
                Ok(false)
            }
        }
    }

    /// What the turn itself changed: a pull or a rebase can bring in thousands
    /// of files it did not write. `None` when git cannot say.
    async fn changed_files(
        &self,
        scope: &CheckpointScope,
        diff: &CheckpointDiff,
    ) -> Result<Option<Vec<FileSummary>>, CheckpointError> {
        let to_ref = &diff.to_ref;
        let numstat = match self.git.diff_checkpoints(diff).await {
            Ok(numstat) => numstat,
            Err(error) => {
                let error = not_cancelled(error)?;
                tracing::warn!(scope = %scope.id, to_ref, %error, "could not list a checkpoint's files");
                return Ok(None);
            }
        };
        let authored = self
            .git
            .list_authored_paths(&diff.cwd, &diff.from_ref, to_ref, diff.range.as_ref())
            .await;
        let authored = match authored {
            Ok(authored) => authored,
            Err(error) => {
                let error = not_cancelled(error)?;
                tracing::warn!(scope = %scope.id, to_ref, %error, "could not tell the turn's files from git's");
                None
            }
        };
        let own = parse_numstat(&numstat)
            .into_iter()
            .filter(|file| !is_git_import(file, authored.as_ref()));
        let own = own.map(|file| FileSummary {
            path: file.path,
            kind: TrimmedNonEmptyString::new("modified").expect("not blank"),
            additions: file.additions,
            deletions: file.deletions,
        });
        Ok(Some(own.collect()))
    }
}

pub(crate) fn folder(scope: &CheckpointScope) -> &Path {
    Path::new(scope.cwd.as_str())
}

fn not_cancelled(error: talia_git::Error) -> Result<talia_git::Error, CheckpointError> {
    if error.is_cancelled() {
        Err(CheckpointError::Cancelled)
    } else {
        Ok(error)
    }
}

#[async_trait]
impl CheckpointScopes for Checkpoints {
    /// Nothing: which folders are a project's is not known here. The server
    /// provides `SharedCheckpoints`, which does this.
    async fn prepare_project_checkpoint(&self, _cwd: &str) {}

    async fn leave_folder(&self, folder: &Path) {
        self.preparations().end_in(folder).await;
    }

    async fn prepare_root_run_scope(
        &self,
        input: RootScopeInput,
    ) -> Result<CheckpointScope, Cause> {
        let run_id = input.run_id.clone();
        root_scope(input).map_err(|error| {
            cause(CheckpointError::RootScope {
                run_id,
                source: cause(error),
            })
        })
    }

    async fn capture_baseline(&self, input: BaselineInput) -> Result<(), Cause> {
        let ordinal = input.ordinal_within_scope;
        let source = input.source_ordinal_within_scope;
        let scope = &input.scope;
        let thread = Whereabouts {
            project_id: &input.project_id,
            worktree_path: input.worktree_path.as_deref(),
        };
        let found = self.repository_scopes_if_readable(scope, thread).await;
        let is_known = found.is_some();
        let repositories = found.unwrap_or_default();
        let captured = if repositories.is_empty() {
            if is_known {
                self.there_at_start(&scope.thread_id, ordinal, Vec::new());
            }
            self.scope_baseline(scope, ordinal, source, &[]).await
        } else {
            let nested = self.nested_scope_paths([scope].into_iter().chain(&repositories));
            let nested = nested.await;
            let excluded = nested.get(&scope.id).map_or(&[][..], Vec::as_slice);
            let there = self.there_at_start(&scope.thread_id, ordinal, repositories);
            // Side by side, so that the repositories add no wait of their own.
            let (own, ()) = tokio::join!(
                self.scope_baseline(scope, ordinal, source, excluded),
                self.repository_baselines(&there, ordinal, &nested),
            );
            own
        };
        captured.map_err(|source| {
            cause(CheckpointError::Baseline {
                scope_id: input.scope.id,
                ordinal,
                source,
            })
        })
    }
}
