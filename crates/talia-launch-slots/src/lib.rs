//! Holds delegated tasks back while the account they would run on cannot take
//! them (`orchestration-v2/DelegateLaunches.ts`).
//!
//! - [`state`]: accounts, the queue and what holds an account back, as plain
//!   functions of the time. `pressure` is how fast one may start again.
//! - `usage`: what a reading of an account's limits says.
//! - `signal`: what a stored error says.
//! - [`limited`]: the limits that still hold when the server starts.
//! - [`service`]: the lock, the waiting and the dispatcher.
//!
//! What it is for and who calls it: `docs/design/as-built/talia-launch-slots.md`.

mod feature;
pub mod limited;
mod pressure;
pub mod service;
mod signal;
mod state;
pub mod usage;

pub use feature::LaunchSlotsFeature;
