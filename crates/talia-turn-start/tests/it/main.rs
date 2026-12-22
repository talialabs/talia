#![allow(clippy::unwrap_used, reason = "test helpers")]
#![allow(
    clippy::result_large_err,
    reason = "the error type is the provider interface's"
)]

mod admission;
mod effects;
mod refusals;
mod upstream;
mod world;
