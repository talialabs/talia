//! The launch the server makes by itself, for a scheduled task
//! (`ServerLaunches`).

use async_trait::async_trait;
use talia_kernel::{ServerLaunch, ServerLaunches};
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
            scheduled_task_id,
        };
        let launched = self.launch_as(input, Some(server)).await.map_err(told)?;
        launched["threadId"]
            .as_str()
            .and_then(|id| ThreadId::new(id).ok())
            .ok_or_else(|| "The launch named no thread.".to_owned())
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
