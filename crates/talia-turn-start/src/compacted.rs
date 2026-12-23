//! A copy that was compacted beside the session while it worked, taken by the
//! next run of its provider thread (`applyPreparedCompaction`,
//! `ProviderTurnStartService.ts:772-955`).

use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2ContextHandoffDeliveryStatus as DeliveryStatus,
    OrchestrationV2ConversationMessageRole as Role,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderThreadStatus as ThreadStatus,
    OrchestrationV2ProviderTurnTokenUsage as TokenUsage,
    OrchestrationV2RunAttemptReason as AttemptReason,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2TurnItemCompaction as CompactionItem, OrchestrationV2TurnItemStatus,
};
use talia_kernel::{RecordFilter, Write, cause};
use talia_model::*;
use talia_provider::{BackgroundCompactions, ReadyCompaction, SessionRuntime};
use talia_rules::{self as rules, CompactionApply, CompactionMessage};

use crate::handoff::delivery;
use crate::settle::last_ordinal;
use crate::starter::{Halt, Start};
use crate::{prompt, records};

/// What became of a copy that this start took.
enum Outcome {
    /// Nothing was written.
    Unused,
    /// The run moved on before the write.
    Stopped,
    /// The thread is on the copy, and the run ended with it.
    Ended,
    /// The thread is on the copy, and the run is still to start.
    Moved,
}

/// A copy that is this start's to use. Unless the thread moved onto it, it is
/// removed, also when the start is given up on.
struct Taken {
    compactions: Arc<BackgroundCompactions>,
    session: Arc<dyn SessionRuntime>,
    copy: ReadyCompaction,
    used: bool,
}

impl Taken {
    /// The thread is on the copy.
    fn keep(&mut self) {
        self.used = true;
    }

    async fn discard(mut self) {
        self.used = true;
        self.compactions.release(&self.copy);
        let prepared = &self.copy.prepared;
        self.session.discard_prepared_compaction(prepared).await;
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        if self.used {
            return;
        }
        self.compactions.release(&self.copy);
        let (session, prepared) = (Arc::clone(&self.session), self.copy.prepared.clone());
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { session.discard_prepared_compaction(&prepared).await });
        }
    }
}

impl Start {
    fn background_compaction_enabled(&self) -> bool {
        let settings = self.services.settings.get();
        settings.is_some_and(|settings| settings.current().background_compaction_enabled)
    }

    /// Whether nothing else decides what this run resumes: only then may it
    /// start on a copy.
    fn takes_a_copy(&self, manual: bool) -> bool {
        let (records, run, thread) = (self.records(), self.run(), &self.provider_thread);
        records::unsettled_stopped_turn(records, run, thread).is_none()
            && records::abandoned_turns(records, run, &thread.id).is_empty()
            && self.fork.is_none()
            && self.carried.is_empty()
            && !self.side_chat.carries()
            && !manual
            && run.fresh_context.flatten() != Some(true)
            && run.restart_continuation_of_run_id.is_none()
            && self.starting.attempt.reason != AttemptReason::SteeringRestart
            && thread.status != ThreadStatus::Error
            && !records.runs.iter().any(|other| {
                other.id != run.id
                    && other.provider_thread_id.as_ref() == Some(&thread.id)
                    && rules::is_active_run(other)
            })
    }

