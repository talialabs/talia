//! Compares decisions with those of upstream's orchestrator. The answers are in
//! `tests/upstream/expected/`; `tests/upstream/regenerate.sh` makes them again.

#![allow(clippy::unwrap_used)]

mod compare;
mod queued;
mod refuse;
mod run;
mod sessions;
mod stored;
mod worktree;
