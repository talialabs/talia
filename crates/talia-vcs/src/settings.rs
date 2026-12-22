//! What the server's settings say about background reads
//! (`resolveServerBackgroundActivitySettings`) and automatic pulls.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use talia_contracts::{
    BackgroundActivityProfile as Profile, BackgroundActivityProfileSelection as Selection,
    ServerSettings,
};
use talia_kernel::SettingsReader;
use talia_store::Store;

use crate::broadcaster::Policy;
use crate::records;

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
        && *overrides == Default::default();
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

pub(crate) struct ServerPolicy {
    pub settings: Arc<dyn SettingsReader>,
    pub store: Store,
}

#[async_trait]
impl Policy for ServerPolicy {
    fn fetch_interval(&self) -> Duration {
        fetch_interval(&self.settings.current())
    }

    async fn auto_pull(&self, folder: &str) -> bool {
        let project = match records::project_at(&self.store, folder).await {
            Ok(Some(project)) => project,
            Ok(None) => return false,
            Err(error) => {
                tracing::warn!(%error, "could not read the project of a folder");
                return false;
            }
        };
        let settings = self.settings.current();
        let own = settings
            .project_settings_overrides
            .iter()
            .find(|(id, _)| id.as_str() == project.project_id)
            .and_then(|(_, own)| own.default_auto_pull);
        own.unwrap_or(settings.default_auto_pull)
    }
}
