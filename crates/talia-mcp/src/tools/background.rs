//! `t3_background_wait`: which background commands keep the thread working
//! (`ThreadManagementService.awaitBackgroundTasks`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_kernel::{Reads, RecordFilter, Sessions};
use talia_model::RecordField;
use talia_prims::{clock, js};
use talia_provider::AwaitTasks;

use super::access::Services;
use super::{output, user_action};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

const LONGEST_MARK: Duration = Duration::from_secs(15);
const NO_SESSION: &str = "This thread has no live provider session.";
const UNSUPPORTED: &str = "This provider cannot mark background work as awaited.";
const NO_USER_ACTION: &str = "This provider keeps the thread Working while it waits, so it cannot show that the wait needs the user. Nothing was marked. Tell the user in your message what they must do, then call again without `needsUserAction`.";
const FAILED: &str = "Failed to update the awaited background work.";
const UNMATCHED: &str = "None of these IDs is running background work on this thread, so this request registers no wait for them. If the task already finished, read its output now. Otherwise pass the task ID of a background command or Monitor you started. Subagent, Agent tool, and Workflow runs already keep the thread working until they finish, and delegate_task IDs don't go here either.";

pub(super) struct BackgroundWait {
    pub services: Arc<Services>,
    pub reads: Want<dyn Reads>,
    pub sessions: Want<dyn Sessions>,
}

fn refused(message: &str) -> ToolError {
    ToolError::orchestrator("orchestration_error", message)
}

impl BackgroundWait {
    async fn mark(&self, call: &ToolCall) -> Result<Value, ToolError> {
        let thread = &call.caller.agent()?.thread_id;
        let task_ids: Vec<String> = { call.arguments.get("taskIds") }
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|id| js::trim(id).to_owned())
            .collect();
        let flag = |name| call.arguments.get(name).and_then(Value::as_bool);
        let awaited = flag("waiting").unwrap_or(true);
        let needs_user_action = awaited && flag("needsUserAction") == Some(true);
        // What takes a mark back says nothing any more.
        let user_action = match awaited {
            true => user_action::read(&call.arguments, needs_user_action)
                .map_err(|why| ToolError::orchestrator("invalid_request", why))?,
            false => None,
        };

        let (Some(reads), Some(sessions)) = (self.reads.get(), self.sessions.get()) else {
            return Err(refused(NO_SESSION));
        };
        let fields = [RecordField::ProviderThreads];
        let records = reads.thread_records(thread, &fields, RecordFilter::default());
        let records = records.await.map_err(|_| refused(NO_SESSION))?;
        let active = records.thread.active_provider_thread_id.as_ref();
        let provider_thread = records
            .provider_threads
            .into_iter()
            .find(|it| Some(&it.id) == active && it.app_thread_id.as_ref() == Some(thread));
        let provider_thread = provider_thread.filter(|_| records.thread.deleted_at.is_none());
        let Some(provider_thread) = provider_thread else {
            return Err(refused(NO_SESSION));
        };
        let Some(session) = provider_thread.provider_session_id.as_ref() else {
            return Err(refused(NO_SESSION));
        };
        let Some(runtime) = sessions.get(session).await else {
            return Err(refused(NO_SESSION));
        };
        let features = runtime.features();
        if !features.await_background_tasks {
            return Err(ToolError::orchestrator("invalid_request", UNSUPPORTED));
        }
        if needs_user_action && features.holds_turn_for_background_wait {
            return Err(ToolError::orchestrator("invalid_request", NO_USER_ACTION));
        }

        let marking = runtime.await_background_tasks(AwaitTasks {
            provider_thread,
            task_ids: task_ids.clone(),
            awaited,
            needs_user_action,
            user_action,
        });
        let env = self.services.env.get();
        let marked = clock::timeout(env.clock.as_ref(), LONGEST_MARK, marking).await;
        let marked = match marked {
            Some(Ok(marked)) => marked,
            Some(Err(error)) => {
                tracing::warn!(%error, "Could not mark background work as awaited");
                return Err(refused(FAILED));
            }
            None => return Err(refused(FAILED)),
        };
        // Taking back a mark that is not there is no error.
        let matched = marked.unwrap_or_default();
        if awaited && matched.is_empty() {
            return Err(ToolError::orchestrator("task_not_found", UNMATCHED));
        }
        let unmatched: Vec<&String> = { task_ids.iter() }
            .filter(|id| !matched.contains(id))
            .collect();
        Ok(json!({ "matched": matched, "unmatched": unmatched }))
    }
}

#[async_trait]
impl Tool for BackgroundWait {
    fn is_available(&self) -> bool {
        self.reads.get().is_some() && self.sessions.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.services.caller(&call.caller).await?;
        let result = self.mark(&call).await?;
        Ok(output("t3_background_wait", &result))
    }
}
