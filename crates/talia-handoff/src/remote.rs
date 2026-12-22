//! What a move asks of the linked environment, as the thread's own agent would
//! over the link (`PeerForwarding.ts`), and which project there is the same as
//! the thread's (`ThreadHandoff.ts`, `inspectRemoteProject`).

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use talia_kernel::{AgentToolFailure, LinkedCall};
use talia_model::{ProjectId, Thread};

use crate::refusal::Refusal;
use crate::service::Moves;

const PAGE: u64 = 100;

/// A refusal of the other environment, as the move reports it.
pub(crate) fn refused_there(failure: &AgentToolFailure) -> Refusal {
    let message = if refuses_argument(failure, "scratch") {
        "Update T3 Code on the other machine before moving a No project thread."
    } else if refuses_argument(failure, "subagentBranches") {
        "Update T3 Code on the other machine before moving a thread with subagent branches."
    } else {
        &failure.message
    };
    let cause = json!({ "name": "OrchestratorMcpFailure", "message": failure.message });
    Refusal::failed(message).because(cause)
}

/// An older peer says which argument it does not know.
pub(crate) fn refuses_argument(failure: &AgentToolFailure, name: &str) -> bool {
    if failure.code != "invalid_request" {
        return false;
    }
    let listed = || {
        let rest = failure
            .message
            .strip_prefix("Invalid parameters for tool 't3_thread_import': Unknown argument")?;
        let rest = rest.strip_prefix('s').unwrap_or(rest).strip_prefix(' ')?;
        let (listed, _) = rest.split_once(". Accepted arguments: ")?;
        Some(listed.split(", ").any(|it| it == format!("\"{name}\"")))
    };
    listed() == Some(true)
}

/// A project there that could take the thread.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Choice {
    pub id: String,
    pub title: Value,
    pub workspace_root: Value,
}

/// What the other environment has for the thread's project.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Found {
    pub project_id: Option<String>,
    pub reason: Option<String>,
    /// Set when the user has to choose.
    pub choices: Option<Vec<Choice>>,
}

impl Moves {
    /// Runs a tool of `environment` for `thread`.
    pub async fn ask(
        &self,
        thread: &Thread,
        environment: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, AgentToolFailure> {
        let failed = |refusal: Refusal| AgentToolFailure {
            code: "orchestration_error",
            message: refusal.message,
        };
        let here = self.environment_id().await.map_err(failed)?;
        let Value::Object(arguments) = arguments else {
            return Err(AgentToolFailure {
                code: "invalid_request",
                message: "Arguments are an object.".to_owned(),
            });
        };
        let arguments: Map<String, Value> = arguments;
        let linked = self.linked().map_err(failed)?;
        linked
            .call(LinkedCall {
                environment_id: environment.to_owned(),
                tool: tool.to_owned(),
                arguments,
                runtime_mode: thread.runtime_mode,
                interaction_mode: thread.interaction_mode,
                sender: Some(json!({
                    "environmentId": here,
                    "threadId": thread.id,
                    "title": thread.title,
                })),
                request_namespace: format!("handoff:{}", thread.id),
                follower: None,
            })
            .await
    }

    /// The project there with the repository of the project here.
    pub async fn same_project(
        &self,
        thread: &Thread,
        environment: &str,
    ) -> Result<Found, Refusal> {
        let projects = self.services.projects.get();
        let root = projects.workspace_root(&thread.project_id).await;
        let key = match root.ok().flatten() {
            Some(root) => projects.repository_key(&root).await,
            None => None,
        };
        let Some(key) = key else {
            return Ok(Found {
                project_id: None,
                reason: Some("Choose the destination project for this thread.".to_owned()),
                choices: None,
            });
        };
        let mut matches: Vec<Choice> = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = 0;
        loop {
            let arguments = json!({ "limit": PAGE, "cursor": cursor });
            let page = self
                .ask(thread, environment, "t3_project_list", arguments)
                .await
                .map_err(|failure| refused_there(&failure))?;
            for project in page["projects"].as_array().into_iter().flatten() {
                let same = project["repositoryIdentity"]["canonicalKey"].as_str() == Some(&key);
                let Some(id) = project["id"].as_str() else {
                    continue;
                };
                if same && seen.insert(id.to_owned()) {
                    matches.push(Choice {
                        id: id.to_owned(),
                        title: project["title"].clone(),
                        workspace_root: project["workspaceRoot"].clone(),
                    });
                }
            }
            // A page that does not move on would be asked for without end.
            match page["nextCursor"].as_u64() {
                Some(next) if next > cursor => cursor = next,
                _ => break,
            }
        }
        if let [only] = matches.as_slice() {
            return Ok(Found {
                project_id: Some(only.id.clone()),
                reason: None,
                choices: None,
            });
        }
        let reason = if matches.is_empty() {
            format!("No project there has this repository ({key}). Add it there first.")
        } else {
            let titles: Vec<&str> = matches.iter().filter_map(|it| it.title.as_str()).collect();
            format!(
                "Several projects there have this repository; pick one: {}.",
                titles.join(", ")
            )
        };
        Ok(Found {
            project_id: None,
            reason: Some(reason),
            choices: (matches.len() > 1).then_some(matches),
        })
    }

    /// Where the thread goes. `None` moves a folder without a project, which
    /// gets one there.
    pub async fn destination(
        &self,
        thread: &Thread,
        environment: &str,
        requested: Option<ProjectId>,
    ) -> Result<Option<ProjectId>, Refusal> {
        if self.moves_as_folder(thread).await {
            return Ok(None);
        }
        if requested.is_some() {
            return Ok(requested);
        }
        let found = self.same_project(thread, environment).await?;
        let id = found.project_id.and_then(|id| ProjectId::new(id).ok());
        match id {
            Some(id) => Ok(Some(id)),
            None => Err(Refusal::project_required(
                found.reason.unwrap_or_default(),
            )),
        }
    }

    /// Whether the thread has a folder of its own that is no Git checkout: the
    /// files of a thread without a project. A scratch folder that has become a
    /// checkout still moves with its history.
    pub async fn moves_as_folder(&self, thread: &Thread) -> bool {
        let Some(worktree) = &thread.worktree_path else {
            return false;
        };
        let Some(scratch) = self.services.scratch.get() else {
            return false;
        };
        scratch.is_scratch_project(&thread.project_id).await
            && !self.can_pack(worktree.as_str()).await
    }
}
