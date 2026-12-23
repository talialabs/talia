//! Makes a task folder: every worktree on one branch name. A failure takes
//! back what this call made (`TaskFolders.create`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::StreamExt as _;
use futures_util::stream;
use sha2::{Digest as _, Sha256};
use talia_contracts_rpc::WorktreeLayoutCommandKind as Kind;
use talia_git::{
    GitDriver, NewWorktree, RemoteBranch, WorktreeEvent, WorktreeProgress,
    flatten_temporary_worktree_branch_name, is_temporary_worktree_branch,
};
use tokio_util::sync::CancellationToken;

use super::layout::{Asker, Cleared, LayoutRun, refused_detail};
use super::names::{collides, free_branch_name, nests_under_any};
use super::plan::Tracked;
use super::repositories::{is_repository, occupied};
use super::{Folder, Operation, Plan, Repository, TaskError, detail_of, joined, store};
use crate::feature::Services;
use crate::worktree_base;

/// Checkouts of one task folder that run at once (`REPOSITORY_CONCURRENCY`).
const CHECKOUTS_AT_ONCE: usize = 4;

/// UTF-8 bytes of the branch in the folder's name.
const BRANCH_IN_NAME: usize = 23;

/// Told as soon as the folder is recorded, so that a caller that is cancelled
/// knows what there is.
pub(crate) type OnClaimed = Arc<dyn Fn(&Folder, &str) + Send + Sync>;
/// The name of a repository, how many are done and how many there are.
pub(crate) type OnRepository = Arc<dyn Fn(&str, usize, usize) + Send + Sync>;

pub(crate) struct Creation {
    pub plan: Plan,
    pub branch: String,
    /// What the project folder's branch starts at, and its recorded base.
    pub project_start: (String, String),
    /// The branch the thread starts from; a repository that lacks it starts
    /// from its own default branch.
    pub base_branch: Option<String>,
    pub start_from_origin: bool,
    pub asker: Asker,
    /// Whether git may run the repositories' own hooks.
    pub hooks: bool,
    pub cancel: CancellationToken,
    pub progress: Option<WorktreeProgress>,
    pub on_claimed: Option<OnClaimed>,
    pub on_repository: Option<OnRepository>,
}

/// What a creation has done, for taking it back.
#[derive(Default)]
struct Made {
    /// The repositories where this call made the branch.
    made_in: Vec<String>,
    /// The project's create command was started.
    laid_out: bool,
}

/// How the checkouts went.
#[derive(Default)]
struct Built {
    skipped: Vec<(String, String)>,
    laid_out_by_project: bool,
    from_origin: bool,
}

#[derive(Debug)]
pub(crate) struct Created {
    pub folder: Folder,
    pub branch: String,
    /// The repositories with a checkout where this call made the branch.
    pub made_in: Vec<String>,
    /// Found repositories that could not get a worktree, and why.
    pub skipped: Vec<(String, String)>,
    /// The project's own command made the checkouts.
    pub laid_out_by_project: bool,
    /// A repository starts at what its remote has.
    pub repositories_started_from_origin: bool,
}

/// What a person or an agent reads of the repositories that were left out
/// (`leftOutRepositoriesDetail`).
pub(crate) fn left_out_detail(skipped: &[(String, String)]) -> Option<String> {
    let details: Vec<&str> = skipped
        .iter()
        .map(|(_, detail)| detail.trim_end_matches('.'))
        .collect();
    let without = if details.len() == 1 { "it" } else { "them" };
    (!details.is_empty()).then(|| format!("{}. Continued without {without}.", details.join("; ")))
}

/// `HEAD` as a chosen base is no base.
fn normalized(base: Option<&str>) -> Option<String> {
    let base = base?.trim_matches(|c: char| c.is_ascii_whitespace());
    (!base.is_empty() && base != "HEAD").then(|| base.to_owned())
}

