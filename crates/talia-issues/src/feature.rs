//! What this crate adds to the server.

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_app::{
    EnvironmentCapabilities, Feature, Registry, RpcError, RpcRequest, ServerOptions, Want,
};
use talia_contracts_rpc::ThreadIssueKey;
use talia_kernel::{Env, IssueActions, OrchestrationRegistry, SecretReader, SettingsReader};
use talia_pull_requests::GitHubClient;
use talia_settings::SecretFiles;
use talia_shell::ProjectShells;
use talia_store::Store;

use crate::cli::{Processes, Tools};
use crate::connections::{ConnectionError, Connections};
use crate::error::IssueError;
use crate::github::github_issues;
use crate::http::Network;
use crate::links::{self, IssueCommands, linked_threads};
use crate::secrets::Credentials;
use crate::service::IssueService;
use crate::{
    HostSettings, azure_issues, forgejo_issues, host_trackers, hosted_trackers, standalone_trackers,
};

/// The `issues.*` and `issueTrackers.*` calls and the two commands that link an
/// issue to a thread.
pub struct IssuesFeature;

/// What the calls ask, made at the first of them: features get their services
/// only after all have registered.
struct Built {
    service: IssueService,
    connections: Arc<Connections>,
}

type Lazy = Arc<LazyLock<Built, Box<dyn FnOnce() -> Built + Send>>>;

fn decode<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
    serde_json::from_value(payload).map_err(|error| RpcError::Die(error.to_string()))
}

/// The hosts' logins as Settings have them, their secrets filled in.
struct Hosts(Arc<dyn SettingsReader>, Want<dyn SecretReader>);

impl HostSettings for Hosts {
    fn host(&self, kind: &str) -> (Value, Value) {
        let settings = self.0.current();
        (
            serde_json::to_value(settings.source_control_hosts.get(kind)).unwrap_or_default(),
            serde_json::to_value(&settings.secret_providers).unwrap_or_default(),
        )
    }

    fn secrets(&self) -> Option<Arc<dyn SecretReader>> {
        self.1.get().cloned()
    }
}

/// What the agents' issue tools ask.
struct Agents(Lazy);

#[async_trait]
impl IssueActions for Agents {
    async fn issues(&self, method: &str, input: Value) -> Result<Value, Value> {
        let service = &self.0.service;
        let text = |key: &str| input[key].as_str().map(str::to_owned);
        let needed = |key: &str| text(key).unwrap_or_default();
        let answer = match method {
            "projectScope" => {
                let (scope, key) = (text("scope"), text("key"));
                service
                    .project_scope(&needed("projectId"), scope.as_deref(), key.as_deref())
                    .await
            }
            "resolveUrl" => {
                let preferred = text("preferredProjectId");
                service
                    .resolve_url(&needed("url"), preferred.as_deref())
                    .await
            }
            "linkMetadata" => {
                service
                    .link_metadata(
                        &needed("projectId"),
                        &needed("tracker"),
                        &needed("host"),
                        &needed("scope"),
                        &needed("key"),
                    )
                    .await
            }
            "list" => service.list(read(input)?).await,
            "detail" => service.detail(read(input)?).await,
            "create" => service.create(read(input)?).await,
            "comment" => service.comment(read(input)?).await,
            "setState" => service.set_state(read(input)?).await,
            other => Err(IssueError::operation(
                "request",
                format!("There is no issue call {other}."),
            )),
        };
        answer.map_err(|error| error.to_value())
    }
}

fn read<T: DeserializeOwned>(input: Value) -> Result<T, Value> {
    serde_json::from_value(input)
        .map_err(|error| IssueError::operation("request", error.to_string()).to_value())
}

/// Registers a call that reads its input and asks the service.
macro_rules! call {
    ($app:ident, $built:ident, $method:literal, $name:ident) => {{
        let built = Arc::clone(&$built);
        $app.unary($method, move |request: RpcRequest| {
            let built = Arc::clone(&built);
            async move {
                let input = decode(request.payload)?;
                built.service.$name(input).await.map_err(RpcError::from)
            }
        });
    }};
}

impl From<ConnectionError> for RpcError {
    fn from(error: ConnectionError) -> Self {
        RpcError::Fail(error.to_value())
    }
}

