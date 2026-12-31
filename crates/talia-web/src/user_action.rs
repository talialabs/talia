//! "Done": the user says with a message that they did what background work of
//! the thread waited for (`doneTaskIds` of `message.dispatch`, talia's own
//! addition). The work is waited for as before, but no longer for the user, on
//! any of their devices. The agent looks, and marks it again if it is not done.

use std::time::Duration;

use talia_app::{Need, Want};
use talia_kernel::{Env, Reads, RecordFilter, Sessions};
use talia_model::{RecordField, ThreadId};
use talia_prims::timeout;
use talia_provider::{AwaitTasks, UnmatchedTasks};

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
        // The agent has the message and can take the mark down itself.
        match taken.unwrap_or(Err(Kept::Fault("the agent's process does not answer"))) {
            Ok(()) => {}
            Err(Kept::Nothing(why)) => {
                tracing::info!(%thread, ?tasks, why, "no mark to take down for what the user has done");
            }
            Err(Kept::Fault(why)) => {
                tracing::warn!(%thread, ?tasks, why, "could not take down the mark of what the user has done");
            }
        }
    }

    async fn take(&self, thread: &ThreadId, tasks: &[String]) -> Result<(), Kept> {
        let fields = [RecordField::ProviderThreads];
        let reads = self.reads.get();
        let records = reads.thread_records(thread, &fields, RecordFilter::default());
        let records = { records.await }.map_err(|_| Kept::Fault("the thread cannot be read"))?;
        let active = records.thread.active_provider_thread_id;
        let provider_thread = { records.provider_threads.into_iter() }
            .find(|it| Some(&it.id) == active.as_ref())
            .ok_or(Kept::Nothing("the thread has no conversation"))?;
        let listed = serde_json::to_value(&provider_thread.pending_background_tasks)
            .map_err(|_| Kept::Fault("its tasks cannot be read"))?;
        // Only a mark is taken off: naming a task here does not make the agent wait for it.
        let marked: Vec<String> = { listed.as_array().into_iter().flatten() }
            .filter(|task| task["needsUserAction"] == true)
            .filter_map(|task| task["taskId"].as_str())
            .filter(|id| tasks.iter().any(|done| done == id))
            .map(str::to_owned)
            .collect();
        if marked.is_empty() {
            return Err(Kept::Nothing("none of the tasks waits for the user"));
        }
        // The turn that the message starts opens one, which knows of no task.
        let no_session = Kept::Nothing("the agent's process does not run");
        let Some(session) = provider_thread.provider_session_id.as_ref() else {
            return Err(no_session);
        };
        let sessions = self.sessions.get();
        let sessions = sessions.ok_or(Kept::Fault("there are no agents on this server"))?;
        let runtime = sessions.get(session).await.ok_or(no_session)?;
        let wait = AwaitTasks {
            provider_thread,
            task_ids: marked,
            awaited: true,
            needs_user_action: false,
            user_action: None,
        };
        match runtime.await_background_tasks(wait).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(UnmatchedTasks::Finished)) => Err(Kept::Nothing("the tasks have ended")),
            Ok(Err(UnmatchedTasks::NeverListed | UnmatchedTasks::Unknown)) => {
                Err(Kept::Fault("the agent's process does not know the tasks"))
            }
            Err(_) => Err(Kept::Fault("the agent's process refuses")),
        }
    }
}

/// Why no mark was taken down.
#[derive(Clone, Copy)]
enum Kept {
    /// There is none, or none that stays.
    Nothing(&'static str),
    Fault(&'static str),
}