fn without_remote(name: &str) -> &str {
    ["refs/heads/", "refs/remotes/origin/", "origin/"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(name)
}

/// Stands in for a folder that is no repository: every entry links to the
/// original, so nothing is copied, except the folders that lead to a tracked
/// repository, which are real so that a worktree can sit in them.
pub(crate) fn link_folder(
    source: &Path,
    target: &Path,
    tracked: &[PathBuf],
) -> std::io::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let original = entry.path();
        let link = target.join(entry.file_name());
        if entry.file_name() == ".git" || tracked.contains(&original) {
            continue;
        }
        if link.symlink_metadata().is_ok() {
            continue;
        }
        if tracked.iter().any(|it| it.starts_with(&original)) {
            link_folder(&original, &link, tracked)?;
        } else {
            std::os::unix::fs::symlink(&original, &link)?;
        }
    }
    Ok(())
}

fn create_failed(detail: impl std::fmt::Display) -> TaskError {
    TaskError {
        cause: Some(crate::error::defect("Error", &detail)),
        ..TaskError::new(
            Operation::Create,
            format!("Could not create the worktrees: {detail}"),
        )
    }
}

impl Services {
    async fn branches(&self, folder: &str) -> Result<Vec<String>, TaskError> {
        let listed = self.workflow.git.list_local_branch_names(Path::new(folder));
        listed.await.map_err(|error| {
            TaskError::new(
                Operation::Create,
                format!("Could not list branches: {error}"),
            )
        })
    }

    /// Where a repository's branch starts: `base` when it has it, else its
    /// default branch; the remote's commit of either when starting from there.
    pub(super) async fn repository_start(
        &self,
        git: &GitDriver,
        cwd: &str,
        start_from_origin: bool,
        base: Option<&str>,
    ) -> talia_git::Result<(String, String)> {
        let cwd = Path::new(cwd);
        if let Some(wanted) = base.map(without_remote)
            && let Some(start) = start_at(git, cwd, start_from_origin, wanted).await?
        {
            return Ok(start);
        }
        let default = match git.resolve_default_branch_name(cwd, "origin").await? {
            Some(name) => Some(name),
            None => git.current_branch(cwd).await?,
        };
        if let Some(default) = default
            && let Some(start) = start_at(git, cwd, start_from_origin, &default).await?
        {
            return Ok(start);
        }
        Ok(("HEAD".to_owned(), "HEAD".to_owned()))
    }

