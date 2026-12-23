//! What this crate adds to the server.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use talia_app::{EnvironmentCapabilities, Feature, Need, Phase, Registry, ServerOptions, Want};
use talia_git::{CheckoutCache, GitDriver, GitSettings};
use talia_kernel::{
    BackgroundWork, BranchPullRequests, Cause, CheckedOut, CheckpointScopes, Dispatcher, Env,
    FolderInUse, FolderLeases, ImportedWork, ManagedCeiling, ProviderSnapshots, Reads,
    ScriptTerminals, SettingsReader, SettleScripts, ThreadFolders, ThreadRepositories,
    ThreadWorktrees, VcsStatusRefresh, WorkspaceHolds, WorktreeCleanup, WorktreeLaunches,
    WorktreeRestore,
};
use talia_store::Store;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::actions::GitActionHost;
use crate::at_risk::Processes;
use crate::auto_pull;
use crate::broadcaster::{Broadcaster, follow_branches};
use crate::checkout_cache;
use crate::cleanup::Fetches;
use crate::cleanup::leftovers::Leftovers;
use crate::leases::Leases;
use crate::locks::Locks;
use crate::neighbours::Neighbours;
use crate::restore::Restores;
use crate::rpc;
use crate::settings::ServerPolicy;
use crate::setup::Setups;
use crate::tools::Worktrees;
use crate::undo::GivingBack;
use crate::workflow::Workflow;

/// What the methods work with, once per server.
pub(crate) struct Services {
    pub workflow: Workflow,
    pub broadcaster: Broadcaster,
    pub leases: Arc<Leases>,
    pub store: Store,
    pub setups: Setups,
    pub restores: Restores,
    pub env: Env,
    pub settings: Arc<dyn SettingsReader>,
    /// Without them no setup script runs.
    pub terminals: Want<dyn ScriptTerminals>,
    pub reads: Want<dyn Reads>,
    pub ceiling: Want<dyn ManagedCeiling>,
    pub checkpoints: Want<dyn CheckpointScopes>,
    /// For what the server records by itself: a worktree's branch.
    pub dispatcher: Want<dyn Dispatcher>,
    /// Told to read a worktree again when a setup script has written into it.
    pub providers: Want<dyn ProviderSnapshots>,
    /// Where new worktrees go unless the settings say otherwise.
    pub worktrees: PathBuf,
    pub home: PathBuf,
    /// For the `fastWorktreeCheckout` setting.
    pub checkout_cache: Option<CheckoutCache>,
    /// Worktrees that another server uses too.
    pub imported: Option<Arc<dyn ImportedWork>>,
    pub neighbours: Neighbours,
    /// What a project's own commands run with.
    pub environment: Vec<(OsString, OsString)>,
    pub processes: Processes,
    /// One layout command of a project at a time.
    pub layouts: Locks,
    /// What the storage cleanup fetched.
    pub fetches: Fetches,
    pub leftovers: Leftovers,
    /// One rename of a task's branch in a repository at a time.
    pub branch_renames: Locks,
    /// The worktrees whose folder, which an undo set aside, goes back just now.
    pub giving_back: GivingBack,
    /// Cancelled when the server stops.
    pub stopping: CancellationToken,
}

/// Made at its first use: features get their services only after all have
/// registered.
#[derive(Clone)]
pub(crate) struct Shared(Arc<LazyLock<Services, Box<dyn FnOnce() -> Services + Send>>>);

impl Shared {
    pub fn get(&self) -> &Services {
        &self.0
    }
}

#[async_trait]
impl VcsStatusRefresh for Shared {
    async fn refresh_local_status(&self, cwd: &str) -> Result<CheckedOut, Cause> {
        let refreshed = self.get().broadcaster.refresh_local_status(cwd).await;
        refreshed.map_err(talia_kernel::cause)
    }

    async fn refresh_pull_request_status(&self, cwd: &str) -> Result<(), Cause> {
        let refreshed = self
            .get()
            .broadcaster
            .refresh_pull_request_status(cwd)
            .await;
        refreshed.map_err(talia_kernel::cause)
    }

