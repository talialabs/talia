//! Tells the agent what it missed: messages of failed turns, and the whole
//! conversation when its session is gone (`prepareRetryHandoff`,
//! `prepareRecoveryHandoff` and `handoffContextForThread`,
//! `ProviderTurnStartService.ts:2026-2420`; `prepareProviderHandoff`,
//! `ContextHandoffService.ts:618-690`).

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2Actor, OrchestrationV2ContextHandoffCoveredRunOrdinals as Covered,
    OrchestrationV2ContextHandoffDeliveryStatus as DeliveryStatus,
    OrchestrationV2ContextHandoffStrategy as Strategy, OrchestrationV2ContextSourcePoint,
    OrchestrationV2ContextTransferResolution as Resolution,
    OrchestrationV2ContextTransferResolutionVariant1 as Portable,
    OrchestrationV2ContextTransferStatus, OrchestrationV2ContextTransferType,
    OrchestrationV2TurnItemHandoff, OrchestrationV2TurnItemHandoffStrategy,
    OrchestrationV2TurnItemStatus,
};
use talia_kernel::{ReadError, RecordFilter};
use talia_model::*;
use talia_prims::ids;
use talia_rules::handoff;
use talia_rules::history::{self, Room};

use crate::delivery::Prompt;
use crate::records;
use crate::starter::Start;

/// What the agent must still be told of earlier turns.
#[derive(Clone, Debug, Default)]
pub(crate) struct Earlier {
    pub handoffs: Vec<ContextHandoff>,
    /// What a side chat must be told of its parent.
    pub side_chat: Option<ContextHandoff>,
    /// The handoff of missed messages; when the prompt is dropped, the next
    /// turn makes a new one.
    pub retry: Option<ContextHandoffId>,
    /// Files of missed messages. History is text only, so they go with the
    /// prompt.
    pub attachments: Vec<ChatAttachment>,
    /// Bytes for the history.
    pub budget: i64,
    /// Items that this native session was told of already.
    pub told: HashSet<TurnItemId>,
}

impl Earlier {
    pub fn is_empty(&self) -> bool {
        self.handoffs.is_empty() && self.attachments.is_empty() && self.side_chat.is_none()
    }
}

/// A new session that is told the whole conversation.
#[derive(Clone, Debug)]
pub(crate) struct Recovery {
    pub handoff: ContextHandoff,
    transfer: ContextTransfer,
    pub item: TurnItem,
}

pub(crate) fn delivery(
    handoff: &ContextHandoff,
) -> Option<&talia_contracts::OrchestrationV2ContextHandoffDelivery> {
    handoff.delivery.as_ref().and_then(Option::as_ref)
}

/// The common fields of the items that history can say.
struct Row {
    item: TurnItem,
    id: TurnItemId,
    ordinal: u64,
    run_id: Option<RunId>,
    provider_thread_id: Option<ProviderThreadId>,
}

impl Row {
    fn of(item: TurnItem) -> Option<Self> {
        macro_rules! row {
            ($($kind:ident),*) => {
                match &item {
                    $(TurnItem::$kind(fields) => (
                        fields.id.clone(),
                        fields.ordinal,
                        fields.run_id.clone(),
                        fields.provider_thread_id.clone(),
                    ),)*
                    _ => return None,
                }
            };
        }
        let (id, ordinal, run_id, provider_thread_id) = row!(
            UserMessage,
            AssistantMessage,
            CommandExecution,
            DynamicTool,
            WebSearch,
            Error,
            RunInterruptResult,
            FileChange,
            ProposedPlan
        );
        Some(Self {
            item,
            id,
            ordinal,
            run_id,
            provider_thread_id,
        })
    }

    fn attachments(&self) -> &[ChatAttachment] {
        match &self.item {
            TurnItem::UserMessage(item) => &item.attachments,
            _ => &[],
        }
    }
}

/// Which handoff to make.
struct Order<'a> {
    from_instance: &'a ProviderInstanceId,
    transfer: Option<ContextTransferId>,
    strategy: Strategy,
    covered: Covered,
    now: Timestamp,
}

