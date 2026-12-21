//! Writing to the log (`orchestration-v2/EventSink.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use talia_kernel::{
    CommandCommit, CommandReceipt, Committed, EventSink, EventStream, Guard, PendingEffect,
    ReceiptStatus, RejectedCommand, SinkError, Subscription, Write, Written, cause,
};
use talia_model::*;
use talia_store::WriteTx;

use crate::error::Failure;
use crate::events::{self, Range};
use crate::outbox;
use crate::publish::Delivery;
use crate::receipts::{self, Found};
use crate::{Log, Shared};

fn write_error(event_count: usize) -> impl FnOnce(Failure) -> SinkError {
    move |error| SinkError::Write {
        event_count,
        cause: Some(cause(error)),
    }
}

/// Appends events that were placed and checked, and applies them. Publication
/// waits for the commit; a rolled back transaction or savepoint drops it.
///
/// Every write goes through here inside one `WriteTx`, so several writes can
/// later share a transaction (`ProviderCommitBatch.ts`), each in a savepoint.
fn append_and_apply(
    shared: &Arc<Shared>,
    tx: &mut WriteTx<'_>,
    command_id: Option<&CommandId>,
    events: Vec<Event>,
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
    let published: Vec<Delivery> = stored.iter().cloned().zip(appended.sizes).collect();
    let shared = Arc::clone(shared);
    tx.after_commit(move || shared.publisher.publish(&published));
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

/// The effect rows of a write, and after the commit their lanes.
fn enqueue(
    shared: &Shared,
    tx: &mut WriteTx<'_>,
    effects: &[PendingEffect],
) -> Result<(), Failure> {
    outbox::enqueue(tx, effects, shared.now())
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
    place(shared, tx, &mut events, None)?;
    let stored = append_and_apply(shared, tx, Some(&commit.command_id), events)?;
    // A stop that changes nothing can still queue the stop of its delegated tasks.
    receipt.result_sequence = match stored.last() {
        Some(last) => last.sequence,
        None if !commit.effects.is_empty() => {
            events::latest_sequence(tx, Some(&commit.thread_id))?
        }
        None => return Err(Failure::NoEvents(commit.command_id)),
    };
    let cancelled = match &commit.cancel_effects {
        Some(cancel) => outbox::cancel(tx, &commit.thread_id, cancel, shared.now())?,
        None => Vec::new(),
    };
    enqueue(shared, tx, &commit.effects)?;
    receipts::upsert(tx, &receipt)?;
    Ok(Committed {
        receipt,
        events: stored,
        committed: true,
        cancelled_effects: cancelled.len(),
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

fn commit_rejected(
    tx: &WriteTx<'_>,
    rejected: RejectedCommand,
) -> Result<CommandReceipt, Failure> {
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
    if !matches!(write.guard, Guard::None) {
        return Err(Failure::Stored {
            what: "guard",
            value: "not built".to_owned(),
        });
    }
    let mut events = write.events;
    place(shared, tx, &mut events, write.move_turn_item_to_end.as_ref())?;
    let stored = append_and_apply(shared, tx, write.command_id.as_ref(), events)?;
    enqueue(shared, tx, &write.effects)?;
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
