//! The periodic check of each instance, on a timer of its own (upstream's
//! `makeManagedServerProvider`): the whole check only where its driver says
//! so, the limits alone where those need it, and a failure over a ready entry
//! shown only once a check soon after has found it too.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::Value;
use talia_contracts::{
    BackgroundActivityProfile as Profile, BackgroundActivityProfileSelection as Selection,
    ServerSettings,
};
use tokio::sync::watch;
use tokio::task::JoinSet;

use super::{Providers, Slot, lock};

/// `FAILED_CHECK_RECHECK_DELAY`.
const RECHECK: Duration = Duration::from_secs(30);
/// How long a timer sleeps at a time while periodic checks are off.
const OFF: Duration = Duration::from_secs(60);

/// `providerHealthRefreshInterval` of a preset, in milliseconds.
fn preset(profile: Profile) -> f64 {
    match profile {
        Profile::Performance => 60_000.0,
        Profile::Balanced => 300_000.0,
        Profile::BatterySaver => 900_000.0,
    }
}

/// How often the providers are checked; zero for never
/// (`resolveServerBackgroundActivitySettings`).
pub fn interval(settings: &ServerSettings) -> Duration {
    let activity = &settings.background_activity;
    let overrides = &activity.overrides;
    let untouched = activity.profile == Selection::Balanced
        && activity.base_profile.is_none()
        && serde_json::to_value(overrides).is_ok_and(|set| set == serde_json::json!({}));
    let millis = match activity.profile {
        // Settings from before the profiles: this value beside its default, or
        // the default itself.
        _ if untouched => settings.provider_health_refresh_interval.into(),
        Selection::Balanced => preset(Profile::Balanced),
        Selection::Performance => preset(Profile::Performance),
        Selection::BatterySaver => preset(Profile::BatterySaver),
        Selection::Custom => overrides.provider_health_refresh_interval.map_or_else(
            || preset(activity.base_profile.unwrap_or(Profile::Balanced)),
            Into::into,
        ),
    };
    Duration::try_from_secs_f64(millis / 1000.0).unwrap_or_default()
}

/// Whether the limits of an entry are read again between its checks
/// (`intervalUsageRead`): those it shows, or those that could not be read.
fn rereads(shown: &Value) -> bool {
    let limits = &shown["usageLimits"];
    shown["installed"] == true
        && shown["status"] == "ready"
        && shown["auth"]["status"] == "authenticated"
        && (limits["unavailable"]["reason"] == "probeFailed"
            || limits["windows"]
                .as_array()
                .is_some_and(|windows| !windows.is_empty()))
}

impl Providers {
    /// Starts the timer of each instance that has none yet.
    pub(super) fn time(
        self: &Arc<Self>,
        timers: &mut JoinSet<()>,
        every: &watch::Sender<Duration>,
    ) {
        for slot in self.slots() {
            if !slot.timed.swap(true, Ordering::AcqRel) {
                let (slot, every) = (Arc::downgrade(&slot), every.subscribe());
                timers.spawn(Arc::clone(self).follow_resets(slot.clone(), every.clone()));
                timers.spawn(Arc::clone(self).keep_checking(slot, every));
            }
        }
    }

    /// Ends when the settings have dropped or altered the instance.
    async fn keep_checking(
        self: Arc<Self>,
        slot: Weak<Slot>,
        mut every: watch::Receiver<Duration>,
    ) {
        loop {
            let configured = *every.borrow_and_update();
            let Some(soon) = slot
                .upgrade()
                .map(|slot| slot.recheck.load(Ordering::Acquire))
            else {
                return;
            };
            let delay = if soon && !configured.is_zero() {
                RECHECK
            } else {
                configured
            };
            let sleep = self
                .clock()
                .sleep(if delay.is_zero() { OFF } else { delay });
            tokio::select! {
                () = sleep => {}
                changed = every.changed() => match changed {
                    // Sleeps anew, by the new interval.
                    Ok(()) => continue,
                    Err(_) => return,
                },
            }
            let Some(slot) = slot.upgrade() else {
                return;
            };
            if !delay.is_zero() {
                self.on_interval(&slot).await;
            }
        }
    }

    /// `shouldRunBackgroundWork` for this instance's `provider-status`.
    pub(super) fn wanted(&self, slot: &Slot) -> bool {
        match self.policy.get() {
            Some(policy) => policy.provider_work(Some(slot.instance.id.as_str())),
            None => self.changes.receiver_count() > 0,
        }
    }

    async fn on_interval(&self, slot: &Arc<Slot>) {
        let listed = self.slots().iter().any(|kept| Arc::ptr_eq(kept, slot));
        let Some(status) = slot.status() else {
            return;
        };
        let shown = lock(&slot.snapshot).clone();
        if !listed || shown["enabled"] != true {
            return;
        }
        let limits = status.rereads_limits() && rereads(&shown);
        if !(limits || status.checks_on_interval(&shown)) || !self.wanted(slot) {
            return;
        }
        let soon = slot.recheck.swap(false, Ordering::AcqRel);
        if limits {
            self.read_limits(slot, false).await;
        } else {
            // What already is the second look is shown as it comes out.
            self.check(slot, !soon).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interval_of_the_settings_is_upstreams() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/interval.json")).unwrap();
        for case in recorded["settings"].as_array().unwrap() {
            let mut settings = serde_json::to_value(crate::config::default_settings()).unwrap();
            for (key, value) in case["patch"].as_object().unwrap() {
                settings[key] = value.clone();
            }
            let settings = serde_json::from_value(settings).unwrap();
            let millis = case["millis"].as_u64().unwrap();
            assert_eq!(
                interval(&settings),
                Duration::from_millis(millis),
                "{}",
                case["patch"]
            );
        }
    }
}