impl Start {
    /// The items that history can say, in order; of the whole thread without
    /// `runs`.
    async fn history_items(&self, runs: Option<&[RunId]>) -> Result<Vec<Row>, ReadError> {
        let filter = RecordFilter {
            turn_item_types: Some(history::ITEM_TYPES.to_vec()),
            turn_item_run_ids: runs.map(|runs| runs.iter().cloned().map(Some).collect()),
            ..RecordFilter::default()
        };
        let items = self.read(&[RecordField::TurnItems], filter).await?;
        let mut rows: Vec<Row> = items.turn_items.into_iter().filter_map(Row::of).collect();
        // `historyWithPromptReference`
        if let Some((message, reference)) = self.reference.get() {
            for row in &mut rows {
                if let TurnItem::UserMessage(item) = &mut row.item
                    && item.message_id == *message
                {
                    item.text.clone_from(reference);
                }
            }
        }
        rows.sort_by(|a, b| (a.ordinal, a.id.as_str()).cmp(&(b.ordinal, b.id.as_str())));
        Ok(rows)
    }

    /// Runs, attempts and provider turns without the ones that a start leaves
    /// out.
    async fn all_turns(&self) -> Result<Option<ThreadRecords>, ReadError> {
        if !self.context.omitted_completed_runs {
            return Ok(None);
        }
        let fields = [
            RecordField::Runs,
            RecordField::Attempts,
            RecordField::ProviderTurns,
        ];
        self.read(&fields, RecordFilter::default()).await.map(Some)
    }

    /// `prepareProviderHandoff` for this provider thread's own history.
    fn handoff(&self, order: Order<'_>, items: &[&TurnItem], runs: &[Run]) -> ContextHandoff {
        let run = self.run();
        let thread = &self.thread().id;
        let id = ids::context_handoff(
            thread.as_str(),
            order.from_instance.as_str(),
            run.provider_instance_id.as_str(),
            &self.env().uuids.v4(),
        );
        let route = handoff::Route {
            id: ContextHandoffId::new(id).expect("the id has a prefix"),
            transfer_id: order.transfer,
            thread_id: thread.clone(),
            target_run_id: run.id.clone(),
            from: vec![self.provider_thread.id.clone()],
            to: self.provider_thread.id.clone(),
            covered: order.covered,
            now: order.now,
        };
        handoff::provider_handoff(route, thread, order.strategy, items, runs)
    }

    /// What `loaded` must be told besides `handoffs`: the messages that never
    /// reached the agent. After a move to a new session the summary has them
    /// already, and only their files are left.
    pub async fn earlier(
        &self,
        loaded: &ProviderThread,
        mut handoffs: Vec<ContextHandoff>,
        summarised: bool,
        prompt: &Prompt,
    ) -> Result<Earlier, ReadError> {
        let (records, run) = (self.records(), self.run());
        let native = records::native_id(loaded);
        let settled: Vec<_> = records
            .context_handoffs
            .iter()
            .filter(|handoff| handoff.to_provider_thread_id == self.provider_thread.id)
            .filter_map(|handoff| Some((handoff, delivery(handoff)?)))
            .filter(|(_, delivery)| {
                Some(delivery.native_thread_id.as_str()) == native
                    && delivery.status != DeliveryStatus::Pending
            })
            .collect();
        let told: HashSet<TurnItemId> = settled
            .iter()
            .flat_map(|(_, delivery)| delivery.item_ids.iter().cloned())
            .collect();
        let omitted = settled
            .iter()
            .flat_map(|(_, delivery)| delivery.omitted_item_ids.iter().flatten().flatten());
        let covered: HashSet<TurnItemId> = told.iter().chain(omitted).cloned().collect();

        let missed = records::missed_runs(records, run, &self.provider_thread.id);
        let missed_ids: Vec<RunId> = missed.iter().map(|run| run.id.clone()).collect();
        let rows = if missed.is_empty() {
            Vec::new()
        } else {
            self.history_items(Some(&missed_ids)).await?
        };
        let of_missed = rows.iter().filter(|row| {
            let run = row.run_id.as_ref();
            run.is_some_and(|run| missed_ids.contains(run))
        });
        let of_missed: Vec<&Row> = of_missed.collect();
        let untold = of_missed.iter().filter(|row| !covered.contains(&row.id));
        let untold: Vec<&TurnItem> = untold.map(|row| &row.item).collect();
        let side_chat = self.side_chat_for(native, &handoffs);
        let mut retry = None;
        // History from before a rewind ends at the switch, so it lacks them.
        let in_summary = summarised && self.rewound.handoff.is_none();
        if let (Some(first), Some(last), false, false) =
            (missed.first(), missed.last(), untold.is_empty(), in_summary)
        {
            let order = Order {
                from_instance: &run.provider_instance_id,
                transfer: None,
                strategy: Strategy::DeltaSinceTargetLastSeen,
                covered: Covered {
                    from: first.ordinal,
                    to: last.ordinal,
                },
                now: self.env().now(),
            };
            let handoff = self.handoff(order, &untold, &records.runs);
            retry = Some(handoff.id.clone());
            handoffs.push(handoff);
        }

        // A command carries none, but the agent's history can take it before.
        let injects = { self.session.get() }.is_some_and(|it| it.features().inject_history);
        let is_carried = injects || !prompt.slash_command;
        let budget = if handoffs.is_empty() || !is_carried {
            0
        } else {
            self.budget(loaded, &told, &covered, prompt).await?
        };
        let mut attachments = self.missed_attachments(&missed_ids, &of_missed);
        for attachment in self.unanswered_attachments().await? {
            let id = attachment_id(&attachment);
            if !attachments.iter().any(|known| attachment_id(known) == id) {
                attachments.push(attachment);
            }
        }
        Ok(Earlier {
            attachments,
            handoffs,
            side_chat,
            retry,
            budget,
            told,
        })
    }

