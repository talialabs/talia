//! "Done": the user says with a message that they did what background work of
//! the thread waited for (`doneTaskIds` of `message.dispatch`, talia's own
//! addition). The work is waited for as before, but no longer for the user, on
//! any of their devices. The agent looks, and marks it again if it is not done.

use std::time::Duration;

use talia_app::{Need, Want};
use talia_kernel::{Env, Reads, RecordFilter, Sessions};
use talia_model::{RecordField, ThreadId};
use talia_prims::timeout;
use talia_provider::AwaitTasks;

/// The message is with the server by then: its sender does not wait for an
/// agent that does not answer.
const LONGEST: Duration = Duration::from_secs(5);

pub(crate) struct UserAction {
    pub reads: Need<dyn Reads>,
    pub sessions: Want<dyn Sessions>,
    pub env: Need<Env>,
}

impl UserAction {
    /// Takes the mark that needs the user off those of `tasks` that have it.
    pub async fn done(&self, thread: &ThreadId, tasks: &[String]) {
        let clock = &self.env.get().clock;
        let taken = timeout(clock.as_ref(), LONGEST, self.take(thread, tasks)).await;
        if taken.flatten().is_none() {
            // The agent has the message and takes the mark down itself.
            tracing::warn!(%thread, "could not take down the mark of what the user has done");
        }
    }

    async fn take(&self, thread: &ThreadId, tasks: &[String]) -> Option<()> {
        let fields = [RecordField::ProviderThreads];
        let reads = self.reads.get();
        let records = reads.thread_records(thread, &fields, RecordFilter::default());
        let records = records.await.ok()?;
        let active = records.thread.active_provider_thread_id;
        let provider_thread =
            { records.provider_threads.into_iter() }.find(|it| Some(&it.id) == active.as_ref())?;
        let listed = serde_json::to_value(&provider_thread.pending_background_tasks).ok()?;
        // Only a mark is taken off: naming a task here does not make the agent wait for it.
        let marked: Vec<String> = { listed.as_array().into_iter().flatten() }
            .filter(|task| task["needsUserAction"] == true)
            .filter_map(|task| task["taskId"].as_str())
            .filter(|id| tasks.iter().any(|done| done == id))
            .map(str::to_owned)
            .collect();
        if marked.is_empty() {
            return Some(());
        }
        let session = provider_thread.provider_session_id.as_ref()?;
        let runtime = self.sessions.get()?.get(session).await?;
        let wait = AwaitTasks {
            provider_thread,
            task_ids: marked,
            awaited: true,
            needs_user_action: false,
            user_action: None,
        };
        runtime.await_background_tasks(wait).await.ok().map(drop)
    }
}
