//! The worktree of a thread that is launched: what is refused before the
//! thread exists, and the git steps behind it (`ThreadLaunchService.ts`:
//! `checkWorktreeBase`, the worktree part of `prepareInBackground`).
//!
//! A project of several repositories gets a folder with a worktree of each
//! (`tasks/`).

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use talia_contracts::{
    AuthMcpClientAccess as Access, OrchestrationV2LinkOrigin as LinkOrigin, ProjectScript,
};
use talia_contracts_rpc::{
    WorktreeSetupPhase as Phase, WorktreeSetupSnapshotSetupScript, WorktreeSetupStageId as StageId,
    WorktreeSetupStageStatus as Status,
};
use talia_git::{
    GitDriver, GitFailureReason, Invoke, NewWorktree, RemoveWorktree, WorktreeEvent,
    WorktreeProgress, flatten_temporary_worktree_branch_name, is_temporary_worktree_branch,
};
use talia_kernel::{
    Cause, ChildWorktree, MadeWorktree, WantedWorktree, WorkspaceHold, WorkspaceHolds,
    WorktreeAttempt, WorktreeEnd, WorktreeLaunches, WorktreeRefusal, cause,
};
use talia_model::{ProjectId, ProviderInteractionMode, RuntimeMode, ThreadId};
use tokio::task::JoinHandle;

use crate::error::defect;
use crate::feature::{Services, Shared};
use crate::places::threads_in;
use crate::records::{self, ProjectPlace};
use crate::scripts::{self, Completion, End, OnLine, ScriptError, SetupScript};
use crate::settings::{project_scripts, temporary_branch};
use crate::setup::{Begin, Cancel};
use crate::tasks::{Asker, Chosen, Creation, DEFAULT_REPOSITORIES_MAX, Folder, Plan};

pub(crate) const SEVERAL_REPOSITORIES: &str = "Handing a thread of a project with several repositories to a worktree is not available on this server yet. Start a new worktree thread instead.";

/// The ref as commands other than `git worktree add` read it, for which `-` is
/// the branch that was checked out before.
fn as_revision(name: &str) -> &str {
    if name == "-" { "@{-1}" } else { name }
}

fn refusal(name: &'static str, message: String) -> WorktreeRefusal {
    WorktreeRefusal {
        name,
        message,
        cause: None,
    }
}

fn no_such_base(project: &ProjectPlace, base_ref: &str) -> WorktreeRefusal {
    refusal(
        "ThreadLaunchBaseRefError",
        format!(
            "Base ref \"{base_ref}\" does not resolve to a commit in project \"{}\" ({}).",
            project.title, project.workspace_root
        ),
    )
}

/// Whether the project tracks a repository beside its own.
pub(crate) async fn has_more_repositories(project: &ProjectPlace) -> bool {
    for folder in &project.tracked_folders {
        // A submodule has a file there and comes with its repository.
        let own = Path::new(folder) == Path::new(&project.workspace_root);
        let git = tokio::fs::metadata(Path::new(folder).join(".git")).await;
        if !own && git.is_ok_and(|git| git.is_dir()) {
            return true;
        }
    }
    false
}

/// A refusal as the agent that delegates reads it.
fn child(wanted: WantedWorktree) -> ChildWorktree {
    ChildWorktree {
        base_ref: wanted.base_ref,
        repositories: wanted.repositories,
        discovered_optional: wanted.discovered_optional,
    }
}

/// `requireSomeRepository`: a plain folder with no repository in it would be no
/// worktree at all.
fn require_some_repository(plan: Option<&Plan>) -> Result<(), WorktreeRefusal> {
    let Some(plan) = plan else {
        return Ok(());
    };
    if plan.project_is_repository
        || plan.lays_out_folder
        || !plan.repositories.is_empty()
        || plan.tracked.is_empty()
    {
        return Ok(());
    }
    let tracked = plan.tracked.len();
    let message = if tracked > DEFAULT_REPOSITORIES_MAX {
        format!(
            "The project tracks {tracked} repositories, more than the {DEFAULT_REPOSITORIES_MAX} a worktree gets by default, so the worktree would hold none of them."
        )
    } else {
        "None of the project's repositories can get a worktree, so the worktree would hold none of them.".to_owned()
    };
    Err(refusal("TaskFolderError", message))
}

fn for_agent(refusal: WorktreeRefusal) -> WorktreeRefusal {
    WorktreeRefusal {
        message: format!(
            "{} Use isolation \"shared\" to work in the parent's folder.",
            refusal.message
        ),
        ..refusal
    }
}

/// `resolveCommit`: `None` when `revision` names no commit there.
async fn commit(git: &GitDriver, folder: &Path, revision: &str) -> Option<String> {
    let commit = format!("{revision}^{{commit}}");
    let args = ["rev-parse", "--verify", &commit];
    let done = git.run(Invoke::new("GitVcsDriver.resolveCommit", folder, args));
    Some(done.await.ok()?.stdout.trim().to_owned())
}

/// A link paired below full access grants the server's tools and never the
/// project's own commands (`linkOriginIsFenced`).
fn is_fenced(origin: &LinkOrigin) -> bool {
    origin.access.flatten() != Some(Access::FullAccess) && origin.adopted.flatten().is_none()
}

