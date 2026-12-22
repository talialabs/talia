//! What this crate adds to the server.

use std::sync::{Arc, LazyLock};

use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_app::{EnvironmentCapabilities, Feature, Registry, RpcError, RpcRequest};
use talia_contracts_rpc::ThreadIssueKey;
use talia_kernel::{Env, OrchestrationRegistry};
use talia_pull_requests::GitHubClient;
use talia_shell::ProjectShells;
use talia_store::Store;

use crate::github::github_issues;
use crate::links::{self, IssueCommands, linked_threads};
use crate::service::IssueService;

/// The `issues.*` calls and the two commands that link an issue to a thread.
pub struct IssuesFeature;

/// Made at its first use: features get their services only after all have
/// registered.
type Lazy = Arc<LazyLock<IssueService, Box<dyn FnOnce() -> IssueService + Send>>>;

fn decode<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
    serde_json::from_value(payload).map_err(|error| RpcError::Die(error.to_string()))
}

/// Registers a call that reads its input and asks the service.
macro_rules! call {
    ($app:ident, $service:ident, $method:literal, $name:ident) => {{
        let service = Arc::clone(&$service);
        $app.unary($method, move |request: RpcRequest| {
            let service = Arc::clone(&service);
            async move {
                let input = decode(request.payload)?;
                service.$name(input).await.map_err(RpcError::from)
            }
        });
    }};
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
        let service: Lazy = Arc::new(LazyLock::new(Box::new(move || {
            IssueService::new(
                Arc::clone(shells.get()),
                vec![github_issues(Arc::clone(github.get()))],
                Arc::clone(&env.get().clock),
            )
        })));
        call!(app, service, "issues.list", list);
        call!(app, service, "issues.detail", detail);
        call!(app, service, "issues.comments", comments);
        call!(app, service, "issues.summaries", summaries);
        call!(app, service, "issues.templates", templates);
        call!(app, service, "issues.candidates", candidates);
        call!(app, service, "issues.create", create);
        call!(app, service, "issues.comment", comment);
        call!(app, service, "issues.update", update);
        call!(app, service, "issues.setState", set_state);
        call!(app, service, "issues.react", react);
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
        app.slot::<EnvironmentCapabilities>()
            .announce(&["issues", "issueLinkedThreads"]);
    }
}
