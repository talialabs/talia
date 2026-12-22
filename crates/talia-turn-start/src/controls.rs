//! What a running turn asks about its run while it runs (`makeRunControls`,
//! `ProviderTurnStartService.ts:511-610`), and the move to a new native session
//! when the agent lost the old one (`recoverLostNativeSession`, 3456-3560).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use talia_kernel::{Cause, ReadError, Reads, RecordFilter, RunControls, Write, cause};
use talia_model::*;
use talia_provider::*;

use crate::delivery::{Inline, Prompt};
use crate::records;
use crate::starter::Start;

/// Asks whether an attempt is still the one its run waits for.
#[derive(Clone)]
pub(crate) struct Current {
    pub reads: Arc<dyn Reads>,
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub attempt_id: RunAttemptId,
}

impl Current {
    pub async fn is(&self, statuses: &[RunStatus]) -> Result<bool, ReadError> {
        let filter = RecordFilter {
            run_ids: Some(vec![self.run_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = &self.reads;
        let stored = reads.thread_records(&self.thread_id, &[RecordField::Runs], filter);
        let runs = stored.await?.runs;
        let run = runs.iter().find(|run| run.id == self.run_id);
        Ok(run.is_some_and(|run| {
            run.active_attempt_id.as_ref() == Some(&self.attempt_id)
                && statuses.contains(&run.status)
        }))
    }
}

/// The run as it was handed over.
pub(crate) struct Controls {
    pub start: Arc<Start>,
    pub session: Arc<dyn SessionRuntime>,
    pub policy: RuntimePolicy,
    pub prompt: Prompt,
    pub provider_thread: ProviderThread,
    pub attempt: RunAttempt,
    pub inline: Arc<Inline>,
    /// The turn is in a new native session already; it moves only once.
    pub moved: AtomicBool,
}

impl Controls {
    /// The whole error of a prompt that was not sent, as the executor expects
    /// it.
    fn start_failed(&self, error: impl std::error::Error + Send + Sync + 'static) -> AdapterError {
        self.start.turn_start_error(&self.session, cause(error))
    }
}

#[async_trait]
impl RunControls for Controls {
    async fn should_start_turn(&self) -> Result<bool, Cause> {
        let current = self.start.current();
        current.is(&[RunStatus::Running]).await.map_err(cause)
    }

    async fn should_finalize(&self) -> Result<bool, Cause> {
        let statuses = [RunStatus::Starting, RunStatus::Running];
        self.start.current().is(&statuses).await.map_err(cause)
    }

    async fn has_unpaired_interrupt_request(&self) -> bool {
        let stored = async |signal| {
            let item = derive::run_signal_turn_item(&self.start.run().id, signal);
            let item = self.start.reads().turn_item(&self.start.thread().id, &item);
            item.await.map(|item| item.is_some())
        };
        matches!(stored("interrupt-request").await, Ok(true))
            && matches!(stored("interrupt-result").await, Ok(false))
    }

    async fn interrupt_reason(&self) -> Option<String> {
        let run = &self.start.run().id;
        let filter = RecordFilter {
            turn_item_types: Some(vec!["run_interrupt_request"]),
            turn_item_statuses: Some(vec!["completed"]),
            turn_item_run_ids: Some(vec![Some(run.clone())]),
            ..RecordFilter::default()
        };
        let items = self.start.read(&[RecordField::TurnItems], filter).await;
        items.ok()?.turn_items.iter().find_map(|item| match item {
            TurnItem::RunInterruptRequest(item) if item.run_id.as_ref() == Some(run) => {
                Some(item.message.clone())
            }
            _ => None,
        })
    }

    async fn latest_provider_turn_ordinal(&self) -> Result<u64, Cause> {
        let filter = RecordFilter {
            provider_turn_thread_ids: Some(vec![self.provider_thread.id.clone()]),
            latest_provider_turn_only: true,
            ..RecordFilter::default()
        };
        let turns = match self.start.read(&[RecordField::ProviderTurns], filter).await {
            Ok(records) => records.provider_turns,
            Err(error) => {
                let thread = self.start.thread().id.as_str();
                tracing::warn!(thread, %error, "cannot read the stored provider turns");
                return Ok(0);
            }
        };
        let turns = turns.iter();
        let own = turns.filter(|turn| turn.provider_thread_id == self.provider_thread.id);
        Ok(own.map(|turn| turn.ordinal).max().unwrap_or(0))
    }

    async fn workspace_moved(&self) -> bool {
        let thread = self.start.thread();
        let stored = self.start.reads().find_thread(&thread.id).await;
        matches!(stored, Ok(Some(stored)) if stored.worktree_path != thread.worktree_path)
    }

    async fn dropped_inline_handoffs(&self) -> Vec<ContextHandoff> {
        self.inline.dropped().await
    }

    async fn unsettled_work(
        &self,
        thread_id: &ThreadId,
        node_ids: &[NodeId],
    ) -> Result<Option<ThreadRecords>, Cause> {
        let filter = RecordFilter {
            node_ids: Some(node_ids.to_vec()),
            subagent_ids: Some(node_ids.to_vec()),
            turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
            ..RecordFilter::default()
        };
        let fields = [
            RecordField::Subagents,
            RecordField::Nodes,
            RecordField::TurnItems,
        ];
        let work = self
            .start
            .reads()
            .thread_records(thread_id, &fields, filter);
        match work.await {
            Ok(records) => Ok(Some(records)),
            Err(ReadError::NotFound(_)) => Ok(None),
            Err(error) => Err(cause(error)),
        }
    }

    async fn recover_lost_session(
        &self,
        turn: &StartTurn,
        error: &AdapterError,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        let start = &self.start;
        let lost = find_cause::<NativeSessionLoadFailed>(error).is_some()
            && find_cause::<OutcomeUnknown>(error).is_none();
        if !lost || self.moved.load(Ordering::Acquire) {
            return Ok(None);
        }
        let running = start.current().is(&[RunStatus::Running]).await;
        if !running.map_err(|error| self.start_failed(error))?
            || self
                .session
                .has_background_work(Some(&self.provider_thread))
                .await
            || start.inherits_history()
        {
            return Ok(None);
        }
        let run = start.run();
        tracing::warn!(
            run = run.id.as_str(),
            "the agent lost its session; the turn moves to a new one"
        );
        let replacement = start
            .ensure(
                &self.session,
                &self.policy,
                start.without_native_thread(),
                true,
            )
            .await
            .map_err(|error| self.start_failed(error))?;
        let native = records::native_id(&replacement);
        if native.is_none() || native == records::native_id(&self.provider_thread) {
            return Ok(None);
        }
        let mut thread = self.provider_thread.clone();
        thread.native_metadata = replacement.native_metadata.clone();
        thread.native_thread_ref = replacement.native_thread_ref.clone();
        thread.native_conversation_head_ref = replacement.native_conversation_head_ref.clone();
        thread.context_usage = start.context_usage(&replacement).into();
        thread.updated_at = start.env().now();
        let mut attempt = self.attempt.clone();
        attempt.native_thread_id = Some(native.map(str::to_owned));
        let recovery = start.recovery().await;
        let recovery = recovery.map_err(|error| self.start_failed(error))?;
        let mut events = recovery.map_or_else(Vec::new, |recovery| recovery.events(start));
        let item = recovery.map(|recovery| {
            let item = Box::new(recovery.item.clone());
            EventBody::TurnItemUpdated(item)
        });
        let bodies = item.into_iter().chain([
            EventBody::ProviderThreadUpdated(Box::new(thread.clone())),
            EventBody::RunAttemptUpdated(Box::new(attempt)),
        ]);
        events.extend(bodies.map(|body| {
            let mut draft = start.draft(thread.updated_at, body).run(run.id.clone());
            draft.node_id = run.root_node_id.clone();
            draft.driver = Some(self.session.driver().clone());
            draft.with_id(start.env().event_id())
        }));
        let written = start.sink().write(Write {
            events,
            turn_item_at_run_start: recovery.map(|_| start.recovered_item_place()),
            guard: start.starting.guard(RunStatus::Running),
            ..Write::default()
        });
        if !written
            .await
            .map_err(|error| self.start_failed(error))?
            .committed
        {
            return Ok(None);
        }
        self.moved.store(true, Ordering::Release);
        let handoffs = start.with_recovery(recovery);
        let earlier = start.earlier(&replacement, handoffs, true, &self.prompt);
        let earlier = earlier.await.map_err(|error| self.start_failed(error))?;
        let mut turn = turn.clone();
        turn.provider_thread = thread.clone();
        let (session, inline) = (&self.session, &self.inline);
        start
            .send(session, &self.prompt, &earlier, inline, turn, false)
            .await?;
        Ok(Some(thread))
    }
}