    async fn checked_out_branch(&self, cwd: &str) -> Option<String> {
        let branch = self.get().workflow.current_branch(cwd).await;
        branch.ok().flatten()
    }
}

struct Needs {
    environment: Vec<(OsString, OsString)>,
    processes: Processes,
    options: Need<ServerOptions>,
    env: Need<Env>,
    store: Need<Store>,
    settings: Need<dyn SettingsReader>,
    pull_requests: Want<dyn BranchPullRequests>,
    terminals: Want<dyn ScriptTerminals>,
    reads: Want<dyn Reads>,
    ceiling: Want<dyn ManagedCeiling>,
    checkpoints: Want<dyn CheckpointScopes>,
    imported: Want<dyn ImportedWork>,
    dispatcher: Want<dyn Dispatcher>,
    background: Want<dyn BackgroundWork>,
    providers: Want<dyn ProviderSnapshots>,
    stopping: CancellationToken,
}

impl Needs {
    fn build(self) -> Services {
        let env = self.env.get();
        let store = self.store.get().as_ref().clone();
        let options = self.options.get();
        let base = options.base_dir.clone();
        let restores = Restores::new(options.state_dir.join("pending-worktree-setup"));
        let home = self.environment.iter().find(|(name, _)| name == "HOME");
        let home: PathBuf = home.map(|(_, home)| home.into()).unwrap_or_default();
        let mut variables = self.environment.iter();
        let named = variables.find(|(name, _)| name == "T3CODE_HOME");
        let named = named.map(|(_, folder)| folder.clone());
        let neighbours = Neighbours::new(&home, named, &base);
        let mut git = GitSettings::new(self.environment.iter().cloned().collect());
        // A folder under the state directory never belongs to a repository
        // around it, say after `git init ~`.
        git.ceiling = Some(base.clone());
        let git = GitDriver::new(git, Arc::clone(&env.uuids));
        let workflow = Workflow::new(git.with_clock(Arc::clone(&env.clock)))
            .with_pull_requests(self.pull_requests);
        let leases = Arc::new(Leases::default());
        let policy = ServerPolicy {
            settings: Arc::clone(self.settings.get()),
            store: store.clone(),
            workflow: workflow.clone(),
            background: self.background,
        };
        let broadcaster = Broadcaster::new(
            workflow.clone(),
            Arc::clone(&env.clock),
            Arc::new(policy),
            Arc::clone(&leases),
        );
        Services {
            workflow,
            broadcaster,
            leases,
            store,
            setups: Setups::new(env.as_ref().clone()),
            restores,
            env: env.as_ref().clone(),
            settings: Arc::clone(self.settings.get()),
            terminals: self.terminals,
            reads: self.reads,
            ceiling: self.ceiling,
            checkpoints: self.checkpoints,
            dispatcher: self.dispatcher,
            providers: self.providers,
            worktrees: base.join("worktrees"),
            checkout_cache: checkout_cache::of(&self.environment, &base, &home, env),
            home,
            imported: self.imported.get().cloned(),
            neighbours,
            environment: self.environment,
            processes: self.processes,
            layouts: Locks::default(),
            fetches: Fetches::default(),
            leftovers: Leftovers::new(&options.state_dir),
            stopping: self.stopping,
            branch_renames: Locks::default(),
            giving_back: GivingBack::default(),
        }
    }
}

/// Records the branch of each worktree on its threads while the server runs.
fn follow_in_background(app: &mut Registry, services: &Shared) {
    let (tasks, stop) = (TaskTracker::new(), CancellationToken::new());
    let (shared, spawned, stopped) = (services.clone(), tasks.clone(), stop.clone());
    app.on_start(Phase::StartWorkers, move |_| {
        spawned.spawn(follow_branches(shared.clone(), stopped.clone()));
        std::future::ready(Ok(()))
    });
    app.on_stop(move || {
        let (tasks, stop) = (tasks.clone(), stop.clone());
        async move {
            stop.cancel();
            tasks.close();
            tasks.wait().await;
            Ok(())
        }
    });
}

