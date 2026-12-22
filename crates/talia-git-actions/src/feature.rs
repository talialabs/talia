//! What this crate adds to the server.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use serde::Serialize;
use serde::de::DeserializeOwned;
use talia_app::{Feature, Need, Registry, RpcError, RpcRequest, ServerOptions};
use talia_contracts::DateTimeUtc;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    AgentPullRequests, Dispatcher, Env, ImportedWork, PullRequestCheckout, PullRequestCreation,
    Reads, SettingsReader, SourceControlModel,
};
use talia_store::Store;
use talia_vcs::GitActionHost;

use crate::agent::Opener;
use crate::prepare::PullRequestThreads;
use crate::review::Review;
use crate::stacked::StackedActions;
use crate::workspaces::Workspaces;

/// The server's own state files, which no file read serves
/// (`auth/serverInternalPaths.ts`).
pub(crate) struct Internal {
    state_dir: PathBuf,
    secrets: PathBuf,
}

impl Internal {
    /// Takes a path without symlinks.
    pub fn holds(&self, path: &Path) -> bool {
        let database = path.parent() == Some(&self.state_dir)
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().contains(".sqlite"));
        database || path.starts_with(&self.secrets) || path.starts_with("/dev/fd")
    }
}

/// What the methods work with, once per server.
pub(crate) struct Services {
    pub git: GitDriver,
    pub workspaces: Workspaces,
    /// The folder the server was started in.
    pub cwd: PathBuf,
    pub state_dir: PathBuf,
    env: Env,
    /// The folders that commands are looked for in.
    path: OsString,
}

impl Services {
    pub fn now(&self) -> DateTimeUtc {
        DateTimeUtc::from_epoch_millis(self.env.clock.now_millis()).unwrap_or_default()
    }

    pub fn new_id(&self) -> String {
        self.env.uuids.v4()
    }

    pub fn has_program(&self, name: &str) -> bool {
        std::env::split_paths(&self.path).any(|folder| folder.join(name).is_file())
    }

    pub async fn internal(&self) -> Internal {
        let real = async |path: PathBuf| tokio::fs::canonicalize(&path).await.unwrap_or(path);
        Internal {
            state_dir: real(self.state_dir.clone()).await,
            secrets: real(self.state_dir.join("secrets")).await,
        }
    }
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

struct Needs {
    environment: Vec<(OsString, OsString)>,
    options: Need<ServerOptions>,
    env: Need<Env>,
    store: Need<Store>,
    settings: Need<dyn SettingsReader>,
}

impl Needs {
    fn build(self) -> Services {
        let env = self.env.get().as_ref().clone();
        let options = self.options.get();
        let base = options.base_dir.clone();
        let variable = |wanted: &str| {
            let found = self.environment.iter().find(|(name, _)| name == wanted);
            found.map(|(_, value)| value.clone()).unwrap_or_default()
        };
        let home = PathBuf::from(variable("HOME"));
        let path = variable("PATH");
        let mut git = GitSettings::new(self.environment.into_iter().collect());
        // A folder under the state directory never belongs to a repository
        // around it, say after `git init ~`.
        git.ceiling = Some(base.clone());
        let git = GitDriver::new(git, Arc::clone(&env.uuids)).with_clock(Arc::clone(&env.clock));
        Services {
            workspaces: Workspaces {
                git: git.clone(),
                store: self.store.get().as_ref().clone(),
                settings: Arc::clone(self.settings.get()),
                worktrees: base.join("worktrees"),
                home,
            },
            git,
            cwd: options.cwd.clone(),
            state_dir: options.state_dir.clone(),
            env,
            path,
        }
    }
}

/// The `review.*` methods of the diff panel, and the git menu's actions.
pub struct GitActionsFeature {
    environment: Vec<(OsString, OsString)>,
}

impl GitActionsFeature {
    /// `environment` is what git runs with.
    pub fn new(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            environment: environment.into_iter().collect(),
        }
    }
}

impl Default for GitActionsFeature {
    fn default() -> Self {
        Self::new(std::env::vars_os())
    }
}

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

pub(crate) fn decode<T: DeserializeOwned>(payload: serde_json::Value) -> Result<T, RpcError> {
    serde_json::from_value(payload).map_err(die)
}

fn encode(value: impl Serialize) -> Result<serde_json::Value, RpcError> {
    serde_json::to_value(value).map_err(die)
}

/// A read, which stops with the client.
macro_rules! read {
    ($app:expr, $services:expr, $method:literal, $handler:ident) => {{
        let services = $services.clone();
        $app.unary($method, move |request: RpcRequest| {
            let services = services.clone();
            async move {
                let input = decode(request.payload)?;
                let review = Review {
                    services: &services.0,
                    git: services.0.git.with_cancel(request.cancelled),
                };
                encode(review.$handler(input).await?)
            }
        });
    }};
}

impl Feature for GitActionsFeature {
    fn name(&self) -> &'static str {
        "git-actions"
    }

    fn register(&self, app: &mut Registry) {
        let needs = Needs {
            environment: self.environment.clone(),
            options: app.needs::<ServerOptions>(),
            env: app.needs::<Env>(),
            store: app.needs::<Store>(),
            settings: app.needs::<dyn SettingsReader>(),
        };
        let services = Shared(Arc::new(LazyLock::new(Box::new(move || needs.build()))));
        read!(app, services, "review.getDiffPreview", diff_preview);
        read!(
            app,
            services,
            "review.getDiffFileContents",
            diff_file_contents
        );
        read!(app, services, "review.getBranchCommits", branch_commits);
        let threads = PullRequestThreads {
            services: services.clone(),
            host: app.wants::<dyn GitActionHost>(),
            checkout: app.wants::<dyn PullRequestCheckout>(),
            imported: app.wants::<dyn ImportedWork>(),
        };
        let resolving = threads.clone();
        app.unary("git.resolvePullRequest", move |request: RpcRequest| {
            let threads = resolving.clone();
            async move {
                let input = decode(request.payload)?;
                threads.resolve(input, request.cancelled).await
            }
        });
        app.unary(
            "git.preparePullRequestThread",
            move |request: RpcRequest| {
                let threads = threads.clone();
                async move { threads.prepare(decode(request.payload)?).await }
            },
        );
        let opener = Opener {
            services: services.clone(),
            host: app.wants::<dyn GitActionHost>(),
            creation: app.wants::<dyn PullRequestCreation>(),
        };
        app.provides::<dyn AgentPullRequests>(Arc::new(opener));
        let actions = StackedActions {
            services,
            host: app.wants::<dyn GitActionHost>(),
            model: app.wants::<dyn SourceControlModel>(),
            creation: app.wants::<dyn PullRequestCreation>(),
            reads: app.wants::<dyn Reads>(),
            dispatcher: app.wants::<dyn Dispatcher>(),
        };
        app.stream("git.runStackedAction", actions);
    }
}
