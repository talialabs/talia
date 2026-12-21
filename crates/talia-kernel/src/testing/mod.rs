//! Fakes, so that a crate can be tested before the ones it calls exist.
//! Enable with the feature `testing` in `[dev-dependencies]`.

mod session;
mod store;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use talia_model::*;

pub use session::{Call, FakeSession};
pub use store::{FakeReads, FakeSink, UpsertOverlay};

use crate::decide::{CommandHandler, Decide, Plan};
use crate::env::{Clock, Env, Ids};
use crate::error::DispatchError;
use crate::lock::KeyedLocks;
use crate::ports::Overlay;
use crate::reads::Reads;
use crate::tables::CommandTable;

/// Starts at the Unix epoch, like upstream's test clock.
#[derive(Default)]
pub struct TestClock(AtomicI64);

impl TestClock {
    pub fn advance_ms(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::Relaxed);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_epoch_millis(self.0.load(Ordering::Relaxed)).expect("a valid date")
    }
}

/// `event:1`, `event:2`, … and `uuid-1`, …
#[derive(Default)]
pub struct CountingIds(AtomicU64);

impl Ids for CountingIds {
    fn event(&self) -> EventId {
        let n = self.0.fetch_add(1, Ordering::Relaxed) + 1;
        id(&format!("event:{n}"))
    }
    fn uuid(&self) -> String {
        format!("uuid-{}", self.0.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

pub fn id<T: TryFrom<String, Error: std::fmt::Debug>>(text: &str) -> T {
    T::try_from(text.to_owned()).expect("a valid id")
}

pub fn env() -> Env {
    Env {
        clock: Arc::new(TestClock::default()),
        ids: Arc::new(CountingIds::default()),
    }
}

/// Runs one handler as the engine would, and returns what it planned.
pub async fn decide(
    handler: &dyn CommandHandler,
    command: &Command,
    reads: FakeReads,
    others: &CommandTable,
) -> Result<Plan, DispatchError> {
    let env = env();
    let reads: Arc<dyn Reads> = Arc::new(reads);
    let overlay: Arc<dyn Overlay> = Arc::new(UpsertOverlay);
    let lock = KeyedLocks::default()
        .thread(command.thread_id().clone())
        .await;
    let mut cx = Decide::new(&lock, &env, &reads, &overlay, others);
    handler.decide(&mut cx, command).await?;
    Ok(cx.plan)
}