/// Pulls the projects with "Pull automatically" while the server runs.
fn pull_in_background(app: &mut Registry, services: &Shared) {
    let (tasks, stop) = (TaskTracker::new(), CancellationToken::new());
    let (shared, spawned, stopped) = (services.clone(), tasks.clone(), stop.clone());
    app.on_start(Phase::Background, move |_| {
        spawned.spawn(auto_pull::run(shared.clone(), stopped.clone()));
        std::future::ready(Ok(()))
    });
    app.on_stop(move || {
        let (tasks, stop) = (tasks.clone(), stop.clone());
        async move {
            stop.cancel();
            tasks.close();
            tasks.wait().await;
            Ok(())
        }
    });
}

/// The `vcs.*` methods and the two streams of a folder's status.
pub struct VcsFeature {
    environment: Vec<(OsString, OsString)>,
    processes: Processes,
}

impl VcsFeature {
    /// `environment` is what git and setup scripts run with.
    pub fn new(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            environment: environment.into_iter().collect(),
            processes: Processes::default(),
        }
    }

    /// For tests: what runs is read from this folder, laid out as `/proc`, so
    /// that a stranger's program on the machine keeps nothing.
    #[must_use]
    pub fn with_processes(mut self, proc: PathBuf) -> Self {
        self.processes = Processes(Some(proc));
        self
    }
}

impl Default for VcsFeature {
    fn default() -> Self {
        Self::new(std::env::vars_os())
    }
}

impl Feature for VcsFeature {
    fn name(&self) -> &'static str {
        "vcs"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>()
            .announce(&["vcsBranchStatus", "worktreesDirectory"]);
        // Only where a folder can be cloned: macOS.
        if talia_git::native_cloner().is_some() {
            app.slot::<EnvironmentCapabilities>()
                .announce(&["fastWorktreeCheckout"]);
        }
        let stopping = CancellationToken::new();
        let stop = stopping.clone();
        app.on_stop(move || {
            stop.cancel();
            std::future::ready(Ok(()))
        });
        let needs = Needs {
            stopping,
            environment: self.environment.clone(),
            processes: self.processes.clone(),
            options: app.needs::<ServerOptions>(),
            env: app.needs::<Env>(),
            store: app.needs::<Store>(),
            settings: app.needs::<dyn SettingsReader>(),
            pull_requests: app.wants::<dyn BranchPullRequests>(),
            terminals: app.wants::<dyn ScriptTerminals>(),
            reads: app.wants::<dyn Reads>(),
            ceiling: app.wants::<dyn ManagedCeiling>(),
            checkpoints: app.wants::<dyn CheckpointScopes>(),
            imported: app.wants::<dyn ImportedWork>(),
            dispatcher: app.wants::<dyn Dispatcher>(),
            background: app.wants::<dyn BackgroundWork>(),
            providers: app.wants::<dyn ProviderSnapshots>(),
        };
        let services = Shared(Arc::new(LazyLock::new(Box::new(move || needs.build()))));
        app.provides::<dyn VcsStatusRefresh>(Arc::new(services.clone()));
        app.provides::<dyn WorkspaceHolds>(Arc::new(services.clone()));
        app.provides::<dyn WorktreeLaunches>(Arc::new(services.clone()));
        app.provides::<dyn ThreadFolders>(Arc::new(services.clone()));
        app.provides::<dyn ThreadRepositories>(Arc::new(services.clone()));
        app.provides::<dyn WorktreeRestore>(Arc::new(services.clone()));
        app.provides::<dyn FolderLeases>(Arc::new(services.clone()));
        app.provides::<dyn WorktreeCleanup>(Arc::new(services.clone()));
        app.provides::<dyn FolderInUse>(Arc::new(services.clone()));
        app.provides::<dyn GitActionHost>(Arc::new(services.clone()));
        app.provides::<dyn SettleScripts>(Arc::new(services.clone()));
        let worktrees = Worktrees::new(services.clone(), app.wants::<dyn Dispatcher>());
        app.provides::<dyn ThreadWorktrees>(Arc::new(worktrees));
        rpc::register(app, &services);
        follow_in_background(app, &services);
        pull_in_background(app, &services);
        checkout_cache::follow(app, &services);
    }
}
