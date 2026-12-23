//! What clients do to a repository: list and switch branches, pull, make a
//! repository (`ws.ts`, `GitWorkflowService.ts`, `VcsProvisioningService.ts`).

use std::path::Path;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_contracts::lit;
use talia_contracts_rpc::{
    GitRefName, VcsCreateRefInput, VcsCreateWorktreePayload, VcsDriverKind, VcsInitInput,
    VcsListRefsInput, VcsPullInput, VcsRemoveWorktreeInput, VcsSwitchRefInput,
    VcsUnsupportedOperationError,
};
use talia_git::{NewWorktree, RemoveWorktree, SubmoduleMode, WorktreeSettings, resolve_path};
use talia_kernel::FolderLease;

use crate::at_risk::{ASKED, reason_to_keep};
use crate::broadcaster::real_folder;
use crate::error::{self, Result, VcsError};
use crate::feature::Services;
use crate::guard::assert_checkout_idle;
use crate::rpc::encode;
use crate::settings;
use crate::tasks;
use crate::worktree_base;

impl Services {
    /// The status of a folder that changed, for its followers. Nobody waits.
    pub(crate) fn refresh_in_background(&self, cwd: &str) {
        let (broadcaster, cwd) = (self.broadcaster.clone(), cwd.to_owned());
        tokio::spawn(async move {
            if let Err(error) = broadcaster.refresh_status(&cwd, false).await {
                tracing::warn!(%error, "could not read the status again");
            }
        });
    }

    /// The right to move the checkout of `cwd`. Projects inside one repository
    /// and other names of its folder share it.
    async fn checkout_lease(&self, operation: &str, cwd: &str) -> Result<FolderLease> {
        let repository = self.workflow.repository(operation, cwd).await?;
        let root = repository.root_path.to_string_lossy();
        Ok(self.leases.checkout(&root).await)
    }

    /// The same, refused while a thread works there.
    async fn idle_checkout(&self, operation: &str, cwd: &str) -> Result<FolderLease> {
        let lease = self.checkout_lease(operation, cwd).await?;
        assert_checkout_idle(&self.store, &self.workflow, operation, cwd).await?;
        Ok(lease)
    }

    pub(crate) async fn list_refs(&self, input: VcsListRefsInput) -> Result<Value, RpcError> {
        encode(self.workflow.list_refs(&input).await?)
    }

    pub(crate) async fn pull(&self, input: VcsPullInput) -> Result<Value, RpcError> {
        const OPERATION: &str = "GitWorkflowService.pullCurrentBranch";
        let pulled = {
            let _lease = self.checkout_lease(OPERATION, &input.cwd).await?;
            self.refuse_unfinished(OPERATION, "git pull", &input.cwd)
                .await?;
            let pulled = self
                .workflow
                .git
                .pull_current_branch(Path::new(input.cwd.as_str()));
            pulled.await.map_err(VcsError::from)?
        };
        self.refresh_in_background(&input.cwd);
        encode(pulled)
    }

    pub(crate) async fn create_ref(&self, input: VcsCreateRefInput) -> Result<Value, RpcError> {
        const OPERATION: &str = "GitWorkflowService.createRef";
        let switches = input.switch_ref.flatten() == Some(true);
        let created = {
            let _lease = if switches {
                let lease = self.idle_checkout(OPERATION, &input.cwd).await?;
                self.refuse_unfinished(OPERATION, "git switch", &input.cwd)
                    .await?;
                Some(lease)
            } else {
                self.workflow.repository(OPERATION, &input.cwd).await?;
                None
            };
            let created = self.workflow.git.create_ref(&input).await;
            created.map_err(VcsError::from)?
        };
        if switches {
            self.broadcaster.refresh_after_checkout(&input.cwd).await;
        } else {
            self.refresh_in_background(&input.cwd);
        }
        encode(created)
    }

    pub(crate) async fn switch_ref(&self, input: VcsSwitchRefInput) -> Result<Value, RpcError> {
        const OPERATION: &str = "GitWorkflowService.switchRef";
        let switched = {
            let _lease = self.idle_checkout(OPERATION, &input.cwd).await?;
            self.refuse_unfinished(OPERATION, "git switch", &input.cwd)
                .await?;
            let switched = self.workflow.git.switch_ref(&input).await;
            switched.map_err(VcsError::from)?
        };
        self.broadcaster.refresh_after_checkout(&input.cwd).await;
        encode(switched)
    }

    /// How the user wants worktrees made (`GitManager.createWorktree`).
    pub(crate) async fn worktree_settings(&self, cwd: &str) -> WorktreeSettings {
        let settings = self.settings.current();
        let own = settings::for_project_at(&self.store, &settings, cwd).await;
        let submodules = own
            .flatten()
            .and_then(|own| own.worktree_submodules)
            .or(settings.worktree_submodules);
        WorktreeSettings {
            default_directory: self.worktrees.clone(),
            directory: settings.worktrees_directory.clone(),
            home: self.home.clone(),
            submodules: submodules.and_then(|mode| SubmoduleMode::from_wire(mode.as_str())),
            refresh_index_before_returning: false,
            checkout_cache: (self.checkout_cache.clone())
                .filter(|_| settings.fast_worktree_checkout),
        }
    }