impl Services {
    /// Whether the project's own commands may run for this thread now
    /// (`projectCommandsFor`): not for a link below full access, and for an
    /// agent only in full access. Without knowing the thread, never.
    pub(crate) async fn may_run_project_commands(
        &self,
        thread: &ThreadId,
        asked_by: Option<&ThreadId>,
    ) -> Result<bool, Cause> {
        let reads = self
            .reads
            .get()
            .ok_or_else(|| cause("no threads to read"))?;
        let found = reads.find_thread(thread).await.map_err(cause)?;
        let origin = found
            .as_ref()
            .and_then(|thread| thread.link_origin.as_ref());
        if origin.and_then(Option::as_ref).is_some_and(is_fenced) {
            return Ok(false);
        }
        let Some(asked_by) = asked_by else {
            return Ok(true);
        };
        // An asker that cannot be read might be below full access.
        let asker = reads.find_thread(asked_by).await.ok().flatten();
        let ceiling = self.ceiling.get().and_then(|it| it.runtime_mode());
        Ok(asker.is_some_and(|asker| {
            asker.deleted_at.is_none()
                && asker.runtime_mode == RuntimeMode::FullAccess
                && asker.interaction_mode == ProviderInteractionMode::Default
                && ceiling.is_none_or(|ceiling| asker.runtime_mode <= ceiling.max)
        }))
    }

    pub(crate) async fn project(&self, id: &ProjectId) -> Option<ProjectPlace> {
        let found = records::project(&self.store, id.as_str()).await;
        found.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read a project");
            None
        })
    }

    /// Whether the base is on the remote, or some ref has its name. Also true
    /// in a repository without a commit, where git has the better words.
    async fn base_may_resolve(
        &self,
        cwd: &Path,
        wanted: &WantedWorktree,
    ) -> talia_git::Result<bool> {
        let git = &self.workflow.git;
        if wanted.start_from_origin
            && let Some(remote) = git.resolve_worktree_base_remote(cwd, &wanted.base_ref).await?
            // The remote may have deleted the branch; ask it.
            && git
                .fetch_worktree_base_commit(cwd, &wanted.base_ref, Some(remote))
                .await?
                .is_some()
        {
            return Ok(true);
        }
        Ok(git.has_ref_named(cwd, &wanted.base_ref).await? || !git.has_commit(cwd, "HEAD").await?)
    }

    async fn plan_of(
        &self,
        project_id: &str,
        wanted: &WantedWorktree,
    ) -> Result<Option<Plan>, WorktreeRefusal> {
        let chosen = Chosen {
            repositories: wanted.repositories.as_deref(),
            discovered_optional: wanted.discovered_optional,
            uncapped: wanted.uncapped,
        };
        let plan = self.plan_task_folder(project_id, chosen).await;
        plan.map_err(|error| WorktreeRefusal {
            cause: error.cause,
            ..refusal("TaskFolderError", error.detail)
        })
    }

    /// The repositories a delegated child gets
    /// (`childWorktreeRepositories`): those of the parent's task folder, else
    /// every one of the project when the default would take none.
    async fn child_repositories(
        &self,
        project_id: &ProjectId,
        parent_worktree: Option<&str>,
    ) -> Result<Option<Vec<String>>, WorktreeRefusal> {
        let parent = match parent_worktree {
            Some(worktree) => {
                let found = crate::tasks::store::find_containing(&self.store, worktree).await;
                found.unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not read the task folders");
                    None
                })
            }
            None => None,
        };
        if let Some(folder) = parent {
            let theirs = folder.repositories.into_iter();
            let repositories: Vec<String> = theirs.map(|it| it.repository_path).collect();
            let wanted = WantedWorktree {
                repositories: Some(repositories.clone()),
                ..WantedWorktree::default()
            };
            let plan = self.plan_of(project_id.as_str(), &wanted).await?;
            require_some_repository(plan.as_ref())?;
            return Ok(Some(repositories));
        }
        let wanted = WantedWorktree {
            uncapped: true,
            ..WantedWorktree::default()
        };
        let plan = self.plan_of(project_id.as_str(), &wanted).await?;
        require_some_repository(plan.as_ref())?;
        // A layout command picks its own checkouts from an empty selection.
        let past_the_cap = plan.filter(|plan| {
            !plan.lays_out_folder && plan.repositories.len() > DEFAULT_REPOSITORIES_MAX
        });
        Ok(past_the_cap.map(|plan| plan.repositories.into_iter().map(|it| it.path).collect()))
    }

    async fn check_worktree(
        &self,
        project: &ProjectPlace,
        wanted: &WantedWorktree,
    ) -> Result<(), WorktreeRefusal> {
        let plan = self.plan_of(&project.project_id, wanted).await?;
        // Each repository of a plain project folder starts from its own
        // default branch.
        if let Some(plan) = plan.as_ref()
            && !plan.project_is_repository
        {
            if wanted.repositories.is_none() {
                require_some_repository(Some(plan))?;
            }
            return Ok(());
        }
        let git = &self.workflow.git;
        let cwd = Path::new(&project.workspace_root);
        let base = wanted.base_ref.as_str();
        let (repository, has_base, branches) = tokio::join!(
            git.detect_repository(cwd),
            async {
                // `:/text` searches for a commit and cannot be asked for its type.
                base.starts_with(':')
                    || git.has_commit(cwd, as_revision(base)).await.unwrap_or(true)
            },
            async {
                match wanted.branch {
                    Some(_) => git.list_local_branch_names(cwd).await.unwrap_or_default(),
                    None => Vec::new(),
                }
            },
        );
        let place = format!("\"{}\" ({})", project.title, project.workspace_root);
        match repository {
            Ok(Some(_)) => {}
            Ok(None) => {
                return Err(refusal(
                    "ThreadLaunchNotRepositoryError",
                    format!("Project {place} is not a Git repository."),
                ));
            }
            Err(error) => {
                return Err(WorktreeRefusal {
                    cause: Some(defect(error.tag(), &error)),
                    ..refusal(
                        "ThreadLaunchRepositoryUnusableError",
                        format!(
                            "Git cannot use the repository of project {place}, so it cannot get a worktree. Check the repository's Git configuration, such as a core.worktree that points outside the project folder."
                        ),
                    )
                });
            }
        }
        if !has_base && !self.base_may_resolve(cwd, wanted).await.unwrap_or(true) {
            // A chosen repository that has the base starts there; the project
            // folder falls back to its default branch.
            let mut resolves = false;
            for repository in plan.iter().flat_map(|plan| &plan.repositories) {
                let path = Path::new(&repository.path);
                resolves = git
                    .has_commit(path, as_revision(base))
                    .await
                    .unwrap_or(true)
                    || self.base_may_resolve(path, wanted).await.unwrap_or(true);
                if resolves {
                    break;
                }
            }
            if !resolves {
                return Err(no_such_base(project, base));
            }
        }
        let Some(branch) = &wanted.branch else {
            return Ok(());
        };
        if branches.contains(branch) {
            return Err(refusal(
                "ThreadLaunchBranchExistsError",
                format!(
                    "Branch \"{branch}\" already exists in project \"{}\".",
                    project.title
                ),
            ));
        }
        // A temporary name that collides is made flat later.
        if is_temporary_worktree_branch(branch) {
            return Ok(());
        }
        let under = |name: &str, folder: &str| {
            name.strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        let conflict = branches
            .iter()
            .find(|other| under(other, branch) || under(branch, other));
        match conflict {
            Some(other) => Err(refusal(
                "ThreadLaunchBranchConflictError",
                format!(
                    "Branch \"{branch}\" cannot be created in project \"{}\": branch \"{other}\" exists.",
                    project.title
                ),
            )),
            None => Ok(()),
        }
    }
}

