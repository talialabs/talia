//! `RuntimePolicy.ts:135-226`

use std::collections::BTreeMap;

use async_trait::async_trait;
use talia_app::{Need, Want};
use talia_kernel::{
    Cause, ForgeEnvironment, InstanceModes, ManagedCeiling, PolicyAboveCeiling, PolicyResolver,
    ProjectFolders, SettingsReader, ThreadFolders, cause,
};
use talia_model::*;
use talia_provider::{RuntimePolicy, Secret, Workspace};
use talia_reports::REPORT_THREAD;

/// Where the parts of a policy come from.
pub struct PolicySources {
    pub projects: Need<dyn ProjectFolders>,
    pub settings: Need<dyn SettingsReader>,
    pub ceiling: Want<dyn ManagedCeiling>,
    pub modes: Want<dyn InstanceModes>,
    pub folders: Want<dyn ThreadFolders>,
    pub forge: Want<dyn ForgeEnvironment>,
}

pub struct Policy(PolicySources);

/// `RuntimePolicyResolveError`
#[derive(Clone, Debug, thiserror::Error)]
#[error("Failed to resolve runtime policy for provider instance {instance} in project {project}.")]
pub struct PolicyError {
    pub project: ProjectId,
    pub instance: ProviderInstanceId,
    #[source]
    pub cause: Cause,
}

/// The only driver that can be held to reading ([`RuntimePolicy::only_reads`]).
const READS: &str = "claudeAgent";

/// The agent of a report may not run with a driver that cannot be held to
/// reading. talia's own, not upstream's.
#[derive(Clone, Debug, thiserror::Error)]
#[error("Only Claude can write a report: other agents cannot be kept to reading.")]
pub struct NotHeldToReading;

impl Policy {
    pub fn new(sources: PolicySources) -> Self {
        Self(sources)
    }

    /// Refuses a mode above the ceiling and returns the ceiling. The decision to
    /// start a run refuses it too; this catches a run it never saw, such as one
    /// continued after a restart.
    fn ceiling(&self, thread: &Thread) -> Result<Option<RuntimeMode>, PolicyAboveCeiling> {
        let Some(ceiling) = self.0.ceiling.get().and_then(|c| c.runtime_mode()) else {
            return Ok(None);
        };
        // The modes are declared, and so ordered, from the narrowest up.
        if thread.runtime_mode <= ceiling.max {
            return Ok(Some(ceiling.max));
        }
        Err(PolicyAboveCeiling(format!(
            "{} limits threads to {}. Switch this thread's mode to continue.",
            ceiling.organization,
            label(ceiling.max)
        )))
    }

    async fn runtime_mode(&self, thread: &Thread, instance: &ProviderInstanceId) -> RuntimeMode {
        let supported = match self.0.modes.get() {
            Some(modes) => modes.supported_runtime_modes(instance).await,
            None => Vec::new(),
        };
        if supported.is_empty() || supported.contains(&thread.runtime_mode) {
            thread.runtime_mode
        } else {
            RuntimeMode::ApprovalRequired
        }
    }

    /// An instance without an entry has the name of its driver.
    fn driver(&self, instance: &ProviderInstanceId) -> String {
        let settings = self.0.settings.get().current();
        match settings.provider_instances.get(instance) {
            Some(own) => own.driver.to_string(),
            None => instance.to_string(),
        }
    }

    async fn project_folder(&self, project: &ProjectId) -> Result<String, Cause> {
        let folder = self.0.projects.get().workspace_root(project).await?;
        folder.ok_or_else(|| cause("Project not found."))
    }

    async fn workspace(&self, thread: &Thread) -> Option<Workspace> {
        let folders = self.0.folders.get()?;
        let worktree = thread.worktree_path.as_deref();
        match folders.for_thread(&thread.project_id, worktree).await {
            Ok(workspace) => Some(workspace).filter(|w| !w.folders.is_empty()),
            // The turn can still run in its own folder.
            Err(error) => {
                let thread = thread.id.as_str();
                tracing::warn!(thread, %error, "could not resolve the thread's tracked folders");
                None
            }
        }
    }

    async fn environment(
        &self,
        instance: &ProviderInstanceId,
        cwd: &str,
    ) -> BTreeMap<String, Secret> {
        let Some(forge) = self.0.forge.get() else {
            return BTreeMap::new();
        };
        let settings = self.0.settings.get().current();
        let own = settings.provider_instances.get(instance);
        let mut own = own.into_iter().flat_map(|i| i.environment.iter().flatten());
        // A GitHub token set on the instance itself names who that agent is.
        if own.any(|variable| matches!(variable.name.as_str(), "GH_TOKEN" | "GITHUB_TOKEN")) {
            return BTreeMap::new();
        }
        forge.for_checkout(cwd).await
    }
}

#[async_trait]
impl PolicyResolver for Policy {
    async fn resolve(
        &self,
        thread: &Thread,
        selection: &ModelSelection,
        include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause> {
        let max_runtime_mode = self.ceiling(thread).map_err(cause)?;
        let instance = &selection.instance_id;
        // Its prompt has what strangers wrote, and nobody watches it.
        let writes_report = thread.id.as_str().starts_with(REPORT_THREAD);
        if writes_report && self.driver(instance) != READS {
            return Err(cause(NotHeldToReading));
        }
        let cwd = match &thread.worktree_path {
            Some(path) => path.to_string(),
            None => {
                let folder = self.project_folder(&thread.project_id).await;
                folder.map_err(|error| {
                    cause(PolicyError {
                        project: thread.project_id.clone(),
                        instance: instance.clone(),
                        cause: error,
                    })
                })?
            }
        };
        if writes_report {
            return Ok(RuntimePolicy {
                runtime_mode: RuntimeMode::ApprovalRequired,
                interaction_mode: ProviderInteractionMode::Default,
                cwd: Some(cwd),
                approval_policy: None,
                sandbox_policy: Some(RuntimePolicy::reading_only()),
                max_runtime_mode,
                workspace: None,
                environment: BTreeMap::new(),
            });
        }
        let (workspace, environment) = if include_workspace {
            let workspace = self.workspace(thread).await;
            (workspace, self.environment(instance, &cwd).await)
        } else {
            (None, BTreeMap::new())
        };
        Ok(RuntimePolicy {
            runtime_mode: self.runtime_mode(thread, instance).await,
            interaction_mode: thread.interaction_mode,
            cwd: Some(cwd),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode,
            workspace,
            environment,
        })
    }
}

/// `RUNTIME_MODE_LABELS`, `managedPolicy.ts:179-184`
fn label(mode: RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::ApprovalRequired => "Supervised",
        RuntimeMode::AutoAcceptEdits => "Auto-accept edits",
        RuntimeMode::Auto => "Auto",
        RuntimeMode::FullAccess => "Full access",
    }
}
