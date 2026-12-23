//! Writing to the log (`orchestration-v2/EventSink.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use talia_fold::Placement;
use talia_kernel::{
    CancelEffects, CommandCommit, CommandReceipt, Committed, EventSink, EventStream, Guard, Lane,
    PendingEffect, ReceiptStatus, RejectedCommand, SinkError, Subscription, Write, Written, cause,
};
use talia_model::*;
use talia_store::WriteTx;

use crate::error::Failure;
use crate::events::{self, Range};
use crate::fold;
use crate::guards;
use crate::outbox;
use crate::publish::Delivery;
use crate::receipts::{self, Found};
use crate::rewrite;
use crate::runs;
use crate::{Log, Shared};

fn write_error(event_count: usize) -> impl FnOnce(Failure) -> SinkError {
    move |error| SinkError::Write {
        event_count,
        cause: Some(cause(error)),
    }
}

/// What the commit of one write has to tell, in upstream's order: cancelled
/// effects, new effects, events.
#[derive(Default)]
struct Announcement {
    cancelled: Vec<String>,
    lanes: Vec<Lane>,
    effects: usize,
    events: Vec<Delivery>,
    /// Runs these events ended, for the metrics.
    ended: Vec<runs::Outcome>,
}

impl Announcement {
    /// A rolled back transaction or savepoint drops it.
    fn after_commit(self, shared: &Arc<Shared>, tx: &mut WriteTx<'_>) {
        let shared = Arc::clone(shared);
        tx.after_commit(move || {
            if !self.cancelled.is_empty() {
                shared.cancellations.signal(&self.cancelled);
                shared.lanes.wake(&Lane::ALL, self.cancelled.len());
                shared.settled.announce();
            }
            shared.lanes.wake(&self.lanes, self.effects);
            // Before publication, so that a publish cut short loses none.
            runs::record(&shared.counted_runs, &self.ended);
            shared.publisher.publish(&self.events);
        });
    }
}

/// Appends events that were placed and checked, and applies them.
///
/// Every write goes through here inside one `WriteTx`, so several writes can
/// later share a transaction (`ProviderCommitBatch.ts`), each in a savepoint.
fn append_and_apply(
    shared: &Shared,
    tx: &WriteTx<'_>,
    command_id: Option<&CommandId>,
    events: Vec<Event>,
    announcement: &mut Announcement,
) -> Result<Vec<Arc<StoredEvent>>, Failure> {
    let appended = events::append(tx, &shared.prompts, command_id, events)?;
    if appended.events.is_empty() {
        return Ok(Vec::new());
    }
    shared
        .tables
        .apply(tx, &appended.events, shared.now())
        .map_err(Failure::Fold)?;
    let stored: Vec<_> = appended.events.into_iter().map(Arc::new).collect();
    announcement.events = stored.iter().cloned().zip(appended.sizes).collect();
    announcement.ended = runs::outcomes(tx, &stored);
    Ok(stored)
}

fn place(
    shared: &Shared,
    tx: &WriteTx<'_>,
    events: &mut [Event],
    move_to_end: Option<&TurnItemId>,
) -> Result<(), Failure> {
    shared
        .tables
        .place(tx, events, move_to_end)
        .map_err(Failure::Fold)
}

/// Cancels and then stores the effect rows of a write.
fn effects(
    shared: &Shared,
    tx: &WriteTx<'_>,
    own: Option<&ThreadId>,
    cancel: Option<&CancelEffects>,
    pending: &[PendingEffect],
    announcement: &mut Announcement,
) -> Result<(), Failure> {
    if let Some(cancel) = cancel {
        announcement.cancelled = outbox::cancel(tx, own, cancel, shared.now())?;
    }
    outbox::enqueue(tx, pending, shared.now())?;
    announcement.lanes = outbox::lanes_of(pending);
    announcement.effects = pending.len();
    Ok(())
}

