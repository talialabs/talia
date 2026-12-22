//! Delegated tasks against upstream's answers, on the real store, log, reads and
//! engine. `tests/upstream/` made the answers.

#![allow(clippy::unwrap_used)]

mod agents;
mod compare;
mod complete;
mod request;
mod wake;
mod world;
