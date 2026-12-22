//! Updates that nobody asked for (`ProviderAutoUpdate.ts`), off unless the
//! settings say otherwise: an installation gets a release only when it has been
//! the newest one for a day, so that one which is pulled in that time is never
//! installed, and only while nothing here or on this machine works.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use talia_prims::Clock;

use crate::{Gate, Runner};

/// The first look waits for the checks of a server that just started.
const FIRST: Duration = Duration::from_secs(5 * 60);
const EVERY: Duration = Duration::from_secs(30 * 60);
const DAY_MS: i64 = 86_400_000;
/// One attempt and, a day later, one more.
const ATTEMPTS: u8 = 2;

/// The newest release of each installation, as far as it was seen.
#[derive(Default)]
pub struct Seen(HashMap<String, Release>);

struct Release {
    version: String,
    install_at: i64,
    attempts: u8,
}

/// What a sweep sees and does.
#[async_trait]
pub trait Fleet: Send + Sync {
    /// Whether updates may run now.
    async fn eligible(&self) -> bool;
    /// Checks every instance again and returns the list.
    async fn refresh(&self) -> Vec<Value>;
    fn list(&self) -> Vec<Value>;
    /// The name of the installation that the instance runs.
    async fn installation(&self, instance: &str) -> Option<String>;
    /// Installs `release`, unless it stops being the newest one or updates stop
    /// being allowed before the installer runs. Returns when that is over.
    async fn update(&self, instance: &str, release: &str);
}

fn snapshot<'a>(list: &'a [Value], instance: &str) -> Option<&'a Value> {
    list.iter().find(|it| it["instanceId"] == instance)
}

/// When the last update of the instance ended.
fn finished(list: &[Value], instance: &str) -> Value {
    let state = snapshot(list, instance).map(|it| &it["updateState"]["finishedAt"]);
    state.cloned().unwrap_or_default()
}

/// Installs what is due at `now`.
pub async fn sweep(fleet: &dyn Fleet, now: i64, seen: &mut Seen) {
    if !fleet.eligible().await {
        return;
    }
    let mut skipped = HashSet::new();
    for listed in fleet.refresh().await {
        let Some(instance) = listed["instanceId"].as_str() else {
            continue;
        };
        // Read again: an update's result lands on every instance that shares
        // its installation.
        let list = fleet.list();
        let Some(next) = snapshot(&list, instance) else {
            continue;
        };
        let advisory = &next["versionAdvisory"];
        let latest = advisory["latestVersion"].as_str();
        let behind = next["enabled"] == true
            && advisory["status"] == "behind_latest"
            && advisory["canUpdate"] == true;
        let Some(latest) = latest.filter(|latest| behind && !latest.is_empty()) else {
            continue;
        };
        let installation = fleet.installation(instance).await;
        let installation = installation.unwrap_or_else(|| instance.to_owned());
        let compatibility = next["compatibilityAdvisory"]["latestVersionStatus"].as_str();
        if matches!(compatibility, Some("broken" | "unsupported")) {
            // Its day starts again if it comes back.
            seen.0.remove(&installation);
            continue;
        }
        if skipped.contains(&installation) {
            continue;
        }
        let fresh = || Release {
            version: latest.to_owned(),
            install_at: now.saturating_add(DAY_MS),
            attempts: 0,
        };
        let release = seen.0.entry(installation.clone()).or_insert_with(fresh);
        if release.version != latest {
            *release = fresh();
        }
        if now < release.install_at || release.attempts >= ATTEMPTS {
            continue;
        }
        if !fleet.eligible().await {
            return;
        }
        let before = finished(&list, instance);
        fleet.update(instance, latest).await;
        // A dropped update puts back the state it replaced, so only an attempt
        // that ended counts.
        if finished(&fleet.list(), instance) == before {
            skipped.insert(installation);
        } else {
            release.attempts += 1;
            release.install_at = now.saturating_add(DAY_MS);
        }
    }
}

/// The server's own instances, updated by `runner`: the one that the settings'
/// button uses, so that the two never run one installer twice.
pub struct Unasked {
    pub runner: Arc<Runner>,
    pub gate: Arc<dyn Gate>,
}

#[async_trait]
impl Fleet for Unasked {
    async fn eligible(&self) -> bool {
        self.gate.open().await
    }

    async fn refresh(&self) -> Vec<Value> {
        self.runner.instances().refresh().await
    }

    fn list(&self) -> Vec<Value> {
        self.runner.instances().list()
    }

    async fn installation(&self, instance: &str) -> Option<String> {
        self.runner.installation(instance).await
    }

    async fn update(&self, instance: &str, release: &str) {
        let gate = Arc::clone(&self.gate);
        if let Err(why) = self.runner.update_unattended(instance, release, gate).await {
            tracing::info!(%instance, %why, "a provider was not updated by itself");
        }
    }
}

/// Sweeps from five minutes after now on, every half hour, for good.
pub async fn run_unasked(fleet: &dyn Fleet, clock: Arc<dyn Clock>) {
    let mut seen = Seen::default();
    clock.sleep(FIRST).await;
    loop {
        sweep(fleet, clock.now_millis(), &mut seen).await;
        clock.sleep(EVERY).await;
    }
}