    /// A folder of its own under the worktrees folder, made here so that two
    /// creations on one branch do not share it.
    async fn allocate_root(&self, plan: &Plan, branch: &str) -> Result<String, TaskError> {
        let settings = self.worktree_settings(&plan.project_root).await;
        let parent = talia_git::worktrees_directory(&settings).ok_or_else(|| {
            TaskError::new(
                Operation::Create,
                "The worktree location must be an absolute folder on this machine, not a drive root. Change it in Settings → Worktrees.",
            )
        })?;
        let text = format!("{}\0{}\0{branch}", plan.project_id, plan.anchor);
        let hash: String = Sha256::digest(text.as_bytes())
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let mut prefix = String::new();
        for character in branch.replace('/', "-").chars() {
            if prefix.len() + character.len_utf8() > BRANCH_IN_NAME {
                break;
            }
            prefix.push(character);
        }
        let name = Path::new(&plan.anchor).file_name();
        let name = name.map_or("workspace".into(), |name| name.to_owned());
        let base = parent.join(name).join(format!("{prefix}-{hash}"));
        let claimed = tokio::task::spawn_blocking(move || -> std::io::Result<PathBuf> {
            if let Some(parent) = base.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut root = base.clone();
            for suffix in 2.. {
                match std::fs::create_dir(&root) {
                    Ok(()) => break,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
                let mut name = base.clone().into_os_string();
                name.push(format!("-{suffix}"));
                root = name.into();
            }
            Ok(root)
        });
        let failed = |error: String| {
            TaskError::new(
                Operation::Create,
                format!("Could not create the worktree folder: {error}"),
            )
        };
        let root = claimed.await.map_err(|error| failed(error.to_string()))?;
        let root = root.map_err(|error| failed(error.to_string()))?;
        Ok(root.to_string_lossy().into_owned())
    }

    pub(crate) async fn create_task_folder(
        &self,
        creation: Creation,
    ) -> Result<Created, TaskError> {
        let plan = &creation.plan;
        let mut names = Vec::new();
        for repository in &plan.repositories {
            names.push(self.branches(&repository.path).await?);
        }
        let project_names = if plan.project_is_repository {
            self.branches(&plan.project_root).await?
        } else {
            Vec::new()
        };
        let mut all = names.clone();
        all.push(project_names.clone());
        // A temporary name nests under its prefix, which may be a branch.
        let requested = if is_temporary_worktree_branch(&creation.branch)
            && nests_under_any(&creation.branch, &all)
        {
            flatten_temporary_worktree_branch_name(&creation.branch)
        } else {
            creation.branch.clone()
        };
        // A name the project folder has is git's to refuse, as for a single
        // worktree.
        let branch = if project_names.iter().any(|it| collides(it, &requested)) {
            requested
        } else {
            free_branch_name(&requested, &all)
        };
        let mut missing_in: Vec<String> = plan
            .repositories
            .iter()
            .zip(&names)
            .filter(|(_, names)| !names.contains(&branch))
            .map(|(repository, _)| repository.path.clone())
            .collect();
        if plan.project_is_repository && !project_names.contains(&branch) {
            missing_in.push(plan.project_root.clone());
        }

        let root = self.allocate_root(plan, &branch).await?;
        let relative = Path::new(&plan.project_root)
            .strip_prefix(&plan.anchor)
            .unwrap_or(Path::new(""));
        let mut folder = Folder {
            project_path: joined(&root, relative),
            root,
            project_id: plan.project_id.clone(),
            project_root: plan.project_root.clone(),
            anchor: plan.anchor.clone(),
            project_is_worktree: plan.project_is_repository,
            repositories: Vec::new(),
            base_branch: normalized(creation.base_branch.as_deref()),
        };
        // Recorded before any checkout, so that a creation that was cut off is
        // still found.
        store::put(&self.store, &folder, self.env.now().to_string()).await?;
        if let Some(claimed) = &creation.on_claimed {
            claimed(&folder, &branch);
        }
        let mut taken = Made::default();
        let built = self.build(&creation, &mut folder, &branch, &missing_in, &mut taken);
        let built = built.await;
        let Made {
            mut made_in,
            laid_out,
        } = taken;
        match built {
            Ok(built) => {
                // A later name is checked as free only where there is a
                // checkout, and a removal deletes the branch wherever this
                // lists (`launchRepositories`).
                made_in.retain(|repository| {
                    (folder.project_is_worktree && *repository == folder.project_root)
                        || folder
                            .repositories
                            .iter()
                            .any(|it| it.repository_path == *repository)
                });
                Ok(Created {
                    folder,
                    branch,
                    made_in,
                    skipped: built.skipped,
                    laid_out_by_project: built.laid_out_by_project,
                    repositories_started_from_origin: built.from_origin,
                })
            }
            Err(error) => {
                // Recorded first: a checkout that cannot be removed stays
                // known.
                let now = self.env.now().to_string();
                if let Err(error) = store::put(&self.store, &folder, now).await {
                    tracing::warn!(%error, "could not record a failed task folder");
                }
                let laid_out = laid_out.then_some(&creation.asker);
                self.discard_created(&folder, &branch, &made_in, creation.hooks, laid_out)
                    .await;
                Err(error)
            }
        }
    }

    /// The checkouts and links.
    async fn build(
        &self,
        creation: &Creation,
        folder: &mut Folder,
        branch: &str,
        missing_in: &[String],
        taken: &mut Made,
    ) -> Result<Built, TaskError> {
        let plan = &creation.plan;
        let go_on = || match creation.cancel.is_cancelled() {
            true => Err(create_failed("cancelled")),
            false => Ok(()),
        };
        std::fs::create_dir_all(&folder.root).map_err(create_failed)?;
        let layout = self.layout_command(folder, Kind::Create, &creation.asker);
        match layout.await {
            Some(Cleared::Refused(reason)) => {
                return Err(TaskError::new(Operation::Create, refused_detail(reason)));
            }
            Some(Cleared::Run(command)) => {
                return self
                    .lay_out(creation, folder, branch, &command, taken)
                    .await
                    .map(|()| Built {
                        laid_out_by_project: true,
                        ..Built::default()
                    });
            }
            None => {}
        }
        let git = self.workflow.git.with_cancel(creation.cancel.clone());
        let git = if creation.hooks {
            git
        } else {
            git.without_hooks()
        };
        if plan.project_is_repository {
            if let Some(parent) = Path::new(&folder.project_path).parent() {
                std::fs::create_dir_all(parent).map_err(create_failed)?;
            }
            let request = NewWorktree {
                cwd: plan.project_root.as_str().into(),
                ref_name: creation.project_start.0.clone(),
                new_ref_name: Some(branch.to_owned()),
                base_ref_name: Some(creation.project_start.1.clone()),
                path: Some(folder.project_path.clone()),
            };
            let settings = self.worktree_settings(&plan.project_root).await;
            let (progress, branched) = noting_branch(creation.progress.clone());
            let made =
                worktree_base::create_worktree(&git, &request, &settings, Some(&progress)).await;
            let ours = missing_in.contains(&plan.project_root);
            if ours && may_have_branched(&made, &branched) {
                taken.made_in.push(plan.project_root.clone());
            }
            made.map_err(|error| create_failed(detail_of(&error)))?;
        } else {
            let (source, target) = (
                PathBuf::from(&plan.project_root),
                PathBuf::from(&folder.project_path),
            );
            let tracked: Vec<PathBuf> = plan.tracked.iter().map(PathBuf::from).collect();
            let linked =
                tokio::task::spawn_blocking(move || link_folder(&source, &target, &tracked));
            linked
                .await
                .map_err(create_failed)?
                .map_err(create_failed)?;
        }
        go_on()?;

        // A repository inside another waits for the one that holds it; those
        // that do not hold each other are checked out side by side.
        let depth = |of: &Tracked| {
            let holds = |outer: &&Tracked| {
                outer.path != of.path && Path::new(&of.path).starts_with(&outer.path)
            };
            plan.repositories.iter().filter(holds).count()
        };
        let mut repositories = plan.repositories.clone();
        repositories.sort_by_key(depth);
        let total = repositories.len();
        let mut finished = 0;
        // A skipped one counts too.
        let mut count = |name: &str| {
            finished += 1;
            if let Some(told) = &creation.on_repository {
                told(name, finished, total);
            }
        };
        let mut skipped_paths: Vec<String> = Vec::new();
        let mut left_out: Vec<(String, String)> = Vec::new();
        let mut first_failure = None;
        let mut from_origin = false;
        for level in repositories.chunk_by(|left, right| depth(left) == depth(right)) {
            let checkouts: Vec<_> = level
                .iter()
                .map(|repository| {
                    // What stands at a skipped path also stands for what is
                    // inside it.
                    let path = Path::new(&repository.path);
                    let covered = skipped_paths.iter().any(|it| path.starts_with(it));
                    let worktree = folder.mapped(&repository.path);
                    self.checkout(&git, creation, repository, worktree, covered, branch)
                })
                .collect();
            let mut running = stream::iter(checkouts).buffer_unordered(CHECKOUTS_AT_ONCE);
            let mut failed = Vec::new();
            while let Some((repository, worktree, made)) = running.next().await {
                match made {
                    Ok(Some(started_at_origin)) => {
                        from_origin |= started_at_origin;
                        if missing_in.contains(&repository.path) {
                            taken.made_in.push(repository.path.clone());
                        }
                        folder.repositories.push(Repository {
                            repository_path: repository.path.clone(),
                            worktree_path: worktree,
                            name: repository.name.clone(),
                        });
                        count(&repository.name);
                    }
                    Ok(None) => {
                        skipped_paths.push(repository.path.clone());
                        count(&repository.name);
                    }
                    Err(error) => failed.push((repository, worktree, error)),
                }
            }
            drop(running);
            // Each one that failed is cleared away before the folder fails.
            failed.sort_by(|left, right| left.0.path.cmp(&right.0.path));
            let mut fatal = None;
            let mut leavable = Vec::new();
            for (repository, worktree, lost) in failed {
                // git keeps a worktree whose post-checkout hook failed.
                let removed = self
                    .discard_checkout(folder, &repository.path, &worktree, None)
                    .await;
                let detail = format!(
                    "Could not create the {} worktree: {}",
                    repository.name,
                    detail_of(&lost.error)
                );
                let optional = plan.optional.contains(&repository.path);
                if optional && !occupied(Path::new(&worktree)) {
                    leavable.push((repository, detail, lost.started_at));
                    continue;
                }
                if removed && lost.ours && missing_in.contains(&repository.path) {
                    taken.made_in.push(repository.path.clone());
                }
                fatal.get_or_insert(detail);
            }
            let stop = match fatal {
                Some(detail) => Err(TaskError::new(Operation::Create, detail)),
                None => go_on(),
            };
            if let Err(error) = stop {
                // Nothing stays of a folder that is given up: also not the
                // empty branch of a repository that would have been left out.
                let git = &self.workflow.git;
                for (repository, _, started_at) in leavable {
                    if let Some(at) = started_at
                        && missing_in.contains(&repository.path)
                        && still_at(git, &repository.path, branch, &at).await
                    {
                        taken.made_in.push(repository.path.clone());
                    }
                }
                return Err(error);
            }
            // Their branches stay: the folder goes on without them, and what
            // a hook has put on one is in no other place.
            for (repository, detail, _) in leavable {
                tracing::warn!(
                    repository = repository.path,
                    detail,
                    "left a found repository out of a task folder"
                );
                skipped_paths.push(repository.path.clone());
                first_failure.get_or_insert_with(|| detail.clone());
                left_out.push((repository.name.clone(), detail));
            }
        }
        // Recorded in the order of the plan, whatever finished first.
        let place = |path: &str| repositories.iter().position(|it| it.path == path);
        folder
            .repositories
            .sort_by_key(|it| place(&it.repository_path));
        // A plain folder holds nothing of its own.
        if !plan.project_is_repository
            && folder.repositories.is_empty()
            && let Some(detail) = first_failure
        {
            return Err(TaskError::new(Operation::Create, detail));
        }
        store::put(&self.store, folder, self.env.now().to_string()).await?;
        Ok(Built {
            skipped: left_out,
            laid_out_by_project: false,
            from_origin,
        })
    }

    /// One repository of [`Self::build`]: `None` when what stands in its
    /// place already provides it, say after the project's own checkout.
    async fn checkout<'a>(
        &self,
        git: &GitDriver,
        creation: &Creation,
        repository: &'a Tracked,
        worktree: String,
        covered: bool,
        branch: &str,
    ) -> (
        &'a Tracked,
        String,
        Result<Option<bool>, Lost>,
    ) {
        // Nothing more is begun once the creation is cancelled.
        if covered || creation.cancel.is_cancelled() || occupied(Path::new(&worktree)) {
            return (repository, worktree, Ok(None));
        }
        let made = self
            .add_checkout(git, creation, &repository.path, &worktree, branch)
            .await;
        (repository, worktree, made.map(Some))
    }

