//! Compares decisions with those of upstream's orchestrator. The answers are in
//! `tests/upstream/expected/`; `tests/upstream/regenerate.sh` makes them again.

#![allow(clippy::unwrap_used)]

mod compare;
/// Upstream's answers to the reads of a decision, as the messages' tests have them.
#[path = "../../../talia-cmd-message/tests/it/stored.rs"]
mod stored;
