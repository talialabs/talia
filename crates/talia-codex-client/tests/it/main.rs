#![allow(clippy::unwrap_used)]

mod client;
#[cfg(target_os = "linux")]
mod crash;
mod process;
mod stderr;
