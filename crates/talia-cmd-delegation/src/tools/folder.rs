//! The folder a thread works in, and what its own provider config adds to the
//! agents' models (`parentWorkspaceCwd`, `withWorkspaceModels`,
//! `mcp/OrchestratorMcpService.ts`).

use talia_kernel::ProviderSnapshot as Provider;
use talia_model::*;

use crate::Delegation;
use crate::support::value;

impl Delegation {
    /// The folder the composer's model picker scans for this thread.
    pub(super) async fn folder_of(&self, thread: &Thread) -> Option<String> {
        match &thread.worktree_path {
            Some(path) => Some(path.to_string()),
            None => {
                let projects = self.services().projects.get()?;
                projects.workspace_root(&thread.project_id).await.ok()?
            }
        }
    }
}

/// Only the snapshot of a folder lists the models that the folder's config adds.
pub(super) fn with_folder_models(
    mut providers: Vec<Provider>,
    folder: Option<&str>,
) -> Vec<Provider> {
    let Some(folder) = folder else {
        return providers;
    };
    for provider in &mut providers {
        let models = { provider.workspace_snapshots.iter().flatten() }
            .find(|snapshot| snapshot.cwd.as_str() == folder)
            .and_then(|snapshot| value(&snapshot.models));
        if let Some(models) = models {
            provider.models.clone_from(models);
        }
    }
    providers
}
