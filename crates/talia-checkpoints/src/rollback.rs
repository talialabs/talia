//! The effect `provider-thread.rollback` (`CheckpointRollbackService.ts`):
//! takes the turns after a checkpoint out of the agent's conversation, puts the
//! files back if asked to, and marks what it discarded.

use std::collections::HashSet;
use std::error::Error;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use talia_app::Want;
use talia_contracts::{
    OrchestrationV2AppThreadRollbackUnrestored as Unrestored,
    OrchestrationV2CheckpointStatus as Status, OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemSystemNotice as Notice,
    TrimmedNonEmptyString, lit,
};
use talia_git::GIT_INDEX_LOCKED_DETAIL;
use talia_kernel::{
    Cause, DispatchOptions, EffectError, EffectHandler, EffectRequest, FolderLease, FolderLeases,
    ImportedWork, KeptByUndos, MissingWorktree, PendingEffect, PolicyAboveCeiling, PolicyResolver,
    ProjectFolders, ReadError, RecordFilter, ReplacedFolder, SessionError, Sessions, SinkError,
    ThreadRepositories, ThreadShells, ThreadTaskFolder, UndoAttempt, WorktreeRestore, Write, cause,
};
use talia_model::*;
use talia_provider::{
    AdapterCatalog, AdapterError, OpenSession, ProviderAdapter, RollbackTarget, RollbackThread,
};
use talia_rules::latest_provider_turn_for_attempt;
use tokio_util::sync::CancellationToken;

use crate::isolation::Isolation;
use crate::request::{SHARED_WORKSPACE, can_go_back_to, is_linked};
use crate::restore::{
    Changed, KeptSnapshot, RestoreError, RestoreFailure, Unfinished, names, repository_name,
};
use crate::rewind::{
    Rewind, Target, is_baseline_between_runs, is_current, is_inline, ordinal_of, plan_fields,
    superseded,
};
use crate::undo::{self, Folders, unrestored_event};
use crate::{Services, SharedCheckpoints};

const ROLLBACK_FAILED: &str = "The provider could not roll back this conversation. Try again; if it keeps failing, check the provider and server logs.";

/// How many folders a message names at most.
const MOST_NAMED: usize = 3;

/// What a rollback needs besides [`Services`].
#[derive(Clone)]
pub struct RollbackServices {
    pub adapters: Want<dyn AdapterCatalog>,
    pub sessions: Want<dyn Sessions>,
    pub policy: Want<dyn PolicyResolver>,
    pub projects: Want<dyn ProjectFolders>,
    pub shells: Want<dyn ThreadShells>,
    pub imported: Want<dyn ImportedWork>,
    /// Without it a rewind changes only the thread's own folder.
    pub repositories: Want<dyn ThreadRepositories>,
    /// Without it nobody else changes folders.
    pub leases: Want<dyn FolderLeases>,
    /// Without it a worktree that is gone stays gone.
    pub worktrees: Want<dyn WorktreeRestore>,
}

/// `ProviderAdapterRegistryLookupError`.
#[derive(Debug, thiserror::Error)]
#[error("No orchestration provider adapter is registered for {0}.")]
pub(crate) struct AdapterMissing(ProviderInstanceId);