    /// Files go with every prompt until the agent takes one. Commands carry
    /// none, and a missed run's own prompt was sent before what it missed.
    fn missed_attachments(&self, missed: &[RunId], rows: &[&Row]) -> Vec<ChatAttachment> {
        if rows.iter().all(|row| row.attachments().is_empty()) {
            return Vec::new();
        }
        let records = self.records();
        let delivered = records::delivered_attempts(&records.provider_turns);
        let prompted = records.attempts.iter().filter(|attempt| {
            attempt.provider_thread_id == self.provider_thread.id
                && delivered.contains(&attempt.id)
                && !missed.contains(&attempt.run_id)
        });
        let ordinal = |id: &RunId| {
            let run = records.runs.iter().find(|run| run.id == *id)?;
            (!self.commands.contains(&run.user_message_id)).then_some(run.ordinal)
        };
        let last = prompted
            .filter_map(|attempt| ordinal(&attempt.run_id))
            .max();
        let after = |row: &Row| {
            let mut runs = records.runs.iter();
            let run = runs.find(|run| Some(&run.id) == row.run_id.as_ref());
            run.is_some_and(|run| run.ordinal > last.unwrap_or(0))
        };
        let mut attachments: Vec<ChatAttachment> = Vec::new();
        for attachment in rows
            .iter()
            .filter(|row| after(row))
            .flat_map(|row| row.attachments())
        {
            let id = attachment_id(attachment);
            if !attachments.iter().any(|known| attachment_id(known) == id) {
                attachments.push(attachment.clone());
            }
        }
        attachments
    }

