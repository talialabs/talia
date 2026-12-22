//! Keeps the agent processes: opens one when a thread needs it, shares it
//! between threads, passes its events on, and ends it. Upstream's
//! `ProviderSessionManager.ts`.

// `AdapterError` is an interface type and large; errors are rare here.
#![allow(clippy::result_large_err)]

mod exposed;
mod failure;
mod feature;
mod holds;
mod idle;
mod items;
mod manager;
mod pump;
mod released;
mod retired;
mod retry;
mod subscribers;
mod suggestions;
mod work;

pub use failure::failure_message;
pub use feature::SessionsFeature;
pub use manager::{SessionDeps, SessionManager};
