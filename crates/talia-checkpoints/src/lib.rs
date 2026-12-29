//! Snapshots of a thread's folder before and after each run, as git refs, with
//! the records the client shows (`CheckpointService.ts`,
//! `CheckpointCaptureService.ts`).
//!
//! - [`Checkpoints`]: the snapshots. It is the kernel's `CheckpointScopes`.
//! - [`CaptureEffect`]: the effect `checkpoint.capture`.
//! - [`Refreshes`]: what clients see of the folder, read again after a capture.
//! - [`Diffs`]: what turns changed, for the web app.
//! - [`RollbackCommands`] and [`RollbackEffect`]: going back to a checkpoint.
//!
//! What is left out is in `docs/design/as-built/talia-checkpoints.md`.

mod capture;
mod diff;
mod isolation;
mod records;
mod refresh;
mod repositories;
mod repository_diffs;
mod request;
mod restore;
mod rewind;
mod rollback;
mod saved;
mod service;
mod staging;
mod undo;

use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    BaselineInput, Cause, CheckpointScopes, DelegationHooks, Dispatcher, Env, EventSink, FileIndex,
    FolderLeases, ImportedWork, OrchestrationRegistry, PolicyResolver, ProjectFolders, Reads,
    RootScopeInput, Sessions, ThreadRepositories, ThreadShells, VcsStatusRefresh, WorktreeRestore,
};
use talia_model::CheckpointScope;
use talia_prims::{Clock, timeout};
use talia_provider::AdapterCatalog;
use tokio::sync::Mutex;
use tokio_util::task::TaskTracker;

pub use capture::{CaptureEffect, CaptureError};
pub use diff::{DiffError, Diffs};
pub use refresh::{RefreshPorts, Refreshes};
pub use request::RollbackCommands;
pub use restore::{Changed, KeptSnapshot, RestoreError, RestoreFailure, RestoreTarget};
pub use rollback::{RollbackEffect, RollbackError, RollbackServices};
pub use service::{CheckpointError, Checkpoints, SnapshotError};
pub use undo::Folders;

/// How long a stopping server waits for folders that are being put back: it is
/// gone after that (`talia-server`'s `stopping.rs`).
const RESTORES_LIMIT: Duration = Duration::from_secs(4);
/// How long a checkpoint may take to be made ready (`CheckpointStore.ts`).
const PREPARATION_LIMIT: Duration = Duration::from_secs(3);

/// What the effects call.
#[derive(Clone)]
pub struct Services {
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub sink: Need<dyn EventSink>,
    /// Only for the thread's lock.
    pub dispatcher: Need<dyn Dispatcher>,
    pub delegation: Want<dyn DelegationHooks>,
    pub refreshes: Refreshes,
}

/// The one [`Checkpoints`] of the server, made at its first use: features get
/// their services only after all have registered.
pub struct SharedCheckpoints {
    made: LazyLock<Checkpoints, Box<dyn FnOnce() -> Checkpoints + Send>>,
    /// The folders that are being put back. Each is a task of its own, which goes
    /// on when the effect that started it is dropped.
    pub(crate) restores: TaskTracker,
    /// Which folders are a project's: only those are prepared.
    projects: Option<Want<dyn ProjectFolders>>,
    /// Held while one checkpoint is made ready; another is not waited for.
    preparing: Mutex<()>,
}

impl SharedCheckpoints {
    pub fn new(
        options: Need<ServerOptions>,
        env: Need<Env>,
        imported: Want<dyn ImportedWork>,
        repositories: Want<dyn ThreadRepositories>,
    ) -> Self {
        Self::from_fn(move || {
            let env = env.get();
            let mut settings = GitSettings::new(std::env::vars_os().collect());
            // A folder under the state directory never belongs to a repository
            // around it, say after `git init ~`.
            settings.ceiling = Some(options.get().base_dir.clone());
            let git = GitDriver::new(settings, Arc::clone(&env.uuids));
            Checkpoints::new(git.with_clock(Arc::clone(&env.clock)), env.as_ref().clone())
                .with_imported(imported.get().cloned())
                .with_repositories(repositories.get().cloned())
        })
    }

    fn from_fn(make: impl FnOnce() -> Checkpoints + Send + 'static) -> Self {
        Self {
            made: LazyLock::new(Box::new(make)),
            restores: TaskTracker::new(),
            projects: None,
            preparing: Mutex::new(()),
        }
    }

    /// With the folders of the projects, for
    /// [`CheckpointScopes::prepare_project_checkpoint`].
    #[must_use]
    pub fn with_projects(mut self, projects: Want<dyn ProjectFolders>) -> Self {
        self.projects = Some(projects);
        self
    }

    pub fn get(&self) -> &Checkpoints {
        &self.made
    }

