//! The launches other parts of the server ask for: a scheduled task's and an
//! agent's (`ServerLaunches`).

use async_trait::async_trait;
use serde_json::Value;
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2ThreadLaunchInput as LaunchInput,
};
use talia_git::Invoke;
use talia_kernel::{
    AgentLaunch, AgentLaunchError, DispatchError, LinkedLaunch, ServerLaunch, ServerLaunches,
    WorkflowLaunch,
};
use talia_model::ThreadId;

use crate::error::{LaunchError, Underlying};
use crate::launch::Launcher;
use crate::strategy::ServerFields;

#[async_trait]
impl ServerLaunches for Launcher {
    async fn launch_for_server(&self, launch: ServerLaunch) -> Result<ThreadId, String> {
        let ServerLaunch {
            input,
            created_by,
            scheduled_task_id,
        } = launch;
        let server = ServerFields {
            created_by,
            scheduled_task_id: Some(scheduled_task_id),
            sender_thread_id: None,
            link: LinkedLaunch::default(),
            tool_overrides: None,
            title_renamed: true,
            output_schema: None,
            workflow_run: None,
            review_pull_request: None,
        };
        let launched = self.launch_as(input, Some(server)).await.map_err(told)?;
        thread_of(&launched)
    }

    async fn launch_for_system(&self, input: LaunchInput) -> Result<ThreadId, String> {
        let server = ServerFields {
            created_by: Actor::System,
            scheduled_task_id: None,
            sender_thread_id: None,
            link: LinkedLaunch::default(),
            tool_overrides: None,
            title_renamed: false,
            output_schema: None,
            workflow_run: None,
            review_pull_request: None,
        };
        let launched = self.launch_as(input, Some(server)).await.map_err(told)?;
        thread_of(&launched)
    }

    async fn launch_for_workflow(&self, launch: WorkflowLaunch) -> Result<ThreadId, String> {
        let WorkflowLaunch {
            input,
            output_schema,
            origin,
        } = launch;
        let server = ServerFields {
            created_by: Actor::System,
            scheduled_task_id: None,
            sender_thread_id: None,
            link: LinkedLaunch::default(),
            tool_overrides: None,
            title_renamed: true,
            output_schema,
            workflow_run: Some(origin),
            review_pull_request: None,
        };
        let launched = self.launch_as(input, Some(server)).await.map_err(told)?;
        thread_of(&launched)
    }

    async fn launch_for_agent(&self, launch: AgentLaunch) -> Result<Value, AgentLaunchError> {
        let AgentLaunch {
            input,
            sender_thread_id,
            tool_overrides,
            link,
            output_schema,
            review_pull_request,
        } = launch;
        let server = ServerFields {
            created_by: Actor::Agent,
            scheduled_task_id: None,
            sender_thread_id,
            link,
            tool_overrides,
            title_renamed: input.generate_title.flatten() != Some(true),
            output_schema,
            workflow_run: None,
            review_pull_request,
        };
        let launched = self.launch_as(input, Some(server)).await;
        launched.map_err(refused)
    }

    async fn registered_worktree(&self, root: &str, path: &str) -> Option<String> {
        let listed = self
            .git_line(root, &["worktree", "list", "--porcelain"])
            .await?;
        let real = async |path: &str| tokio::fs::canonicalize(path).await.ok();
        let requested = real(path).await?;
        for candidate in listed.lines().filter_map(|it| it.strip_prefix("worktree ")) {
            if real(candidate).await.as_ref() == Some(&requested) {
                return Some(candidate.to_owned());
            }
        }
        None
    }

    async fn default_worktree_base(&self, root: &str) -> Option<String> {
        if let Some(base) = self.remote_default(root).await {
            return Some(base);
        }
        let folder = root.as_ref();
        match self.git().detect_repository(folder).await {
            Ok(None) => return Some("HEAD".to_owned()),
            Ok(Some(_)) => {}
            Err(_) => return None,
        }
        // A checkout with no commit or a detached HEAD has no branch to start from.
        if self.git().has_no_commits(folder).await.ok()? {
            return Some("HEAD".to_owned());
        }
        let branch = self.git().current_branch(folder).await.ok()?;
        Some(branch.unwrap_or_else(|| "HEAD".to_owned()))
    }
}

impl Launcher {
    /// What git prints, or `None` when it fails.
    async fn git_line(&self, root: &str, arguments: &[&str]) -> Option<String> {
        let invoke = Invoke::new("talia-launch.agent", root.as_ref(), arguments);
        let done = self.git().run(invoke).await.ok()?;
        Some(done.stdout)
    }

    /// `<remote>/<branch>` of the primary remote's default branch.
    async fn remote_default(&self, root: &str) -> Option<String> {
        let remotes = self.git_line(root, &["remote"]).await?;
        let mut names = remotes.lines().map(str::trim).filter(|it| !it.is_empty());
        let first = names.clone().next()?;
        let remote = names.find(|name| *name == "origin").unwrap_or(first);
        let head = format!("refs/remotes/{remote}/HEAD");
        let branch = self.git_line(root, &["symbolic-ref", &head]).await?;
        let branch = branch
            .trim()
            .strip_prefix(&format!("refs/remotes/{remote}/"))?;
        Some(format!("{remote}/{branch}"))
    }
}

fn thread_of(launched: &Value) -> Result<ThreadId, String> {
    launched["threadId"]
        .as_str()
        .and_then(|id| ThreadId::new(id).ok())
        .ok_or_else(|| "The launch named no thread.".to_owned())
}

/// What the agent's tool makes of a failed launch.
fn refused(error: LaunchError) -> AgentLaunchError {
    match error {
        LaunchError::Attachment(message) => AgentLaunchError::Attachment(message),
        LaunchError::ProviderDisabled { .. } => AgentLaunchError::Refused(error.to_string()),
        LaunchError::Refused(refusal) => AgentLaunchError::Worktree(refusal),
        LaunchError::Operation {
            cause: Underlying::Dispatch(cause),
            ..
        } if matches!(*cause, DispatchError::AboveCeiling { .. }) => {
            AgentLaunchError::Refused(cause.to_string())
        }
        _ => AgentLaunchError::Unavailable,
    }
}

/// What a run's history says (`dispatchErrorMessage`): a step's own short
/// reason, or the error.
fn told(error: LaunchError) -> String {
    match error {
        LaunchError::Operation {
            cause: Underlying::Text(reason),
            ..
        } => reason.to_owned(),
        error => error.to_string(),
    }
}