    /// One repository's worktree, and whether it starts at what the remote has.
    async fn add_checkout(
        &self,
        git: &GitDriver,
        creation: &Creation,
        repository: &str,
        worktree: &str,
        branch: &str,
    ) -> Result<bool, Lost> {
        let start = self
            .repository_start(
                git,
                repository,
                creation.start_from_origin,
                normalized(creation.base_branch.as_deref()).as_deref(),
            )
            .await
            .map_err(|error| Lost {
                error,
                ours: false,
                started_at: None,
            })?;
        if let Some(parent) = Path::new(worktree).parent() {
            // A failure shows when git makes the worktree.
            let _ = std::fs::create_dir_all(parent);
        }
        // Only a fetched start is a commit beside the name it is recorded as.
        let from_origin = start.0 != start.1;
        let request = NewWorktree {
            cwd: repository.into(),
            ref_name: start.0,
            new_ref_name: Some(branch.to_owned()),
            base_ref_name: Some(start.1),
            path: Some(worktree.to_owned()),
        };
        let settings = self.worktree_settings(repository).await;
        let at = self.commit_at(repository, &request.ref_name).await;
        let (progress, branched) = noting_branch(None);
        let made = worktree_base::create_worktree(git, &request, &settings, Some(&progress)).await;
        let ours = may_have_branched(&made, &branched);
        made.map(|_| from_origin).map_err(|error| Lost {
            error,
            ours,
            started_at: at.filter(|_| branched.load(Ordering::Relaxed)),
        })
    }

