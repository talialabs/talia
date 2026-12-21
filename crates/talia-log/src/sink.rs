//! Writing to the log (`orchestration-v2/EventSink.ts`).

use std::sync::Arc;

use talia_kernel::{EventStream, SinkError, Subscription, Write, Written, cause};
use talia_model::*;
use talia_store::WriteTx;

use crate::error::Failure;
use crate::events;
use crate::publish::Delivery;
use crate::{Log, Shared};

fn write_error(event_count: usize) -> impl FnOnce(Failure) -> SinkError {
    move |error| SinkError::Write {
        event_count,
        cause: Some(cause(error)),
    }
}

/// Places turn items, appends the events and applies them. Publication waits
/// for the commit; a rolled back transaction or savepoint drops it.
///
/// Every write goes through here inside one `WriteTx`, so several writes can
/// later share a transaction (`ProviderCommitBatch.ts`), each in a savepoint.
pub(crate) fn append_and_apply(
    shared: &Arc<Shared>,
    tx: &mut WriteTx<'_>,
    command_id: Option<&CommandId>,
    mut events: Vec<Event>,
    move_to_end: Option<&TurnItemId>,
) -> Result<Vec<Arc<StoredEvent>>, Failure> {
    let fold = shared.fold.get();
    fold.place(tx, &mut events, move_to_end)
        .map_err(Failure::Fold)?;
    let appended = events::append(tx, &shared.prompts, command_id, events)?;
    if appended.events.is_empty() {
        return Ok(Vec::new());
    }
    fold.apply(tx, &appended.events).map_err(Failure::Fold)?;
    let stored: Vec<_> = appended.events.into_iter().map(Arc::new).collect();
    let published: Vec<Delivery> = stored.iter().cloned().zip(appended.sizes).collect();
    let shared = Arc::clone(shared);
    tx.after_commit(move || shared.publisher.publish(&published));
    Ok(stored)
}

impl Log {
    /// Events that no command caused.
    pub async fn write(&self, write: Write) -> Result<Written, SinkError> {
        let event_count = write.events.len();
        let shared = Arc::clone(&self.0);
        self.store()
            .write(move |tx| -> Result<Written, Failure> {
                let events = append_and_apply(
                    &shared,
                    tx,
                    write.command_id.as_ref(),
                    write.events,
                    write.move_turn_item_to_end.as_ref(),
                )?;
                Ok(Written {
                    committed: true,
                    events,
                })
            })
            .await
            .map_err(write_error(event_count))
    }

    pub async fn latest_sequence(&self, thread_id: Option<&ThreadId>) -> Result<i64, SinkError> {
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

    pub fn subscribe(&self, subscription: Subscription) -> EventStream {
        self.stream(subscription)
    }
}