#[async_trait]
impl WorkspaceHolds for Shared {
    fn is_held(&self, thread_id: &ThreadId) -> bool {
        self.get().setups.is_held(thread_id)
    }

    async fn released(&self, thread_id: &ThreadId) {
        self.get().setups.released(thread_id).await;
    }

    fn failure(&self, thread_id: &ThreadId) -> Option<String> {
        self.get().setups.failure(thread_id)
    }
}

#[async_trait]
impl WorktreeLaunches for Shared {
    async fn is_plain_folder(&self, project_id: &ProjectId) -> bool {
        let services = self.get();
        let Some(project) = services.project(project_id).await else {
            return false;
        };
        let folder = Path::new(&project.workspace_root);
        let found = services.workflow.git.detect_repository(folder).await;
        matches!(found, Ok(None))
    }

    async fn has_task_folder(&self, project_id: &ProjectId) -> bool {
        let wanted = WantedWorktree::default();
        // A plan that cannot be made is left to the launch, which says why.
        let plan = self.get().plan_of(project_id.as_str(), &wanted).await;
        plan.map_or(true, |plan| plan.is_some())
    }

    async fn check(
        &self,
        project_id: &ProjectId,
        wanted: &WantedWorktree,
    ) -> Result<(), WorktreeRefusal> {
        match self.get().project(project_id).await {
            Some(project) => self.get().check_worktree(&project, wanted).await,
            // The launch says that there is no such project.
            None => Ok(()),
        }
    }