    /// The commit a new branch would start at, to tell later whether it moved.
    pub(super) async fn commit_at(&self, repository: &str, start: &str) -> Option<String> {
        let found = self
            .workflow
            .git
            .resolve_commit(Path::new(repository), start);
        found.await.ok()
    }

    /// The project's own command makes the checkouts; what it made where a
    /// repository belongs is the thread's.
    async fn lay_out(
        &self,
        creation: &Creation,
        folder: &mut Folder,
        branch: &str,
        command: &str,
        taken: &mut Made,
    ) -> Result<(), TaskError> {
        let plan = &creation.plan;
        let project = plan.project_is_repository.then_some(&plan.project_root);
        let checked_out_from: Vec<&String> = project.into_iter().chain(&plan.tracked).collect();
        let turn = self.layout_turn(&folder.project_root, &creation.cancel);
        let turn = turn.await.ok_or_else(|| create_failed("cancelled"))?;
        // The wait can be long, so the command is looked at again, and only now
        // the branches: one made meanwhile is not this call's to delete.
        self.still_cleared(folder, Kind::Create, &creation.asker, command)
            .await
            .map_err(|reason| TaskError::new(Operation::Create, refused_detail(reason)))?;
        let mut new_in = Vec::new();
        for repository in &checked_out_from {
            if !self
                .branches(repository)
                .await?
                .iter()
                .any(|it| it == branch)
            {
                new_in.push((*repository).clone());
            }
        }
        let chosen: Vec<String> = plan.repositories.iter().map(|it| it.path.clone()).collect();
        let own = project.map(|it| (it.clone(), folder.project_path.clone()));
        let tracked = plan.tracked.iter();
        let tracked = tracked.map(|it| (it.clone(), folder.mapped(it)));
        let places: Vec<_> = tracked.chain(own).collect();
        let run = LayoutRun {
            operation: Operation::Create,
            command,
            folder,
            branch,
            base_branch: creation.base_branch.as_deref(),
            repositories: &chosen,
            checkouts: &places,
            cancel: &creation.cancel,
        };
        taken.laid_out = true;
        let ran = self.run_layout(&turn, run).await;
        drop(turn);
        taken.made_in.extend(new_in);
        let mut refused = Vec::new();
        for repository in &plan.tracked {
            let worktree = folder.mapped(repository);
            if !is_repository(Path::new(&worktree)) {
                continue;
            }
            match self.unadoptable(repository, &worktree, branch).await {
                Some(reason) => refused.push(reason),
                None => {
                    let name = Path::new(repository).file_name();
                    folder.repositories.push(Repository {
                        repository_path: repository.clone(),
                        worktree_path: worktree,
                        name: name.unwrap_or_default().to_string_lossy().into_owned(),
                    });
                }
            }
        }
        ran?;
        if !Path::new(&folder.project_path).exists() {
            return Err(TaskError::new(
                Operation::Create,
                format!(
                    "The project's worktree layout command left no folder at {}.",
                    folder.project_path
                ),
            ));
        }
        let own = plan.project_is_repository && is_repository(Path::new(&folder.project_path));
        folder.project_is_worktree = own;
        if own
            && let Some(reason) = self
                .unadoptable(&plan.project_root, &folder.project_path, branch)
                .await
        {
            refused.push(reason);
        }
        if !refused.is_empty() {
            return Err(TaskError::new(
                Operation::Create,
                format!(
                    "The project's worktree layout command must make each checkout with git worktree add on the thread's branch: {}.",
                    refused.join("; ")
                ),
            ));
        }
        store::put(&self.store, folder, self.env.now().to_string()).await
    }

