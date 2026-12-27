//! `t3_feedback` (`toolkits/feedback`): a report about the app, which
//! `talia-feedback` keeps here or shows to the user first. Nothing is sent.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value};
use talia_agent_names as names;
use talia_app::{Need, Registry, Want};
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
            input: Value::Object(stored_subject(call.arguments.clone())),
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

/// An agent names a tool or a command as it knows them; a report has their
/// stored names.
fn stored_subject(mut arguments: Map<String, Value>) -> Map<String, Value> {
    if let Some(Value::String(subject)) = arguments.get_mut("subject") {
        let said = subject.trim();
        let stored = match said.strip_prefix("talia") {
            Some(command) if command.is_empty() || command.starts_with(' ') => {
                format!("t3{command}")
            }
            _ => names::stored(&names::stored_label(said)).to_owned(),
        };
        *subject = stored;
    }
    arguments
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
                private.extend(talia_shell::project_names(project).map_err(unavailable)?);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subject_has_its_stored_name() {
        for (said, stored) in [
            ("thread_send", "t3_thread_send"),
            ("mcp__talia__thread_queue", "mcp__t3-code__t3_queue"),
            ("t3_thread_send", "t3_thread_send"),
            ("preview_open", "preview_open"),
            ("talia thread list", "t3 thread list"),
            ("talia", "t3"),
            ("general", "general"),
        ] {
            let mut arguments = Map::new();
            arguments.insert("subject".into(), said.into());
            assert_eq!(stored_subject(arguments)["subject"], stored);
        }
    }
}