    async fn child_worktree(
        &self,
        project_id: &ProjectId,
        worktree: Option<&str>,
        branch: Option<&str>,
    ) -> Result<ChildWorktree, WorktreeRefusal> {
        let refuse = |message: String| refusal("OrchestratorMcpFailure", message);
        let services = self.get();
        let Some(project) = services.project(project_id).await else {
            return Err(refuse(format!("Project {project_id} was not found.")));
        };
        let git = &services.workflow.git;
        let root = Path::new(&project.workspace_root);
        if self.is_plain_folder(project_id).await {
            // Upstream makes a folder with a worktree of each repository in it.
            // Each starts from the parent's branch where it has it, and `HEAD`
            // leaves it on its default branch.
            let repositories = services.child_repositories(project_id, worktree).await;
            let repositories = repositories.map_err(for_agent)?;
            let wanted = WantedWorktree {
                base_ref: branch.unwrap_or("HEAD").to_owned(),
                discovered_optional: repositories.is_some() && worktree.is_none(),
                repositories,
                ..WantedWorktree::default()
            };
            { services.check_worktree(&project, &wanted).await }.map_err(for_agent)?;
            return Ok(child(wanted));
        }
        let folder = worktree.map_or(root, Path::new);
        let Some(base) = commit(git, folder, "HEAD").await else {
            let why = "Unable to resolve the parent checkout commit.";
            return Err(refuse(why.to_owned()));
        };
        // The worktree is made from the project's folder, which may be another
        // repository than the parent's.
        if worktree.is_some() && commit(git, root, &base).await.is_none() {
            return Err(refuse(format!(
                "Isolation \"worktree\" creates the child checkout in project \"{}\" ({}), which does not contain the parent checkout's commit. Use isolation \"shared\" to work in the parent's checkout.",
                project.title, project.workspace_root
            )));
        }
        let mut base_ref = base.clone();
        if let Some(branch) = branch {
            let at = commit(git, root, &format!("refs/heads/{branch}")).await;
            if at.as_ref() == Some(&base) {
                base_ref = branch.to_owned();
            }
        }
        // Past its cap the launch's default selection takes no nested
        // repository. A parent in a worktree keeps that default: its saved
        // selection may name untracked folders.
        let repositories = match worktree {
            None => services.child_repositories(project_id, None).await,
            Some(_) => Ok(None),
        };
        let repositories = repositories.map_err(for_agent)?;
        let wanted = WantedWorktree {
            base_ref,
            discovered_optional: repositories.is_some(),
            repositories,
            ..WantedWorktree::default()
        };
        // What this server cannot make is refused before there is a child.
        { services.check_worktree(&project, &wanted).await }.map_err(for_agent)?;
        Ok(child(wanted))
    }

    fn hold(&self, thread_id: &ThreadId) -> WorkspaceHold {
        self.get().setups.hold(thread_id)
    }

    fn fail(&self, thread_id: &ThreadId, detail: &str) {
        self.get().setups.fail(thread_id, detail);
    }

    fn begin(
        &self,
        thread_id: &ThreadId,
        project_id: &ProjectId,
        wanted: WantedWorktree,
    ) -> Arc<dyn WorktreeAttempt> {
        let cancel = Cancel::default();
        self.get().setups.begin(
            thread_id,
            Begin {
                branch: wanted.branch.clone(),
                base_ref: wanted.base_ref.clone(),
                project_check_started_at: wanted.project_check_started_at.map(|at| at.to_string()),
                cancel: cancel.clone(),
            },
        );
        Arc::new(Attempt {
            services: self.clone(),
            thread: thread_id.clone(),
            project_id: project_id.clone(),
            wanted,
            cancel,
            made: Arc::default(),
            task: Arc::default(),
            terminal: Mutex::default(),
            beside: Mutex::default(),
        })
    }

    async fn run_setup_script(
        &self,
        thread_id: &ThreadId,
        project_id: &ProjectId,
        worktree_path: &str,
        asked_by: Option<ThreadId>,
    ) -> Result<(), Cause> {
        let setup = SetupOf {
            services: self,
            thread: thread_id,
            project: project_id,
            worktree: worktree_path,
            asked_by,
            terminal: &Mutex::default(),
        };
        setup.start(None).await.map(drop).map_err(cause)
    }

    async fn rename_branch(
        &self,
        worktree_path: &str,
        branch: &str,
        wanted: &str,
    ) -> Result<String, Cause> {
        let services = self.get();
        if let Some(folder) = services.task_folder_at(worktree_path).await {
            let renamed = services.rename_task_branch(&folder, branch, wanted);
            return renamed.await.map_err(cause);
        }
        let git = &services.workflow.git;
        let renamed = git.rename_branch(worktree_path.as_ref(), branch, wanted, false);
        renamed.await.map_err(cause)
    }
}

/// A task folder, and the repositories where the launch made its branch.
type MadeFolder = (Folder, Vec<String>);

