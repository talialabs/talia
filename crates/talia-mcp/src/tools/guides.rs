//! `write_pull_request_guides` and `read_pull_request_guide`
//! (`toolkits/pullRequests/handlers.ts`). A call names its pull requests; the
//! guides themselves are `talia-pull-requests`', asked through
//! [`PullRequestActions`].

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::{StreamExt as _, stream};
use serde_json::{Map, Value, json};
use talia_app::{Registry, Want};
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::PullRequestActions;
use talia_provider::McpCapability;

use super::access::{Services, id_argument, unavailable};
use super::forge::message_of;
use super::output;
use super::pull_requests::{Target, failure, plain, resolve};
use super::routed::{Check, add_routed_with};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

/// How many runs are started side by side.
const STARTED_AT_ONCE: usize = 4;

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let actions = app.wants::<dyn PullRequestActions>();
    for (name, writes) in [
        ("write_pull_request_guides", true),
        ("read_pull_request_guide", false),
    ] {
        let check = if writes { Check::Writes } else { Check::Reads };
        let tool = GuideTool {
            services: Arc::clone(services),
            actions: actions.clone(),
            name,
            writes,
        };
        add_routed_with(app, services, name, check, plain, tool);
    }
}

struct GuideTool {
    services: Arc<Services>,
    actions: Want<dyn PullRequestActions>,
    name: &'static str,
    writes: bool,
}

/// One pull request a call names (`locateAll`).
struct Located {
    /// Or why the arguments name none.
    target: Result<Target, String>,
    /// The project that is a checkout of its repository.
    project: Option<String>,
}

/// The pull requests a call names, and the calling thread's project.
struct Call {
    located: Vec<Located>,
    caller_project: Option<String>,
}

/// `requireMcpCapability("pull-requests")`: the guide service asks no one, so
/// the tools do.
fn may_read_pull_requests(caller: &Caller) -> Result<(), ToolError> {
    match caller.may(McpCapability::PullRequests) {
        true => Ok(()),
        false => Err(failure(
            "McpCapabilityUnavailableError",
            "MCP credential does not grant the pull-requests capability.",
        )),
    }
}

fn guide_failed(detail: &str) -> ToolError {
    failure("PullRequestGuideFailedError", detail)
}

fn no_project(repository: &str) -> String {
    format!(
        "No project in this environment is a checkout of {repository}, so its pull requests cannot be read here. Add one with t3_project_create."
    )
}

/// `guideFailureDetail`
fn detail_of(error: &Value) -> String {
    error["detail"]
        .as_str()
        .map_or_else(|| message_of(error), str::to_owned)
}

/// `guideReference`
fn reference(project: &str, target: &Target) -> Value {
    json!({
        "projectId": project,
        "host": target.key.host,
        "repository": target.key.repository,
        "number": target.key.number,
    })
}

fn identity_of(target: &Target) -> Value {
    json!({
        "host": target.key.host,
        "repository": target.key.repository,
        "number": target.key.number,
        "url": target.url,
    })
}

impl GuideTool {
    async fn actions(&self, method: &str, input: Value) -> Result<Value, Value> {
        match self.actions.get() {
            Some(actions) => actions.pull_requests(method, input).await,
            None => Err(json!({ "message": "This server reads no pull requests." })),
        }
    }

    /// The project with what its checkout is of, which the list may not know
    /// yet.
    async fn identified(
        &self,
        mut project: OrchestrationProjectShell,
    ) -> OrchestrationProjectShell {
        if project
            .repository_identity
            .as_ref()
            .is_none_or(Option::is_none)
            && let Some(projects) = self.services.projects.get()
        {
            let identity = projects.identity(project.workspace_root.as_str()).await;
            project.repository_identity = Some(identity);
        }
        project
    }

    /// The project that is a checkout of `repository`, the caller's first
    /// (`projectForPullRequest`).
    async fn holding(
        &self,
        host: &str,
        repository: &str,
        preferred: Option<&str>,
    ) -> Option<String> {
        let asked = json!({ "host": host, "repository": repository, "preferred": preferred });
        let found = self.actions("guideProject", asked).await.ok()?;
        found["projectId"].as_str().map(str::to_owned)
    }

    async fn locate_all(
        &self,
        caller: &Arc<Caller>,
        inputs: &[&Map<String, Value>],
    ) -> Result<Call, ToolError> {
        may_read_pull_requests(caller)?;
        let thread = match caller.thread_id() {
            Some(id) => {
                let found = self.services.reads()?.find_thread(id).await;
                found.ok().flatten()
            }
            None => None,
        };
        let listed = match self.services.projects.get() {
            Some(projects) => projects.list().await.map_err(|_| {
                failure(
                    "PullRequestListFailedError",
                    "Could not list the pull request.",
                )
            })?,
            None => Vec::new(),
        };
        let shell = |id: &str| listed.iter().find(|it| it.id.as_str() == id).cloned();
        let caller_project = match thread.and_then(|thread| shell(thread.project_id.as_str())) {
            Some(project) => Some(self.identified(project).await),
            None => None,
        };
        let preferred = caller_project.as_ref().map(|it| it.id.as_str());
        let mut located = Vec::with_capacity(inputs.len());
        for input in inputs {
            // A pull request named by host and repository builds its URL
            // through the project that holds it, which need not be the
            // caller's.
            let held = match (
                id_argument(input, "url"),
                id_argument(input, "host"),
                id_argument(input, "repository"),
            ) {
                (None, Some(host), Some(repository)) => {
                    let held = self.holding(host, repository, preferred).await;
                    held.and_then(|id| shell(&id))
                }
                _ => None,
            };
            let held = match held {
                Some(project) => Some(self.identified(project).await),
                None => None,
            };
            let url_project = held.as_ref().or(caller_project.as_ref());
            let target = resolve(input, url_project).map_err(|error| match error.into() {
                ToolError::Failure { text, .. } => text,
                other => other.to_string(),
            });
            let project = match &target {
                Ok(target) => {
                    let key = &target.key;
                    self.holding(&key.host, &key.repository, preferred).await
                }
                Err(_) => None,
            };
            located.push(Located { target, project });
        }
        Ok(Call {
            located,
            caller_project: preferred.map(str::to_owned),
        })
    }

