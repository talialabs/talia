//! `notifyOnCompletion` of `t3_thread_launch` (`notifyWhenLaunchEnds`): the
//! caller is told when the launched thread's run ends. Like upstream's, the
//! wait is forgotten when the server stops.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use talia_kernel::DelegatedTasks;
use talia_model::{ClientCommand, RunId, RunStatus, ThreadId};
use talia_prims::clock;

use super::Services;
use crate::tool::ToolError;
use crate::tools::access::unavailable;

/// `NOTICE_WAIT_MS`.
const LONGEST: Duration = Duration::from_secs(24 * 60 * 60);
const EVERY: Duration = Duration::from_secs(1);

pub(super) struct Launched {
    pub caller: ThreadId,
    pub thread: ThreadId,
    pub run: RunId,
    pub link: String,
}

impl Services {
    /// Sends the notice once the run has ended. Nothing waits for it.
    pub(super) fn notify_when_ended(
        self: &Arc<Self>,
        delegated: Arc<dyn DelegatedTasks>,
        launched: Launched,
    ) {
        let services = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(error) = services.notice(&delegated, &launched).await {
                tracing::warn!(%error, "an agent was not told that its launch ended");
            }
        });
    }

    async fn notice(
        &self,
        delegated: &Arc<dyn DelegatedTasks>,
        launched: &Launched,
    ) -> Result<(), ToolError> {
        let Launched {
            caller,
            thread,
            run,
            link,
        } = launched;
        let time = Arc::clone(&self.env.get().clock);
        let ended = self.work_end(delegated, thread.clone(), run.clone(), EVERY);
        let Some(status) = clock::timeout(time.as_ref(), LONGEST, ended).await else {
            return Ok(());
        };
        let Some(status) = status? else {
            return Ok(());
        };
        // An archived or deleted caller is not woken.
        let found = self.reads()?.find_thread(caller).await;
        let awake = found
            .map_err(unavailable)?
            .is_some_and(|it| it.deleted_at.is_none() && it.archived_at.is_none());
        if !awake {
            return Ok(());
        }
        let outcome = match status {
            RunStatus::Completed => "completed",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled | RunStatus::Interrupted => "cancelled",
            _ => "unknown",
        };
        let status = status.as_str();
        let key = format!("here:{thread}:{run}");
        let command = json!({
            "type": "message.dispatch",
            "commandId": format!("server:launch-notice:{key}"),
            "threadId": caller,
            "messageId": format!("message:launch-notice:{key}"),
            "text": format!(
                "The thread you launched, {link}, ended: {status}. Read it with t3_thread_read threadId {thread}."
            ),
            "notification": {
                "source": { "kind": "system", "launchedThreadId": thread },
                "outcome": outcome,
                "summary": format!("Launched thread {status}"),
            },
            "attachments": [],
            "dispatchMode": { "type": "queue_after_active" },
            "createdBy": "agent",
            "creationSource": "server",
        });
        let command: ClientCommand = serde_json::from_value(command).map_err(unavailable)?;
        let dispatcher = self.dispatcher.get();
        let dispatcher = dispatcher.ok_or_else(|| unavailable("no dispatcher"))?;
        let sent = dispatcher
            .dispatch(command.into(), Default::default())
            .await;
        sent.map_err(unavailable)?;
        Ok(())
    }
}