struct Attempt {
    services: Shared,
    thread: ThreadId,
    project_id: ProjectId,
    wanted: WantedWorktree,
    cancel: Cancel,
    /// Set as soon as the folder is ours, for the cleanup.
    made: Arc<Mutex<Option<MadeWorktree>>>,
    task: Arc<Mutex<Option<MadeFolder>>>,
    /// The terminal of the setup script.
    terminal: Mutex<Option<String>>,
    /// The script that runs beside the agent.
    beside: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.cancel.ended.cancel();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The submodule a line of git's output is about.
fn submodule_path(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("Submodule path '")?;
    // The path itself may contain quotes.
    let end = rest.rfind("': ").filter(|end| *end > 0)?;
    Some(&rest[..end])
}

/// Whether git counts something in this line (`parseGitCloneProgressLine`).
fn is_transfer_progress(line: &str) -> bool {
    const PREFIXES: [&str; 8] = [
        "remote: Enumerating objects",
        "remote: Counting objects",
        "remote: Compressing objects",
        "Receiving objects",
        "Resolving deltas",
        "Updating files",
        "Checking out files",
        "Filtering content",
    ];
    let line = line.trim();
    PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

/// A thread's setup script, before it runs.
pub(crate) struct SetupOf<'a> {
    pub services: &'a Shared,
    pub thread: &'a ThreadId,
    pub project: &'a ProjectId,
    pub worktree: &'a str,
    pub asked_by: Option<ThreadId>,
    /// Gets the terminal's id before that opens, for the cleanup.
    pub terminal: &'a Mutex<Option<String>>,
}

impl SetupOf<'_> {
    /// `None` when the project has no script, or not for whoever asked.
    pub async fn start(
        &self,
        on_line: Option<OnLine>,
    ) -> Result<Option<(ProjectScript, Option<Completion>)>, ScriptError> {
        let services = self.services.get();
        let (thread, worktree) = (self.thread.as_str(), self.worktree);
        let asked = (self.thread.clone(), self.asked_by.clone());
        let Some(terminals) = services.terminals.get() else {
            return Ok(None);
        };
        let may_run = services.may_run_project_commands(&asked.0, asked.1.as_ref());
        let may_run = may_run.await;
        if !may_run.map_err(|error| scripts::failed("readThread", thread, worktree, error))? {
            return Ok(None);
        }
        let project = records::project(&services.store, self.project.as_str()).await;
        let project = project
            .map_err(|error| scripts::failed("resolveProject", thread, worktree, cause(error)))?
            .ok_or_else(|| ScriptError::NoProject {
                thread: thread.to_owned(),
                worktree: worktree.to_owned(),
            })?;
        let settings = services.settings.current();
        let scripts = project_scripts(&settings, self.project.as_str(), project.scripts);
        let Some(script) = scripts::of_setup(&scripts) else {
            return Ok(None);
        };
        *lock(self.terminal) = Some(scripts::terminal_id(script));
        let shared = self.services.clone();
        let started = scripts::start(
            terminals,
            &services.env,
            SetupScript {
                thread_id: thread,
                project_root: &project.workspace_root,
                worktree,
                script,
                terminal_id: scripts::terminal_id(script),
                on_line,
                may_write: Arc::new(move || {
                    let (shared, asked) = (shared.clone(), asked.clone());
                    Box::pin(async move {
                        let services = shared.get();
                        let may = services.may_run_project_commands(&asked.0, asked.1.as_ref());
                        may.await.unwrap_or(false)
                    })
                }),
            },
        );
        Ok(Some((script.clone(), started.await?)))
    }
}

/// Shows how the script ended. True when it worked or was not typed.
fn show_end(services: &Shared, thread: &ThreadId, end: End) -> bool {
    let setups = &services.get().setups;
    if end.skipped {
        setups.status(thread, StageId::SetupScript, Status::Skipped, None);
        return true;
    }
    let worked = end.exit_code == Some(0);
    let status = match worked {
        true => Status::Done,
        false => Status::Failed,
    };
    let detail = format!("exited with {}", exit_code(end));
    setups.status(thread, StageId::SetupScript, status, Some(&detail));
    worked
}

fn exit_code(end: End) -> String {
    let code = end.exit_code.map(|code| code.to_string());
    code.unwrap_or_else(|| "no exit code".to_owned())
}

impl Attempt {
    fn stage(&self, id: StageId, status: Status) {
        let setups = &self.services.get().setups;
        setups.status(&self.thread, id, status, None);
    }

    /// The name the new branch gets. `t3/…` is made flat when a branch `t3`
    /// blocks it.
    async fn branch(&self, git: &GitDriver, cwd: &Path) -> talia_git::Result<String> {
        let services = self.services.get();
        let (name, generated) = match &self.wanted.branch {
            Some(name) => (name.clone(), false),
            None => {
                let hex = services.env.uuids.v4();
                let settings = services.settings.current();
                let name = temporary_branch(&settings, self.project_id.as_str(), &hex);
                (name, true)
            }
        };
        if !generated && !is_temporary_worktree_branch(&name) {
            return Ok(name);
        }
        for (end, _) in name.match_indices('/') {
            if git
                .has_commit(cwd, &format!("refs/heads/{}", &name[..end]))
                .await?
            {
                return Ok(match generated {
                    true => name.replace('/', "-"),
                    false => flatten_temporary_worktree_branch_name(&name),
                });
            }
        }
        Ok(name)
    }

    /// The commit to start from and the ref to remember as its base.
    async fn start(&self, git: &GitDriver, cwd: &Path) -> talia_git::Result<(String, String)> {
        let base = &self.wanted.base_ref;
        let remote = match self.wanted.start_from_origin {
            true => git.resolve_worktree_base_remote(cwd, base).await?,
            false => None,
        };
        let remote_name = remote.as_ref().map(|remote| remote.remote.clone());
        if remote.is_some() {
            self.stage(StageId::Fetch, Status::Running);
            let fetched = git.fetch_worktree_base_commit(cwd, base, remote).await?;
            self.stage(StageId::Fetch, Status::Done);
            if let Some(fetched) = fetched {
                let base = format!("refs/remotes/{}", fetched.remote_ref_name);
                return Ok((fetched.commit_sha, base));
            }
        } else {
            self.stage(StageId::Fetch, Status::Skipped);
        }
        if !base.starts_with(':') && !git.has_commit(cwd, as_revision(base)).await? {
            let fallback = git
                .worktree_fallback_base(cwd, remote_name.as_deref())
                .await;
            if let Ok(Some(fallback)) = fallback {
                let name = fallback.base_ref_name.clone();
                self.services.get().setups.update(&self.thread, |snapshot| {
                    snapshot.base_ref = name.try_into().ok();
                });
                return Ok((fallback.start_ref, fallback.base_ref_name));
            }
        }
        Ok((base.clone(), base.clone()))
    }

