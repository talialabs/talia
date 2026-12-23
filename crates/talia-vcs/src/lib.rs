//! The branch, the changes and the worktrees of a folder, as clients follow and
//! change them (`vcs/` and `git/` of upstream's server).

mod actions;
mod at_risk;
mod auto_pull;
mod broadcaster;
mod changes;
mod checkout_cache;
mod cleanup;
mod error;
mod feature;
mod guard;
mod half;
mod handoff;
mod launches;
mod leases;
mod locks;
mod measure;
mod neighbours;
mod places;
mod provider;
mod records;
mod restore;
mod restore_tasks;
mod rpc;
mod scan;
mod scripts;
mod settings;
mod settle;
mod setup;
mod tasks;
mod text;
mod thread_repositories;
mod tools;
mod undo;
mod unused;
mod watch;
mod workflow;
mod worktree_base;

pub use actions::GitActionHost;
pub use broadcaster::{Broadcaster, Policy};
pub use error::VcsError;
pub use feature::VcsFeature;
pub use half::{locked_worktree, unfinished_worktree};
pub use handoff::{HandoffHost, HandoffProject, HandoffThread, Setup, handoff};
pub use leases::Leases;
pub use provider::recognize_remote;
pub use tasks::{
    Unscanned, discover_folders, every_project_folder, merge_project_folders, project_folders,
};
pub use text::cut_graphemes;
pub use workflow::Workflow;
