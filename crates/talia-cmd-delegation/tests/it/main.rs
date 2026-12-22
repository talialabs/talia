//! Delegated tasks against upstream's answers, on the real store, log, reads and
//! engine. `tests/upstream/` made the answers.

#![allow(clippy::unwrap_used)]

mod agents;
mod callers;
mod compare;
mod complete;
mod followup;
mod request;
mod stop;
mod tools;
mod wake;
mod world;
