//! Watched pull requests: what a read is news of ([`rules`]), what the thread
//! is told ([`message`]), the commands ([`commands`]) and what reads them
//! ([`watcher`]).

pub(crate) mod commands;
mod markup;
mod message;
mod rules;
mod source;
pub(crate) mod watcher;

pub(crate) use source::{Follow, StoreThreads};
pub use watcher::{Feeds, Fingerprint, WatchHost, WatchedThreads, Watcher};

#[cfg(test)]
mod tests;
