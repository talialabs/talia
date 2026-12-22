//! Sessions of an instance whose settings changed since they were opened
//! (`ProviderInstanceRegistry.ts` 67-103 and 519-600,
//! `ProviderSessionManager.ts` 3633-3660 and 3744-3751).
//!
//! A change of what a process is started with ends it at once, with a turn
//! that runs in it: that run fails and says why. A change of the custom models
//! alone lets it finish: it ends as soon as it is idle, and no new turn is
//! given to it while it is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::StreamExt;
use futures_util::future::join_all;
use futures_util::stream::BoxStream;
use serde_json::Value;
use talia_contracts::ProviderInstanceId;
use talia_kernel::{OwnTurns, ReleaseReason};
use talia_model::ProviderSessionId;
use tokio_util::sync::CancellationToken;

use crate::manager::{Inner, Live, Release, SessionManager};

/// What a process was started with.
pub(crate) struct Launch {
    /// Follows changes that the process does not see.
    settings: Mutex<Option<Value>>,
    /// It is to end when it is next idle.
    superseded: AtomicBool,
    /// It is being ended for its settings, with whatever runs in it.
    retired: AtomicBool,
}

impl Launch {
    pub fn new(settings: Option<Value>) -> Self {
        Self {
            settings: Mutex::new(settings),
            superseded: AtomicBool::new(false),
            retired: AtomicBool::new(false),
        }
    }

    pub fn superseded(&self) -> bool {
        self.superseded.load(Ordering::Acquire)
    }

    pub fn retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    /// How `now` differs from what the process runs with. A change it does not
    /// see is taken over (`ProviderInstanceRegistry.ts` 610-627), so that the
    /// next one is told from it: access to usage granted now and custom models
    /// added later end no turn.
    fn differs(&self, now: Option<Value>) -> Change {
        let mut settings = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        let change = change(settings.as_ref(), now.as_ref());
        // One that waits to end keeps what it was started with.
        if change == Change::None && !self.superseded() {
            *settings = now;
        }
        change
    }
}

#[derive(Debug, PartialEq)]
enum Change {
    /// Nothing that the process knows of.
    None,
    /// The custom models.
    Models,
    Process,
}

/// The entry without what is only shown, or only read while it runs.
fn run_by(entry: &Value) -> Value {
    let mut entry = entry.clone();
    if let Some(entry) = entry.as_object_mut() {
        for shown in ["displayName", "accentColor", "usageAccess"] {
            entry.shift_remove(shown);
        }
    }
    entry
}

fn without_models(entry: &Value) -> Value {
    let mut entry = run_by(entry);
    let config = &mut entry["config"];
    // The first custom model turns a built-in instance into one with a config.
    if config.is_null() {
        *config = Value::Object(serde_json::Map::new());
    }
    if let Some(config) = config.as_object_mut() {
        config.shift_remove("customModels");
    }
    entry
}

/// How `now` differs for a process started with `then`.
fn change(then: Option<&Value>, now: Option<&Value>) -> Change {
    let (then, now) = match (then, now) {
        (Some(then), Some(now)) => (then, now),
        (None, None) => return Change::None,
        // Removed, or added since.
        _ => return Change::Process,
    };
    if run_by(then) == run_by(now) {
        Change::None
    } else if then.get("usageAccess") == now.get("usageAccess")
        && without_models(then) == without_models(now)
    {
        Change::Models
    } else {
        Change::Process
    }
}

fn why(instance: &ProviderInstanceId) -> String {
    format!("Provider instance {} was reconfigured.", instance.as_str())
}

impl Inner {
    pub async fn instance_settings(&self, instance: &ProviderInstanceId) -> Option<Value> {
        self.deps.catalog.get().instance_settings(instance).await
    }

    async fn changed_since(&self, live: &Live) -> Change {
        let now = self.instance_settings(live.runtime.instance_id()).await;
        live.launch.differs(now)
    }

    async fn release_logged(self: &Arc<Self>, id: &ProviderSessionId, release: Release) {
        if let Err(error) = self.release(id, release).await {
            tracing::warn!(session = %id, %error, "a reconfigured agent was not stopped");
        }
    }

    /// Ends `live` if its instance has another program, environment, home or
    /// the like by now.
    async fn end_retired(self: &Arc<Self>, live: &Arc<Live>) {
        live.launch.retired.store(true, Ordering::Release);
        let detail = why(live.runtime.instance_id());
        let release = Release::new(ReleaseReason::ManualShutdown, Some(detail));
        self.release_logged(&live.id, release.only(live)).await;
    }

