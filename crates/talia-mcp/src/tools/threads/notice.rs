//! `notifyOnCompletion` of `t3_thread_launch` (`notifyWhenLaunchEnds`): the
//! caller is told when the launched thread's run ends. Like upstream's, the
//! wait is forgotten when the server stops.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_kernel::DelegatedTasks;
use talia_model::{ClientCommand, RunId, ThreadId};
use talia_prims::clock;

use super::Services;
use crate::caller::Caller;
use crate::tool::ToolError;
use crate::tools::access::unavailable;

/// `NOTICE_WAIT_MS`.
const LONGEST: Duration = Duration::from_secs(24 * 60 * 60);
const EVERY: Duration = Duration::from_secs(1);
/// How long one wait in a linked environment lasts.
const ONE_WAIT_THERE_MS: u64 = 45_000;

pub(in crate::tools) struct Launched {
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
            let (thread, run) = (launched.thread.clone(), launched.run.clone());
            let ended = async {
                let status = services.work_end(&delegated, thread, run, EVERY).await?;
                Ok(status.map(|status| status.as_str().to_owned()))
            };
            services.notice(ended, &launched, None).await;
        });
    }

    /// The same for a thread launched in a linked environment.
    pub(in crate::tools) fn notify_when_ended_there(
        self: &Arc<Self>,
        caller: Arc<Caller>,
        environment: String,
        launched: Launched,
    ) {
        let services = Arc::clone(self);
        tokio::spawn(async move {
            let ended = services.end_there(&caller, &environment, &launched);
            services.notice(ended, &launched, Some(&environment)).await;
        });
    }

    async fn end_there(
        &self,
        caller: &Arc<Caller>,
        environment: &str,
        launched: &Launched,
    ) -> Result<Option<String>, ToolError> {
        let arguments = Map::from_iter([
            ("threadId".to_owned(), json!(launched.thread)),
            ("runId".to_owned(), json!(launched.run)),
            ("timeoutMs".to_owned(), json!(ONE_WAIT_THERE_MS)),
            ("untilDelegatedWorkSettled".to_owned(), json!(true)),
        ]);
        loop {
            let wait = self.call_there(caller, environment, "t3_thread_wait", arguments.clone());
            let waited = wait.await?;
            if waited["timedOut"] != Value::Bool(true) {
                let status = waited["resultRun"]["status"].as_str();
                let status = status.or(waited["status"].as_str());
                return Ok(status.map(str::to_owned));
            }
            self.env.get().clock.sleep(EVERY).await;
        }
    }

    async fn notice(
        &self,
        ended: impl Future<Output = Result<Option<String>, ToolError>>,
        launched: &Launched,
        environment: Option<&str>,
    ) {
        let time = Arc::clone(&self.env.get().clock);
        let told = match clock::timeout(time.as_ref(), LONGEST, ended).await {
            Some(Ok(Some(status))) => self.tell(launched, environment, &status).await,
            Some(Err(error)) => Err(error),
            Some(Ok(None)) | None => Ok(()),
        };
        if let Err(error) = told {
            tracing::warn!(%error, "an agent was not told that its launch ended");
        }
    }

    async fn tell(
        &self,
        launched: &Launched,
        environment: Option<&str>,
        status: &str,
    ) -> Result<(), ToolError> {
        let Launched {
            caller,
            thread,
            run,
            link,
        } = launched;
        // An archived or deleted caller is not woken.
        let found = self.reads()?.find_thread(caller).await;
        let awake = found
            .map_err(unavailable)?
            .is_some_and(|it| it.deleted_at.is_none() && it.archived_at.is_none());
        if !awake {
            return Ok(());
        }
        let outcome = match status {
            "completed" | "failed" => status,
            "cancelled" | "interrupted" => "cancelled",
            _ => "unknown",
        };
        let key = format!("{}:{thread}:{run}", environment.unwrap_or("here"));
        let place = environment.map(|id| format!(" environmentId {id}"));
        let place = place.unwrap_or_default();
        let command = json!({
            "type": "message.dispatch",
            "commandId": format!("server:launch-notice:{key}"),
            "threadId": caller,
            "messageId": format!("message:launch-notice:{key}"),
            "text": format!(
                "The thread you launched, {link}, ended: {status}. Read it with t3_thread_read threadId {thread}{place}."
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
