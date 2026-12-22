//! Compares what the queue writes with what upstream's orchestrator writes. The
//! answers are in `tests/upstream/expected/`; `tests/upstream/regenerate.sh`
//! makes them again.

#![allow(clippy::unwrap_used)]

mod busy;
mod compare;
mod own;
mod stored;
mod world;
