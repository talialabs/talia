//! The folders the server manages itself (`project/ManagedProjectFolders.ts`):
//! those of threads without a project, under `<base>/scratch`, and those of new
//! projects, under `<base>/projects`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{ClientSession, ConfigPart, Need, ServerOptions, Want};
use talia_contracts::TrimmedNonEmptyString;
use talia_contracts_rpc::{ProjectMutationProjectCreate, ProjectMutationProjectUpdate};
use talia_git::{Done, GitDriver, GitSettings, Invoke};
use talia_kernel::{Cause, Env, ScratchFolders};
use talia_model::{ProjectId, ThreadId};

use crate::error::{Defect, ProjectError};
use crate::names;
use crate::paths;
use crate::rows::{self, ProjectRow};
use crate::service::Projects;

const NAMED_FOLDER_ATTEMPTS: u32 = 100;

/// The environment git runs with when it is not the server's own.
pub struct GitEnvironment(pub BTreeMap<OsString, OsString>);

/// Why a call failed, as `ws.ts` answers it
/// (`OrchestrationDispatchCommandError`): the message and the error behind it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Refused(Defect);

impl Refused {
    pub fn new(name: &str, message: impl Into<String>) -> Self {
        Self(Defect::new(name, message))
    }

    pub fn because(self, cause: Defect) -> Self {
        Self(self.0.because(cause))
    }

    pub fn message(&self) -> &str {
        self.0.message()
    }

    /// The error itself, as the cause of another.
    pub fn defect(self) -> Defect {
        self.0
    }

    pub fn into_wire(self) -> Value {
        let message = self.0.message().to_owned();
        json!({
            "_tag": "OrchestrationDispatchCommandError",
            "message": message,
            "cause": self.0.into_value(),
        })
    }
}

/// Why No project is off: the repository the T3 home is inside, if that was
/// found.
fn unavailable(base_dir: &str, repository: Option<&str>) -> Refused {
    let message = match repository {
        None => "Threads without a project are not available on this environment.".to_owned(),
        Some(root) => format!(
            "Threads without a project are off because the T3 home {base_dir} is inside the Git \
             repository {root}. If that repository was created by mistake, move {root}/.git out \
             of the way; otherwise point T3CODE_HOME (or --base-dir) at a folder outside it. Then \
             restart T3 Code."
        ),
    };
    Refused::new("ScratchUnavailableError", message)
}

fn scratch_folder(cause: &std::io::Error) -> Refused {
    Refused::new(
        "ScratchFolderError",
        "Failed to create the folder for threads without a project.",
    )
    .because(Defect::of(cause))
}

fn scratch_project(cause: Defect) -> Refused {
    Refused::new(
        "ScratchProjectError",
        "Failed to create the project for threads without a project.",
    )
    .because(cause)
}

fn named_folder(cause: Defect) -> Refused {
    Refused::new(
        "NamedProjectFolderError",
        "Failed to create the project folder.",
    )
    .because(cause)
}

fn named_create(cause: Defect) -> Refused {
    Refused::new("NamedProjectCreateError", "Failed to create the project.").because(cause)
}

/// A git command that could not run, or failed without being allowed to.
fn git_failure(operation: &str, cwd: &Path, error: &talia_git::Error) -> Refused {
    let missing = matches!(error, talia_git::Error::Spawn { source, .. }
        if source.kind() == ErrorKind::NotFound);
    let failed = |detail: &str| {
        let cwd = cwd.display();
        let message = format!("Git command failed in {operation} ({cwd}): {detail}");
        Defect::new("GitCommandError", message)
    };
    if !missing {
        return named_folder(failed(&error.to_string()));
    }
    let spawn = Defect::new("PlatformError", "NotFound: ChildProcess.spawn");
    Refused::new(
        "NamedProjectFolderError",
        "Git isn't installed on this machine. Install Git to create a project.",
    )
    .because(failed("failed to spawn").because(spawn))
}

fn made<T>(value: Result<T, impl std::error::Error>) -> Result<T, Refused> {
    value.map_err(|error| named_folder(Defect::of(&error)))
}

fn text(value: String) -> Result<TrimmedNonEmptyString, Defect> {
    TrimmedNonEmptyString::new(value).map_err(|error| Defect::of(&error))
}

fn decoded<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Defect> {
    serde_json::from_value(value).map_err(|error| Defect::of(&error))
}