impl RollbackServices {
    pub(crate) async fn adapter(
        &self,
        instance: &ProviderInstanceId,
    ) -> Result<Arc<dyn ProviderAdapter>, AdapterMissing> {
        let found = match self.adapters.get() {
            Some(adapters) => adapters.get(instance).await,
            None => None,
        };
        found.ok_or_else(|| AdapterMissing(instance.clone()))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RollbackError {
    #[error("The rollback target is incomplete or invalid.")]
    InvalidTarget,
    #[error("The active provider changed before the rollback could execute.")]
    ProviderChanged,
    #[error("The provider turn of the rollback target is unavailable.")]
    TurnUnavailable,
    #[error("{SHARED_WORKSPACE}")]
    SharedWorkspace,
    #[error("The thread's repositories could not be read.")]
    RepositoriesUnreadable,
    #[error("The server cannot {0}: nothing provides it.")]
    NotBuilt(&'static str),
    #[error("Provider instance {instance} runs {found}, not {expected}.")]
    OtherDriver {
        instance: ProviderInstanceId,
        expected: ProviderDriverKind,
        found: ProviderDriverKind,
    },
    #[error(transparent)]
    Adapter(#[from] Box<AdapterError>),
    #[error(transparent)]
    Session(#[from] Box<SessionError>),
    #[error(transparent)]
    Restore(#[from] RestoreError),
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Sink(#[from] SinkError),
    #[error(transparent)]
    Other(Cause),
    #[error("The rollback was cancelled.")]
    Cancelled,
}

impl RollbackError {
    /// What the client shows. Other reasons carry internal ids or raw output of
    /// git (`rollbackFailureClientMessage`).
    fn client_message(&self) -> String {
        match self {
            Self::Other(cause) => match cause.downcast_ref::<PolicyAboveCeiling>() {
                Some(PolicyAboveCeiling(message)) => message.clone(),
                None => ROLLBACK_FAILED.to_owned(),
            },
            Self::Restore(RestoreError {
                source, repository, ..
            }) => {
                let repository = repository.as_deref();
                let why = why(source, repository);
                match source {
                    RestoreFailure::NotPutBack { kept, .. } => format!(
                        "{} The files are only partly as they were before it.{} Git keeps them as they were under {}, there and in each submodule. Get them from there before you roll back again: a rollback that works deletes it.",
                        why.as_deref().unwrap_or("The rollback failed."),
                        left_changed(kept),
                        names(kept)
                    ),
                    RestoreFailure::ChangedSince(changed) => changed_since(changed),
                    RestoreFailure::NotSaved(error) => format!(
                        "The files were not rolled back, because git cannot save them as they are now{}{}. Nothing in the folder has changed.",
                        in_repository(repository),
                        reason(error)
                    ),
                    RestoreFailure::Git(error) if is_index_locked(error) => {
                        index_locked(repository)
                    }
                    _ => match why {
                        Some(why) => format!("{why} The files are as they were before it."),
                        None => ROLLBACK_FAILED.to_owned(),
                    },
                }
            }
            _ => ROLLBACK_FAILED.to_owned(),
        }
    }
}

fn is_index_locked(error: &talia_git::Error) -> bool {
    matches!(error, talia_git::Error::Exit(exit) if exit.detail == GIT_INDEX_LOCKED_DETAIL)
}

/// The first few of the names.
fn some_of(files: &[String]) -> String {
    let (shown, others) = files.split_at(files.len().min(3));
    match others.len() {
        0 => shown.join(", "),
        others => format!("{} and {others} more", shown.join(", ")),
    }
}

fn in_repository(name: Option<&str>) -> String {
    name.map(|name| format!(" in {name}")).unwrap_or_default()
}

/// Why a rollback failed, when the person can do something about it.
fn why(failure: &RestoreFailure, repository: Option<&str>) -> Option<String> {
    Some(match failure {
        RestoreFailure::NotPutBack { source, .. } => return why(source, repository),
        RestoreFailure::Git(error) if is_index_locked(error) => index_locked(repository),
        RestoreFailure::ChangedDuring(files) => format!(
            "While the rollback was under way, {}{} changed. It did not go on, so that this is not lost.",
            some_of(files),
            in_repository(repository),
        ),
        RestoreFailure::NotSaved(error) => format!(
            "The rollback failed, because git cannot save the files as they are now{}{}.",
            in_repository(repository),
            reason(error)
        ),
        RestoreFailure::Submodule { name, source } => format!(
            "The rollback failed in the submodule {name}{}{}.",
            { repository.map(|name| format!(" of {name}")) }.unwrap_or_default(),
            reason(source)
        ),
        _ => return None,
    })
}

fn index_locked(repository: Option<&str>) -> String {
    let where_it_is = format!("locked{}.", in_repository(repository));
    GIT_INDEX_LOCKED_DETAIL.replacen("locked.", &where_it_is, 1)
}

fn changed_since(changed: &[Changed]) -> String {
    let (unknown, known): (Vec<_>, Vec<_>) = { changed.iter() }.partition(|it| it.files.is_empty());
    let known = known.into_iter().map(|it| {
        let repository = in_repository(it.repository.as_deref());
        format!("{}{repository}", some_of(&it.files))
    });
    let unknown = unknown.into_iter().map(|it| match &it.repository {
        Some(name) => name.clone(),
        None => "the thread's own folder".to_owned(),
    });
    let (known, unknown) = (and(known.collect()), and(unknown.collect()));
    let mut message = "The rollback was interrupted".to_owned();
    if !known.is_empty() {
        message += &format!(", and since then {known} changed");
    }
    if !unknown.is_empty() {
        let also = if known.is_empty() {
            ""
        } else {
            ". It was interrupted"
        };
        message += &format!(
            "{also} before it had looked at {unknown}, so what changed there since is not known"
        );
    }
    let again = "It did not go on, so that this is not lost. Roll back again to discard it too.";
    format!("{message}. {again}")
}

fn left_changed(kept: &[KeptSnapshot]) -> String {
    let changed = kept.iter().filter(|it| !it.changed.is_empty());
    let changed = changed.map(|it| {
        let repository = in_repository(it.repository.as_deref());
        format!("{}{repository}", some_of(&it.changed))
    });
    match and(changed.collect()) {
        changed if changed.is_empty() => changed,
        changed => format!(" Meanwhile {changed} changed, and that was left."),
    }
}

/// `a, b and c`
fn and(mut names: Vec<String>) -> String {
    let last = names.pop().unwrap_or_default();
    match names.is_empty() {
        true => last,
        false => format!("{} and {last}", names.join(", ")),
    }
}

/// What git said, for the end of a sentence.
fn reason(error: &talia_git::Error) -> String {
    let talia_git::Error::Exit(exit) = error else {
        return String::new();
    };
    let said = match exit.said.trim() {
        "" => &exit.detail,
        said => said,
    };
    let said: Vec<_> = said.split_whitespace().collect();
    match said.join(" ").trim_end_matches('.') {
        "" => String::new(),
        said => format!(": {said}"),
    }
}

/// `provider-thread.rollback`.
pub struct RollbackEffect {
    services: Services,
    rollback: RollbackServices,
    checkpoints: Arc<SharedCheckpoints>,
}

/// The target after all checks.
struct Checked<'a> {
    rewind: &'a Rewind,
    provider_thread: &'a ProviderThread,
    checkpoint: &'a Checkpoint,
    scope: &'a CheckpointScope,
    target: RollbackTarget,
}

/// What the person is told of an undo that worked.
struct Left {
    unrestored: Option<Unrestored>,
    /// Where files are that were in the way, and the request that moved them.
    kept: Option<(CommandId, String)>,
}

/// What the commit discarded.
struct Gone {
    thread: Thread,
    checkpoints: Vec<Checkpoint>,
}

impl RollbackEffect {
    pub fn new(
        services: Services,
        rollback: RollbackServices,
        checkpoints: Arc<SharedCheckpoints>,
    ) -> Self {
        Self {
            services,
            rollback,
            checkpoints,
        }
    }

    async fn check<'a>(
        &self,
        rewind: &'a Rewind,
        restores: bool,
        task: Option<&ThreadTaskFolder>,
    ) -> Result<Checked<'a>, RollbackError> {
        let (Some(provider_thread), Some(checkpoint), Some(scope)) =
            (&rewind.provider_thread, &rewind.checkpoint, &rewind.scope)
        else {
            return Err(RollbackError::InvalidTarget);
        };
        if provider_thread.provider_session_id.is_none()
            || scope.repository_path.is_some()
            || checkpoint.scope_id != scope.id
            || !can_go_back_to(checkpoint, restores, task.is_some_and(is_linked))
        {
            return Err(RollbackError::InvalidTarget);
        }
        if !is_current(&rewind.thread, provider_thread) {
            return Err(RollbackError::ProviderChanged);
        }
        let between_runs = is_baseline_between_runs(checkpoint);
        if between_runs && (restores || !rewind.first_handoff.as_ref().is_some_and(is_inline)) {
            return Err(RollbackError::InvalidTarget);
        }
        let ordinal = ordinal_of(checkpoint);
        let target = if between_runs || ordinal == 0 {
            RollbackTarget::ThreadStart {
                checkpoint: checkpoint.id.clone(),
            }
        } else {
            let (run, attempt) = rewind.kept.as_ref().ok_or(RollbackError::TurnUnavailable)?;
            let named = |turn: &&ProviderTurn| Some(&turn.id) == attempt.provider_turn_id.as_ref();
            let turn = latest_provider_turn_for_attempt(&rewind.turns, Some(&attempt.id))
                .or_else(|| rewind.turns.iter().find(named))
                .filter(|turn| turn.provider_thread_id == provider_thread.id)
                .ok_or(RollbackError::TurnUnavailable)?;
            let filter = RecordFilter {
                message_ids: Some(vec![run.user_message_id.clone()]),
                ..RecordFilter::default()
            };
            let reads = self.services.reads.get();
            let fields = [RecordField::Messages];
            let found = reads.thread_records(&rewind.thread.id, &fields, filter);
            let message = found.await?.messages.into_iter().next();
            RollbackTarget::Turn {
                checkpoint: checkpoint.id.clone(),
                run_ordinal: i64::try_from(ordinal).unwrap_or(i64::MAX),
                turn: Box::new(turn.clone()),
                message: message.map(Box::new),
            }
        };
        Ok(Checked {
            rewind,
            provider_thread,
            checkpoint,
            scope,
            target,
        })
    }

    /// The instance can be another agent's by now, which must not get this
    /// conversation (`checkCompatible`).
    async fn check_agent(&self, checked: &Checked<'_>) -> Result<(), RollbackError> {
        let provider_thread = checked.provider_thread;
        let instance = &checked.rewind.thread.model_selection.instance_id;
        let adapter = self.rollback.adapter(instance).await;
        let adapter = adapter.map_err(|error| RollbackError::Other(cause(error)))?;
        let native = provider_thread.native_thread_ref.as_ref();
        let expected = native.map_or(&provider_thread.driver, |native| &native.driver);
        if adapter.driver() == expected {
            return Ok(());
        }
        Err(RollbackError::OtherDriver {
            instance: instance.clone(),
            expected: expected.clone(),
            found: adapter.driver().clone(),
        })
    }

    /// Whether putting the files back touches only what is the thread's.
    async fn check_isolated(
        &self,
        checked: &Checked<'_>,
        task: Option<&ThreadTaskFolder>,
    ) -> Result<(), RollbackError> {
        let isolation = Isolation {
            reads: Arc::clone(self.services.reads.get()),
            shells: self.rollback.shells.clone(),
            projects: self.rollback.projects.clone(),
            imported: self.rollback.imported.clone(),
        };
        let holds = isolation.holds(&checked.rewind.thread, checked.scope, task);
        match holds.await.map_err(RollbackError::Other)? {
            true => Ok(()),
            false => Err(RollbackError::SharedWorkspace),
        }
    }

    /// Makes the worktree again if it is gone, in which the agent and the files
    /// have to be. Gives what was in its place. `restored`, when files go back:
    /// the thread's task folder.
    async fn bring_worktree_back(
        &self,
        checked: &Checked<'_>,
        attempt: UndoAttempt,
        restored: Option<Option<&ThreadTaskFolder>>,
        lease: Option<&Arc<FolderLease>>,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, RollbackError> {
        let Some(worktrees) = self.rollback.worktrees.get() else {
            return Ok(None);
        };
        let thread = &checked.rewind.thread;
        let Some(missing) = worktrees.missing_for_undo(thread, restored.is_some()).await else {
            return Ok(None);
        };
        // Nothing moves for an agent that cannot go back, or in a folder that
        // others use.
        self.check_agent(checked).await?;
        if let Some(task) = restored {
            if matches!(
                missing,
                MissingWorktree::Leftover | MissingWorktree::SetAside
            ) {
                self.check_isolated(checked, task).await?;
            }
            if missing.is_own_made_again() {
                self.forget_restore(checked, &attempt.request_id).await?;
            }
            self.forget_others(checked, &attempt.request_id, task)
                .await?;
        }
        let made = worktrees.make_again_for_undo(thread, missing, lease.cloned(), attempt);
        made.await.map_err(RollbackError::Other)
    }

    /// An earlier attempt can have put the files back in the worktree that is gone
    /// now, and its mark is still in the repository. Before the new worktree is
    /// made: once that is there, nobody can tell that the files are not back.
    async fn forget_restore(
        &self,
        checked: &Checked<'_>,
        request_id: &CommandId,
    ) -> Result<(), RollbackError> {
        let project = &checked.rewind.thread.project_id;
        let root = match self.rollback.projects.get() {
            Some(projects) => projects.workspace_root(project).await,
            None => Ok(None),
        };
        let root = root.map_err(RollbackError::Other)?;
        let root = root.ok_or(RollbackError::NotBuilt("find the project's folder"))?;
        let checkpoints = self.checkpoints.get();
        let forgotten =
            checkpoints.forget_restore(request_id.as_str(), checked.scope, Path::new(&root));
        let forgotten = forgotten.await;
        forgotten.map_err(|error| RollbackError::Other(cause(error)))
    }

    /// [`Self::forget_restore`] for the other repositories of the task: each that is
    /// gone is made again too.
    async fn forget_others(
        &self,
        checked: &Checked<'_>,
        request_id: &CommandId,
        task: Option<&ThreadTaskFolder>,
    ) -> Result<(), RollbackError> {
        let Some(task) = task else {
            return Ok(());
        };
        let reads = self.services.reads.get();
        let fields = [RecordField::CheckpointScopes];
        let thread_id = &checked.rewind.thread.id;
        let found = reads.thread_records(thread_id, &fields, RecordFilter::default());
        for scope in found.await?.checkpoint_scopes {
            let Some(repository) = &scope.repository_path else {
                continue;
            };
            let git_file = Path::new(scope.cwd.as_str()).join(".git");
            if !{ task.worktrees.iter() }.any(|it| it == scope.cwd.as_str())
                // In doubt it is there.
                || tokio::fs::try_exists(git_file).await.unwrap_or(true)
            {
                continue;
            }
            let (checkpoints, repository) = (self.checkpoints.get(), repository.as_str());
            let forgotten =
                checkpoints.forget_restore(request_id.as_str(), &scope, Path::new(repository));
            let forgotten = forgotten.await;
            forgotten.map_err(|error| RollbackError::Other(cause(error)))?;
        }
        Ok(())
    }

    /// Lets the agent forget the turns; gives its thread as it is then. Once the
    /// agent is there, what only the old worktree in `replaced` has is moved into
    /// the new one.
    async fn rewind_conversation(
        &self,
        checked: &Checked<'_>,
        replaced: &mut Option<Box<dyn ReplacedFolder>>,
    ) -> Result<ProviderThread, RollbackError> {
        let &Checked {
            rewind,
            provider_thread,
            ref target,
            ..
        } = checked;
        let native = provider_thread.native_thread_ref.as_ref();
        let native_id = native.and_then(|native| native.native_id.as_ref());
        let thread = &rewind.thread;
        let selection = &thread.model_selection;
        self.check_agent(checked).await?;
        let policy = self.rollback.policy.get();
        let policy = policy.ok_or(RollbackError::NotBuilt("find a thread's modes and folder"))?;
        let policy = policy.resolve(thread, selection, true).await;
        let policy = policy.map_err(RollbackError::Other)?;
        let sessions = self.rollback.sessions.get();
        let sessions = sessions.ok_or(RollbackError::NotBuilt("open provider sessions"))?;
        let session_id = provider_thread.provider_session_id.clone();
        let metadata = provider_thread.native_metadata.as_ref();
        let session = sessions.open(OpenSession {
            thread_id: thread.id.clone(),
            provider_session_id: session_id.ok_or(RollbackError::InvalidTarget)?,
            model_selection: selection.clone(),
            runtime_policy: policy,
            allow_prompt_suggestions: false,
            background_compaction: false,
            resume_from: rewind.session.clone(),
            initial_native_thread_id: native_id.map(ToString::to_string),
            item_identity_v2: metadata
                .is_some_and(|metadata| metadata.item_identity_version.flatten().is_some()),
        });
        let session = session.await.map_err(Box::new)?;
        if let Some(replaced) = replaced {
            replaced.merge().await;
        }
        // Turns taken back earlier stay in the history of the thread, but the
        // agent does not know them any more.
        let is_there = |turn: &&ProviderTurn| {
            turn.provider_thread_id == provider_thread.id && { turn.run_attempt_id.as_ref() }
                .is_none_or(|attempt| !rewind.gone_attempts.contains(attempt))
        };
        let turns: Vec<_> = rewind.turns.iter().filter(is_there).cloned().collect();
        // A first prompt stopped before the agent started left no conversation.
        let never_started = native_id.is_none() && turns.is_empty();
        if rewind.runs.is_empty() || never_started {
            return Ok(provider_thread.clone());
        }
        let rolled_back = session.rollback_thread(RollbackThread {
            provider_thread: provider_thread.clone(),
            target: target.clone(),
            turns,
        });
        Ok(rolled_back.await.map_err(Box::new)?.provider_thread)
    }

    /// The thread's worktree, kept from everybody else.
    async fn reserve(
        &self,
        thread_id: &ThreadId,
        restores: bool,
    ) -> Result<Option<FolderLease>, ReadError> {
        let Some(leases) = self.rollback.leases.get() else {
            return Ok(None);
        };
        let worktree = async || {
            let thread = self.services.reads.get().find_thread(thread_id).await?;
            Ok::<_, ReadError>(thread.and_then(|thread| thread.worktree_path))
        };
        let mut found = worktree().await?;
        loop {
            let Some(path) = &found else {
                return Ok(None);
            };
            let lease = leases.undo(path.as_str(), restores).await;
            // The thread can have gone to another one during the wait.
            let now = worktree().await?;
            if now == found {
                return Ok(Some(lease));
            }
            found = now;
        }
    }

    async fn run(
        &self,
        effect: &PendingEffect,
        target: &Target<'_>,
        restores: bool,
        will_retry: bool,
        cancelled: &CancellationToken,
    ) -> Result<(), RollbackError> {
        let (thread_id, request_id) = (&effect.thread_id, &effect.command_id);
        let reads = self.services.reads.get();
        // From before the checks, so that nobody comes to the folder between them
        // and the last file.
        let reserving = self.reserve(thread_id, restores);
        let reserved = cancelled.run_until_cancelled(reserving).await;
        let lease = reserved.ok_or(RollbackError::Cancelled)??.map(Arc::new);
        let rewind = Rewind::read(reads.as_ref(), thread_id, target).await?;
        if rewind.thread.deleted_at.is_some() {
            return Ok(());
        }
        if rewind.is_running {
            return Err(RollbackError::InvalidTarget);
        }
        if restores
            && self.is_recorded(request_id, &rewind).await
            && let (Some(scope), Some(checkpoint)) = (&rewind.scope, &rewind.checkpoint)
        {
            let gone = Gone {
                thread: rewind.thread.clone(),
                checkpoints: Vec::new(),
            };
            self.clean_up(&gone, scope, checkpoint).await;
            return Ok(());
        }
        let repositories = &self.rollback.repositories;
        let task = undo::task_folder(repositories, &rewind.thread).await;
        let task = task.map_err(RollbackError::Other)?;
        let checked = self.check(&rewind, restores, task.as_ref()).await?;
        let (scope, checkpoint) = (checked.scope, checked.checkpoint);
        let before = checked.provider_thread;
        let mut replaced = None;
        let checkpoints = self.checkpoints.get();
        let conversation = async {
            let restored = restores.then_some(task.as_ref());
            let attempt = UndoAttempt {
                request_id: request_id.clone(),
                will_retry,
            };
            let bringing = self.bring_worktree_back(&checked, attempt, restored, lease.as_ref());
            replaced = bringing.await?;
            let mut folders = None;
            if restores {
                // Another thread can have come to the folder since the request.
                self.check_isolated(&checked, task.as_ref()).await?;
                // Not before: which repositories there are is read from the folder.
                let chosen = Folders::choose(
                    checkpoints,
                    reads.as_ref(),
                    &rewind.thread,
                    (scope, checkpoint),
                    ordinal_of(checkpoint),
                    task.as_ref(),
                );
                folders = Some(chosen.await?);
            }
            let after = self.rewind_conversation(&checked, &mut replaced).await?;
            Ok::<_, RollbackError>((after, folders))
        };
        let conversation = cancelled.run_until_cancelled(conversation).await;
        let (after, folders) = conversation.ok_or(RollbackError::Cancelled)??;
        let mut left = Left {
            unrestored: None,
            kept: None,
        };
        if let Some(folders) = &folders {
            // Cancelled, it still puts back what it changed.
            let checkpoints = checkpoints.with_cancel(cancelled.clone());
            let (folders, request) = (folders.clone(), request_id.clone());
            // The engine drops an effect that is slow to end after its thread was
            // deleted. The folder must not stay half put back then, nor be free.
            let lease = lease.clone();
            let restoring = self.checkpoints.restores.spawn(async move {
                let restored = folders.restore(&checkpoints, &request).await;
                drop(lease);
                restored
            });
            let restored = restoring.await;
            left.unrestored = restored.map_err(|error| RollbackError::Other(cause(error)))??;
            if let Some(replaced) = replaced {
                replaced.discard().await;
            }
            // Also of an earlier attempt, which was cut off before the commit.
            let kept = self.kept_aside(thread_id, request_id, true).await;
            left.kept = kept.map(|kept| (request_id.clone(), kept));
        }
        let conversation = (before, after);
        let commit = self.commit(thread_id, target, conversation, checkpoint, left, cancelled);
        let recorded = commit.await?;
        let Some(gone) = recorded else {
            return Ok(());
        };
        self.clean_up(&gone, scope, checkpoint).await;
        Ok(())
    }

    /// Whether an earlier attempt did everything but [`Self::clean_up`]: then the
    /// files are not put back again, nor the agent asked again.
    async fn is_recorded(&self, request_id: &CommandId, rewind: &Rewind) -> bool {
        if rewind.checkpoint.is_none() || !rewind.runs.is_empty() || !rewind.stale.is_empty() {
            return false;
        }
        // The thread's own folder can be one without a repository.
        let reads = self.services.reads.get();
        let fields = [RecordField::CheckpointScopes];
        let found = reads.thread_records(&rewind.thread.id, &fields, RecordFilter::default());
        let scopes = found.await.map(|it| it.checkpoint_scopes);
        let scopes = scopes.unwrap_or_default();
        let others = scopes.iter().filter(|it| it.repository_path.is_some());
        let checkpoints = self.checkpoints.get();
        for scope in rewind.scope.iter().chain(others) {
            let unfinished = checkpoints.unfinished(request_id.as_str(), scope).await;
            if unfinished.is_ok_and(|it| it.is_done) {
                return true;
            }
        }
        false
    }

    /// Drops the snapshots of what is gone.
    async fn clean_up(&self, gone: &Gone, scope: &CheckpointScope, checkpoint: &Checkpoint) {
        let checkpoints = self.checkpoints.get();
        // After the commit: a capture can hold the folder's lock for long. Before
        // the effect ends, so that the next turn's baseline comes after it.
        let stale: Vec<_> = { gone.checkpoints.iter() }
            .filter(|it| it.scope_id == scope.id && it.status != Status::Missing)
            .cloned()
            .collect();
        if !stale.is_empty()
            && let Err(error) = checkpoints.delete_stale_refs(scope, &stale).await
        {
            tracing::warn!(
                thread_id = %scope.thread_id,
                error = &error as &dyn Error,
                "a rewind kept the refs of discarded checkpoints"
            );
        }
        let (thread, last) = (&gone.thread, ordinal_of(checkpoint));
        let discard = checkpoints.discard_repository_snapshots(scope, thread, last);
        discard.await;
    }

    /// Records what is gone. A capture can commit during the work above, so the
    /// thread is read again under its lock. `None` when the
    /// thread was deleted meanwhile.
    async fn commit(
        &self,
        thread_id: &ThreadId,
        target: &Target<'_>,
        (before, after): (&ProviderThread, ProviderThread),
        checkpoint: &Checkpoint,
        left: Left,
        cancelled: &CancellationToken,
    ) -> Result<Option<Gone>, RollbackError> {
        let _lock = self.services.dispatcher.get().lock_thread(thread_id).await;
        if cancelled.is_cancelled() {
            return Err(RollbackError::Cancelled);
        }
        let reads = self.services.reads.get();
        let fresh = Rewind::read(reads.as_ref(), thread_id, target).await?;
        if fresh.thread.deleted_at.is_some() {
            return Ok(None);
        }
        if !{ fresh.provider_thread.as_ref() }.is_some_and(|it| is_current(&fresh.thread, it)) {
            return Err(RollbackError::ProviderChanged);
        }
        let env = self.services.env.get();
        let gone = Gone {
            thread: fresh.thread.clone(),
            checkpoints: fresh.stale.clone(),
        };
        // First, so that a client that sees the runs gone knows what was left.
        let unrestored =
            { left.unrestored }.map(|it| unrestored_event(&gone.thread, it, env.now()));
        let run = fresh.kept.as_ref().map(|(run, _)| run.id.clone());
        let kept = { left.kept }.and_then(|kept| kept_event(&gone.thread, run, kept, env.now()));
        let drafts = events(fresh, before, after, checkpoint, env.now());
        let events = unrestored
            .into_iter()
            .chain(drafts)
            .chain(kept)
            .map(|draft| draft.with_id(env.event_id()));
        let write = Write {
            events: events.collect(),
            ..Write::default()
        };
        self.services.sink.get().write(write).await?;
        Ok(Some(gone))
    }

    /// Where files are that this undo or an earlier one moved out of the way. They
    /// can be large, and nothing deletes them by itself. With `only_new` without
    /// those that the message of an earlier undo named.
    async fn kept_aside(
        &self,
        thread_id: &ThreadId,
        request_id: &CommandId,
        only_new: bool,
    ) -> Option<String> {
        let worktrees = self.rollback.worktrees.get()?;
        let found = self.services.reads.get().find_thread(thread_id).await;
        let thread = found.ok()??;
        let kept = worktrees.kept_by_undos(&thread, request_id, only_new, MOST_NAMED);
        let KeptByUndos {
            named: mut kept,
            more,
        } = kept.await;
        if more > 0 {
            kept.push(format!("{more} more"));
        }
        let (last, others) = kept.split_last()?;
        let kept = match others {
            [] => last.clone(),
            others => format!("{} and {last}", others.join(", ")),
        };
        Some(format!(
            "Files that were in the way are kept in {kept}. Some may exist nowhere else, so look before you delete them."
        ))
    }

    /// What an earlier attempt did to the files, or left in git: it can have
    /// stopped with the server in the middle.
    async fn earlier_attempt(
        &self,
        effect: &PendingEffect,
        scope: &CheckpointScopeId,
    ) -> Option<String> {
        let reads = self.services.reads.get();
        let fields = [RecordField::CheckpointScopes];
        let found = reads.thread_records(&effect.thread_id, &fields, RecordFilter::default());
        let scopes = found.await.ok()?.checkpoint_scopes;
        let own = { scopes.iter() }.filter(|it| it.id == *scope || it.repository_path.is_some());
        let checkpoints = self.checkpoints.get();
        let mut found = Vec::new();
        for scope in own {
            let unfinished = checkpoints.unfinished(effect.command_id.as_str(), scope);
            // A repository can be gone.
            if let Ok(unfinished) = unfinished.await {
                found.push((scope, unfinished));
            }
        }
        let is_done = found.iter().any(|(_, it)| it.is_done);
        let anew = found.iter().any(|(_, it)| it.is_made_anew);
        // One that was done need not have come to drop its snapshots.
        let done: HashSet<_> = found.iter().flat_map(|(_, it)| &it.done).collect();
        let is_over =
            |it: &Unfinished| !it.begun.is_empty() && it.begun.iter().all(|it| done.contains(it));
        let mut kept = Vec::new();
        for (scope, unfinished) in found.iter().filter(|(_, it)| !is_over(it)) {
            let snapshots = unfinished.snapshots.iter();
            kept.extend(snapshots.map(|before| KeptSnapshot {
                before: before.clone(),
                repository: repository_name(scope),
                changed: Vec::new(),
            }));
        }
        if is_done && !anew {
            return Some("The files are already back as they were then.".to_owned());
        }
        (!kept.is_empty()).then(|| {
            format!(
                "An earlier attempt was interrupted, so the files can be only partly put back. Git keeps them as they were before it under {}, there and in each submodule.",
                names(&kept)
            )
        })
    }

    /// Tells the client that the last attempt failed.
    async fn give_up(
        &self,
        effect: &PendingEffect,
        error: &RollbackError,
        restored: Option<&CheckpointScopeId>,
    ) {
        let id = format!("{}:rollback-failed", effect.command_id);
        let mut message = error.client_message();
        // One that left the folder halfway names its own snapshot.
        if let Some(scope) = restored.filter(|_| !is_half_done(error))
            && let Some(earlier) = self.earlier_attempt(effect, scope).await
        {
            message = format!("{message} {earlier}");
        }
        if restored.is_some()
            && let Some(kept) = self
                .kept_aside(&effect.thread_id, &effect.command_id, false)
                .await
        {
            message = format!("{message} {kept}");
        }
        let (Ok(command_id), Ok(message)) =
            (CommandId::new(id), TrimmedNonEmptyString::new(message))
        else {
            return;
        };
        let command = InternalCommand::CheckpointRollbackFail {
            command_id,
            thread_id: effect.thread_id.clone(),
            request_id: effect.command_id.clone(),
            message,
        };
        let dispatcher = self.services.dispatcher.get();
        let done = dispatcher.dispatch(Command::from(command), DispatchOptions::default());
        if let Err(error) = done.await {
            tracing::warn!(
                effect = effect.id,
                error = &error as &dyn Error,
                "failed to record the failure of a rollback"
            );
        }
    }
}

/// Tells of an undo that worked what [`RollbackEffect::kept_aside`] says, after the
/// last turn that is left.
fn kept_event(
    thread: &Thread,
    run: Option<RunId>,
    (request_id, message): (CommandId, String),
    now: Timestamp,
) -> Option<EventDraft> {
    let notice = Notice {
        id: TurnItemId::new(format!("turn-item:undo-kept:{request_id}")).ok()?,
        thread_id: thread.id.clone(),
        run_id: run.clone(),
        node_id: None,
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        // The sink puts it after the items the run has.
        ordinal: 0,
        status: ItemStatus::Completed,
        title: Some("Files kept".to_owned()),
        started_at: Some(now),
        completed_at: Some(now),
        updated_at: now,
        r#type: lit::SystemNotice,
        message,
        level: None,
        mcp_sign_in: None,
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
    };
    let body = EventBody::TurnItemUpdated(Box::new(TurnItem::SystemNotice(Box::new(notice))));
    Some(EventDraft {
        run_id: run,
        ..EventDraft::new(thread.id.clone(), now, body)
    })
}

/// The folder is neither as it was before the rollback nor as it should be.
fn is_half_done(error: &RollbackError) -> bool {
    matches!(
        error,
        RollbackError::Restore(RestoreError {
            source: RestoreFailure::NotPutBack { .. },
            ..
        })
    )
}

/// Another try would take what somebody changed for the state before the rollback,
/// and discard it.
fn is_final(error: &RollbackError) -> bool {
    let RollbackError::Restore(RestoreError { source, .. }) = error else {
        return false;
    };
    matches!(
        source,
        RestoreFailure::NotPutBack { .. }
            | RestoreFailure::ChangedSince(_)
            | RestoreFailure::ChangedDuring(_)
    )
}

/// Everything that a rollback changes in the thread, in upstream's order.
fn events(
    fresh: Rewind,
    before: &ProviderThread,
    after: ProviderThread,
    checkpoint: &Checkpoint,
    now: Timestamp,
) -> Vec<EventDraft> {
    let thread_id = fresh.thread.id.clone();
    let draft = |body| {
        EventDraft::new(thread_id.clone(), now, body).instance(before.provider_instance_id.clone())
    };
    let last = ordinal_of(checkpoint);
    // The rewind can give the agent's conversation a new id, but runs that wait
    // point at this record. Usage measured before counts discarded turns.
    let thread = ProviderThread {
        id: before.id.clone(),
        created_at: before.created_at,
        context_usage: None.into(),
        first_run_ordinal: if is_baseline_between_runs(checkpoint) {
            before.first_run_ordinal
        } else {
            after.first_run_ordinal
        },
        last_run_ordinal: (last > 0).then_some(last),
        updated_at: now,
        ..after
    };
    let mut events = vec![EventDraft {
        driver: Some(before.driver.clone()),
        ..draft(EventBody::ProviderThreadUpdated(Box::new(thread)))
    }];
    // The history was part of a discarded prompt, so it has to be sent again.
    let first = fresh.first_handoff.as_ref().map(|first| first.id.clone());
    let others = fresh.handoffs.into_iter();
    let others = others.filter(|handoff| Some(&handoff.id) != first.as_ref());
    events.extend(
        fresh
            .first_handoff
            .into_iter()
            .chain(others)
            .map(|handoff| {
                draft(EventBody::ContextHandoffUpdated(Box::new(ContextHandoff {
                    delivery: None,
                    to_provider_thread_id: before.id.clone(),
                    updated_at: now,
                    ..handoff
                })))
            }),
    );
    events.extend(fresh.stale.into_iter().map(|stale| EventDraft {
        run_id: stale.run_id.clone(),
        node_id: Some(stale.node_id.clone()),
        ..draft(EventBody::CheckpointCaptured(Box::new(Checkpoint {
            status: Status::Stale,
            ..stale
        })))
    }));
    events.extend(fresh.plans.into_iter().map(|plan| {
        let fields = plan_fields(&plan);
        let (run_id, node_id) = (fields.run_id.cloned(), fields.node_id.clone());
        EventDraft {
            run_id,
            node_id: Some(node_id),
            ..draft(EventBody::PlanUpdated(Box::new(superseded(plan))))
        }
    }));
    for run in fresh.runs {
        let root = { fresh.nodes.iter() }.find(|node| Some(&node.id) == run.root_node_id.as_ref());
        let of_run = |body| EventDraft {
            run_id: Some(run.id.clone()),
            node_id: root.map(|root| root.id.clone()),
            provider_instance_id: Some(run.provider_instance_id.clone()),
            ..draft(body)
        };
        events.push(of_run(EventBody::RunUpdated(Box::new(Run {
            status: RunStatus::RolledBack,
            completed_at: Some(now),
            ..run.clone()
        }))));
        if let Some(root) = root {
            events.push(of_run(EventBody::NodeUpdated(Box::new(Node {
                status: NodeStatus::RolledBack,
                completed_at: Some(now),
                ..root.clone()
            }))));
        }
    }
    events
}

#[async_trait]
impl EffectHandler for RollbackEffect {
    async fn execute(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let failed = |retry, source| EffectError {
            message: "The thread could not be rolled back.".to_owned(),
            retry,
            cause: Some(source),
        };
        let EffectRequest::ThreadRollback {
            restore_files,
            provider_thread_id,
            checkpoint_id,
            scope_id,
        } = &effect.request
        else {
            let kind = effect.request.kind();
            return Err(failed(false, cause(format!("not a rollback: {kind}"))));
        };
        let target = Target {
            provider_thread: provider_thread_id,
            checkpoint: checkpoint_id,
            scope: scope_id,
        };
        let restores = *restore_files != Some(false);
        let done = self.run(effect, &target, restores, will_retry, &cancelled);
        let Err(error) = done.await else {
            return Ok(());
        };
        let is_final = is_final(&error);
        if is_final || (!will_retry && !cancelled.is_cancelled()) {
            let restored = restores.then_some(scope_id);
            self.give_up(effect, &error, restored).await;
        }
        Err(failed(!is_final, Arc::new(error)))
    }
}