    /// Moves the provider thread onto a compaction that was prepared while it
    /// worked. A `/compact` then ends here, with [`Halt::Settled`]. `true`: the
    /// thread is on the copy and the start begins again.
    pub async fn apply_compaction(
        &self,
        message: &Message,
        session: &Arc<dyn SessionRuntime>,
        manual: bool,
    ) -> Result<bool, Halt> {
        let Some(compactions) = self.services.compactions.get() else {
            return Ok(false);
        };
        if !session.prepares_compaction() || !self.takes_a_copy(manual) {
            return Ok(false);
        }
        let Some(copy) = compactions.ready(&self.provider_thread.id) else {
            return Ok(false);
        };
        let (run, thread) = (self.run(), &self.provider_thread);
        let source = records::native_id(thread);
        // A delivery still pending on the source is settled by a turn on the
        // source; moving now would leave it there and send its history again.
        // The copy is kept for a later turn.
        let pending = self.records().context_handoffs.iter().any(|handoff| {
            handoff.to_provider_thread_id == thread.id
                && delivery(handoff).is_some_and(|delivery| {
                    delivery.status == DeliveryStatus::Pending
                        && Some(delivery.native_thread_id.as_str()) == source
                })
        });
        if pending {
            return Ok(false);
        }
        let matches = rules::background_compaction_matches(&copy.source, thread, run)
            && self.background_compaction_enabled();
        let usage = if matches {
            self.usage_since_compaction().await?
        } else {
            Vec::new()
        };
        let usage: Vec<_> = usage.iter().collect();
        let kind = if message.role == Role::User
            && prompt::is_compact_text(&message.text)
            && message.attachments.is_empty()
        {
            CompactionMessage::Compaction
        } else if prompt::is_slash_command(message) {
            CompactionMessage::OtherSlash
        } else {
            CompactionMessage::Normal
        };
        let threshold = session.compaction_threshold(&copy.source.source_native_thread_id);
        let threshold = threshold.await;
        let prepared = &copy.prepared;
        let reason = if matches {
            rules::background_compaction_apply_reason(
                prepared.after_token_count,
                prepared.tokens_at_cut,
                copy.source.used_tokens_at_cut,
                kind,
                &usage,
                threshold,
            )
        } else {
            None
        };
        // Kept for a later turn only while it still fits the session and nothing
        // asked to compact.
        if reason.is_none() && matches && kind != CompactionMessage::Compaction {
            return Ok(false);
        }
        // It stays in sight of what drops copies until the write.
        if !compactions.take(&copy) {
            return Ok(false);
        }
        let taken = Taken {
            compactions: Arc::clone(compactions),
            session: Arc::clone(session),
            copy,
            used: false,
        };
        match self.move_onto(taken, reason, &usage).await? {
            Outcome::Unused => Ok(false),
            Outcome::Stopped | Outcome::Ended => Err(Halt::Settled),
            Outcome::Moved => Ok(true),
        }
    }

    async fn move_onto(
        &self,
        taken: Taken,
        reason: Option<CompactionApply>,
        usage: &[&TokenUsage],
    ) -> Result<Outcome, Halt> {
        let (run, thread) = (self.run(), &self.provider_thread);
        let (session, copy) = (&taken.session, &taken.copy);
        let command = match reason {
            Some(CompactionApply::Command) => true,
            Some(CompactionApply::Due) => false,
            Some(CompactionApply::DoesNotFit) | None => {
                taken.discard().await;
                return Ok(Outcome::Unused);
            }
        };
        let selection = &copy.source.model_selection;
        let applied = session.apply_prepared_compaction(thread, &copy.prepared, selection);
        let applied = applied.await.unwrap_or_else(|error| {
            tracing::warn!(run = run.id.as_str(), %error, "background compaction could not be applied");
            None
        });
        let Some(applied) = applied.filter(|applied| records::native_id(applied).is_some()) else {
            taken.discard().await;
            return Ok(Outcome::Unused);
        };
        let counts = rules::background_compaction_token_counts(
            copy.prepared.after_token_count,
            copy.prepared.tokens_at_cut,
            copy.source.used_tokens_at_cut,
            usage.last().copied(),
        );
        let written = self.write_compacted(applied, counts, command, taken);
        Ok(match written.await? {
            None => Outcome::Unused,
            Some(false) => Outcome::Stopped,
            Some(true) if command => Outcome::Ended,
            Some(true) => Outcome::Moved,
        })
    }

    /// The usage of each earlier run since the latest compaction of the
    /// provider thread.
    async fn usage_since_compaction(&self) -> Result<Vec<TokenUsage>, Halt> {
        // The turn-start records hold only this run's items.
        let filter = RecordFilter {
            turn_item_types: Some(vec!["compaction"]),
            turn_item_statuses: Some(vec!["completed"]),
            ..RecordFilter::default()
        };
        let compactions = match self.read(&[RecordField::TurnItems], filter).await {
            Ok(records) => records.turn_items,
            Err(_) => self.records().turn_items.clone(),
        };
        let full = if self.context.omitted_completed_runs {
            let fields = [
                RecordField::Runs,
                RecordField::Attempts,
                RecordField::ProviderTurns,
            ];
            Some(self.read(&fields, RecordFilter::default()).await?)
        } else {
            None
        };
        let records = full.as_ref().unwrap_or_else(|| self.records());
        let usage = rules::provider_thread_usage_by_run(
            &records.runs,
            &records.attempts,
            &records.provider_turns,
            &compactions,
            &self.provider_thread.id,
            self.run().ordinal,
        );
        Ok(usage.into_iter().cloned().collect())
    }