    /// Why a checkout the layout command made cannot be the thread's.
    async fn unadoptable(&self, repository: &str, worktree: &str, branch: &str) -> Option<String> {
        let git = &self.workflow.git;
        let linked = Path::new(worktree).join(".git").is_file();
        let same = match (
            common_dir(git, repository).await,
            common_dir(git, worktree).await,
        ) {
            (Some(of), Some(at)) => of == at,
            _ => false,
        };
        if !linked || !same {
            return Some(format!("{worktree} is not a Git worktree of {repository}"));
        }
        let head = git.current_branch(Path::new(worktree)).await.ok().flatten();
        (head.as_deref() != Some(branch))
            .then(|| format!("{worktree} is not on the branch {branch}"))
    }
}

/// Why one repository got no checkout.
struct Lost {
    error: talia_git::Error,
    /// Whether git may have made the branch before it failed.
    ours: bool,
    /// Where git said it started the branch, when it said so.
    started_at: Option<String>,
}

/// Whether `branch` still points at `commit`: nobody has committed to it.
pub(super) async fn still_at(git: &GitDriver, repository: &str, branch: &str, commit: &str) -> bool {
    let name = format!("refs/heads/{branch}");
    let found = git.resolve_commit(Path::new(repository), &name).await;
    found.is_ok_and(|at| at == commit)
}

