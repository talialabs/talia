//! The tasks as the agent tools reach them (`ScheduledTaskTools`).

use async_trait::async_trait;
use serde_json::Value;
use talia_contracts_rpc::{ScheduledTask, ScheduledTaskUpsertInput};
use talia_kernel::{ScheduledTaskRan, ScheduledTaskTools};

use crate::service::Schedules;

#[async_trait]
impl ScheduledTaskTools for Schedules {
    async fn list_tasks(&self) -> Result<Vec<Value>, String> {
        let list = self.list().await.map_err(|error| error.message)?;
        list.tasks.iter().map(encoded).collect()
    }

    async fn save_task(&self, input: Value) -> Result<Value, String> {
        let invalid = |error: String| format!("Invalid scheduled task: {error}");
        let schema = talia_schema::schema("rpc:scheduledTasks.upsert:payload")
            .ok_or_else(|| invalid("no schema".to_owned()))?;
        let input = schema
            .decode(&input)
            .map_err(|error| invalid(error.to_string()))?;
        let input: ScheduledTaskUpsertInput =
            serde_json::from_value(input).map_err(|error| invalid(error.to_string()))?;
        let task = self.upsert(input).await.map_err(|error| error.message)?;
        encoded(&task)
    }

    async fn delete_task(&self, task_id: &str) -> Result<(), String> {
        self.delete(task_id).await.map_err(|error| error.message)
    }

    async fn run_task_now(&self, task_id: &str) -> Result<ScheduledTaskRan, String> {
        let ran = self.run_now(task_id).await.map_err(|error| error.message)?;
        Ok(ScheduledTaskRan {
            task: encoded(&ran.task)?,
            thread_id: ran.thread_id,
            dispatch_failed: ran.dispatch_failed,
        })
    }

    fn arrived(&self) {
        self.notify();
    }
}

fn encoded(task: &ScheduledTask) -> Result<Value, String> {
    serde_json::to_value(task).map_err(|error| error.to_string())
}
