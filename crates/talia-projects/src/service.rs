//! `ProjectService` (`project/ProjectService.ts`): create, update and delete a
//! project, each committed once per command id.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::sync::{Arc, Weak};

use talia_app::{Need, ServerOptions, Want};
use talia_contracts::{
    CommandId, OrchestrationProjectShell, ProjectId, ProjectTrackedFolder, TrimmedNonEmptyString,
    lit,
};
use talia_contracts_rpc::{
    Project, ProjectAddedFoldersItem, ProjectMutationProjectCreate, ProjectMutationProjectDelete,
    ProjectMutationProjectUpdate,
};
use talia_kernel::{
    Cause, Dispatcher, Env, ForgeLogins, KeyedLocks, PendingUploads, ProjectSettings,
    ProjectSettingsChange,
};
use talia_prims::DateTimeUtc;
use talia_prims::meter;
use talia_store::{Store, rusqlite};
use tokio::sync::{Mutex, watch};

use crate::discovery::FolderSyncs;
use crate::error::{Defect, Operation, ProjectError};
use crate::identity::Identities;
use crate::log::{self, NewEvent, NewReceipt, Receipt};
use crate::plan::{self, Command, PlanError, Planned, Rejection, State};
use crate::rows::{self, ProjectRow, RowError};
use crate::{folders, history, paths, pictures};

/// The folders relative paths and `~` are read against.
#[derive(Clone, Debug)]
pub struct Folders {
    pub cwd: String,
    pub home: String,
}

impl Folders {
    pub(crate) fn of(options: &ServerOptions, home: &str) -> Self {
        Self {
            cwd: options.cwd.to_string_lossy().into_owned(),
            home: home.to_owned(),
        }
    }
}

/// What `bootstrap` did.
#[derive(Clone, Debug)]
pub struct Bootstrapped {
    pub project: ProjectRow,
    pub created: bool,
}

