//! Reads one session's events and gives each to whoever it is for
//! (`startEventPump`, `ProviderSessionManager.ts:3425-3632`).

use std::collections::HashSet;
use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2ProviderSessionStatus, OrchestrationV2ProviderThreadStatus,
    OrchestrationV2TurnItemStatus,
};
use talia_kernel::*;
use talia_model::*;
use talia_provider::failure::{FailureInput, provider_failure};
use talia_provider::*;
use tokio::sync::{mpsc, oneshot};

use crate::manager::{Inner, Live, Release};
use crate::retry::RetryWatch;
use crate::work::RosterTask;

/// Reads and drops events until the process has closed.
pub(crate) fn discard(mut events: ReportedEvents, live: &Live) {
    let closed = live.closed.clone();
    tokio::spawn(async move {
        tokio::select! {
            () = closed.cancelled() => {}
            () = async { while events.recv().await.is_some() {} } => {}
        }
    });
}

/// Told when everything is stored that the agent had reported by then.
pub(crate) type Waits = mpsc::UnboundedReceiver<oneshot::Sender<()>>;

impl Live {
    /// Waits until everything is stored that the agent has reported so far, or
    /// until nothing of it is read any more.
    pub async fn caught_up(&self) {
        let (tell, told) = oneshot::channel();
        if self.waits.send(tell).is_ok() {
            let _ = told.await;
        }
    }
}

pub(crate) fn start(
    inner: Arc<Inner>,
    live: Arc<Live>,
    mut events: ReportedEvents,
    mut waits: Waits,
) {
    tokio::spawn(async move {
        // Each with how many events are before it.
        let mut waiting: Vec<(usize, oneshot::Sender<()>)> = Vec::new();
        let mut retries = RetryWatch::new(Arc::clone(&inner), Arc::clone(&live));
        let mut pump = Pump {
            status: live.runtime.provider_session().status,
            stopped_by_agent: false,
            inner,
            live,
        };
        let failure = loop {
            // What the agent reports while it closes comes before the end. An
            // adapter that never ends its stream must not keep this task.
            let event = tokio::select! {
                biased;
                Some(wait) = waits.recv() => {
                    waiting.push((events.len(), wait));
                    answer(&mut waiting);
                    continue;
                }
                event = events.recv() => event,
                turn = retries.stalled() => {
                    retries.stop(turn);
                    continue;
                }
                () = pump.live.closed.cancelled() => return,
            };
            match event {
                None => break None,
                Some(Err(error)) => break Some(error),
                Some(Ok(event)) => {
                    if let Err(error) = pump.handle(event, &mut retries).await {
                        break Some(error);
                    }
                    for (before, _) in &mut waiting {
                        *before -= 1;
                    }
                    answer(&mut waiting);
                }
            }
        };
        // Whoever waits may hold up the release.
        drop((waits, waiting));
        drop(retries);
        discard(events, &pump.live);
        pump.ended(failure).await;
    });
}

/// Tells those that have nothing before them any more.
fn answer(waiting: &mut Vec<(usize, oneshot::Sender<()>)>) {
    for (_, wait) in waiting.extract_if(.., |(before, _)| *before == 0) {
        let _ = wait.send(());
    }
}

struct Pump {
    inner: Arc<Inner>,
    live: Arc<Live>,
    /// The last one the agent reported.
    status: OrchestrationV2ProviderSessionStatus,
    /// The agent reported that it stopped, so the end of its stream is expected.
    stopped_by_agent: bool,
}

impl Pump {
    /// An error ends the session: an event that is not stored would leave the
    /// thread wrong without anybody knowing.
    async fn handle(
        &mut self,
        event: AdapterEvent,
        retries: &mut RetryWatch,
    ) -> Result<(), AdapterError> {
        if self.inner.is_deaf() {
            return Ok(());
        }
        let event = match event {
            // Live output bypasses storage and subscribers, so that a flood of
            // it cannot delay the run's events.
            AdapterEvent::CommandOutput {
                thread,
                item,
                chunk,
                replace,
            } => {
                self.inner.touch_pinned(&self.live);
                if let Some(output) = self.inner.deps.command_output.get() {
                    output.append(&thread, &item, &chunk, replace);
                }
                return Ok(());
            }
            AdapterEvent::PromptSuggestion { thread, run, text } => {
                self.inner.suggestions.put(thread, run, text);
                return Ok(());
            }
            // The process of a turn can end under a live session, after the
            // last event of the run. Stored after a release too.
            AdapterEvent::BackgroundWorkLost {
                thread,
                provider_thread,
                tasks,
            } => {
                let tasks = tasks.iter().filter_map(RosterTask::read);
                let work = tasks.filter_map(|task| task.work());
                let lost = work.map(|work| (provider_thread.clone(), work)).collect();
                let no_items = HashSet::new();
                let noted = self.inner.write_work_note(&thread, lost, &no_items).await;
                return noted.map_err(|error| self.raised(error));
            }
            event => retries.track(event),
        };
        self.finish_output(&event);
        let (inner, live) = (&self.inner, &self.live);
        // Its other fields change by themselves, also while nobody uses it.
        let mut is_activity = true;
        match &event {
            AdapterEvent::SessionUpdated(session) => {
                is_activity = session.status != self.status;
                self.status = session.status;
                self.stopped_by_agent |=
                    session.status == OrchestrationV2ProviderSessionStatus::Stopped;
                self.store_session(session).await;
            }
            AdapterEvent::ThreadUpdated { thread, .. }
                if thread.status == OrchestrationV2ProviderThreadStatus::Error =>
            {
                if let Some(thread_id) = &thread.app_thread_id {
                    inner.forget_loaded(live, thread_id);
                }
            }
            _ => {}
        }
        let ended = match &event {
            AdapterEvent::TurnTerminal {
                provider_thread,
                run_ordinal,
                ..
            } => Some((provider_thread.clone(), *run_ordinal)),
            _ => None,
        };
        match owner(&event) {
            Some(owned) => self.store(owned, event).await?,
            None => live.subscribers.publish(event),
        }
        if let Some(turn) = ended {
            inner.mark_idle(live, &turn);
        } else if is_activity {
            inner.agent_reported(live);
        }
        Ok(())
    }