    /// Files of requests that another provider thread took and never answered.
    /// A provider switch hands history over as text, so they go with the prompt.
    async fn unanswered_attachments(&self) -> Result<Vec<ChatAttachment>, ReadError> {
        let (run, own) = (self.run(), &self.provider_thread.id);
        let moved = self.carried.iter().filter(|handoff| {
            handoff.thread_id == self.thread().id
                && handoff.to_provider_thread_id == *own
                && handoff.from_provider_thread_ids.iter().any(|id| id != own)
        });
        let moved: Vec<&ContextHandoff> = moved.collect();
        if moved.is_empty() {
            return Ok(Vec::new());
        }
        let all = self.all_turns().await?;
        let runs = &all.as_ref().unwrap_or(self.records()).runs;
        let mut unanswered: Vec<RunId> = Vec::new();
        for handoff in moved {
            let Covered { from, to } = handoff.covered_run_ordinals;
            // Merged history numbers another thread's runs; only the provider
            // threads tell them apart.
            let covered = || {
                runs.iter().filter(move |source| {
                    let thread = source.provider_thread_id.as_ref();
                    (from..=to).contains(&source.ordinal)
                        && source.ordinal < run.ordinal
                        && thread.is_some_and(|id| {
                            id == own || handoff.from_provider_thread_ids.contains(id)
                        })
                })
            };
            let answered = covered().filter(|source| {
                source.status == RunStatus::Completed
                    && !self.commands.contains(&source.user_message_id)
            });
            let answered = answered.map(|source| source.ordinal).max().unwrap_or(0);
            let owed = covered().filter(|source| {
                source.provider_thread_id.as_ref() != Some(own)
                    && matches!(source.status, RunStatus::Failed | RunStatus::Interrupted)
                    && source.ordinal > answered
            });
            unanswered.extend(owed.map(|source| source.id.clone()));
        }
        if unanswered.is_empty() {
            return Ok(Vec::new());
        }
        let rows = self.history_items(Some(&unanswered)).await?;
        let files = rows.iter().flat_map(|row| row.attachments());
        Ok(files.cloned().collect())
    }

    async fn budget(
        &self,
        loaded: &ProviderThread,
        told: &HashSet<TurnItemId>,
        covered: &HashSet<TurnItemId>,
        prompt: &Prompt,
    ) -> Result<i64, ReadError> {
        let known = self.known_usage(loaded);
        let usage = known.usage.as_ref();
        let estimate = if usage.is_none() && known.same_native {
            self.estimate(loaded, told, covered).await?
        } else {
            0
        };
        let room = Room {
            model_window: known.window,
            reported_window: usage.and_then(|usage| usage.max_tokens.flatten()),
            compacts_at: usage.and_then(|usage| usage.auto_compact_threshold.flatten()),
            used: usage.map(|usage| usage.used_tokens),
            estimate,
        };
        let text = if prompt.context.is_empty() {
            prompt.text.clone()
        } else {
            format!("{}\n\n{}", prompt.context, prompt.text)
        };
        Ok(history::budget(room, &text, &prompt.attachments))
    }

    /// Tokens the native session holds, counted from the stored items
    /// (`nativeContextEstimate`).
    async fn estimate(
        &self,
        loaded: &ProviderThread,
        told: &HashSet<TurnItemId>,
        covered: &HashSet<TurnItemId>,
    ) -> Result<i64, ReadError> {
        let all = self.all_turns().await?;
        let records = all.as_ref().unwrap_or(self.records());
        let thread = &self.provider_thread.id;
        let native = records::native_id(loaded);
        let delivered = records::delivered_attempts(&records.provider_turns);
        let accepted = || {
            records.attempts.iter().filter(|attempt| {
                attempt.provider_thread_id == *thread && delivered.contains(&attempt.id)
            })
        };
        let in_session: HashSet<&RunId> = accepted()
            .filter(|attempt| {
                let id = attempt.native_thread_id.as_ref().and_then(Option::as_ref);
                id.is_some() && id.map(String::as_str) == native
            })
            .map(|attempt| &attempt.run_id)
            .collect();
        // Older attempts do not name their session.
        let unnamed: HashSet<&RunId> = accepted()
            .filter(|attempt| attempt.native_thread_id.is_none())
            .map(|attempt| &attempt.run_id)
            .collect();
        let summaries: Vec<&Covered> = self
            .records()
            .context_handoffs
            .iter()
            .filter(|handoff| {
                let settled = delivery(handoff).is_some_and(|delivery| {
                    Some(delivery.native_thread_id.as_str()) == native
                        && delivery.status != DeliveryStatus::Pending
                });
                settled
                    && handoff.to_provider_thread_id == *thread
                    && handoff.strategy == Strategy::FullThreadSummary
                    && handoff.from_provider_thread_ids.contains(thread)
            })
            .map(|handoff| &handoff.covered_run_ordinals)
            .collect();
        let elsewhere: HashSet<&RunId> = records
            .runs
            .iter()
            .filter(|run| {
                run.status == RunStatus::RolledBack
                    || (run.provider_thread_id.as_ref() == Some(thread)
                        && summaries
                            .iter()
                            .any(|covered| (covered.from..=covered.to).contains(&run.ordinal)))
            })
            .map(|run| &run.id)
            .collect();

        let mut tokens = 0;
        for row in self.history_items(None).await? {
            let native = row.provider_thread_id.as_ref() == Some(thread)
                && row.run_id.as_ref().is_some_and(|run| {
                    in_session.contains(run)
                        || (unnamed.contains(run)
                            && !covered.contains(&row.id)
                            && !elsewhere.contains(run))
                });
            if row.run_id.as_ref() == Some(&self.run().id) || !(native || told.contains(&row.id)) {
                continue;
            }
            let message = history::historical_message(&row.item, true);
            tokens += message.map_or(0, |message| history::text_tokens(&message.text));
            if native {
                tokens += history::attachment_tokens(row.attachments());
            }
        }
        Ok(tokens)
    }

