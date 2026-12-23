//! Sessions against a scripted server.

#![allow(clippy::unwrap_used, reason = "test helpers")]
#![allow(
    clippy::result_large_err,
    reason = "the errors are the provider interface's"
)]

mod compaction;
mod fake;
mod orphan;
mod second;
mod service;
mod texts;
mod watch;