    /// Writes the move onto the copy, and for a `/compact` the end of the run
    /// (`writeBeforeStart`). `None`: the copy was dropped meanwhile and nothing
    /// was written. `Some(false)`: the run moved on.
    ///
    /// The write and what becomes of the copy after it do not depend on the
    /// caller (`Effect.uninterruptible`): a write that was handed over commits
    /// also when the server stops meanwhile, and then the thread is on the copy.
    async fn write_compacted(
        &self,
        applied: ProviderThread,
        counts: Option<(u64, u64)>,
        command: bool,
        mut taken: Taken,
    ) -> Result<Option<bool>, Halt> {
        let run = self.run();
        let (attempt, root_node) = (&self.starting.attempt, &self.starting.root_node);
        let now = self.env().now();
        let source = records::native_id(&self.provider_thread).map(str::to_owned);
        let copied = records::native_id(&applied).map(str::to_owned);
        let mut switched = applied;
        // Usage measured before the switch counts what the compaction removed.
        switched.context_usage = None.into();
        switched.updated_at = now;
        if command {
            switched.status = ThreadStatus::Idle;
        }
        let item = CompactionItem {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: derive::run_signal_turn_item(&run.id, "background-compaction"),
            thread_id: run.thread_id.clone(),
            run_id: Some(run.id.clone()),
            node_id: Some(root_node.id.clone()),
            provider_thread_id: Some(self.provider_thread.id.clone()),
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: last_ordinal(&self.records().turn_items, &run.id) + 1,
            status: OrchestrationV2TurnItemStatus::Completed,
            title: Some("Context compacted".to_owned()),
            started_at: Some(now),
            completed_at: Some(now),
            updated_at: now,
            r#type: Default::default(),
            driver: Some(taken.session.driver().clone()),
            summary: None,
            before_token_count: counts.map(|(before, _)| Some(before)),
            after_token_count: counts.map(|(_, after)| Some(after)),
        };
        let mut bodies = vec![EventBody::TurnItemUpdated(Box::new(TurnItem::Compaction(
            Box::new(item),
        )))];
        if command {
            let mut run = run.clone();
            run.status = RunStatus::Completed;
            run.started_at = Some(now);
            run.completed_at = Some(now);
            let mut attempt = attempt.clone();
            attempt.status = AttemptStatus::Completed;
            attempt.started_at = Some(now);
            attempt.completed_at = Some(now);
            let mut node = root_node.clone();
            node.status = NodeStatus::Completed;
            node.started_at = Some(now);
            node.completed_at = Some(now);
            bodies.push(EventBody::RunUpdated(Box::new(run)));
            bodies.push(EventBody::RunAttemptUpdated(Box::new(attempt)));
            bodies.push(EventBody::NodeUpdated(Box::new(node)));
        }
        bodies.push(EventBody::ProviderThreadUpdated(Box::new(switched)));
        // The copy holds everything the source did, so history delivered to the
        // source stays delivered; else a missed run's retry would be sent into
        // the copy again. Upstream numbers these events first.
        let handoffs = self.records().context_handoffs.iter().filter(|handoff| {
            handoff.to_provider_thread_id == self.provider_thread.id
                && delivery(handoff).is_some_and(|delivery| {
                    delivery.status != DeliveryStatus::Pending
                        && Some(delivery.native_thread_id.as_str()) == source.as_deref()
                })
        });
        let carried: Vec<Event> = handoffs
            .map(|handoff| {
                let mut handoff = handoff.clone();
                if let (Some(Some(delivery)), Some(copied)) = (&mut handoff.delivery, &copied) {
                    delivery.native_thread_id.clone_from(copied);
                }
                handoff.updated_at = now;
                let body = EventBody::ContextHandoffUpdated(Box::new(handoff));
                let draft = self.draft(now, body).run(run.id.clone());
                draft.with_id(self.env().event_id())
            })
            .collect();
        let mut events: Vec<Event> = bodies
            .into_iter()
            .map(|body| {
                let draft = self.draft(now, body).run(run.id.clone());
                let draft = draft.node(root_node.id.clone());
                draft.with_id(self.env().event_id())
            })
            .collect();
        events.extend(carried);
        if !(self.background_compaction_enabled() && taken.compactions.release(&taken.copy)) {
            taken.discard().await;
            return Ok(None);
        }
        let sink = Arc::clone(self.sink());
        let write = Write {
            events,
            guard: self.starting.guard(RunStatus::Starting),
            ..Write::default()
        };
        let written = tokio::spawn(async move {
            let written = sink.write(write).await;
            if written.as_ref().is_ok_and(|written| written.committed) {
                taken.keep();
            } else {
                taken.discard().await;
            }
            written
        });
        let written = written.await.map_err(|error| Halt::Failed(cause(error)))?;
        Ok(Some(written?.committed))
    }
}