/// What a command is decided from and writes.
#[derive(Debug, thiserror::Error)]
enum WriteError {
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error(transparent)]
    Json(#[from] talia_json::Error),
    #[error(transparent)]
    Encode(#[from] serde_json::Error),
    /// Upstream's defect text.
    #[error("Command {0} was already used by a thread command.")]
    UsedByThread(String),
    #[error("the receipt of command {0} went missing")]
    ReceiptGone(String),
}

fn flag(value: Option<Option<bool>>) -> bool {
    value.flatten() == Some(true)
}

fn text(value: Option<Option<TrimmedNonEmptyString>>) -> Option<String> {
    value.flatten().map(|text| text.as_str().to_owned())
}

fn added(items: &[ProjectAddedFoldersItem]) -> Vec<ProjectTrackedFolder> {
    items
        .iter()
        .map(|item| ProjectTrackedFolder {
            path: item.path.clone(),
            name: item.name.clone(),
            discovered: None,
        })
        .collect()
}

pub struct Projects {
    pub(crate) store: Need<Store>,
    env: Need<Env>,
    folders: Need<ServerOptions>,
    home: String,
    pub(crate) settings: Want<dyn ProjectSettings>,
    pub(crate) dispatcher: Want<dyn Dispatcher>,
    pub(crate) uploads: Want<dyn PendingUploads>,
    pub(crate) pictures: pictures::Lock,
    /// Upstream also locks the folder a command names: a project's commands are
    /// decided and committed one at a time here, and so are all of them that
    /// name a folder.
    pub(crate) project_locks: KeyedLocks<String>,
    root_locks: KeyedLocks<String>,
    /// One command id sent for two projects must not write the settings twice.
    before_commit: Mutex<()>,
    /// The sequence of the last committed project event.
    pub(crate) committed: watch::Sender<i64>,
    /// The repository each project folder belongs to.
    pub(crate) identities: Arc<Identities>,
    /// What the server was started with.
    variables: Arc<BTreeMap<OsString, OsString>>,
    /// The looks into project folders for repositories.
    pub(crate) folder_syncs: FolderSyncs,
    /// For what goes on after a call.
    pub(crate) this: Weak<Projects>,
}

impl Projects {
    /// Where `~` points.
    pub(crate) fn home(&self) -> &str {
        &self.home
    }
}

pub struct Parts {
    pub store: Need<Store>,
    pub env: Need<Env>,
    pub options: Need<ServerOptions>,
    /// Where `~` points.
    pub home: String,
    /// What git and ssh run with.
    pub processes: BTreeMap<OsString, OsString>,
    pub settings: Want<dyn ProjectSettings>,
    pub dispatcher: Want<dyn Dispatcher>,
    pub forges: Want<dyn ForgeLogins>,
    pub uploads: Want<dyn PendingUploads>,
}

/// The server's clock, once the server has one.
fn now(env: Need<Env>) -> Box<dyn Fn() -> i64 + Send + Sync> {
    Box::new(move || env.get().clock.now_millis())
}

impl Projects {
    pub fn new(parts: Parts) -> Arc<Self> {
        Arc::new_cyclic(|this| Self {
            folder_syncs: FolderSyncs::default(),
            this: this.clone(),
            variables: Arc::new(parts.processes.clone()),
            identities: Identities::new(now(parts.env.clone()), parts.processes, parts.forges),
            store: parts.store,
            env: parts.env,
            folders: parts.options,
            home: parts.home,
            settings: parts.settings,
            dispatcher: parts.dispatcher,
            uploads: parts.uploads,
            pictures: pictures::Lock::default(),
            project_locks: KeyedLocks::default(),
            root_locks: KeyedLocks::default(),
            before_commit: Mutex::new(()),
            committed: watch::Sender::new(0),
        })
    }

    pub(crate) fn store(&self) -> &Store {
        self.store.get()
    }

    pub(crate) fn env(&self) -> &Env {
        self.env.get()
    }

    /// Where the user's earlier sessions are looked for, and the time.
    pub(crate) fn places(&self) -> (history::Places, String) {
        let now = self.env.get().clock.now_millis();
        let places = history::Places {
            home: self.home.clone(),
            base_dir: self.folders.get().base_dir.clone(),
            env: Arc::clone(&self.variables),
        };
        let now = DateTimeUtc::from_millis(now).map_or_else(String::new, DateTimeUtc::format_iso);
        (places, now)
    }

    pub(crate) fn now_millis(&self) -> i64 {
        self.env.get().clock.now_millis()
    }

    pub(crate) fn state_dir(&self) -> &std::path::Path {
        &self.folders.get().state_dir
    }

    fn dirs(&self) -> Folders {
        Folders::of(self.folders.get(), &self.home)
    }

    /// The row of a project, a deleted one included.
    pub async fn row(&self, project_id: &str) -> Result<Option<ProjectRow>, ProjectError> {
        let id = project_id.to_owned();
        self.store()
            .read(move |conn| rows::get(conn, &id))
            .await
            .map_err(|error| ProjectError::operation(Operation::ReadProject, project_id, error))
    }

    pub(crate) async fn active_by_root(
        &self,
        root: &str,
    ) -> Result<Option<ProjectRow>, talia_store::Error> {
        let root = root.to_owned();
        self.store()
            .read(move |conn| rows::active_by_workspace_root(conn, &root))
            .await
    }

    /// Every project that was not deleted, oldest first (`snapshot`).
    pub async fn active(&self) -> Result<Vec<Project>, ProjectError> {
        let rows = self.store().read(rows::active).await;
        rows.map_err(ProjectError::unlisted)?
            .iter()
            .inspect(|row| self.sync_folders_later(row))
            .map(|row| self.hydrated(row).map_err(ProjectError::unreadable))
            .collect()
    }

    /// A page of [`active`](Self::active). Whoever asks finds projects by their
    /// repository, so one that is not known yet is waited for.
    pub(crate) async fn page_of(
        &self,
        cursor: usize,
        limit: usize,
    ) -> Result<(Vec<Project>, Option<usize>), ProjectError> {
        let rows = self.store().read(rows::active).await;
        let rows = rows.map_err(ProjectError::unlisted)?;
        let end = cursor.saturating_add(limit);
        let mut projects = Vec::new();
        for row in rows.iter().skip(cursor).take(limit) {
            self.sync_folders_later(row);
            let mut project = self.hydrated(row).map_err(ProjectError::unreadable)?;
            if project.repository_identity == Some(None) {
                let known = self.identities.read(&row.workspace_root).await;
                project.repository_identity = Some(known);
            }
            projects.push(project);
        }
        Ok((projects, (end < rows.len()).then_some(end)))
    }

    /// A row as clients see it, with what is known of its repository
    /// (`hydrate`).
    pub(crate) fn hydrated(&self, row: &ProjectRow) -> Result<Project, RowError> {
        let mut project = row.to_project()?;
        let known = match row.deleted_at {
            None => self.identities.available(&row.workspace_root),
            Some(_) => self.identities.peek(&row.workspace_root),
        };
        project.repository_identity = Some(known.identity);
        Ok(project)
    }

    /// Puts what is known of its repository on a sidebar project; whether it
    /// was looked up.
    pub(crate) fn identify(&self, project: &mut OrchestrationProjectShell) -> bool {
        let known = self.identities.available(project.workspace_root.as_str());
        project.repository_identity = Some(known.identity);
        known.resolved
    }

    /// Every project the sidebar lists, oldest first (`listShells`).
    pub async fn shells(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        Ok(self.resolved_shells().await?.0)
    }

    /// The same, with the folders whose repository has been looked up.
    pub(crate) async fn resolved_shells(
        &self,
    ) -> Result<(Vec<OrchestrationProjectShell>, Vec<String>), Cause> {
        let rows = self.store().read(rows::active).await;
        let rows = rows.map_err(talia_kernel::cause)?;
        for row in &rows {
            self.identities.refresh_outdated(&row.workspace_root).await;
        }
        let mut resolved = Vec::new();
        let shells = rows
            .iter()
            .map(|row| {
                self.sync_folders_later(row);
                let mut shell = row.to_shell().map_err(talia_kernel::cause)?;
                if self.identify(&mut shell) {
                    resolved.push(row.workspace_root.clone());
                }
                Ok(shell)
            })
            .collect::<Result<_, Cause>>()?;
        Ok((shells, resolved))
    }

    /// `normalizeWorkspaceRoot` of a path as a client gave it.
    async fn normalize_root(
        &self,
        project_id: Option<&str>,
        input: &str,
        create_if_missing: bool,
    ) -> Result<String, ProjectError> {
        let dirs = self.dirs();
        let input = input.trim().to_owned();
        let found = tokio::task::spawn_blocking(move || {
            paths::normalize_workspace_root(&input, &dirs.cwd, &dirs.home, create_if_missing)
        })
        .await
        .unwrap_or_else(|error| Err(Defect::of(&error)));
        found.map_err(|cause| ProjectError::Operation {
            operation: Operation::NormalizeWorkspace,
            project_id: project_id.map(str::to_owned),
            cause,
        })
    }

    async fn reject_worktree_container(
        &self,
        project_id: &str,
        root: &str,
    ) -> Result<(), ProjectError> {
        if !paths::is_worktree_container(root).await {
            return Ok(());
        }
        Err(ProjectError::Invalid {
            project_id: project_id.to_owned(),
            detail: format!(
                "{root} holds a repository's worktrees but is not a checkout itself. Add one of \
                 its worktrees as the project instead."
            ),
        })
    }

    async fn tracked_folders(
        &self,
        project_id: &str,
        root: String,
        listed: Vec<ProjectTrackedFolder>,
        known: Vec<ProjectTrackedFolder>,
        found: Vec<ProjectTrackedFolder>,
    ) -> Result<Vec<ProjectTrackedFolder>, ProjectError> {
        tokio::task::spawn_blocking(move || folders::normalize(&root, &listed, &known, &found))
            .await
            .unwrap_or_else(|error| Err(error.to_string()))
            .map_err(|detail| ProjectError::Invalid {
                project_id: project_id.to_owned(),
                detail,
            })
    }

    pub async fn create(
        &self,
        input: &ProjectMutationProjectCreate,
    ) -> Result<ProjectRow, ProjectError> {
        let id = input.project_id.as_str();
        let root = self
            .normalize_root(
                Some(id),
                &input.workspace_root,
                flag(input.create_workspace_root_if_missing),
            )
            .await?;
        self.reject_worktree_container(id, &root).await?;
        let listed = input.tracked_folders.clone().flatten().unwrap_or_default();
        let tracked = self
            .tracked_folders(id, root.clone(), added(&listed), Vec::new(), Vec::new())
            .await?;
        let selection = input.default_model_selection.clone();
        let scripts = input.scripts.clone().flatten();
        let change = ProjectSettingsChange {
            scripts: scripts.clone(),
            default_model_selection: selection.clone(),
            ..ProjectSettingsChange::default()
        };
        let command = Command::Create(Box::new(plan::Create {
            title: input.title.as_str().to_owned(),
            workspace_root: root,
            default_model_selection: selection.flatten(),
            scripts: scripts.unwrap_or_default(),
            tracked_folders: tracked,
        }));
        let _project = self.project_locks.lock(id.to_owned()).await;
        self.commit(&input.command_id, id, command, Some(change))
            .await?;
        let row = self.committed_row(id).await?;
        self.identities.invalidate(&[&row.workspace_root]);
        self.sync_folders_later(&row);
        Ok(row)
    }

    pub async fn update(
        &self,
        input: &ProjectMutationProjectUpdate,
    ) -> Result<ProjectRow, ProjectError> {
        let row = self.change(input).await?;
        if input.favicon_path.is_some() {
            self.drop_unused_pictures().await;
        }
        Ok(row)
    }

    pub(crate) async fn change(
        &self,
        input: &ProjectMutationProjectUpdate,
    ) -> Result<ProjectRow, ProjectError> {
        let id = input.project_id.as_str();
        let existing = self.row(id).await?.filter(|row| row.deleted_at.is_none());
        let Some(existing) = existing else {
            return Err(ProjectError::NotFound {
                project_id: id.to_owned(),
            });
        };
        let previous = existing.workspace_root;
        let root = match text(input.workspace_root.clone()) {
            None => previous.clone(),
            Some(root) => self.normalize_root(Some(id), &root, false).await?,
        };
        if root != previous {
            self.reject_worktree_container(id, &root).await?;
        }
        let selection = input.default_model_selection.clone();
        let env_mode = input.default_thread_env_mode;
        let auto_pull = input.auto_pull.flatten();
        let scripts = input.scripts.clone().flatten();
        let change = ProjectSettingsChange {
            scripts: scripts.clone(),
            default_model_selection: selection.clone(),
            default_thread_env_mode: env_mode,
            auto_pull,
        };
        let mut update = plan::Update {
            title: text(input.title.clone()),
            workspace_root: (root != previous).then_some(root),
            default_model_selection: selection,
            default_thread_env_mode: env_mode,
            auto_pull,
            favicon_path: input
                .favicon_path
                .clone()
                .map(|path| path.map(|path| path.as_str().to_owned())),
            project_icon: input.project_icon.clone(),
            scripts,
            tracked_folders: None,
            pinned: input.pinned.flatten(),
            archived: input.archived.flatten(),
        };
        let _project = self.project_locks.lock(id.to_owned()).await;
        // Against the row under the lock: an update that ran meanwhile may have
        // moved the project's folder or changed what it tracks.
        update.tracked_folders = self.updated_folders(input, &update).await?;
        let moved = update.workspace_root.is_some() || update.favicon_path.is_some();
        self.commit(
            &input.command_id,
            id,
            Command::Update(Box::new(update)),
            Some(change),
        )
        .await?;
        let row = self.committed_row(id).await?;
        if moved {
            self.identities
                .invalidate(&[&previous, &row.workspace_root]);
        }
        self.sync_folders_later(&row);
        Ok(row)
    }

    /// The list an update stores, `None` when it leaves the folders alone.
    async fn updated_folders(
        &self,
        input: &ProjectMutationProjectUpdate,
        update: &plan::Update,
    ) -> Result<Option<Vec<ProjectTrackedFolder>>, ProjectError> {
        let id = input.project_id.as_str();
        let Some(current) = self.row(id).await?.filter(|row| row.deleted_at.is_none()) else {
            return Ok(None);
        };
        let root = update
            .workspace_root
            .clone()
            .unwrap_or_else(|| current.workspace_root.clone());
        let replaced = input.tracked_folders.clone().flatten();
        let untracked: Vec<String> = input
            .untrack_folders
            .iter()
            .flatten()
            .flatten()
            .map(|path| folders::absolute(path))
            .collect();
        let tracking = added(&input.track_folders.clone().flatten().unwrap_or_default());
        let moved = root != current.workspace_root;
        if replaced.is_none() && untracked.is_empty() && tracking.is_empty() && !moved {
            return Ok(None);
        }
        let listed = replaced
            .as_deref()
            .map_or_else(|| current.tracked_folders.clone(), added);
        let mut kept: Vec<_> = listed
            .into_iter()
            .filter(|folder| {
                folder.discovered != Some(Some(true))
                    && !untracked.contains(&folders::absolute(&folder.path))
            })
            .collect();
        let new: Vec<_> = tracking
            .into_iter()
            .filter(|folder| {
                !kept
                    .iter()
                    .any(|entry| folders::absolute(&entry.path) == folders::absolute(&folder.path))
            })
            .collect();
        kept.extend(new);
        // What was found inside the old folder is not inside the new one.
        let found = if moved {
            Vec::new()
        } else {
            current.tracked_folders.clone()
        };
        let folders = self
            .tracked_folders(id, root, kept, current.tracked_folders, found)
            .await?;
        Ok(Some(folders))
    }

    pub async fn delete(
        &self,
        input: &ProjectMutationProjectDelete,
    ) -> Result<ProjectRow, ProjectError> {
        let id = input.project_id.as_str();
        // Deleted rows too: a retry replays its receipt, another command is told
        // the project is not there.
        let Some(existing) = self.row(id).await? else {
            return Err(ProjectError::NotFound {
                project_id: id.to_owned(),
            });
        };
        let first = existing.deleted_at.is_none();
        if first {
            self.delete_threads(input).await?;
        }
        {
            let _project = self.project_locks.lock(id.to_owned()).await;
            self.commit(&input.command_id, id, Command::Delete, None)
                .await?;
        }
        if first {
            self.clear_settings(&input.project_id).await;
            self.drop_unused_pictures().await;
        }
        self.identities.invalidate(&[&existing.workspace_root]);
        self.committed_row(id).await
    }

    /// Releases what the settings of a deleted project kept alive. Best effort.
    pub(crate) async fn clear_settings(&self, project_id: &ProjectId) {
        let Some(settings) = self.settings.get() else {
            return;
        };
        if let Err(error) = settings.clear(project_id).await {
            tracing::warn!(
                %error,
                "Failed to clear settings overrides for deleted project {project_id}."
            );
        }
    }

    async fn committed_row(&self, project_id: &str) -> Result<ProjectRow, ProjectError> {
        self.row(project_id)
            .await?
            .ok_or_else(|| ProjectError::Operation {
                operation: Operation::ReadProject,
                project_id: Some(project_id.to_owned()),
                cause: Defect::text("The accepted project command did not produce a project row."),
            })
    }

    /// The project of the folder, created when it has none.
    pub async fn bootstrap(
        &self,
        input: &ProjectMutationProjectCreate,
    ) -> Result<Bootstrapped, ProjectError> {
        let root = self
            .normalize_root(None, &input.workspace_root, false)
            .await?;
        let existing =
            self.active_by_root(&root)
                .await
                .map_err(|error| ProjectError::Operation {
                    operation: Operation::ListProjects,
                    project_id: None,
                    cause: Defect::of(&error),
                })?;
        if let Some(project) = existing {
            return Ok(Bootstrapped {
                project,
                created: false,
            });
        }
        Ok(Bootstrapped {
            project: self.create(input).await?,
            created: true,
        })
    }

    /// `autoBootstrapProjectFromCwd`: the project of the folder the server was
    /// started in. `None` when the project rules refuse that folder.
    pub async fn bootstrap_cwd(&self) -> Result<Option<Bootstrapped>, ProjectError> {
        let cwd = self.dirs().cwd;
        let name = cwd.rsplit('/').find(|part| !part.is_empty());
        let env = self.env.get();
        let title = TrimmedNonEmptyString::new(name.unwrap_or("project"));
        let id = |text: String| CommandId::new(text).map(|id| (id, ()));
        let (command_id, ()) = id(env.uuids.v4()).map_err(bootstrap_id)?;
        let project_id = ProjectId::new(env.uuids.v4()).map_err(bootstrap_id)?;
        let workspace_root = TrimmedNonEmptyString::new(cwd.as_str()).map_err(bootstrap_id)?;
        let input = ProjectMutationProjectCreate {
            r#type: lit::ProjectCreate,
            command_id,
            project_id,
            title: title
                .or_else(|_| TrimmedNonEmptyString::new("project"))
                .map_err(bootstrap_id)?,
            workspace_root,
            create_workspace_root_if_missing: None,
            default_model_selection: None,
            scripts: None,
            tracked_folders: None,
        };
        match self.bootstrap(&input).await {
            Ok(done) => Ok(Some(done)),
            Err(ProjectError::Invalid { detail, .. }) => {
                tracing::warn!(%detail, "Skipped bootstrap project");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Plans and commits a command whose project lock the caller holds. A
    /// refusal is stored too, and the first receipt of a command id decides what
    /// a retry is told. `change` goes to the settings just before the first
    /// commit; if that fails nothing is committed.
    pub(crate) async fn commit(
        &self,
        command_id: &CommandId,
        project_id: &str,
        command: Command,
        change: Option<ProjectSettingsChange>,
    ) -> Result<(), ProjectError> {
        meter::measured(
            &meter::COMMANDS,
            Some(&meter::COMMAND_DURATION),
            vec![("commandType", command.kind().to_owned())],
            self.plan_and_commit(command_id, project_id, command, change),
        )
        .await
    }

    async fn plan_and_commit(
        &self,
        command_id: &CommandId,
        project_id: &str,
        command: Command,
        change: Option<ProjectSettingsChange>,
    ) -> Result<(), ProjectError> {
        let _root = match command.workspace_root() {
            Some(root) => Some(self.root_locks.lock(root.to_owned()).await),
            None => None,
        };
        let failed = |cause: Defect| ProjectError::Operation {
            operation: Operation::DispatchProjectCommand,
            project_id: Some(project_id.to_owned()),
            cause,
        };
        let receipt = self
            .write_command(command_id, project_id, &command, change)
            .await
            .map_err(failed)?;
        if receipt.aggregate_id != project_id || receipt.command_type != command.kind() {
            return Err(failed(Defect::text(format!(
                "Command {command_id} was already used by {} for {}.",
                receipt.command_type, receipt.aggregate_id
            ))));
        }
        if receipt.status == "accepted" {
            return Ok(());
        }
        let project_id = project_id.to_owned();
        Err(match receipt.error.as_deref().and_then(Rejection::decode) {
            Some(Rejection::WorkspaceConflict {
                workspace_root,
                conflicting_project_id,
            }) => ProjectError::Conflict {
                project_id,
                workspace_root,
                conflicting_project_id,
            },
            Some(Rejection::MissingProject { .. }) => ProjectError::NotFound { project_id },
            Some(Rejection::Invariant { detail, .. }) => {
                ProjectError::Invalid { project_id, detail }
            }
            None => {
                failed(Defect::text(receipt.error.unwrap_or_else(|| {
                    "The command was previously rejected.".to_owned()
                })))
            }
        })
    }

    /// The command's receipt, written now or before.
    async fn write_command(
        &self,
        command_id: &CommandId,
        project_id: &str,
        command: &Command,
        change: Option<ProjectSettingsChange>,
    ) -> Result<Receipt, Defect> {
        let env = self.env.get();
        let accepted_at = env.now().to_string();
        let event_id = env.event_id();
        let defect = |error: WriteError| Defect::of(&error);
        let change = change.filter(|change| *change != ProjectSettingsChange::default());
        let Some((settings, change)) = self.settings.get().zip(change) else {
            return self
                .write(command_id, project_id, command, &accepted_at, &event_id)
                .await
                .map_err(defect);
        };
        // A retry of a committed command leaves the settings alone, and so does
        // a command that is going to be refused.
        let _one = self.before_commit.lock().await;
        if let Some(receipt) = self.project_receipt(command_id).await.map_err(defect)? {
            return Ok(receipt);
        }
        let planned = self
            .dry_run(project_id, command, &accepted_at)
            .await
            .map_err(defect)?;
        if planned {
            let id = ProjectId::new(project_id).map_err(|error| Defect::of(&error))?;
            settings
                .update(&id, change)
                .await
                .map_err(|error| Defect::of(error.as_ref()))?;
        }
        self.write(command_id, project_id, command, &accepted_at, &event_id)
            .await
            .map_err(defect)
    }

    async fn project_receipt(&self, command_id: &CommandId) -> Result<Option<Receipt>, WriteError> {
        let id = command_id.as_str().to_owned();
        let receipt = self
            .store()
            .read(move |conn| log::receipt(conn, &id))
            .await?;
        match receipt {
            Some(receipt) if receipt.aggregate_kind != "project" => {
                Err(WriteError::UsedByThread(command_id.as_str().to_owned()))
            }
            receipt => Ok(receipt),
        }
    }

    /// Whether the command would be accepted.
    async fn dry_run(
        &self,
        project_id: &str,
        command: &Command,
        occurred_at: &str,
    ) -> Result<bool, WriteError> {
        let (id, command, at) = (
            project_id.to_owned(),
            command.clone(),
            occurred_at.to_owned(),
        );
        self.store()
            .read(move |conn| match decide(conn, &id, &command, &at) {
                Ok(_) => Ok(true),
                Err(WriteError::Plan(PlanError::Rejected(_))) => Ok(false),
                Err(error) => Err(error),
            })
            .await
    }

    async fn write(
        &self,
        command_id: &CommandId,
        project_id: &str,
        command: &Command,
        accepted_at: &str,
        event_id: &talia_contracts::EventId,
    ) -> Result<Receipt, WriteError> {
        let command_id = command_id.as_str().to_owned();
        let project_id = project_id.to_owned();
        let command = command.clone();
        let accepted_at = accepted_at.to_owned();
        let event_id = event_id.as_str().to_owned();
        let committed = self.committed.clone();
        self.store()
            .write(move |tx| {
                let planned = decide(tx, &project_id, &command, &accepted_at);
                let receipt = NewReceipt {
                    command_id: &command_id,
                    project_id: &project_id,
                    command_type: command.kind(),
                    accepted_at: &accepted_at,
                    result_sequence: 0,
                    status: "accepted",
                    error: None,
                };
                match planned {
                    Ok(planned) => {
                        if log::insert_receipt(tx, &receipt)? {
                            let payload = talia_json::to_string(&planned.payload)?;
                            let sequence = log::append(
                                tx,
                                &NewEvent {
                                    event_id: &event_id,
                                    project_id: &project_id,
                                    event_type: planned.event_type,
                                    occurred_at: &accepted_at,
                                    command_id: &command_id,
                                    payload_json: &payload,
                                },
                            )?;
                            if let Some(row) = &planned.row {
                                rows::upsert(tx, row)?;
                            }
                            log::set_result_sequence(tx, &command_id, sequence)?;
                            tx.after_commit(move || {
                                committed.send_replace(sequence);
                            });
                        }
                    }
                    Err(WriteError::Plan(PlanError::Rejected(rejection))) => {
                        let error = rejection.encode()?;
                        log::insert_receipt(
                            tx,
                            &NewReceipt {
                                result_sequence: log::latest_sequence(tx)?,
                                status: "rejected",
                                error: Some(&error),
                                ..receipt
                            },
                        )?;
                    }
                    Err(error) => return Err(error),
                }
                match log::receipt(tx, &command_id)? {
                    Some(receipt) if receipt.aggregate_kind == "project" => Ok(receipt),
                    Some(_) => Err(WriteError::UsedByThread(command_id.clone())),
                    None => Err(WriteError::ReceiptGone(command_id.clone())),
                }
            })
            .await
    }
}

fn bootstrap_id(error: talia_contracts::BlankStringError) -> ProjectError {
    ProjectError::Operation {
        operation: Operation::DispatchProjectCommand,
        project_id: None,
        cause: Defect::of(&error),
    }
}

/// Reads what the command is decided from and plans it.
fn decide(
    conn: &rusqlite::Connection,
    project_id: &str,
    command: &Command,
    occurred_at: &str,
) -> Result<Planned, WriteError> {
    let project = rows::get(conn, project_id)?;
    let owner = match command.workspace_root() {
        Some(root) => rows::active_by_workspace_root(conn, root)?,
        None => None,
    };
    let state = State {
        project: project.as_ref(),
        workspace_owner: owner.as_ref(),
    };
    Ok(plan::plan(command, project_id, &state, occurred_at)?)
}
