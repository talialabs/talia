//! Projects of our own in the sidebar's place.

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use talia_contracts::{OrchestrationProjectShell, RepositoryIdentity};
use talia_kernel::Cause;
use talia_shell::{ProjectChange, ProjectShells};

#[derive(Default)]
pub struct Projects {
    pub listed: Vec<OrchestrationProjectShell>,
    /// What a lookup finds for a project that lists no identity, by folder.
    pub looked_up: Vec<(String, RepositoryIdentity)>,
}

#[async_trait]
impl ProjectShells for Projects {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        Ok(self.listed.clone())
    }

    fn changes(&self, _: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        Box::pin(futures_util::stream::empty())
    }

    async fn identity(&self, workspace_root: &str) -> Option<RepositoryIdentity> {
        let found = self
            .looked_up
            .iter()
            .find(|(root, _)| root == workspace_root);
        found.map(|(_, identity)| identity.clone())
    }
}
