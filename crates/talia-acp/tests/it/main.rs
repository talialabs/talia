//! Integration tests of the general adapter.

#![allow(clippy::unwrap_used)]

mod children;
mod chunks;
mod identity;
mod noticed;
mod prompt;
#[cfg(target_os = "linux")]
mod scope;
mod session;
mod terminals;
mod told;
mod work;