fn commit_command(
    shared: &Arc<Shared>,
    tx: &mut WriteTx<'_>,
    commit: CommandCommit,
) -> Result<Committed, Failure> {
    let mut receipt = CommandReceipt {
        command_id: commit.command_id.clone(),
        thread_id: commit.thread_id.clone(),
        command_type: commit.command_type.to_owned(),
        accepted_at: commit.accepted_at,
        result_sequence: 0,
        status: ReceiptStatus::Accepted,
        error: None,
    };
    if !receipts::insert_if_absent(tx, &receipt)? {
        return earlier_result(tx, &commit.command_id);
    }
    let mut events = commit.events;
    if let Some(error) = guards::missing_source(tx, commit.command_type, &events)? {
        receipt.result_sequence = events::latest_sequence(tx, Some(&commit.thread_id))?;
        receipt.status = ReceiptStatus::Rejected;
        receipt.error = Some(error.to_owned());
        receipts::upsert(tx, &receipt)?;
        return Ok(Committed {
            receipt,
            events: Vec::new(),
            committed: false,
            cancelled_effects: 0,
        });
    }
    if let Some(run_id) = &commit.delegated_completion_only_run {
        rewrite::delegated_completion_only(tx, &mut events, Some(run_id))?;
    }
    rewrite::keep_recorded(tx, &mut events, false)?;
    place(shared, tx, &mut events, None)?;
    let mut announcement = Announcement::default();
    let stored = append_and_apply(
        shared,
        tx,
        Some(&commit.command_id),
        events,
        &mut announcement,
    )?;
    // A stop that changes nothing can still queue the stop of its delegated
    // tasks. A plan with nothing in it is stored as well: the engine sends one
    // for a command that may change nothing (`Orchestrator.ts:19568-19589`).
    receipt.result_sequence = match stored.last() {
        Some(last) => last.sequence,
        None if !commit.effects.is_empty() || commit.cancel_effects.is_none() => {
            events::latest_sequence(tx, Some(&commit.thread_id))?
        }
        None => return Err(Failure::NoEvents(commit.command_id)),
    };
    effects(
        shared,
        tx,
        Some(&commit.thread_id),
        commit.cancel_effects.as_ref(),
        &commit.effects,
        &mut announcement,
    )?;
    receipts::upsert(tx, &receipt)?;
    let cancelled_effects = announcement.cancelled.len();
    announcement.after_commit(shared, tx);
    Ok(Committed {
        receipt,
        events: stored,
        committed: true,
        cancelled_effects,
    })
}

/// What a command id that was handled before answers with.
fn earlier_result(tx: &WriteTx<'_>, command_id: &CommandId) -> Result<Committed, Failure> {
    let receipt = match receipts::find(tx, command_id)? {
        Found::Thread(receipt) => receipt,
        Found::Project => return Err(Failure::ProjectCommand(command_id.clone())),
        Found::None => return Err(Failure::ReceiptGone(command_id.clone())),
    };
    let range = Range {
        command_id: Some(command_id.clone()),
        ..Range::default()
    };
    let page = events::read(tx, &range, i64::MAX as usize, false)?;
    Ok(Committed {
        receipt,
        events: page.events.into_iter().map(Arc::new).collect(),
        committed: false,
        cancelled_effects: 0,
    })
}

fn commit_rejected(tx: &WriteTx<'_>, rejected: RejectedCommand) -> Result<CommandReceipt, Failure> {
    let receipt = CommandReceipt {
        result_sequence: events::latest_sequence(tx, Some(&rejected.thread_id))?,
        command_id: rejected.command_id,
        thread_id: rejected.thread_id,
        command_type: rejected.command_type.to_owned(),
        accepted_at: rejected.rejected_at,
        status: ReceiptStatus::Rejected,
        error: Some(rejected.error),
    };
    if receipts::insert_if_absent(tx, &receipt)? {
        return Ok(receipt);
    }
    Ok(match receipts::find(tx, &receipt.command_id)? {
        Found::Thread(existing) => existing,
        Found::Project | Found::None => receipt,
    })
}

