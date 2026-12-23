//! The tests of the Muse driver.
#![allow(clippy::unwrap_used)]

#[cfg(target_os = "linux")]
mod closed;
mod rules;
#[cfg(target_os = "linux")]
mod scope;
#[cfg(unix)]
mod turns;