/// Makes the folder, or says it is taken. Creating it claims the name, so that
/// two callers never share one.
async fn claim(folder: &str) -> std::io::Result<bool> {
    match tokio::fs::create_dir(folder).await {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) async fn real_path(path: &str) -> String {
    tokio::fs::canonicalize(path)
        .await
        .ok()
        .and_then(|real| real.into_os_string().into_string().ok())
        .unwrap_or_else(|| path.to_owned())
}

/// What `createNew` made.
#[derive(Clone, Debug)]
pub(crate) struct Named {
    pub project_id: ProjectId,
    pub workspace_root: String,
    /// Why the folder has no first commit.
    pub commit_error: Option<String>,
}

/// What the Git check said of the T3 home: the folder No project threads go in,
/// or the repository around the home.
type Probe = Result<String, String>;

pub(crate) struct Managed {
    projects: Arc<Projects>,
    options: Need<ServerOptions>,
    env: Need<Env>,
    environment: Want<GitEnvironment>,
    git: OnceLock<GitDriver>,
    /// The answer of the check, once it gave one.
    probe: tokio::sync::Mutex<Option<Probe>>,
    /// The root the config names, as last found.
    shown: Mutex<Option<String>>,
}

impl Managed {
    pub fn new(
        projects: Arc<Projects>,
        options: Need<ServerOptions>,
        env: Need<Env>,
        environment: Want<GitEnvironment>,
    ) -> Arc<Self> {
        Arc::new(Self {
            projects,
            options,
            env,
            environment,
            git: OnceLock::new(),
            probe: tokio::sync::Mutex::new(None),
            shown: Mutex::new(None),
        })
    }

    pub fn projects(&self) -> &Arc<Projects> {
        &self.projects
    }

    pub fn uuid(&self) -> String {
        self.env.get().uuids.v4()
    }

    fn base_dir(&self) -> String {
        self.options.get().base_dir.to_string_lossy().into_owned()
    }

    fn named_root(&self) -> String {
        paths::resolve(&self.base_dir(), "projects")
    }

    fn git(&self) -> &GitDriver {
        self.git.get_or_init(|| {
            let environment = match self.environment.get() {
                Some(given) => given.0.clone().into_iter().collect(),
                None => std::env::vars_os().collect(),
            };
            let mut settings = GitSettings::new(environment);
            settings.ceiling = Some(self.options.get().base_dir.clone());
            let env = self.env.get();
            GitDriver::new(settings, Arc::clone(&env.uuids))
        })
    }

    /// Scratch inside a checkout would share its Git status and checkpoints, so
    /// the T3 home has to be outside every work tree. A check that failed is no
    /// answer and is made again the next time.
    async fn probe(&self) -> Result<String, Refused> {
        let base = self.base_dir();
        let mut cached = self.probe.lock().await;
        let answer = match cached.as_ref() {
            Some(answer) => answer.clone(),
            None => {
                let found = self.git().detect_repository(Path::new(&base)).await;
                let answer = match found {
                    Ok(Some(repository)) => {
                        Err(repository.root_path.to_string_lossy().into_owned())
                    }
                    Ok(None) => Ok(paths::resolve(&base, "scratch")),
                    Err(talia_git::Error::Spawn { source, .. })
                        if source.kind() == ErrorKind::NotFound =>
                    {
                        Ok(paths::resolve(&base, "scratch"))
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not check the T3 home for a repository");
                        return Err(unavailable(&base, None));
                    }
                };
                if let Err(repository) = &answer {
                    tracing::warn!("{}", unavailable(&base, Some(repository)).message());
                }
                cached.insert(answer).clone()
            }
        };
        answer.map_err(|repository| unavailable(&base, Some(&repository)))
    }

    /// A linked scratch folder lets the No project live at the link or at its
    /// target.
    async fn project_root(&self, root: String) -> String {
        let target = real_path(&root).await;
        if target == root {
            return root;
        }
        match self.projects.active_by_root(&target).await {
            Ok(Some(_)) => target,
            _ => root,
        }
    }

    /// Where No project threads work, if this T3 home allows them.
    pub async fn scratch_root(&self) -> Option<String> {
        let root = match self.probe().await {
            Ok(root) => Some(self.project_root(root).await),
            Err(_) => None,
        };
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.clone_from(&root);
        root
    }

    /// The project of a row that was not deleted (`getById`).
    pub async fn project(&self, project_id: &str) -> Result<Option<ProjectRow>, ProjectError> {
        let row = self.projects.row(project_id).await?;
        Ok(row.filter(|row| row.deleted_at.is_none()))
    }

    async fn is_scratch_root(&self, project_id: &str, root: &str) -> bool {
        matches!(self.project(project_id).await, Ok(Some(project))
            if paths::resolve("/", &project.workspace_root) == paths::resolve("/", root))
    }

    pub async fn is_scratch(&self, project_id: &str) -> bool {
        match self.scratch_root().await {
            Some(root) => self.is_scratch_root(project_id, &root).await,
            None => false,
        }
    }

    /// The No project project, made the first time (`ensureScratchProject`).
    pub async fn ensure_scratch(&self) -> Result<ProjectId, Refused> {
        let probed = self.probe().await?;
        tokio::fs::create_dir_all(&probed)
            .await
            .map_err(|error| scratch_folder(&error))?;
        let workspace_root = self.project_root(probed).await;
        let id = self.uuid();
        let input: ProjectMutationProjectCreate = decoded(json!({
            "type": "project.create",
            "commandId": format!("scratch-project:{id}"),
            "projectId": id,
            "title": "No project",
            "workspaceRoot": workspace_root,
        }))
        .map_err(scratch_project)?;
        let (project_id, created) = match self.projects.bootstrap(&input).await {
            Ok(done) => (done.project.project_id, done.created),
            // Bootstrap reads before it locks; a racing create names the winner.
            Err(ProjectError::Conflict {
                conflicting_project_id,
                ..
            }) => (conflicting_project_id, false),
            Err(error) => return Err(scratch_project(error.defect())),
        };
        // Set once, so that the user's own choice of an icon stays.
        if created {
            let update: ProjectMutationProjectUpdate = decoded(json!({
                "type": "project.update",
                "commandId": format!("scratch-project-icon:{id}"),
                "projectId": project_id,
                "projectIcon": {
                    "kind": "lucide",
                    "name": "message-square-dashed",
                    "color": "gray",
                },
            }))
            .map_err(scratch_project)?;
            self.projects
                .update(&update)
                .await
                .map_err(|error| scratch_project(error.defect()))?;
        }
        self.scratch_root().await;
        ProjectId::new(project_id).map_err(|error| scratch_project(Defect::of(&error)))
    }

    /// A folder of its own for a thread of the No project project, named after
    /// the day, the first words of `text` and the thread.
    pub async fn folder_of_thread(
        &self,
        project_id: &str,
        thread_id: &str,
        text: &str,
    ) -> Result<Option<String>, Refused> {
        let Some(root) = self.scratch_root().await else {
            return Ok(None);
        };
        if !self.is_scratch_root(project_id, &root).await {
            return Ok(None);
        }
        let now = self.env.get().now().to_string();
        let date = now.get(..10).unwrap_or(&now).to_owned();
        let words = names::folder_words(text);
        let id: String = thread_id
            .to_lowercase()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        let folder = |id_part: &str| {
            let parts = [date.as_str(), words.as_str(), id_part];
            let name: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
            paths::resolve(&root, &name.join("-"))
        };
        tokio::fs::create_dir_all(&root)
            .await
            .map_err(|error| scratch_folder(&error))?;
        let full = folder(&id);
        let mut candidates = [folder(&id[id.len().saturating_sub(8)..]), full.clone()].into_iter();
        loop {
            let candidate = candidates.next().unwrap_or_else(|| {
                let uuid = self.uuid();
                format!("{full}-{}", uuid.get(..8).unwrap_or(&uuid))
            });
            if claim(&candidate)
                .await
                .map_err(|error| scratch_folder(&error))?
            {
                return Ok(Some(candidate));
            }
        }
    }

    async fn run_git(&self, invoke: Invoke<'_>) -> Result<Done, Refused> {
        let (operation, cwd) = (invoke.operation, invoke.cwd);
        self.git()
            .run(invoke)
            .await
            .map_err(|error| git_failure(operation, cwd, &error))
    }

    /// Makes a repository with a README, an icon and a first commit in `folder`,
    /// and says why there is no commit when git refused it.
    async fn scaffold(&self, folder: &str, name: &str) -> Result<Option<String>, Refused> {
        let cwd = Path::new(folder);
        let config = Invoke::new(
            "GitVcsDriver.readConfigValue",
            cwd,
            ["config", "--get", "init.defaultBranch"],
        )
        .allow_failure();
        let configured = self.git().run(config).await;
        let branch = configured
            .ok()
            .map(|done| done.stdout.trim_ascii().to_owned())
            .filter(|branch| !branch.is_empty())
            .unwrap_or_else(|| "main".to_owned());
        let init = Invoke::new(
            "ManagedProjectFolders.init",
            cwd,
            ["init".to_owned(), format!("--initial-branch={branch}")],
        )
        .timeout(Duration::from_secs(10));
        self.run_git(init).await?;
        made(tokio::fs::write(cwd.join("README.md"), names::readme(name)).await)?;
        made(tokio::fs::create_dir(cwd.join("assets")).await)?;
        made(tokio::fs::write(cwd.join("assets/icon.svg"), names::icon_svg(name)).await)?;
        // Named files, so that global ignore rules cannot drop them; and
        // `core.safecrlf=true` must not refuse their line ends.
        let add = Invoke::new(
            "ManagedProjectFolders.add",
            cwd,
            [
                "-c",
                "core.safecrlf=false",
                "add",
                "--force",
                "--",
                "README.md",
                "assets/icon.svg",
            ],
        )
        .timeout(Duration::from_secs(10));
        self.run_git(add).await?;
        let commit = Invoke::new(
            "ManagedProjectFolders.commit",
            cwd,
            ["commit", "--message", "Initial commit"],
        )
        .allow_failure()
        .timeout(Duration::from_secs(30));
        Ok(match self.git().run(commit).await {
            Ok(done) if done.exit_code == 0 => None,
            Ok(done) => Some(names::commit_failure(&done.stderr)),
            Err(error) => Some(error.to_string()),
        })
    }

    async fn claim_named(&self, name: &str) -> Result<String, Refused> {
        let root = self.named_root();
        made(tokio::fs::create_dir_all(&root).await)?;
        let folder = names::project_folder(name);
        for attempt in 1..=NAMED_FOLDER_ATTEMPTS {
            let candidate = match attempt {
                1 => paths::resolve(&root, &folder),
                _ => paths::resolve(&root, &format!("{folder}-{attempt}")),
            };
            if made(claim(&candidate).await)? {
                return Ok(candidate);
            }
        }
        Err(named_folder(Defect::text(format!(
            "Every folder name for \"{folder}\" is taken."
        ))))
    }

    /// A new project in a new folder of its own (`createNamedProject`).
    pub async fn create_named(&self, name: &str) -> Result<Named, Refused> {
        let folder = self.claim_named(name).await?;
        let remove = || async {
            if let Err(error) = tokio::fs::remove_dir_all(&folder).await {
                tracing::debug!(%error, "could not remove {folder}");
            }
        };
        let commit_error = match self.scaffold(&folder, name).await {
            Ok(commit_error) => commit_error,
            Err(error) => {
                remove().await;
                return Err(error);
            }
        };
        let id = self.uuid();
        let input = decoded::<ProjectMutationProjectCreate>(json!({
            "type": "project.create",
            "commandId": format!("named-project:{id}"),
            "projectId": id,
            "title": text(name.to_owned()).map_err(named_create)?,
            "workspaceRoot": folder,
        }))
        .map_err(named_create)?;
        match self.projects.create(&input).await {
            Ok(project) => Ok(Named {
                project_id: ProjectId::new(project.project_id)
                    .map_err(|error| named_create(Defect::of(&error)))?,
                workspace_root: folder,
                commit_error,
            }),
            Err(error) => {
                // The folder goes unless some project, a deleted one too, has
                // it.
                if !matches!(error, ProjectError::Conflict { .. }) {
                    let root = folder.clone();
                    let owned = self
                        .projects
                        .store()
                        .read(move |conn| rows::any_by_workspace_root(conn, &root))
                        .await;
                    if matches!(owned, Ok(false)) {
                        remove().await;
                    }
                }
                Err(named_create(error.defect()))
            }
        }
    }
}

#[async_trait]
impl ScratchFolders for Managed {
    async fn is_scratch_project(&self, project_id: &ProjectId) -> bool {
        self.is_scratch(project_id.as_str()).await
    }

    async fn ensure_scratch(&self) -> Result<ProjectId, Cause> {
        let made = Managed::ensure_scratch(self).await;
        made.map_err(|refused| talia_kernel::cause(refused.message().to_owned()))
    }

    async fn folder_for_thread(
        &self,
        project_id: &ProjectId,
        thread_id: &ThreadId,
        text: &str,
    ) -> Result<Option<String>, Cause> {
        self.folder_of_thread(project_id.as_str(), thread_id.as_str(), text)
            .await
            .map_err(|refused| talia_kernel::cause(refused.message().to_owned()))
    }
}

/// `scratchWorkspaceRoot` and `newProjectsRoot` of the server config.
pub(crate) struct ManagedConfig(pub Arc<Managed>);

impl ConfigPart for ManagedConfig {
    fn current(&self, _: &ClientSession, _: &Value) -> serde_json::Map<String, Value> {
        let mut config = serde_json::Map::new();
        let shown = self.0.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(root) = shown.as_ref() {
            config.insert("scratchWorkspaceRoot".to_owned(), root.clone().into());
        }
        config.insert("newProjectsRoot".to_owned(), self.0.named_root().into());
        config
    }
}
