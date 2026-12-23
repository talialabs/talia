//! What upstream's hub and thread feeder did (`tests/upstream/record.sh`), done
//! here with the same input.
#![allow(clippy::unwrap_used)]

mod hub;
mod threads;

use std::sync::Arc;

use talia_app::Need;
use talia_kernel::Env;
use talia_kernel::testing::CountingUuids;
use talia_prims::{DateTimeUtc, ManualClock};

/// The environment at `started`, and its clock.
fn env(started: &str) -> (ManualClock, Need<Env>) {
    let clock = ManualClock::at(DateTimeUtc::parse(started).unwrap().millis());
    let env = Env {
        clock: Arc::new(clock.clone()),
        uuids: Arc::new(CountingUuids::default()),
    };
    (clock, Need::ready(Arc::new(env)))
}
