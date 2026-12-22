//! What this crate adds to the server.

use std::collections::HashMap;
use std::ffi::OsString;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_app::{Feature, Need, Registry, RpcError, RpcRequest, ServerOptions, Want};
use talia_contracts_rpc::{PullRequestInvalidateInput, PullRequestRef};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    BranchHead, BranchPullRequest, BranchPullRequests, Env, EventSink, OrchestrationRegistry,
    ProjectFolders, SettingsReader,
};

use crate::branch::BranchLookup;
use crate::discovery::Discovery;
use crate::github::{GhProcess, GitHub, GitHubConfig, HostSettings, api_endpoints};
use crate::links::{self, PullRequestCommands};
use crate::summary::Summaries;

/// What the parts work with, once per server.
struct Services {
    branches: BranchLookup,
    summaries: Summaries,
    discovery: Discovery,
}

/// Made at its first use: features get their services only after all have
/// registered.
#[derive(Clone)]
struct Shared(Arc<LazyLock<Services, Box<dyn FnOnce() -> Services + Send>>>);

/// The settings as the client reads them: the login Settings choose per host.
struct Hosts(Arc<dyn SettingsReader>);

impl HostSettings for Hosts {
    fn github(&self) -> (Value, Value) {
        let settings = self.0.current();
        let github = settings.source_control_hosts.get("github");
        (
            serde_json::to_value(github).unwrap_or_default(),
            serde_json::to_value(&settings.secret_providers).unwrap_or_default(),
        )
    }
}

struct Needs {
    environment: Vec<(OsString, OsString)>,
    options: Need<ServerOptions>,
    env: Need<Env>,
    settings: Need<dyn SettingsReader>,
    projects: Want<dyn ProjectFolders>,
}

impl Needs {
    fn build(self) -> Services {
        let env = self.env.get();
        let options = self.options.get();
        let base = options.base_dir.clone();
        let settings: Arc<dyn HostSettings> = Arc::new(Hosts(Arc::clone(self.settings.get())));
        let github = GitHub::new(GitHubConfig {
            gh: GhProcess {
                program: "gh".into(),
                env: self.environment.clone(),
                cwd: base.clone(),
            },
            clock: Arc::clone(&env.clock),
            settings: Arc::clone(&settings),
            endpoints: Arc::new(api_endpoints),
        });
        let variables: HashMap<String, String> = self
            .environment
            .iter()
            .filter_map(|(name, value)| Some((name.to_str()?.into(), value.to_str()?.into())))
            .collect();
        let discovery = Discovery::new(
            github.clone(),
            settings,
            self.environment.clone(),
            options.cwd.clone(),
            Arc::clone(&env.clock),
        );
        let mut git = GitSettings::new(self.environment.into_iter().collect());
        // A folder under the state directory never belongs to a repository
        // around it.
        git.ceiling = Some(base);
        let git = GitDriver::new(git, Arc::clone(&env.uuids)).with_clock(Arc::clone(&env.clock));
        let clock = Arc::clone(&env.clock);
        Services {
            branches: BranchLookup::new(git.clone(), github.clone(), variables),
            summaries: Summaries::new(git, github, self.projects, clock),
            discovery,
        }
    }
}

#[async_trait]
impl BranchPullRequests for Shared {
    async fn branch_pull_request(
        &self,
        head: BranchHead<'_>,
        refresh_missing: bool,
    ) -> BranchPullRequest {
        self.0
            .branches
            .branch_pull_request(head, refresh_missing)
            .await
    }

    fn forget(&self, cwd: &str) {
        self.0.branches.forget(cwd);
    }
}

/// The pull request of each branch a status is shown for.
pub struct PullRequestsFeature {
    environment: Vec<(OsString, OsString)>,
}

impl PullRequestsFeature {
    /// `environment` is what git and `gh` run with, and where `GH_TOKEN` is
    /// looked for.
    pub fn new(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            environment: environment.into_iter().collect(),
        }
    }
}

impl Default for PullRequestsFeature {
    fn default() -> Self {
        Self::new(std::env::vars_os())
    }
}

fn decode<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
    serde_json::from_value(payload).map_err(|error| RpcError::Die(error.to_string()))
}

fn register_methods(app: &mut Registry, services: &Shared) {
    let shared = services.clone();
    app.unary("server.discoverSourceControl", move |_: RpcRequest| {
        let shared = shared.clone();
        async move { Ok(shared.0.discovery.discover().await) }
    });
    let shared = services.clone();
    app.unary("pullRequests.summary", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let reference: PullRequestRef = decode(request.payload)?;
            let read = shared.0.summaries.summary(&reference, true).await;
            read.map_err(|failure| RpcError::Fail(failure.wire()))
        }
    });
    let shared = services.clone();
    app.unary("pullRequests.invalidate", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input: PullRequestInvalidateInput = decode(request.payload)?;
            let reference = input.reference.flatten();
            shared.0.summaries.invalidate(reference.as_ref());
            Ok(Value::Null)
        }
    });
}

impl Feature for PullRequestsFeature {
    fn name(&self) -> &'static str {
        "pull-requests"
    }

    fn register(&self, app: &mut Registry) {
        let needs = Needs {
            environment: self.environment.clone(),
            options: app.needs::<ServerOptions>(),
            env: app.needs::<Env>(),
            settings: app.needs::<dyn SettingsReader>(),
            projects: app.wants::<dyn ProjectFolders>(),
        };
        let services = Shared(Arc::new(LazyLock::new(Box::new(move || needs.build()))));
        app.provides::<dyn BranchPullRequests>(Arc::new(services.clone()));
        register_methods(app, &services);

        let commands = Arc::new(PullRequestCommands::new(
            app.wants::<dyn ProjectFolders>(),
            app.wants::<dyn EventSink>(),
        ));
        for kind in links::TYPES {
            app.command(kind, commands.clone());
        }
    }
}
