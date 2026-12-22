//! Snapshots of a thread's folder before and after each run, as git refs, with
//! the records the client shows (`CheckpointService.ts`,
//! `CheckpointCaptureService.ts`).
//!
//! - [`Checkpoints`]: the snapshots. It is the kernel's `CheckpointScopes`.
//! - [`CaptureEffect`]: the effect `checkpoint.capture`.
//! - [`Refreshes`]: the git status clients see, read again after a capture.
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
mod service;
mod undo;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use talia_app::{Feature, Need, Registry, ServerOptions, Want};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    BaselineInput, Cause, CheckpointScopes, DelegationHooks, Dispatcher, Env, EventSink,
    FolderLeases, ImportedWork, OrchestrationRegistry, PolicyResolver, ProjectFolders, Reads,
    RootScopeInput, Sessions, ThreadRepositories, ThreadShells, VcsStatusRefresh,
};
use talia_model::CheckpointScope;
use talia_provider::AdapterCatalog;

pub use capture::{CaptureEffect, CaptureError};
pub use diff::{DiffError, Diffs};
pub use refresh::Refreshes;
pub use request::RollbackCommands;
pub use restore::{RestoreError, RestoreFailure, RestoreTarget};
pub use rollback::{RollbackEffect, RollbackError, RollbackServices};
pub use service::{CheckpointError, Checkpoints, SnapshotError};
pub use undo::Folders;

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
pub struct SharedCheckpoints(LazyLock<Checkpoints, Box<dyn FnOnce() -> Checkpoints + Send>>);

impl SharedCheckpoints {
    pub fn new(
        options: Need<ServerOptions>,
        env: Need<Env>,
        imported: Want<dyn ImportedWork>,
        repositories: Want<dyn ThreadRepositories>,
    ) -> Self {
        Self(LazyLock::new(Box::new(move || {
            let env = env.get();
            let mut settings = GitSettings::new(std::env::vars_os().collect());
            // A folder under the state directory never belongs to a repository
            // around it, say after `git init ~`.
            settings.ceiling = Some(options.get().base_dir.clone());
            let git = GitDriver::new(settings, Arc::clone(&env.uuids));
            Checkpoints::new(git.with_clock(Arc::clone(&env.clock)), env.as_ref().clone())
                .with_imported(imported.get().cloned())
                .with_repositories(repositories.get().cloned())
        })))
    }

    pub fn get(&self) -> &Checkpoints {
        &self.0
    }
}

impl From<Checkpoints> for SharedCheckpoints {
    fn from(checkpoints: Checkpoints) -> Self {
        Self(LazyLock::new(Box::new(move || checkpoints)))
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
            refreshes: Refreshes::new(app.wants::<dyn VcsStatusRefresh>()),
        };
        let refreshes = services.refreshes.clone();
        app.on_stop(move || {
            let refreshes = refreshes.clone();
            async move {
                refreshes.stop().await;
                Ok(())
            }
        });
        let options = app.needs::<ServerOptions>();
        let checkpoints = Arc::new(SharedCheckpoints::new(
            options,
            services.env.clone(),
            app.wants::<dyn ImportedWork>(),
            app.wants::<dyn ThreadRepositories>(),
        ));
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