    /// The whole conversation for a new session, once per start: `None` when
    /// nothing is kept, or the run carries it already
    /// (`prepareRecoveryHandoff` and `recoveryRecords`).
    pub async fn recovery(&self) -> Result<Option<&Recovery>, ReadError> {
        if self.rewound.handoff.is_some() {
            return Ok(None);
        }
        let recovery = self.recovery.get_or_try_init(|| self.make_recovery());
        Ok(recovery.await?.as_ref())
    }

    async fn make_recovery(&self) -> Result<Option<Recovery>, ReadError> {
        let (run, thread) = (self.run(), self.thread());
        let rows = self.history_items(None).await?;
        let all = self.all_turns().await?;
        let runs = &all.as_ref().unwrap_or(self.records()).runs;
        let items: Vec<TurnItem> = rows.iter().map(|row| row.item.clone()).collect();
        let boundary = records::context_boundary(runs, &items);
        let from = boundary.max(1);
        let kept = runs.iter().filter(|source| {
            source.ordinal >= boundary
                && source.ordinal < run.ordinal
                && source.status != RunStatus::RolledBack
        });
        let kept: HashMap<&RunId, u64> = kept.map(|run| (&run.id, run.ordinal)).collect();
        let to = kept.values().copied().max().unwrap_or(from).max(from);
        let rows = rows.iter().filter(|row| match &row.run_id {
            Some(run) => kept.contains_key(run),
            None => boundary == 0,
        });
        let mut items = Vec::new();
        if boundary == 0 && thread.forked_from.is_some() {
            items = self
                .handoffs()?
                .inherited_items(self.reads(), thread)
                .await?;
        }
        let items: Vec<&TurnItem> = items.iter().chain(rows.map(|row| &row.item)).collect();
        if items.is_empty() {
            return Ok(None);
        }
        let stored = &self.provider_thread;
        let id = ids::context_transfer(
            "provider_resume_fallback",
            thread.id.as_str(),
            thread.id.as_str(),
            &self.env().uuids.v4(),
        );
        let transfer_id = ContextTransferId::new(id).expect("the id has a prefix");
        let now = self.env().now();
        let order = Order {
            from_instance: &stored.provider_instance_id,
            transfer: Some(transfer_id.clone()),
            strategy: Strategy::FullThreadSummary,
            covered: Covered { from, to },
            now,
        };
        let handoff = self.handoff(order, &items, runs);
        let transfer = ContextTransfer {
            id: transfer_id,
            r#type: OrchestrationV2ContextTransferType::ProviderHandoff,
            source_thread_id: thread.id.clone(),
            target_thread_id: thread.id.clone(),
            source_point: OrchestrationV2ContextSourcePoint {
                thread_id: thread.id.clone(),
                run_id: None,
                checkpoint_id: None,
                turn_item_id: None,
                provider_thread_ref: None,
                provider_turn_ref: None,
            },
            base_point: None,
            source_provider_instance_id: Some(stored.provider_instance_id.clone()),
            source_token_usage: None,
            target_provider_instance_id: Some(run.provider_instance_id.clone()),
            target_run_id: Some(run.id.clone()),
            status: OrchestrationV2ContextTransferStatus::ResolvedPortable,
            resolution: Some(Resolution::Variant1(Portable {
                strategy: Default::default(),
                context_handoff_id: handoff.id.clone(),
            })),
            created_by: OrchestrationV2Actor::System,
            error: None,
            created_at: now,
            updated_at: now,
            consumed_at: None,
        };
        let item = TurnItem::Handoff(Box::new(self.recovered_item(&handoff, now)));
        Ok(Some(Recovery {
            handoff,
            transfer,
            item,
        }))
    }

