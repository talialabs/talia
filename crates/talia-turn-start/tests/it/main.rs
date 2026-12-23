#![allow(clippy::unwrap_used, reason = "test helpers")]
#![allow(
    clippy::result_large_err,
    reason = "the error type is the provider interface's"
)]

mod admission;
mod compacted;
mod effects;
mod folders;
mod refusals;
mod upstream;
mod world;
mod wrapper;
