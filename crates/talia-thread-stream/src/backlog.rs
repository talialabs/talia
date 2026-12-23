//! What one client of a thread was not sent yet (`LiveStreamBudget.ts` with
//! `ThreadLiveEventCoalescer.ts`). Updates go on replacing each other while a
//! chunk is on its way.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::StreamExt as _;
use talia_kernel::{EventStream, SinkError, cause};
use talia_model::{StoredEvent, ThreadId};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::Live;
use crate::coalesce::{Coalescer, MAX_PENDING};

/// How long an update waits for a later one that replaces it.
const COALESCE_WINDOW: Duration = Duration::from_millis(50);
const MAX_ITEMS: usize = 1_000;
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("The live event buffer is full. Resume from the last received sequence.")]
struct Full;

/// Counts what is written.
struct Size(usize);

impl io::Write for Size {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// How long the event is as it is sent, which can be far less than it is stored.
fn size_of(live: &Live) -> Result<usize, serde_json::Error> {
    let mut size = Size(0);
    serde_json::to_writer(&mut size, &live.item())?;
    Ok(size.0)
}

#[derive(Default)]
struct Held {
    ready: VecDeque<Live>,
    /// After all of `ready`.
    coalescer: Coalescer,
    /// When what is in `coalescer` goes out.
    deadline: Option<Instant>,
    /// Of each event here, by its sequence.
    sizes: HashMap<i64, usize>,
    bytes: usize,
    /// Count and bytes of what the client has not acknowledged.
    in_flight: (usize, usize),
    ended: bool,
}

impl Held {
    fn len(&self) -> usize {
        self.ready.len() + self.coalescer.len()
    }

    fn add(&mut self, live: Live, size: usize) -> Result<(), Full> {
        self.sizes.insert(live.sequence, size);
        self.bytes += size;
        let (now_ready, replaced) = self.coalescer.offer(live);
        self.ready.extend(now_ready);
        self.bytes -= replaced.map_or(0, |sequence| self.sizes.remove(&sequence).unwrap_or(0));
        self.deadline = match self.coalescer.is_empty() {
            true => None,
            false => { self.deadline }.or_else(|| Some(Instant::now() + COALESCE_WINDOW)),
        };
        let items = self.len() + self.in_flight.0;
        // One that is larger than the limit still passes alone: refusing it would
        // make the client's resume fail for ever.
        if items > MAX_ITEMS || (items > 1 && self.bytes + self.in_flight.1 > MAX_BYTES) {
            return Err(Full);
        }
        Ok(())
    }

    /// What goes out now: everything that waits for nothing any more.
    fn take(&mut self) -> Vec<Live> {
        if self.ended || self.deadline.is_some_and(|at| Instant::now() >= at) {
            self.ready.extend(self.coalescer.flush());
            self.deadline = None;
        }
        let count = self.ready.len().min(MAX_PENDING);
        let chunk: Vec<Live> = self.ready.drain(..count).collect();
        let sizes = chunk
            .iter()
            .filter_map(|it| self.sizes.remove(&it.sequence));
        self.in_flight = (count, sizes.sum());
        self.bytes -= self.in_flight.1;
        chunk
    }
}

#[derive(Default)]
pub(crate) struct Backlog {
    held: Mutex<Held>,
    changed: Notify,
}

impl Backlog {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes every event as soon as it is there. Ends only with an error.
    pub(crate) async fn fill(
        &self,
        mut events: EventStream,
        thread_id: &ThreadId,
        cut: impl Fn(&StoredEvent) -> Live,
    ) -> SinkError {
        let failed = |error| SinkError::Stream {
            thread_id: Some(thread_id.clone()),
            cause: Some(error),
        };
        while let Some(event) = events.next().await {
            let live = match event {
                Ok(stored) => cut(&stored),
                Err(error) => return error,
            };
            let size = match size_of(&live) {
                Ok(size) => size,
                Err(error) => return failed(cause(error)),
            };
            if let Err(full) = self.lock().add(live, size) {
                tracing::warn!(%thread_id, "orchestration live event buffer is full");
                return failed(cause(full));
            }
            self.changed.notify_one();
        }
        self.lock().ended = true;
        self.changed.notify_one();
        std::future::pending().await
    }

    /// The next chunk, once the client has the one before. `None` at the end.
    pub(crate) async fn next(&self) -> Option<Vec<Live>> {
        self.lock().in_flight = (0, 0);
        loop {
            let (chunk, ended, deadline) = {
                let mut held = self.lock();
                (held.take(), held.ended, held.deadline)
            };
            if !chunk.is_empty() {
                return Some(chunk);
            }
            if ended {
                return None;
            }
            let changed = self.changed.notified();
            match deadline {
                Some(at) => drop(tokio::time::timeout_at(at, changed).await),
                None => changed.await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    fn live(sequence: i64, body: serde_json::Value) -> Live {
        let event = json!({
            "id": format!("event:{sequence}"),
            "threadId": "thread:1",
            "occurredAt": "2026-01-01T00:00:00.000Z",
            "type": body["type"],
            "payload": body["payload"],
        });
        Live {
            sequence,
            event: serde_json::from_value(event).unwrap(),
        }
    }

    fn message(sequence: i64, id: &str, text: &str, streaming: bool) -> Live {
        live(
            sequence,
            json!({ "type": "message.updated", "payload": {
                "id": id, "threadId": "thread:1", "runId": null, "nodeId": null,
                "role": "assistant", "text": text, "attachments": [], "streaming": streaming,
                "createdBy": "agent", "creationSource": "provider",
                "createdAt": "2026-01-01T00:00:00.000Z", "updatedAt": "2026-01-01T00:00:00.000Z",
            } }),
        )
    }

    fn sequences(chunk: &[Live]) -> Vec<i64> {
        chunk.iter().map(|live| live.sequence).collect()
    }

    fn add(held: &mut Held, live: Live) -> Result<(), Full> {
        let size = size_of(&live).unwrap();
        held.add(live, size)
    }

    #[tokio::test(start_paused = true)]
    async fn an_update_is_replaced_while_a_chunk_is_on_its_way() {
        let mut held = Held::default();
        add(&mut held, message(1, "message:a", "done", false)).unwrap();
        assert_eq!(sequences(&held.take()), [1]);
        // Far longer than the window, and more than the client may have waiting.
        for sequence in 2..5_000 {
            tokio::time::advance(Duration::from_millis(1)).await;
            let text = "x".repeat(10_000);
            add(&mut held, message(sequence, "message:b", &text, true)).unwrap();
        }
        assert_eq!(sequences(&held.take()), [4_999]);
        assert_eq!((held.bytes, held.sizes.len()), (0, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn too_much_that_nothing_replaces_is_an_error() {
        let mut held = Held::default();
        let large = "x".repeat(MAX_BYTES);
        add(&mut held, message(1, "message:a", &large, false)).unwrap();
        assert!(add(&mut held, message(2, "message:b", "", false)).is_err());

        let mut held = Held::default();
        add(&mut held, message(1, "message:a", &large, false)).unwrap();
        held.take();
        assert!(add(&mut held, message(2, "message:b", "", false)).is_err());

        let mut held = Held::default();
        for sequence in 0..1_000 {
            add(&mut held, message(sequence, "message:a", "", false)).unwrap();
        }
        assert!(add(&mut held, message(1_000, "message:a", "", false)).is_err());
    }
}
