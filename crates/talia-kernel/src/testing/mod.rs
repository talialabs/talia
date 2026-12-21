//! Fakes, so that a crate can be tested before the ones it calls exist.
//! Enable with the feature `testing` in `[dev-dependencies]`.

mod session;
mod store;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use talia_model::*;
use talia_prims::{ManualClock, UuidSource};

pub use session::{Call, FakeSession};
pub use store::{FakeReads, FakeSink, UpsertOverlay};

use crate::decide::{CommandHandler, Decide, Plan};
use crate::env::Env;
use crate::error::DispatchError;
use crate::lock::KeyedLocks;
use crate::ports::Overlay;
use crate::reads::Reads;
use crate::tables::CommandTable;

/// Not random: `v4-1`, `v7-2`, …, so an event's id is `event:v7-<n>`.
#[derive(Default)]
pub struct CountingUuids(AtomicU64);

impl CountingUuids {
    fn next(&self) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed) + 1
    }
}

impl UuidSource for CountingUuids {
    fn v4(&self) -> String {
        format!("v4-{}", self.next())
    }
    fn v7(&self) -> String {
        format!("v7-{}", self.next())
    }
}

pub fn id<T: TryFrom<String, Error: std::fmt::Debug>>(text: &str) -> T {
    T::try_from(text.to_owned()).expect("a valid id")
}

/// A clock at the Unix epoch, like upstream's test clock, and [`CountingUuids`].
pub fn env() -> Env {
    Env {
        clock: Arc::new(ManualClock::at(0)),
        uuids: Arc::new(CountingUuids::default()),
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
