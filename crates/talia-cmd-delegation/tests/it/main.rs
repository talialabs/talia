//! Delegated tasks against upstream's answers, on the real store, log, reads and
//! engine. `tests/upstream/` made the answers.

#![allow(clippy::unwrap_used)]

mod agents;
mod callers;
mod compare;
mod complete;
mod continues;
mod faults;
mod followup;
mod questions;
mod recover;
mod remote;
mod request;
mod retries;
mod settle;
mod stop;
mod there;
mod tools;
mod wake;
mod world;