    fn progress(&self, branch: &str) -> WorktreeProgress {
        let (services, thread) = (self.services.clone(), self.thread.clone());
        let (made, branch) = (Arc::clone(&self.made), branch.to_owned());
        let reported = Mutex::new(None);
        Arc::new(move |event| {
            let setups = &services.get().setups;
            let status = |id, status, detail: Option<&str>| {
                setups.status(&thread, id, status, detail);
            };
            match event {
                WorktreeEvent::BranchCreated => {}
                WorktreeEvent::Claimed(path) => {
                    *lock(&made) = Some(MadeWorktree {
                        path: path.to_owned(),
                        branch: branch.clone(),
                    });
                }
                WorktreeEvent::Checkout { percent, .. } => {
                    setups.percent(&thread, StageId::Checkout, percent);
                }
                WorktreeEvent::SubmodulesStarted => {
                    status(StageId::Checkout, Status::Done, None);
                    status(StageId::Submodules, Status::Running, None);
                }
                WorktreeEvent::SubmodulesDisabled { by_project_file } => {
                    let place = if by_project_file {
                        "t3.json"
                    } else {
                        "settings"
                    };
                    let detail = format!("disabled in {place}");
                    status(StageId::Submodules, Status::Skipped, Some(&detail));
                }
                WorktreeEvent::SubmoduleLine(line) => {
                    if let Some(path) = submodule_path(line) {
                        setups.detail(&thread, StageId::Submodules, path);
                    } else if is_transfer_progress(line) {
                        // Git draws every percent; clients get one a second.
                        let now = services.get().env.clock.now_millis();
                        let mut reported = lock(&reported);
                        if reported.is_none_or(|last| now - last >= 1000) {
                            *reported = Some(now);
                            let words: Vec<&str> = line.split_whitespace().collect();
                            setups.detail(&thread, StageId::Submodules, &words.join(" "));
                        }
                    }
                }
                WorktreeEvent::SubmodulesFinished { ok: true, .. } => {
                    status(StageId::Submodules, Status::Done, None);
                }
                WorktreeEvent::SubmodulesFinished { ok: false, detail } => {
                    let detail = detail.unwrap_or("submodule checkout failed");
                    status(StageId::Submodules, Status::Warning, Some(detail));
                }
            }
        })
    }

    async fn check_out(&self, project: &ProjectPlace) -> Result<MadeWorktree, Cause> {
        let services = self.services.get();
        let git = services.workflow.git.with_cancel(self.cancel.asked.clone());
        let cwd = Path::new(&project.workspace_root);
        let (start_ref, base_ref_name) = self.start(&git, cwd).await.map_err(cause)?;
        let branch = self.branch(&git, cwd).await.map_err(cause)?;
        self.stage(StageId::Checkout, Status::Running);
        let request = NewWorktree {
            cwd: cwd.into(),
            ref_name: start_ref,
            new_ref_name: Some(branch.clone()),
            base_ref_name: Some(base_ref_name),
            path: None,
        };
        let settings = services.worktree_settings(&project.workspace_root).await;
        let progress = self.progress(&branch);
        let made = git.create_worktree(&request, &settings, Some(&progress));
        let made = made.await.map_err(|error| match &error {
            talia_git::Error::Git(git) if git.reason == Some(GitFailureReason::RefNotFound) => {
                cause(no_such_base(project, &self.wanted.base_ref))
            }
            _ => cause(error),
        })?;
        Ok(MadeWorktree {
            path: made.path,
            branch: made.ref_name,
        })
    }

