//! The queue between a terminal and one client that reads it, as upstream's
//! `terminalOutputStream` in `terminal/OutputProtocol.ts`. Output that comes
//! close together becomes one event. A client that falls 8 MiB behind loses its
//! queue and gets a new snapshot instead, so it never grows without bound.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use talia_contracts_rpc::TerminalAttachStreamEvent as Event;
use talia_prims::Clock;
use tokio::sync::Notify;

/// What waits for one client.
pub const MAX_QUEUED_BYTES: usize = 8 * 1024 * 1024;
/// What one batch holds.
const MAX_BATCH_BYTES: usize = 64 * 1024;
/// Charged per event so tiny ones cannot slip past the budget.
const EVENT_OVERHEAD: usize = 128;
/// Output within this long of a batch joins the next one, so a keystroke's echo
/// goes at once and a burst is not framed piece by piece.
const WINDOW: Duration = Duration::from_millis(10);
/// Less than this is soon with the client, so nobody waits for it.
const WORTH_SKIPPING: usize = 256 * 1024;

/// What an event costs in the queue: every field whose size varies.
#[must_use]
pub fn queued_size(event: &Event) -> usize {
    let ids = |thread: &str, terminal: &str| thread.len() + terminal.len();
    let snapshot = |s: &talia_contracts_rpc::TerminalSessionSnapshot| {
        let generation = s.session_generation.iter().flatten();
        ids(&s.thread_id, &s.terminal_id)
            + s.history.len()
            + s.cwd.len()
            + s.worktree_path.as_ref().map_or(0, |path| path.len())
            + s.label.len()
            + generation.map(|g| g.len()).sum::<usize>()
    };
    EVENT_OVERHEAD
        + match event {
            Event::Snapshot(e) => snapshot(&e.snapshot),
            Event::Restarted(e) => ids(&e.thread_id, &e.terminal_id) + snapshot(&e.snapshot),
            Event::Output(e) => ids(&e.thread_id, &e.terminal_id) + e.data.len(),
            Event::Error(e) => ids(&e.thread_id, &e.terminal_id) + e.message.len(),
            Event::Activity(e) => ids(&e.thread_id, &e.terminal_id) + e.label.len(),
            Event::Cleared(e) => {
                let pending = e.pending_control_sequence.as_ref();
                ids(&e.thread_id, &e.terminal_id) + pending.map_or(0, String::len)
            }
            Event::Exited(e) => ids(&e.thread_id, &e.terminal_id),
            Event::Closed(e) => ids(&e.thread_id, &e.terminal_id),
        }
}

#[derive(Default)]
struct Queue {
    events: VecDeque<(Event, usize)>,
    bytes: usize,
    /// Events other than output; any of them ends the wait for more.
    urgent: usize,
    overflowed: bool,
    /// When output may next go out without waiting.
    deadline: Duration,
}

impl Queue {
    fn drop_all(&mut self) {
        self.events.clear();
        self.bytes = 0;
        self.urgent = 0;
        self.overflowed = true;
    }
}

#[derive(Debug, PartialEq)]
pub enum Pulled {
    Batch(Vec<Event>),
    /// The queue was dropped: subscribe again, with a new snapshot.
    Overflowed,
}

pub struct OutputQueue {
    queue: Mutex<Queue>,
    ready: Notify,
    clock: Arc<dyn Clock>,
    limit: usize,
}

impl std::fmt::Debug for OutputQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputQueue").finish_non_exhaustive()
    }
}

/// Joins neighbouring output of one terminal; the last sequence stands for all.
fn coalesce(batch: Vec<Event>) -> Vec<Event> {
    let mut joined: Vec<Event> = Vec::with_capacity(batch.len());
    for event in batch {
        if let (Some(Event::Output(last)), Event::Output(next)) = (joined.last_mut(), &event)
            && last.thread_id == next.thread_id
            && last.terminal_id == next.terminal_id
        {
            last.data.push_str(&next.data);
            if next.sequence.is_some() {
                last.sequence = next.sequence;
            }
            continue;
        }
        joined.push(event);
    }
    joined
}

impl OutputQueue {
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>, limit: usize) -> Self {
        Self {
            queue: Mutex::default(),
            ready: Notify::new(),
            clock,
            limit,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Never waits. `false` when the queue overflowed: it takes no more until
    /// [`pull`](Self::pull) has said so.
    pub fn push(&self, event: Event) -> bool {
        let mut queue = self.lock();
        if queue.overflowed {
            return false;
        }
        let size = queued_size(&event);
        queue.bytes += size;
        queue.urgent += usize::from(!matches!(event, Event::Output(_)));
        queue.events.push_back((event, size));
        // One snapshot must fit even when its history fills the budget.
        let first = queue.events.front().map_or(0, |(_, size)| *size);
        if queue.bytes - first > self.limit {
            queue.drop_all();
        }
        let kept = !queue.overflowed;
        drop(queue);
        self.ready.notify_one();
        kept
    }

    /// Drops what waits when a snapshot of `snapshot` bytes tells it sooner.
    /// The reader then hears of it as if the queue had overflowed.
    pub fn skip(&self, snapshot: usize) -> bool {
        let mut queue = self.lock();
        if queue.overflowed || queue.bytes < WORTH_SKIPPING || queue.bytes / 2 < snapshot {
            return false;
        }
        queue.drop_all();
        drop(queue);
        self.ready.notify_one();
        true
    }

    /// The next events for the client. Safe to drop while waiting.
    pub async fn pull(&self) -> Pulled {
        loop {
            let wait = {
                let mut queue = self.lock();
                if queue.overflowed {
                    queue.overflowed = false;
                    return Pulled::Overflowed;
                }
                if queue.events.is_empty() {
                    None
                } else {
                    let now = self.clock.monotonic();
                    if now >= queue.deadline || queue.urgent > 0 || queue.bytes >= MAX_BATCH_BYTES {
                        queue.deadline = now + WINDOW;
                        return Pulled::Batch(coalesce(take(&mut queue)));
                    }
                    Some(queue.deadline - now)
                }
            };
            match wait {
                Some(wait) => tokio::select! {
                    () = self.ready.notified() => {}
                    () = self.clock.sleep(wait) => {}
                },
                None => self.ready.notified().await,
            }
        }
    }
}

/// The first event, and those after it that still fit the batch.
fn take(queue: &mut Queue) -> Vec<Event> {
    let mut batch = Vec::new();
    let mut bytes = 0;
    while let Some((_, size)) = queue.events.front() {
        if !batch.is_empty() && bytes + size > MAX_BATCH_BYTES {
            break;
        }
        let Some((event, size)) = queue.events.pop_front() else {
            break;
        };
        bytes += size;
        queue.urgent -= usize::from(!matches!(event, Event::Output(_)));
        batch.push(event);
    }
    queue.bytes -= bytes;
    batch
}
