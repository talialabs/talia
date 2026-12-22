//! Who may move a checkout's `HEAD` (`withGitCheckoutLease`): one switch, new
//! branch or pull at a time.
//!
//! Upstream's lease also keeps a run from starting meanwhile and a worktree
//! from being removed under one; those that start runs here do not ask yet.

use tokio::sync::OwnedMutexGuard;

use crate::locks::Locks;

#[derive(Debug, Default)]
pub struct Leases {
    checkouts: Locks,
}

/// Held for as long as the checkout may move.
pub type CheckoutLease = OwnedMutexGuard<()>;

impl Leases {
    /// `root` is the real path of the checkout's top folder.
    pub async fn checkout(&self, root: &str) -> CheckoutLease {
        self.checkouts.lock(root).await
    }
}
