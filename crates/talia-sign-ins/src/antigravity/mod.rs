//! Signing in to Antigravity: upstream's `AntigravityAuth.ts`, a state machine
//! of its own, and what `AntigravityDriver.ts` runs for it.

mod agent;
mod flow;
mod link;

pub use agent::Agy;
pub use flow::{Attempt, Driver, Failure, Flow};
pub use talia_antigravity::authorization::{Authorization, Redirect};