impl Feature for IssuesFeature {
    fn name(&self) -> &'static str {
        "issues"
    }

    fn register(&self, app: &mut Registry) {
        let shells = app.needs::<dyn ProjectShells>();
        let github = app.needs::<dyn GitHubClient>();
        let env = app.needs::<Env>();
        let store = app.needs::<Store>();
        let options = app.needs::<ServerOptions>();
        let settings = app.needs::<dyn SettingsReader>();
        let secrets = app.wants::<dyn SecretReader>();
        let kept = store.clone();
        let built: Lazy = Arc::new(LazyLock::new(Box::new(move || {
            let env = env.get();
            let store = Store::clone(kept.get());
            let state_dir = options.get().state_dir.clone();
            let credentials = Credentials::new(move || SecretFiles::new(&state_dir));
            let linear = std::env::var("T3CODE_LINEAR_API_URL").ok();
            let trackers = standalone_trackers(
                &Network::shared(),
                &credentials,
                &env.clock,
                linear.as_deref(),
            );
            let mut hosts = vec![github_issues(Arc::clone(github.get()))];
            let tools = Arc::new(Processes) as Arc<dyn Tools>;
            hosts.extend(host_trackers(&tools));
            hosts.push(azure_issues(Arc::clone(&tools), Arc::clone(&env.clock)));
            hosts.extend(hosted_trackers(
                Network::shared(),
                tools,
                Arc::new(Hosts(Arc::clone(settings.get()), secrets.clone())),
                Arc::clone(&env.clock),
                options.get().cwd.to_string_lossy().into_owned(),
            ));
            let variables = std::env::vars_os()
                .filter_map(|(name, value)| {
                    Some((name.into_string().ok()?, value.into_string().ok()?))
                })
                .collect();
            hosts.push(forgejo_issues(variables, Arc::clone(&env.clock)));
            let service =
                IssueService::new(Arc::clone(shells.get()), hosts, Arc::clone(&env.clock))
                    .with_bindable(trackers.clone(), store.clone());
            let connections = Connections::new(
                trackers,
                credentials,
                store,
                Arc::clone(&env.clock),
                Arc::clone(&env.uuids),
            );
            Built {
                service,
                connections,
            }
        })));
        app.provides::<dyn IssueActions>(Arc::new(Agents(Arc::clone(&built))));
        call!(app, built, "issues.list", list);
        call!(app, built, "issues.detail", detail);
        call!(app, built, "issues.comments", comments);
        call!(app, built, "issues.summaries", summaries);
        call!(app, built, "issues.templates", templates);
        call!(app, built, "issues.candidates", candidates);
        call!(app, built, "issues.create", create);
        call!(app, built, "issues.comment", comment);
        call!(app, built, "issues.update", update);
        call!(app, built, "issues.setState", set_state);
        call!(app, built, "issues.react", react);
        let settings = Arc::clone(&built);
        app.unary("issueTrackers.list", move |_: RpcRequest| {
            let built = Arc::clone(&settings);
            async move { built.connections.list().await.map_err(RpcError::from) }
        });
        let settings = Arc::clone(&built);
        app.unary("issueTrackers.connect", move |request: RpcRequest| {
            let built = Arc::clone(&settings);
            async move {
                // The payload holds a key: what cannot be read is not repeated.
                let input = serde_json::from_value(request.payload)
                    .map_err(|_| RpcError::Die("The request could not be read.".to_owned()))?;
                built
                    .connections
                    .connect(input)
                    .await
                    .map_err(RpcError::from)
            }
        });
        let settings = Arc::clone(&built);
        app.unary("issueTrackers.bindProject", move |request: RpcRequest| {
            let built = Arc::clone(&settings);
            async move {
                let input = decode(request.payload)?;
                built
                    .connections
                    .bind_project(input)
                    .await
                    .map_err(RpcError::from)
            }
        });
        app.unary("issues.linkedThreads", move |request: RpcRequest| {
            let store = store.clone();
            async move {
                let issue: ThreadIssueKey = decode(request.payload)?;
                let found = linked_threads(
                    store.get(),
                    issue.tracker.as_str(),
                    issue.host.as_str(),
                    issue.scope.as_str(),
                    issue.key.as_str(),
                );
                found.await.map_err(RpcError::from)
            }
        });
        let commands = Arc::new(IssueCommands);
        for kind in links::TYPES {
            app.command(kind, commands.clone());
        }
        app.slot::<EnvironmentCapabilities>().announce(&[
            "issues",
            "issueLinkedThreads",
            "issueTrackerAccounts",
            "gitLabIssueSummaries",
            // talia's own: `issues.summaries` reads GitHub's too.
            "gitHubIssueSummaries",
        ]);
    }
}