    pub(crate) async fn create_worktree(
        &self,
        input: VcsCreateWorktreePayload,
        commands: tasks::Commands,
    ) -> Result<Value, RpcError> {
        let cwd = input.cwd.as_str();
        // A project that tracks repositories gets a task folder, as its new
        // worktree threads do.
        let folder = self.create_for_project_folder(&input, commands).await;
        let folder = folder.map_err(|error| {
            VcsError::command("TaskFolders.create", "git worktree add", cwd, &error.detail)
        })?;
        if let Some((path, branch)) = folder {
            self.refresh_in_background(cwd);
            return Ok(json!({ "worktree": { "path": path, "refName": branch } }));
        }
        self.workflow
            .repository("GitWorkflowService.createWorktree", cwd)
            .await?;
        let name = |name: Option<Option<GitRefName>>| name.flatten().map(|name| name.to_string());
        let request = NewWorktree {
            cwd: cwd.into(),
            ref_name: input.ref_name.to_string(),
            new_ref_name: name(input.new_ref_name),
            base_ref_name: name(input.base_ref_name),
            path: None,
        };
        let settings = self.worktree_settings(cwd).await;
        let git = &self.workflow.git;
        let made = worktree_base::create_worktree(git, &request, &settings, None)
            .await
            .map_err(VcsError::from)?;
        self.refresh_in_background(cwd);
        Ok(json!({ "worktree": { "path": made.path, "refName": made.ref_name } }))
    }

    pub(crate) async fn remove_worktree(
        &self,
        input: VcsRemoveWorktreeInput,
        commands: tasks::Commands,
    ) -> Result<Value, RpcError> {
        let force = input.force.flatten() == Some(true);
        let target = resolve_path(Path::new(input.cwd.as_str()), &input.path);
        let named = target.to_string_lossy().into_owned();
        let find = async || {
            let found = tasks::store::find_containing(&self.store, &named);
            found.await.map_err(|error| {
                VcsError::command(
                    "TaskFolders.remove",
                    "git worktree remove",
                    &input.cwd,
                    &error.detail,
                )
            })
        };
        let first = find().await?;
        let hold = first
            .as_ref()
            .map_or(target.clone(), |it| it.project_path.clone().into());
        let _one = self.leases.folder(&hold).await;
        // Read again: another add or removal may have changed the folder while
        // this waited.
        let found = match first {
            Some(_) => {
                let found = find().await?;
                // The other removal took it.
                if found.is_none() && !target.exists() {
                    return Ok(Value::Null);
                }
                found
            }
            None => None,
        };
        // The folder itself or the project folder in it: the whole task folder
        // goes. One repository's checkout goes by itself.
        let whole = found
            .as_ref()
            .is_some_and(|it| named == it.root || named == it.project_path);
        match found {
            Some(folder) if whole => {
                self.remove_task_folder(&input.cwd, folder, commands)
                    .await?;
            }
            found => {
                self.refuse_used_worktree(&input.cwd, &input.path, force)
                    .await?;
                // A thread at the root of a task folder can use any checkout
                // in it.
                if let Some(folder) = found {
                    self.refuse_task_folder_in_use(&input.cwd, &folder).await?;
                    if target.symlink_metadata().is_ok() && !tasks::lies_in(&folder, &named) {
                        let why = format!("{named} {}.", tasks::ELSEWHERE);
                        return Err(VcsError::Kept(why).into());
                    }
                }
                // The app always asks for `force`, after a question that does
                // not say what is lost. So git checks once more, right before
                // it removes.
                let request = RemoveWorktree {
                    cwd: input.cwd.as_str().into(),
                    path: input.path.as_str().into(),
                    force: false,
                    allow_untracked: false,
                };
                let git = &self.workflow.git;
                let removed = match force {
                    true => git.remove_worktree_with_submodules(&request, ASKED).await,
                    false => git.remove_worktree(&request).await,
                };
                if let Err(error) = removed {
                    // The submodules were looked into again right before.
                    // What that found is said as the first look says it.
                    let real = real_folder(&named).await;
                    let lost = reason_to_keep(git, Path::new(&real), force).await;
                    return Err(match lost {
                        Some(reason) if force => VcsError::Kept(reason).into(),
                        _ => VcsError::from(error).into(),
                    });
                }
            }
        }
        // The client asks for the project's own status right after. Those who
        // follow the removed folder learn that it is no repository any more.
        let broadcaster = self.broadcaster.clone();
        tokio::spawn(async move {
            if let Err(error) = broadcaster.refresh_local_status(&input.path).await {
                tracing::warn!(%error, "could not read the status of a removed worktree");
            }
        });
        Ok(Value::Null)
    }

    pub(crate) async fn init(&self, input: VcsInitInput) -> Result<Value, RpcError> {
        let unsupported = |operation: &str, kind: VcsDriverKind, detail: String| {
            let error = encode(VcsUnsupportedOperationError {
                tag: lit::VcsUnsupportedOperationError,
                operation: operation.to_owned(),
                kind,
                detail,
            });
            error.map_or_else(|error| error, RpcError::Fail)
        };
        match input.kind.flatten() {
            None | Some(VcsDriverKind::Git) => {}
            Some(kind @ VcsDriverKind::Unknown) => {
                let detail = "A concrete VCS driver kind is required for repository provisioning.";
                return Err(unsupported(
                    "VcsProvisioningService.resolveRequestedKind",
                    kind,
                    detail.to_owned(),
                ));
            }
            Some(kind @ VcsDriverKind::Jj) => {
                let detail = format!("No {} VCS driver is registered.", kind.as_str());
                return Err(unsupported("VcsDriverRegistry.get", kind, detail));
            }
        }
        let made = self
            .workflow
            .git
            .init_repository(Path::new(input.cwd.as_str()));
        made.await.map_err(error::process_error)?;
        self.refresh_in_background(&input.cwd);
        Ok(Value::Null)
    }
}