    /// Shows the user that the agent goes on in a new session.
    fn recovered_item(
        &self,
        handoff: &ContextHandoff,
        now: Timestamp,
    ) -> OrchestrationV2TurnItemHandoff {
        let (run, stored) = (self.run(), &self.provider_thread);
        let mut earlier = self.records().runs.iter().rev();
        let previous = earlier.find(|source| {
            source.provider_thread_id.as_ref() == Some(&stored.id)
                && source.ordinal < run.ordinal
                && source.started_at.is_some()
        });
        let previous = previous.map(|run| run.model_selection.clone());
        OrchestrationV2TurnItemHandoff {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: self.recovered_item_place().1,
            thread_id: run.thread_id.clone(),
            run_id: Some(run.id.clone()),
            node_id: Some(self.starting.root_node.id.clone()),
            provider_thread_id: Some(stored.id.clone()),
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            // The run's first place; the write asks the store for it.
            ordinal: run.ordinal * 1_000_000,
            status: OrchestrationV2TurnItemStatus::Completed,
            title: Some("Recovered context".to_owned()),
            started_at: Some(now),
            completed_at: Some(now),
            updated_at: now,
            r#type: Default::default(),
            context_handoff_id: handoff.id.clone(),
            from_provider_thread_ids: handoff.from_provider_thread_ids.clone(),
            to_provider_thread_id: handoff.to_provider_thread_id.clone(),
            from_provider_instance_ids: vec![stored.provider_instance_id.clone()],
            to_provider_instance_id: run.provider_instance_id.clone(),
            from_model_selections: Some(Some(previous.into_iter().collect())),
            to_model: Some(Some(run.model_selection.model.to_string())),
            strategy: OrchestrationV2TurnItemHandoffStrategy::FullThreadSummary,
            summary: Some(Some(handoff.summary_text.clone())),
        }
    }

    /// The same for every start of the run, so that a retry writes it again.
    pub fn recovered_item_place(&self) -> (RunId, TurnItemId) {
        let run = &self.run().id;
        let item = derive::run_signal_turn_item(run, "resume-fallback-handoff");
        (run.clone(), item)
    }

    /// The summary goes ahead of what is meant for this run, which is newer,
    /// and after what earlier runs left (`withRecoveryHandoff`).
    pub fn with_recovery(&self, recovery: Option<&Recovery>) -> Vec<ContextHandoff> {
        let Some(recovery) = recovery else {
            return self.carried.clone();
        };
        let carried = self.carried.iter().cloned();
        let (own, mut all): (Vec<_>, Vec<_>) =
            carried.partition(|handoff| handoff.target_run_id == self.run().id);
        all.push(recovery.handoff.clone());
        all.extend(own);
        all
    }
}

impl Recovery {
    /// Stored when the new session is there; the item only once the turn runs.
    pub fn events(&self, start: &Start) -> Vec<Event> {
        let now = self.handoff.created_at;
        let bodies = [
            EventBody::ContextHandoffUpdated(Box::new(self.handoff.clone())),
            EventBody::ContextTransferUpdated(Box::new(self.transfer.clone())),
        ];
        let events = bodies.map(|body| {
            let draft = start.draft(now, body).run(start.run().id.clone());
            draft.with_id(start.env().event_id())
        });
        events.into()
    }
}

pub(crate) fn attachment_id(attachment: &ChatAttachment) -> &str {
    match attachment {
        ChatAttachment::ChatImageAttachment(attachment) => attachment.id.as_str(),
        ChatAttachment::ChatFileAttachment(attachment) => attachment.id.as_str(),
        ChatAttachment::ChatUnknownAttachment(attachment) => attachment.id.as_str(),
    }
}
