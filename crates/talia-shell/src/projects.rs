//! What the shell needs of the projects.

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use talia_contracts::{OrchestrationProjectShell, RepositoryIdentity};
use talia_kernel::Cause;

/// The projects the sidebar groups threads by. `talia-projects` holds them;
/// the server hands them on.
#[async_trait]
pub trait ProjectShells: Send + Sync {
    /// Every project the sidebar lists, in upstream's order
    /// (`ProjectStore.listShells`), with its repository identity.
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause>;

    /// Puts on `project` what is known of its repository by now, without
    /// waiting; a lookup may be started if one is due (`getAvailable`).
    fn identify_known(&self, _project: &mut OrchestrationProjectShell) {}

    /// Each project event after `after_sequence`, in order and without end.
    fn changes(&self, after_sequence: i64) -> BoxStream<'static, Result<ProjectChange, Cause>>;

    /// `list`, with the workspace roots whose repository identity has been
    /// looked up (`resolvedRepositoryIdentityRoots`).
    async fn enriched(&self) -> Result<(Vec<OrchestrationProjectShell>, Vec<String>), Cause> {
        Ok((self.list().await?, Vec::new()))
    }

    /// Each workspace root whose identity is looked up from now on. `list`
    /// has it from then on.
    fn resolutions(&self) -> BoxStream<'static, String> {
        Box::pin(futures_util::stream::pending())
    }

    /// What `workspace_root` is a checkout of, waiting for git where `list`
    /// does not know yet, for a reader that cannot answer without it.
    async fn identity(&self, _workspace_root: &str) -> Option<RepositoryIdentity> {
        None
    }

    /// Looks up again what `workspace_root` is a checkout of, as after its
    /// remotes changed, and says so like any lookup.
    async fn refresh_identity(&self, _workspace_root: &str) {}
}

#[derive(Clone, Debug)]
pub struct ProjectChange {
    /// The event's sequence in the log.
    pub sequence: i64,
    pub project_id: String,
    /// The project as it is now; `None` once it is deleted.
    pub project: Option<OrchestrationProjectShell>,
}

/// What a project is called and where it is, for what must not name one.
pub fn project_names(project: &OrchestrationProjectShell) -> serde_json::Result<Vec<String>> {
    let project = serde_json::to_value(project)?;
    let identity = &project["repositoryIdentity"];
    let mut names: Vec<String> = [
        &project["workspaceRoot"],
        &project["title"],
        &identity["locator"]["remoteUrl"],
        &identity["origin"]["remoteUrl"],
        &identity["webUrl"],
        &identity["canonicalKey"],
    ]
    .into_iter()
    .filter_map(|value| value.as_str().map(str::to_owned))
    .collect();
    let owner = identity["owner"].as_str().zip(identity["name"].as_str());
    names.extend(owner.map(|(owner, name)| format!("{owner}/{name}")));
    Ok(names)
}
