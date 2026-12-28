//! A question of the thread there wakes its parent here, once. An answer takes
//! the wake back while it still waits (`syncQuestions`, `peer/remoteQuestion.ts`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::json;
use talia_kernel::RecordFilter;
use talia_model::*;

use super::{Failed, Tasks, encoded, here, present};

const MESSAGE_PREFIX: &str = "message:remote-question:";

/// The questions the parent was told of, in the order it was.
#[derive(Clone, Default)]
pub(super) struct Told(Arc<Mutex<Vec<String>>>);

impl Told {
    pub fn new(ids: Vec<String>) -> Self {
        Self(Arc::new(Mutex::new(ids)))
    }

    fn ids(&self) -> MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn list(&self) -> Vec<String> {
        self.ids().clone()
    }

    pub fn add(&self, id: &str) {
        let mut ids = self.ids();
        if !ids.iter().any(|known| known == id) {
            ids.push(id.to_owned());
        }
    }

    fn remove(&self, id: &str) {
        self.ids().retain(|known| known != id);
    }

    /// Ends a wait there when it has other questions.
    pub fn cursor(&self) -> String {
        let mut ids = self.list();
        ids.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        talia_json::canonical_digest(&json!(ids))
    }
}

fn notice(task: &NodeId, environment: &str, thread: &ThreadId, request: &str) -> String {
    let question = json!({
        "environmentId": environment,
        "threadId": thread,
        "requestId": request,
    });
    format!(
        "Delegated task {task} is blocked on a question. Use pending_request with {} for both actions. Read it with action read. If still pending, answer with action respond when the answer follows from the task or the user's instructions. Otherwise ask the user first, with your question tool if you have one.",
        talia_json::stringify(&question)
    )
}

/// The questions queued messages tell of, by the encoded id of their task.
pub(super) fn queued_questions(runs: &[Run]) -> HashMap<String, Vec<String>> {
    let mut queued: HashMap<String, Vec<String>> = HashMap::new();
    for run in runs {
        let question = run.user_message_id.as_str().strip_prefix(MESSAGE_PREFIX);
        if let Some((task, id)) = question.and_then(|it| it.split_once(':'))
            && !talia_prims::js::trim(id).is_empty()
        {
            queued
                .entry(task.to_owned())
                .or_default()
                .push(id.to_owned());
        }
    }
    queued
}

impl Tasks {
    pub(super) async fn sync_questions(
        &self,
        parent: &ThreadId,
        task_id: &NodeId,
        told: &Told,
        pending: &[String],
    ) -> Result<(), Failed> {
        let prefix = format!("remote-question:{}:", encoded(task_id.as_str()));
        for id in told.list() {
            if pending.contains(&id) {
                continue;
            }
            let message = MessageId::new(format!("message:{prefix}{id}")).map_err(here)?;
            let filter = RecordFilter {
                run_for_message_id: Some(message.clone()),
                ..RecordFilter::default()
            };
            let reads = self.services().reads.get();
            let read = reads.thread_records(parent, &[RecordField::Runs], filter);
            let runs = read.await.map_err(here)?.runs;
            let waits =
                |run: &&Run| run.status == RunStatus::Queued && run.user_message_id == message;
            if let Some(run) = runs.iter().find(waits) {
                self.dispatch(json!({
                    "type": "queued-run.cancel",
                    "commandId": format!("cancel:{prefix}{id}"),
                    "threadId": parent,
                    "runId": run.id,
                }))
                .await?;
            }
            told.remove(&id);
        }
        let known = told.list();
        if pending.iter().all(|id| known.contains(id)) {
            return Ok(());
        }
        let (thread, task) = self.task(parent, task_id).await?;
        let task = task.filter(|task| task.result.is_none());
        let Some(task) = task else {
            return Ok(());
        };
        let Some(remote) = present(&task.remote_child) else {
            return Ok(());
        };
        let is_closed = thread.archived_at.is_some() || thread.deleted_at.is_some();
        for id in pending {
            if known.contains(id) {
                continue;
            }
            if !is_closed {
                let mut notification = json!({
                    "source": { "kind": "delegated_task", "taskIds": [task_id] },
                    "outcome": "updated",
                    "summary": "Delegated task has a question",
                });
                if let Some(run) = &task.run_id {
                    notification["sourceRunId"] = json!(run);
                }
                let environment = remote.environment_id.as_str();
                self.dispatch(json!({
                    "type": "message.dispatch",
                    "commandId": format!("server:{prefix}{id}"),
                    "threadId": parent,
                    "messageId": format!("message:{prefix}{id}"),
                    "text": notice(task_id, environment, &remote.thread_id, id),
                    "notification": notification,
                    "attachments": [],
                    "dispatchMode": { "type": "queue_after_active" },
                    "createdBy": "agent",
                    "creationSource": "server",
                }))
                .await?;
            }
            told.add(id);
        }
        Ok(())
    }
}