    /// Lets the folders that are being put back become whole. The engine has
    /// stopped by then, so no more come.
    async fn finish_restores(&self, clock: &dyn Clock) {
        self.restores.close();
        if timeout(clock, RESTORES_LIMIT, self.restores.wait())
            .await
            .is_none()
        {
            tracing::warn!("the server ends while a folder is being put back");
        }
    }
}

impl From<Checkpoints> for SharedCheckpoints {
    fn from(checkpoints: Checkpoints) -> Self {
        Self::from_fn(move || checkpoints)
    }
}

#[async_trait]
impl CheckpointScopes for SharedCheckpoints {
    async fn prepare_root_run_scope(
        &self,
        input: RootScopeInput,
    ) -> Result<CheckpointScope, Cause> {
        self.get().prepare_root_run_scope(input).await
    }

    async fn capture_baseline(&self, input: BaselineInput) -> Result<(), Cause> {
        self.get().capture_baseline(input).await
    }

    async fn leave_folder(&self, folder: &Path) {
        self.get().leave_folder(folder).await;
    }

    async fn prepare_project_checkpoint(&self, cwd: &str) {
        let Ok(_one) = self.preparing.try_lock() else {
            return;
        };
        let Some(projects) = self.projects.as_ref().and_then(Want::get) else {
            return;
        };
        let checkpoints = self.get();
        let prepared = async {
            if matches!(projects.is_active_root(cwd).await, Ok(true)) {
                checkpoints.prepare(cwd).await;
            }
        };
        timeout(checkpoints.clock(), PREPARATION_LIMIT, prepared).await;
    }
}

/// Provides `dyn CheckpointScopes`, handles `checkpoint.capture`, answers the
/// two diff requests and takes threads back to a checkpoint.
pub struct CheckpointsFeature;

impl Feature for CheckpointsFeature {
    fn name(&self) -> &'static str {
        "checkpoints"
    }

    fn register(&self, app: &mut Registry) {
        let services = Services {
            env: app.needs::<Env>(),
            reads: app.needs::<dyn Reads>(),
            sink: app.needs::<dyn EventSink>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            delegation: app.wants::<dyn DelegationHooks>(),
            refreshes: Refreshes::new(RefreshPorts {
                status: app.wants::<dyn VcsStatusRefresh>(),
                files: app.wants::<dyn FileIndex>(),
                projects: app.wants::<dyn ProjectFolders>(),
                shells: app.wants::<dyn ThreadShells>(),
            }),
        };
        let options = app.needs::<ServerOptions>();
        let checkpoints = SharedCheckpoints::new(
            options,
            services.env.clone(),
            app.wants::<dyn ImportedWork>(),
            app.wants::<dyn ThreadRepositories>(),
        );
        let checkpoints = Arc::new(checkpoints.with_projects(app.wants::<dyn ProjectFolders>()));
        let stopped = (services.refreshes.clone(), checkpoints.clone());
        let env = services.env.clone();
        app.on_stop(move || {
            let ((refreshes, checkpoints), env) = (stopped.clone(), env.clone());
            async move {
                checkpoints.get().stop().await;
                checkpoints.finish_restores(&*env.get().clock).await;
                refreshes.stop().await;
                Ok(())
            }
        });
        app.provides::<dyn CheckpointScopes>(checkpoints.clone());
        let diffs = Diffs::new(services.reads.clone(), checkpoints.clone());
        let rollback = RollbackServices {
            adapters: app.wants::<dyn AdapterCatalog>(),
            sessions: app.wants::<dyn Sessions>(),
            policy: app.wants::<dyn PolicyResolver>(),
            projects: app.wants::<dyn ProjectFolders>(),
            shells: app.wants::<dyn ThreadShells>(),
            imported: app.wants::<dyn ImportedWork>(),
            repositories: app.wants::<dyn ThreadRepositories>(),
            leases: app.wants::<dyn FolderLeases>(),
            worktrees: app.wants::<dyn WorktreeRestore>(),
        };
        let commands = Arc::new(RollbackCommands::new(rollback.clone()));
        app.command("checkpoint.rollback", commands.clone());
        app.command("checkpoint.rollback.fail", commands);
        app.effect(
            "provider-thread.rollback",
            Arc::new(RollbackEffect::new(
                services.clone(),
                rollback,
                checkpoints.clone(),
            )),
        );
        app.effect(
            "checkpoint.capture",
            Arc::new(CaptureEffect::new(services, checkpoints)),
        );
        let of_turns = diffs.clone();
        app.unary("orchestration.getTurnDiff", move |request| {
            of_turns.clone().turns(request)
        });
        app.unary("orchestration.getFullThreadDiff", move |request| {
            diffs.clone().thread(request)
        });
    }
}
