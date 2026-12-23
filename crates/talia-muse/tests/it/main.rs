//! The tests of the Muse driver.
#![allow(clippy::unwrap_used)]

mod rules;
#[cfg(target_os = "linux")]
mod scope;
#[cfg(unix)]
mod turns;