/// The git folder the checkouts of one repository share.
pub(super) async fn common_dir(git: &GitDriver, checkout: &str) -> Option<PathBuf> {
    let found = git.detect_repository(Path::new(checkout)).await.ok()??;
    let common = talia_git::resolve_path(Path::new(checkout), &found.metadata_path?);
    tokio::fs::canonicalize(common).await.ok()
}

/// Progress that notes when git has made the branch, and passes all on to
/// `then`.
pub(super) fn noting_branch(then: Option<WorktreeProgress>) -> (WorktreeProgress, Arc<AtomicBool>) {
    let branched = Arc::new(AtomicBool::new(false));
    let noted = Arc::clone(&branched);
    let progress: WorktreeProgress = Arc::new(move |event| {
        if matches!(event, WorktreeEvent::BranchCreated) {
            noted.store(true, Ordering::Relaxed);
        }
        if let Some(then) = &then {
            then(event);
        }
    });
    (progress, branched)
}

/// Whether a creation that ended as `made` may have left a branch of its own.
/// Not when git refused to make it, since another creation made it first; and
/// after a cancel only when git has said that it made it (`madeBranch`), since
/// the cancel can land before git was asked.
fn may_have_branched<T>(made: &talia_git::Result<T>, branched: &AtomicBool) -> bool {
    match made {
        Err(talia_git::Error::Git(error)) => {
            error.operation != "GitVcsDriver.createWorktree.createBranch"
        }
        Err(error) if error.is_cancelled() => branched.load(Ordering::Relaxed),
        _ => true,
    }
}

/// `None` when the repository has no branch of this name.
async fn start_at(
    git: &GitDriver,
    cwd: &Path,
    start_from_origin: bool,
    name: &str,
) -> talia_git::Result<Option<(String, String)>> {
    // Clients send `HEAD` when no base was chosen.
    if name.is_empty() || name == "HEAD" {
        return Ok(None);
    }
    let local_ref = format!("refs/heads/{name}");
    let remote_ref = format!("refs/remotes/origin/{name}");
    let local = git.has_commit(cwd, &local_ref).await?;
    if !local && !git.has_commit(cwd, &remote_ref).await? {
        return Ok(None);
    }
    if start_from_origin {
        let remote = match local {
            true => git.resolve_worktree_base_remote(cwd, name).await?,
            false => Some(RemoteBranch {
                remote: "origin".to_owned(),
                branch: name.to_owned(),
            }),
        };
        if remote.is_some()
            && let Some(fetched) = git.fetch_worktree_base_commit(cwd, name, remote).await?
        {
            let base = format!("refs/remotes/{}", fetched.remote_ref_name);
            return Ok(Some((fetched.commit_sha, base)));
        }
    }
    let at = if local { local_ref } else { remote_ref };
    Ok(Some((at.clone(), at)))
}