    /// A folder with a worktree of each chosen repository, all on one branch.
    async fn check_out_task(
        &self,
        project: &ProjectPlace,
        plan: Plan,
    ) -> Result<MadeWorktree, Cause> {
        let services = self.services.get();
        let git = services.workflow.git.with_cancel(self.cancel.asked.clone());
        let project_start = if plan.project_is_repository {
            let cwd = Path::new(&project.workspace_root);
            self.start(&git, cwd).await.map_err(cause)?
        } else {
            self.stage(StageId::Fetch, Status::Skipped);
            ("HEAD".to_owned(), "HEAD".to_owned())
        };
        let branch = match &self.wanted.branch {
            Some(name) => name.clone(),
            None => {
                let hex = services.env.uuids.v4();
                let settings = services.settings.current();
                temporary_branch(&settings, self.project_id.as_str(), &hex)
            }
        };
        self.stage(StageId::Checkout, Status::Running);
        let (made, claimed) = (Arc::clone(&self.made), Arc::clone(&self.task));
        let (shared, thread) = (self.services.clone(), self.thread.clone());
        let created = services
            .create_task_folder(Creation {
                project_start,
                base_branch: Some(self.wanted.base_ref.clone()),
                start_from_origin: self.wanted.start_from_origin,
                asker: self.asker(),
                cancel: self.cancel.asked.clone(),
                progress: Some(self.progress(&branch)),
                on_claimed: Some(Arc::new(move |folder: &Folder, branch: &str| {
                    *lock(&claimed) = Some((folder.clone(), Vec::new()));
                    *lock(&made) = Some(MadeWorktree {
                        path: folder.project_path.clone(),
                        branch: branch.to_owned(),
                    });
                })),
                on_repository: Some(Arc::new(move |name: &str, done, total| {
                    let detail = format!("{name} ({done} of {total})");
                    let setups = &shared.get().setups;
                    setups.detail(&thread, StageId::Checkout, &detail);
                })),
                plan,
                branch,
            })
            .await;
        let created = match created {
            Ok(created) => created,
            Err(error) => {
                // What it had made is gone again.
                *lock(&self.made) = None;
                *lock(&self.task) = None;
                return Err(cause(error));
            }
        };
        if created.skipped.is_empty() {
            self.stage(StageId::Checkout, Status::Done);
        } else {
            let details: Vec<&str> = created
                .skipped
                .iter()
                .map(|(_, detail)| detail.trim_end_matches('.'))
                .collect();
            let without = if details.len() == 1 { "it" } else { "them" };
            let detail = format!("{}. Continued without {without}.", details.join("; "));
            let setups = &services.setups;
            setups.status(
                &self.thread,
                StageId::Checkout,
                Status::Warning,
                Some(&detail),
            );
        }
        let path = created.folder.project_path.clone();
        *lock(&self.task) = Some((created.folder, created.made_in));
        Ok(MadeWorktree {
            path,
            branch: created.branch,
        })
    }

    /// Whose request the project's commands would run for.
    fn asker(&self) -> Asker {
        Asker::Thread {
            thread: self.thread.clone(),
            asked_by: self.wanted.asked_by.clone(),
        }
    }

    /// A cancelled script goes with its terminal and what that showed.
    async fn forget_terminals(&self) {
        let terminal = lock(&self.terminal).take();
        if let (Some(terminal), Some(terminals)) = (terminal, self.services.get().terminals.get()) {
            scripts::forget(terminals.as_ref(), self.thread.as_str(), &terminal).await;
        }
    }

    async fn remove(&self, made: &MadeWorktree) -> Result<(), Cause> {
        let services = self.services.get();
        let task = lock(&self.task).clone();
        if let Some((folder, made_in)) = task {
            // Read again: a repository may have been added since it was made.
            let now = crate::tasks::store::find_containing(&services.store, &folder.root).await;
            if let Some(now) = now.map_err(cause)? {
                let asker = self.asker();
                services
                    .discard_created(&now, &made.branch, &made_in, Some(&asker))
                    .await;
            }
            return match Path::new(&made.path).exists() {
                true => Err(cause("the folder could not be removed")),
                false => Ok(()),
            };
        }
        let project = records::project(&services.store, self.project_id.as_str());
        let project = project.await.map_err(cause)?;
        let project = project.ok_or_else(|| cause("the project is gone"))?;
        let git = &services.workflow.git;
        let request = RemoveWorktree {
            cwd: project.workspace_root.into(),
            path: made.path.as_str().into(),
            force: true,
            allow_untracked: false,
        };
        git.remove_worktree(&request).await.map_err(cause)?;
        let deleted = git.delete_local_branch(&request.cwd, &made.branch, true);
        if let Err(error) = deleted.await {
            tracing::warn!(%error, "could not delete the branch of an abandoned worktree");
        }
        Ok(())
    }
}

#[async_trait]
impl WorktreeAttempt for Attempt {
    fn cancel(&self) {
        self.cancel.asked.cancel();
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.asked.is_cancelled()
    }

    async fn cancelled(&self) {
        self.cancel.asked.cancelled().await;
    }

    fn branch_renamed(&self, branch: &str) {
        if let Some(made) = lock(&self.made).as_mut() {
            made.branch = branch.to_owned();
        }
    }

    async fn create(&self) -> Result<MadeWorktree, Cause> {
        let services = self.services.get();
        let project = records::project(&services.store, self.project_id.as_str());
        let project = project.await.map_err(cause)?;
        let project = project.ok_or_else(|| cause("Project no longer exists."))?;
        let plan = services.plan_of(&project.project_id, &self.wanted).await;
        let plan = plan.map_err(cause)?;
        let several = plan.is_some();
        let made = match plan {
            Some(plan) => self.check_out_task(&project, plan).await?,
            None => self.check_out(&project).await?,
        };
        *lock(&self.made) = Some(made.clone());
        services.setups.update(&self.thread, |snapshot| {
            snapshot.worktree_path = made.path.clone().try_into().ok();
            snapshot.branch = made.branch.clone().try_into().ok();
            for stage in &mut snapshot.stages {
                if stage.id == StageId::Submodules && stage.status == Status::Pending {
                    stage.status = Status::Skipped;
                    stage.detail = Some("none".to_owned());
                }
            }
        });
        // A task folder has said how its checkouts went.
        if !several {
            self.stage(StageId::Checkout, Status::Done);
        }
        Ok(made)
    }