    /// What a change of the settings does to one process.
    async fn retire(self: &Arc<Self>, live: &Arc<Live>) {
        match self.changed_since(live).await {
            Change::None => {}
            Change::Models => {
                if !live.launch.superseded.swap(true, Ordering::AcqRel) {
                    // Ends it now if no turn runs, else when the last one has.
                    self.touch(live);
                }
            }
            Change::Process => self.end_retired(live).await,
        }
    }

    /// For a process that was just opened: the settings may have changed while
    /// it started. One with other models is left to its first turn.
    pub async fn retire_opened(self: &Arc<Self>, live: &Arc<Live>) {
        match self.changed_since(live).await {
            Change::None => {}
            Change::Models => live.launch.superseded.store(true, Ordering::Release),
            Change::Process => self.end_retired(live).await,
        }
    }

    /// Before the process of `id` is used again, so that a turn sent right
    /// after a change does not go to the old one.
    pub async fn retire_before_use(self: &Arc<Self>, id: &ProviderSessionId) {
        let live = self.find(id).map(|(live, _)| live);
        let Some(live) = live else {
            return;
        };
        match self.changed_since(&live).await {
            Change::None => {}
            Change::Models => {
                live.launch.superseded.store(true, Ordering::Release);
                // A turn that runs takes the next message itself.
                let detail = why(live.runtime.instance_id());
                let mut release = Release::new(ReleaseReason::ManualShutdown, Some(detail));
                release.unless_busy = Some(OwnTurns {
                    provider_thread_ids: Vec::new(),
                    through_run_ordinal: 0,
                });
                self.release_logged(id, release.only(&live)).await;
            }
            Change::Process => self.end_retired(&live).await,
        }
    }
}

impl SessionManager {
    /// Deals with every process whose instance has other settings than it was
    /// started with.
    pub async fn release_reconfigured(&self) {
        let sessions = self.0.all();
        join_all(sessions.iter().map(|live| self.0.retire(live))).await;
    }

    /// [`Self::release_reconfigured`] each time `changes` says something.
    pub(crate) async fn follow_settings(
        &self,
        mut changes: BoxStream<'static, ()>,
        stop: CancellationToken,
    ) {
        while let Some(Some(())) = stop.run_until_cancelled(changes.next()).await {
            self.release_reconfigured().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Change, Launch, change};

    #[test]
    fn what_is_only_shown_changes_nothing() {
        let then = json!({"driver": "codex", "config": {"homePath": "/h"}});
        let now = json!({"driver": "codex", "config": {"homePath": "/h"}, "displayName": "Work",
            "accentColor": "#123456", "usageAccess": "allowed"});
        assert_eq!(change(Some(&then), Some(&now)), Change::None);
    }

    #[test]
    fn custom_models_alone_are_told_apart() {
        // The first one turns an instance without a config into one with it.
        let bare = json!({"driver": "codex"});
        let models = json!({"driver": "codex", "config": {"customModels": ["m"]}});
        assert_eq!(change(Some(&bare), Some(&models)), Change::Models);
        let both = json!({"driver": "codex", "config": {"customModels": ["m"], "binaryPath": "b"}});
        assert_eq!(change(Some(&models), Some(&both)), Change::Process);
        let granted = json!({"driver": "codex", "usageAccess": "allowed",
            "config": {"customModels": ["m"]}});
        assert_eq!(change(Some(&bare), Some(&granted)), Change::Process);
    }

    #[test]
    fn a_grant_of_usage_access_is_taken_over_before_the_next_change() {
        let launch = Launch::new(Some(json!({"driver": "codex"})));
        let granted = json!({"driver": "codex", "usageAccess": "allowed"});
        assert_eq!(launch.differs(Some(granted)), Change::None);
        let models = json!({"driver": "codex", "usageAccess": "allowed",
            "config": {"customModels": ["m"]}});
        assert_eq!(launch.differs(Some(models)), Change::Models);
    }

    #[test]
    fn switching_off_removing_and_a_variable_end_the_process() {
        let then = json!({"driver": "codex", "enabled": true});
        let off = json!({"driver": "codex", "enabled": false});
        let variable = json!({"driver": "codex", "enabled": true,
            "environment": [{"name": "A", "value": "1"}]});
        assert_eq!(change(Some(&then), Some(&off)), Change::Process);
        assert_eq!(change(Some(&then), Some(&variable)), Change::Process);
        assert_eq!(change(Some(&then), None), Change::Process);
        assert_eq!(change(None, None), Change::None);
    }
}