    /// The tail of a command that is over is kept only for a short while.
    fn finish_output(&self, event: &AdapterEvent) {
        use OrchestrationV2TurnItemStatus::{Pending, Running, Waiting};
        if let Some(output) = self.inner.deps.command_output.get()
            && let AdapterEvent::TurnItemUpdated { item, .. } = event
            && let TurnItem::CommandExecution(command) = &**item
            && !matches!(command.status, Pending | Running | Waiting)
        {
            output.finish(&command.thread_id, &command.id);
        }
    }

    /// A failure only costs a status in the thread, so the session goes on.
    async fn store_session(&self, session: &ProviderSession) {
        let Some(threads) = self.inner.attached(&self.live) else {
            return;
        };
        let body = EventBody::ProviderSessionUpdated(Box::new(session.clone()));
        let events: Vec<Event> = threads
            .iter()
            .map(|thread_id| {
                self.inner
                    .session_event(&self.live, thread_id, body.clone())
            })
            .collect();
        if events.is_empty() {
            return;
        }
        let write = Write {
            events,
            ..Default::default()
        };
        if let Err(error) = self.inner.write(write).await {
            tracing::warn!(session = %self.live.id, %error, "could not store the status of a session");
        }
    }

    /// Stores an event that is not part of a run. It may come before any run
    /// listens.
    async fn store(&self, owned: Owned, event: AdapterEvent) -> Result<(), AdapterError> {
        let (inner, live) = (&self.inner, &self.live);
        // See `Live::requests`.
        let _permit = live.requests.lock().await;
        let wanted = if owned.only_attached {
            inner.is_attached(live, &owned.thread_id)
        } else {
            inner.is_current(live)
        };
        if !wanted {
            return Ok(());
        }
        let stored = match inner.deps.session_events.get() {
            Some(store) => {
                let session = live.runtime.provider_session();
                store.store(session, &owned.thread_id, event).await
            }
            None => Err(cause("No feature stores the events of a session.")),
        };
        stored.map_err(|error| self.raised(error))
    }

    fn raised(&self, error: Cause) -> AdapterError {
        AdapterError::EventStream {
            driver: self.live.runtime.driver().clone(),
            session: self.live.id.clone(),
            detached_thread: None,
            raised_by_server: true,
            cause: Some(error),
        }
    }

    async fn ended(self, failure: Option<AdapterError>) {
        // A shutdown releases every session itself.
        if self.inner.is_deaf() || !self.inner.is_current(&self.live) {
            return;
        }
        let release = if self.stopped_by_agent && failure.is_none() {
            let mut release = Release::new(ReleaseReason::ManualShutdown, None);
            release.graceful = true;
            release
        } else {
            let error = failure
                .unwrap_or_else(|| self.raised(cause("Provider event stream ended unexpectedly.")));
            tracing::warn!(session = %self.live.id, error = ?error, "an agent process failed");
            // The thread shows this text; the error itself is only in the log.
            let failed = provider_failure(FailureInput {
                cause: Some(&error),
                ..FailureInput::default()
            });
            let detail = Some(String::from(failed.message));
            let mut release = Release::new(ReleaseReason::RuntimeError, detail);
            release.error = Some(error);
            release
        };
        let released = self.inner.release(&self.live.id, release.only(&self.live));
        if let Err(error) = released.await {
            tracing::warn!(session = %self.live.id, %error, "could not record the end of a session");
        }
    }
}

struct Owned {
    thread_id: ThreadId,
    /// Such an event would bring back state of a thread that has left.
    only_attached: bool,
}

/// `sessionScopedArtifactThreadId`: the thread of an event that belongs to the
/// session and not to a run.
fn owner(event: &AdapterEvent) -> Option<Owned> {
    let (thread_id, only_attached) = match event {
        AdapterEvent::ThreadUpdated {
            thread,
            session_scoped: true,
            ..
        } => (thread.app_thread_id.as_ref()?, true),
        AdapterEvent::RuntimeRequestUpdated { thread, request } => {
            let asked_by_session = request.provider_turn_id.is_none();
            (thread.as_ref().filter(|_| asked_by_session)?, false)
        }
        AdapterEvent::NodeUpdated(node)
            if node.run_id.is_none() && node.runtime_request_id.is_some() =>
        {
            (&node.thread_id, false)
        }
        AdapterEvent::SubagentUpdated {
            subagent,
            session_scoped: true,
        } => (&subagent.thread_id, true),
        AdapterEvent::TurnItemUpdated {
            item,
            session_scoped,
            ..
        } => {
            let head = crate::items::head(item);
            let question = matches!(
                **item,
                TurnItem::ApprovalRequest(_) | TurnItem::UserInputRequest(_)
            );
            if !session_scoped && !(question && head.run_id.is_none()) {
                return None;
            }
            (head.thread_id, *session_scoped)
        }
        _ => return None,
    };
    Some(Owned {
        thread_id: thread_id.clone(),
        only_attached,
    })
}
