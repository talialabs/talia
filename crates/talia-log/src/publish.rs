//! Live delivery of committed events. Everything is published from the writer
//! thread, so subscribers see commit order.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use talia_kernel::EventFilter;
use talia_model::{StoredEvent, ThreadId};
use tokio::sync::mpsc;

/// What a client's stream may hold undelivered (`LiveStreamBudget.ts`).
pub(crate) const MAX_ITEMS: usize = 1_000;
pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Wanted {
    pub thread_id: Option<ThreadId>,
    pub kind: Option<&'static str>,
    pub filter: EventFilter,
}

impl Wanted {
    pub fn matches(&self, stored: &StoredEvent) -> bool {
        self.thread_id
            .as_ref()
            .is_none_or(|id| stored.event.thread_id == *id)
            && self
                .kind
                .is_none_or(|kind| stored.event.body.kind() == kind)
            && self.filter.includes(&stored.event.body)
    }
}

/// How much one bounded subscriber holds.
#[derive(Default)]
pub(crate) struct Budget {
    items: AtomicUsize,
    bytes: AtomicUsize,
    overflowed: AtomicBool,
}

impl Budget {
    pub fn overflowed(&self) -> bool {
        self.overflowed.load(Ordering::Acquire)
    }

    pub fn release(&self, bytes: usize) {
        self.items.fetch_sub(1, Ordering::AcqRel);
        self.bytes.fetch_sub(bytes, Ordering::AcqRel);
    }

    /// Takes room for one more item. A single item larger than the byte limit
    /// still passes when nothing else is held: refusing it would make the
    /// client's resume fail for ever.
    fn take(&self, bytes: usize) -> bool {
        let items = self.items.load(Ordering::Acquire);
        let held = self.bytes.load(Ordering::Acquire);
        if items >= MAX_ITEMS || (items > 0 && held.saturating_add(bytes) > MAX_BYTES) {
            self.overflowed.store(true, Ordering::Release);
            return false;
        }
        self.items.fetch_add(1, Ordering::AcqRel);
        self.bytes.fetch_add(bytes, Ordering::AcqRel);
        true
    }
}

pub(crate) type Delivery = (Arc<StoredEvent>, usize);

struct Subscriber {
    wanted: Wanted,
    send: mpsc::UnboundedSender<Delivery>,
    budget: Option<Arc<Budget>>,
}

pub(crate) struct Live {
    pub receive: mpsc::UnboundedReceiver<Delivery>,
    pub budget: Option<Arc<Budget>>,
}

#[derive(Default)]
pub(crate) struct Publisher(Mutex<Vec<Subscriber>>);

impl Publisher {
    fn subscribers(&self) -> std::sync::MutexGuard<'_, Vec<Subscriber>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Everything published from now on that `wanted` matches is delivered.
    pub fn register(&self, wanted: Wanted, bounded: bool) -> Live {
        let (send, receive) = mpsc::unbounded_channel();
        let budget = bounded.then(Arc::<Budget>::default);
        let mut subscribers = self.subscribers();
        subscribers.retain(|subscriber| !subscriber.send.is_closed());
        subscribers.push(Subscriber {
            wanted,
            send,
            budget: budget.clone(),
        });
        Live { receive, budget }
    }

    pub fn publish(&self, events: &[Delivery]) {
        self.subscribers().retain(|subscriber| {
            for (event, bytes) in events {
                if !subscriber.wanted.matches(event) {
                    continue;
                }
                if subscriber
                    .budget
                    .as_ref()
                    .is_some_and(|budget| !budget.take(*bytes))
                {
                    tracing::warn!("orchestration live event buffer is full");
                    return false;
                }
                if subscriber.send.send((Arc::clone(event), *bytes)).is_err() {
                    return false;
                }
            }
            true
        });
    }
}
