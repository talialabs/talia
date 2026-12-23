//! What keeps linked pull requests as their host has them
//! (`PullRequestSyncReactor.ts`).

mod host;
mod notices;
mod reactor;
mod shell;
mod snapshot;
mod source;

pub(crate) use host::ProjectReads;
pub(crate) use notices::Notices;
pub(crate) use reactor::SWEEP_MS;
pub use reactor::{LinkedThreads, SyncHost, Syncer};
pub(crate) use source::{Follow, StoreThreads};