fn write_events(
    shared: &Arc<Shared>,
    tx: &mut WriteTx<'_>,
    write: Write,
) -> Result<Written, Failure> {
    let refused = Written {
        committed: false,
        events: Vec::new(),
    };
    let mut events = write.events;
    if write.skip_unchanged_node && guards::node_is_stored(tx, &events)? {
        return Ok(Written {
            committed: true,
            events: Vec::new(),
        });
    }
    // A guard on a run names the thread whose effects the write may cancel.
    let own = match &write.guard {
        Guard::RunCurrent { thread_id, .. } => Some(thread_id.clone()),
        _ => events.first().map(|event| event.thread_id.clone()),
    };
    if !guards::holds(tx, write.guard)? {
        return Ok(refused);
    }
    if let Some(imported) = &write.unless_native_thread_owned
        && guards::native_thread_owned(tx, imported)?
    {
        return Ok(refused);
    }
    if write.delegated_completion_only {
        rewrite::delegated_completion_only(tx, &mut events, None)?;
    }
    if write.guard_pending_request_cancellations {
        rewrite::drop_stale_cancellations(tx, &mut events)?;
    }
    rewrite::keep_recorded(tx, &mut events, write.keep_stored_context_usage)?;
    if let (Some((run, item)), Some(event)) = (&write.turn_item_at_run_start, events.first()) {
        let thread = &event.thread_id;
        fold::reserve(tx, thread, item, Some(run), Placement::RunStart).map_err(Failure::Fold)?;
    }
    place(
        shared,
        tx,
        &mut events,
        write.move_turn_item_to_end.as_ref(),
    )?;
    let mut announcement = Announcement::default();
    let stored = append_and_apply(
        shared,
        tx,
        write.command_id.as_ref(),
        events,
        &mut announcement,
    )?;
    effects(
        shared,
        tx,
        own.as_ref(),
        write.cancel_effects.as_ref(),
        &write.effects,
        &mut announcement,
    )?;
    announcement.after_commit(shared, tx);
    Ok(Written {
        committed: true,
        events: stored,
    })
}

#[async_trait]
impl EventSink for Log {
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError> {
        let event_count = commit.events.len();
        let shared = Arc::clone(&self.0);
        self.store()
            .write(move |tx| commit_command(&shared, tx, commit))
            .await
            .map_err(write_error(event_count))
    }

    async fn commit_rejected(
        &self,
        rejected: RejectedCommand,
    ) -> Result<CommandReceipt, SinkError> {
        self.store()
            .write(move |tx| commit_rejected(tx, rejected))
            .await
            .map_err(write_error(0))
    }

    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        let event_count = write.events.len();
        let shared = Arc::clone(&self.0);
        self.store()
            .write(move |tx| write_events(&shared, tx, write))
            .await
            .map_err(write_error(event_count))
    }

    async fn receipt(&self, command_id: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        let command_id = command_id.clone();
        self.store()
            .read(move |conn| {
                Ok(match receipts::find(conn, &command_id)? {
                    Found::Thread(receipt) => Some(receipt),
                    Found::Project | Found::None => None,
                })
            })
            .await
            .map_err(|error: Failure| SinkError::Stream {
                thread_id: None,
                cause: Some(cause(error)),
            })
    }

    async fn reserve_turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
        run_id: Option<&RunId>,
    ) -> Result<(), SinkError> {
        let (thread_id, item_id) = (thread_id.clone(), item_id.clone());
        let run_id = run_id.cloned();
        self.store()
            .write(move |tx| {
                fold::reserve(tx, &thread_id, &item_id, run_id.as_ref(), Placement::Append)
                    .map_err(Failure::Fold)
            })
            .await
            .map_err(write_error(0))
    }

    async fn latest_sequence(&self, thread_id: Option<&ThreadId>) -> Result<i64, SinkError> {
        let wanted = thread_id.cloned();
        let owned = wanted.clone();
        self.store()
            .read(move |conn| events::latest_sequence(conn, owned.as_ref()))
            .await
            .map_err(|error: Failure| SinkError::Stream {
                thread_id: wanted,
                cause: Some(cause(error)),
            })
    }

    fn subscribe(&self, subscription: Subscription) -> EventStream {
        self.stream(subscription)
    }
}