    async fn write(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let none = Map::new();
        let inputs: Vec<&Map<String, Value>> = input
            .get("pullRequests")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|one| one.as_object().unwrap_or(&none))
            .collect();
        let call = self.locate_all(caller, &inputs).await?;
        let started: Vec<_> = inputs
            .iter()
            .zip(&call.located)
            .map(|(input, one)| self.start(input, one))
            .collect();
        let guides: Vec<Value> = stream::iter(started)
            .buffered(STARTED_AT_ONCE)
            .collect()
            .await;
        Ok(json!({ "guides": guides }))
    }

    /// Starts one guide, and says what came of it.
    async fn start(&self, input: &Map<String, Value>, one: &Located) -> Value {
        let target = match &one.target {
            Ok(target) => target,
            Err(failure) => {
                let text = |key: &str| id_argument(input, key).unwrap_or_default();
                return json!({
                    "host": text("host"),
                    "repository": text("repository"),
                    "number": input.get("number").and_then(Value::as_u64).unwrap_or_default(),
                    "url": text("url"),
                    "outcome": "failed",
                    "detail": failure,
                });
            }
        };
        let (outcome, detail) = match &one.project {
            None => ("failed", Some(no_project(&target.key.repository))),
            Some(project) => {
                let asked = reference(project, target);
                match self.actions("writeReviewGuide", asked).await {
                    Ok(result) if result["started"] == true => ("started", None),
                    Ok(_) => ("running", None),
                    Err(error) => ("failed", Some(detail_of(&error))),
                }
            }
        };
        let mut answer = identity_of(target);
        answer["outcome"] = outcome.into();
        answer["detail"] = detail.into();
        answer
    }

    async fn read(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let call = self.locate_all(caller, &[input]).await?;
        let caller_project = call.caller_project;
        let one = call.located.into_iter().next();
        let one = one.ok_or_else(|| unavailable("no pull request"))?;
        let target = one.target.map_err(|failure| guide_failed(&failure))?;
        // Hosts readable without a checkout are read through the caller's
        // project; the service decides whether the host allows that.
        let own = one.project.is_some();
        let Some(project) = one.project.or(caller_project) else {
            return Err(failure(
                "PullRequestProjectNotFoundError",
                &no_project(&target.key.repository),
            ));
        };
        let asked = reference(&project, &target);
        let found = self.actions("reviewGuide", asked).await;
        let found = found.map_err(|error| {
            let elsewhere = error["_tag"] == "PullRequestUnavailableError"
                && matches!(
                    error["reason"].as_str(),
                    Some("provider-unsupported" | "repository-without-project")
                );
            match !own && elsewhere {
                true => failure(
                    "PullRequestProjectNotFoundError",
                    &no_project(&target.key.repository),
                ),
                false => guide_failed(&detail_of(&error)),
            }
        })?;
        let guide = &found["guide"];
        let head = &found["currentHeadSha"];
        let stale = !guide.is_null() && !head.is_null() && &guide["headSha"] != head;
        let mut answer = identity_of(&target);
        for key in ["guide", "run", "currentHeadSha"] {
            answer[key] = found[key].clone();
        }
        answer["stale"] = stale.into();
        Ok(answer)
    }
}

#[async_trait]
impl Tool for GuideTool {
    fn is_available(&self) -> bool {
        self.actions.get().is_some() && self.services.reads.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let result = if self.writes {
            // On top of the check that the caller's turn runs.
            let calling = self.services.writing_caller(&call.caller, None).await;
            let calling = calling.map_err(plain)?;
            calling
                .not_linked("start work here that is not its link's")
                .map_err(plain)?;
            self.write(&call.caller, &call.arguments).await?
        } else {
            self.read(&call.caller, &call.arguments).await?
        };
        Ok(output(self.name, &result))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use axum::http::HeaderMap;
    use talia_model::{ProviderInstanceId, ThreadId};

    use super::*;
    use crate::caller::Who;
    use crate::exposure::Exposure;
    use crate::registry::Grant;

    #[test]
    fn an_agent_without_the_capability_names_no_pull_request() {
        let caller = |capabilities: BTreeSet<McpCapability>| Caller {
            who: Who::Agent(Arc::new(Grant {
                credential_id: "one".to_owned(),
                thread_id: ThreadId::new("thread").unwrap(),
                instance_id: ProviderInstanceId::new("codex").unwrap(),
                subagent: false,
                capabilities,
                issued_at: 0,
            })),
            thread_groups: false,
            workflows: false,
            agent_feedback: false,
            feedback_offered: false,
            origin: None,
            exposure: Exposure::read(&HeaderMap::new()),
            input: None,
        };
        let has = BTreeSet::from([McpCapability::PullRequests]);
        assert!(may_read_pull_requests(&caller(has)).is_ok());
        let without = BTreeSet::from([McpCapability::Orchestration]);
        let refused = may_read_pull_requests(&caller(without));
        assert!(matches!(
            refused,
            Err(ToolError::Failure { tag, .. }) if tag == "McpCapabilityUnavailableError"
        ));
    }
}
