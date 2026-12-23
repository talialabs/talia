//! What the server's settings say about background reads
//! (`resolveServerBackgroundActivitySettings`) and automatic pulls.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use talia_app::Want;
use talia_contracts::{
    BackgroundActivityProfile as Profile, BackgroundActivityProfileSelection as Selection,
    BranchNamingMode, ProjectScript, ServerSettings,
    ServerSettingsFullWireProjectSettingsOverridesValue,
};
use talia_git::BranchNaming;
use talia_kernel::{BackgroundWork, SettingsReader};
use talia_store::Store;

use crate::broadcaster::Policy;
use crate::guard::assert_checkout_idle;
use crate::records;
use crate::workflow::Workflow;

/// `automaticGitFetchInterval` of a preset, in milliseconds.
fn preset_interval(profile: Profile) -> f64 {
    match profile {
        Profile::Performance => 15_000.0,
        Profile::Balanced => 30_000.0,
        Profile::BatterySaver => 0.0,
    }
}

/// How often the upstream of a followed branch is fetched; zero for never.
fn fetch_interval(settings: &ServerSettings) -> Duration {
    let activity = &settings.background_activity;
    let overrides = &activity.overrides;
    let untouched = activity.profile == Selection::Balanced
        && activity.base_profile.is_none()
        && serde_json::to_value(overrides).is_ok_and(|set| set == serde_json::json!({}));
    let millis = match activity.profile {
        // Settings from before the profiles: this value beside its default, or
        // the default itself.
        _ if untouched => settings.automatic_git_fetch_interval.into(),
        Selection::Balanced => preset_interval(Profile::Balanced),
        Selection::Performance => preset_interval(Profile::Performance),
        Selection::BatterySaver => preset_interval(Profile::BatterySaver),
        Selection::Custom => overrides.automatic_git_fetch_interval.map_or_else(
            || preset_interval(activity.base_profile.unwrap_or(Profile::Balanced)),
            Into::into,
        ),
    };
    Duration::try_from_secs_f64(millis / 1000.0).unwrap_or_default()
}

type Overrides = ServerSettingsFullWireProjectSettingsOverridesValue;

/// What the settings say about the project in exactly this folder, if anything.
/// `None` when there is no project.
pub(crate) async fn for_project_at(
    store: &Store,
    settings: &ServerSettings,
    folder: &str,
) -> Option<Option<Overrides>> {
    match records::project_at(store, folder).await {
        Ok(project) => {
            let id = project?.project_id;
            let mut overrides = settings.project_settings_overrides.iter();
            let own = overrides.find(|(project, _)| project.as_str() == id);
            Some(own.map(|(_, own)| own.clone()))
        }
        Err(error) => {
            tracing::warn!(%error, "could not read the project of a folder");
            None
        }
    }
}

/// The name of a branch that waits for a better one, from random hex. A project
/// with a prefix of its own gets the same letters under that prefix.
pub(crate) fn temporary_branch(settings: &ServerSettings, project: &str, hex: &str) -> String {
    let mut overrides = settings.project_settings_overrides.iter();
    let own = overrides.find(|(id, _)| id.as_str() == project);
    let own = own.map(|(_, own)| own);
    let mode = own.and_then(|own| own.branch_naming_mode);
    let prefix = own.and_then(|own| own.branch_name_prefix.as_ref());
    let prefix = prefix.map_or(settings.branch_name_prefix.as_str(), |it| it.as_str());
    let naming = match mode.unwrap_or(settings.branch_naming_mode) {
        BranchNamingMode::Semantic => return talia_git::temporary_worktree_branch_name(hex),
        BranchNamingMode::Static => BranchNaming::Static { prefix },
        BranchNamingMode::Custom => BranchNaming::Custom,
    };
    let name = talia_git::temporary_worktree_branch_name(hex);
    let token = name.rsplit('/').next().unwrap_or(&name);
    talia_git::format_generated_branch_name(token, naming)
}

/// The scripts of a project (`resolveProjectScripts`). `own` are those stored
/// with it.
pub(crate) fn project_scripts(
    settings: &ServerSettings,
    project: &str,
    own: Vec<ProjectScript>,
) -> Vec<ProjectScript> {
    let mut overrides = settings.project_settings_overrides.iter();
    let set = overrides.find(|(id, _)| id.as_str() == project);
    if let Some(scripts) = set.and_then(|(_, set)| set.default_project_scripts.clone()) {
        return scripts;
    }
    let defaults = || settings.default_project_scripts.clone();
    if settings.project_settings_folded {
        return defaults();
    }
    let mut older = settings.project_script_overrides.iter();
    match older.find(|(id, _)| id.as_str() == project) {
        Some((_, Some(scripts))) => scripts.clone(),
        Some((_, None)) => defaults(),
        None if own.is_empty() => defaults(),
        None => own,
    }
}

/// `defaultAutoPull` of a project, with its own settings on top.
pub(crate) fn auto_pull_enabled(settings: &ServerSettings, project: &str) -> bool {
    let mut overrides = settings.project_settings_overrides.iter();
    let own = overrides.find(|(id, _)| id.as_str() == project);
    own.and_then(|(_, own)| own.default_auto_pull)
        .unwrap_or(settings.default_auto_pull)
}

pub(crate) struct ServerPolicy {
    pub settings: Arc<dyn SettingsReader>,
    pub store: Store,
    pub workflow: Workflow,
    /// Without it everything runs.
    pub background: Want<dyn BackgroundWork>,
}

#[async_trait]
impl Policy for ServerPolicy {
    fn fetch_interval(&self) -> Duration {
        fetch_interval(&self.settings.current())
    }

    async fn auto_pull(&self, folder: &str) -> bool {
        let settings = self.settings.current();
        match records::project_at(&self.store, folder).await {
            Ok(project) => project.is_some_and(|it| auto_pull_enabled(&settings, &it.project_id)),
            Err(error) => {
                tracing::warn!(%error, "could not read the project of a folder");
                false
            }
        }
    }

    async fn run_works_in(&self, cwd: &str) -> bool {
        const OPERATION: &str = "GitWorkflowService.autoPullDefaultBranch";
        assert_checkout_idle(&self.store, &self.workflow, OPERATION, cwd)
            .await
            .is_err()
    }

    fn may_poll(&self, folder: &str) -> bool {
        self.background
            .get()
            .is_none_or(|work| work.status_work(folder))
    }

    fn may_work(&self) -> bool {
        self.background.get().is_none_or(|work| work.host_work())
    }
}
