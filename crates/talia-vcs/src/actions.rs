//! What the git panel's actions (`talia-git-actions`) ask of the checkouts this
//! crate looks after.

use std::path::Path;

use async_trait::async_trait;
use talia_app::RpcError;

use crate::feature::Shared;
use crate::guard;
use crate::leases::CheckoutLease;

#[async_trait]
pub trait GitActionHost: Send + Sync {
    /// Holds the checkout whose top folder is `root`, a real path, until the
    /// lease is dropped: no branch switch or pull meanwhile.
    async fn hold_checkout(&self, root: &str) -> CheckoutLease;

    /// `assertCheckoutIdle`: refuses while a run works in the checkout of `cwd`.
    async fn assert_checkout_idle(&self, operation: &str, cwd: &str) -> Result<(), RpcError>;

    /// `refreshStatus`: reads the folder's status again and tells its followers.
    async fn refresh_status(&self, cwd: &str);
}

#[async_trait]
impl GitActionHost for Shared {
    async fn hold_checkout(&self, root: &str) -> CheckoutLease {
        self.get().leases.checkout(root).await
    }

    async fn assert_checkout_idle(&self, operation: &str, cwd: &str) -> Result<(), RpcError> {
        let services = self.get();
        guard::assert_checkout_idle(&services.store, &services.workflow, operation, cwd)
            .await
            .map_err(RpcError::from)
    }

    async fn refresh_status(&self, cwd: &str) {
        let services = self.get();
        // The refs moved under this crate's own handle on git.
        services.workflow.git.invalidate_refs(Path::new(cwd)).await;
        if let Err(error) = services.broadcaster.refresh_status(cwd, false).await {
            tracing::warn!(%error, "could not read the status again");
        }
    }
}
