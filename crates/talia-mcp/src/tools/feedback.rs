//! `t3_feedback` (`toolkits/feedback`): a report about the app, which
//! `talia-feedback` keeps here or shows to the user first. Nothing is sent.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Need, Registry, Want};
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::{AgentFeedback, FeedbackDraft, FeedbackRefusal, FeedbackThread};
use talia_model::RunId;

use super::access::{Services, text, unavailable};
use super::output;
use super::routed::{Check, add_routed};
use crate::caller::FEEDBACK_COMMAND;
use crate::catalogue::DEFINITIONS;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput, Tools};

struct Feedback {
    services: Arc<Services>,
    tools: Need<Tools>,
    reports: Want<dyn AgentFeedback>,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let tool = Feedback {
        services: Arc::clone(services),
        tools: app.needs(),
        reports: app.wants(),
    };
    add_routed(app, services, "t3_feedback", Check::Writes, tool);
}

#[async_trait]
impl Tool for Feedback {
    fn is_available(&self) -> bool {
        self.reports.get().is_some() && self.services.reads.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let caller = &call.caller;
        let calling = self.services.acting_caller(caller).await?;
        calling.not_linked("submit feedback")?;
        let draft = FeedbackDraft {
            thread: match caller.thread_id() {
                Some(id) => self.thread(id.as_str()).await?,
                None => None,
            },
            input: Value::Object(call.arguments.clone()),
            from_cli: caller
                .outside()
                .is_some_and(|client| client.label == FEEDBACK_COMMAND),
            tool_names: self.tool_names(),
        };
        let reports = self.reports.get();
        let reports = reports.ok_or_else(|| unavailable("no feedback"))?;
        let report = reports.submit(draft).await;
        let report = report.map_err(|refusal| match refusal {
            FeedbackRefusal::Invalid(why) => ToolError::orchestrator("invalid_request", why),
            FeedbackRefusal::Failed(why) => ToolError::orchestrator("orchestration_error", why),
        })?;
        Ok(output("t3_feedback", &report))
    }
}

/// What a project is called and where it is.
pub(super) fn names_of(project: &OrchestrationProjectShell) -> serde_json::Result<Vec<String>> {
    let project = serde_json::to_value(project)?;
    let identity = &project["repositoryIdentity"];
    let mut names: Vec<String> = [
        &project["workspaceRoot"],
        &project["title"],
        &identity["locator"]["remoteUrl"],
        &identity["origin"]["remoteUrl"],
        &identity["webUrl"],
        &identity["canonicalKey"],
    ]
    .into_iter()
    .filter_map(|value| value.as_str().map(str::to_owned))
    .collect();
    let owner = identity["owner"].as_str().zip(identity["name"].as_str());
    names.extend(owner.map(|(owner, name)| format!("{owner}/{name}")));
    Ok(names)
}

impl Feedback {
    /// The names a report may be about: those behind a flag only when it brought them.
    fn tool_names(&self) -> Vec<String> {
        let tools = self.tools.get();
        let names = DEFINITIONS.iter().map(|tool| tool.name.as_str());
        let names = names.filter(|name| !name.starts_with("t3_widget_") || tools.offers(name));
        names.map(str::to_owned).collect()
    }

    async fn thread(&self, id: &str) -> Result<Option<FeedbackThread>, ToolError> {
        let shell = self.services.shell(id).await.map_err(unavailable)?;
        let Some(shell) = shell else {
            return Ok(None);
        };
        let mut private: Vec<String> = ["projectId", "worktreePath", "branch"]
            .into_iter()
            .filter_map(|key| text(&shell, key).map(str::to_owned))
            .collect();
        if let Some(projects) = self.services.projects.get() {
            let projects = projects.list().await.map_err(unavailable)?;
            let project = projects
                .iter()
                .find(|project| text(&shell, "projectId") == Some(project.id.as_str()));
            if let Some(project) = project {
                private.extend(names_of(project).map_err(unavailable)?);
            }
        }
        let run = text(&shell, "activeRunId");
        Ok(Some(FeedbackThread {
            id: id.to_owned().try_into().map_err(unavailable)?,
            active_run_id: run.and_then(|run| RunId::try_from(run.to_owned()).ok()),
            private,
        }))
    }
}
