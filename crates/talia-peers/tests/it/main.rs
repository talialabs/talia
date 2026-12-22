//! Two servers with nothing in them but signing in and links, on ports of
//! this machine, against what two upstream servers said
//! (`tests/upstream/record.sh`).
#![allow(clippy::unwrap_used)]

mod accepting;
mod calls;
mod linking;
mod strangers;
mod support;
mod tasks;
mod threads;