    async fn run_setup_script(&self) -> Result<(), Cause> {
        let made = lock(&self.made).clone();
        let made = made.ok_or_else(|| cause("there is no worktree"))?;
        self.stage(StageId::SetupScript, Status::Running);
        let lines = {
            let (services, thread) = (self.services.clone(), self.thread.clone());
            Arc::new(move |line: &str| {
                let setups = &services.get().setups;
                setups.tail(&thread, StageId::SetupScript, line);
            })
        };
        let setup = SetupOf {
            services: &self.services,
            thread: &self.thread,
            project: &self.project_id,
            worktree: &made.path,
            asked_by: self.wanted.asked_by.clone(),
            terminal: &self.terminal,
        };
        let asked = &self.cancel.asked;
        let started = asked.run_until_cancelled(setup.start(Some(lines))).await;
        let started = started.ok_or_else(|| cause("cancelled"))?;
        let Some((script, completion)) = started.map_err(cause)? else {
            self.stage(StageId::SetupScript, Status::Skipped);
            return Ok(());
        };
        let shown = scripts::terminal_id(&script).try_into().ok();
        let shown = shown.map(|terminal_id| WorktreeSetupSnapshotSetupScript {
            name: script.name.clone(),
            command: script.command.clone(),
            terminal_id,
        });
        let setups = &self.services.get().setups;
        setups.update(&self.thread, |snapshot| snapshot.setup_script = shown);
        let Some(completion) = completion else {
            return Ok(());
        };
        let (services, thread) = (self.services.clone(), self.thread.clone());
        let asked = asked.clone();
        let follow = async move {
            match asked.run_until_cancelled(completion.end()).await {
                Some(end) => (show_end(&services, &thread, end), end),
                None => {
                    completion.stop().await;
                    let end = End {
                        exit_code: None,
                        skipped: false,
                    };
                    (false, end)
                }
            }
        };
        if scripts::is_async(&script) {
            let beside = tokio::spawn(async move {
                follow.await;
            });
            *lock(&self.beside) = Some(beside);
            return Ok(());
        }
        match follow.await {
            (true, _) => Ok(()),
            (false, end) => Err(cause(format!(
                "Setup script exited with {}.",
                exit_code(end)
            ))),
        }
    }

    fn starting_agent(&self) {
        self.services.get().setups.mark_uncancellable(&self.thread);
        self.stage(StageId::Agent, Status::Running);
    }

    fn agent_started(&self) {
        self.stage(StageId::Agent, Status::Done);
    }

    async fn setup_script_ended(&self) {
        let beside = lock(&self.beside).take();
        if let Some(beside) = beside
            && let Err(error) = beside.await
        {
            tracing::error!(%error, thread = %self.thread, "a setup script was not followed to its end");
        }
    }

    async fn finish(&self, end: WorktreeEnd<'_>) {
        let (phase, error) = match end {
            WorktreeEnd::Done => (Phase::Done, None),
            WorktreeEnd::Cancelled => (Phase::Cancelled, None),
            WorktreeEnd::Failed(error) => (Phase::Failed, Some(error)),
        };
        self.services
            .get()
            .setups
            .finish(&self.thread, phase, error);
        if end == WorktreeEnd::Cancelled {
            self.forget_terminals().await;
        }
    }

    async fn discard(&self) -> bool {
        let Some(made) = lock(&self.made).clone() else {
            return false;
        };
        let task = lock(&self.task).clone();
        let removed = async {
            let services = self.services.get();
            let folder = task.as_ref().map(|(folder, _)| folder);
            // A repository being added records its checkout before the folder
            // is read and removed.
            let _one = match folder {
                Some(folder) => {
                    let project = Path::new(&folder.project_path);
                    Some(services.restores.hold(project).await)
                }
                None => None,
            };
            // A thread anywhere in a task folder can use all of it.
            let root = folder.map_or(&made.path, |folder| &folder.root);
            let users = threads_in(&services.store, root);
            let users = users.await.map_err(cause)?;
            if users.iter().any(|user| *user != self.thread.as_str()) {
                return Ok(false);
            }
            self.remove(&made).await.map(|()| true)
        };
        removed.await.unwrap_or_else(|error: Cause| {
            tracing::warn!(%error, thread = %self.thread, path = made.path, "could not remove an abandoned worktree");
            false
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_git_submodule_update() {
        let line = "  Submodule path 'it's': checked out 'abc'";
        assert_eq!(submodule_path(line), Some("it's"));
        assert_eq!(submodule_path("Cloning into '/a/b'..."), None);
        assert!(is_transfer_progress(
            "Receiving objects:  42% (42/100), 1.00 MiB"
        ));
        assert!(!is_transfer_progress("Submodule 'a' registered"));
    }
}
