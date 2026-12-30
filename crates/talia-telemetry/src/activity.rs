//! What the clients say they are doing (`background/BackgroundPolicy.ts`), as far
//! as anything here asks: work nobody asked for, such as looking for local
//! servers again or fetching a branch, only runs while somebody looks.
//!
//! The server has no power monitor of its own: upstream learns battery, lock,
//! sleep and heat from its desktop app, and without one its snapshot stays
//! stale and holds nothing back. So `pauseWhenHostLocked`,
//! `pauseWhenHostLowPower` and `pauseWhenOnBattery` have nothing to act on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use talia_contracts::{
    BackgroundActivityProfile as Profile, BackgroundActivityProfileSelection as Selection,
    ServerSettings,
};
use talia_contracts_rpc::{BackgroundBooleanState, BackgroundScope, ClientActivityReportInput};
use talia_kernel::{BackgroundWork, Env, SettingsReader};
use tokio::sync::watch;

const DEFAULT_TTL: f64 = 45_000.0;
const MIN_TTL: f64 = 1_000.0;
const MAX_TTL: f64 = 120_000.0;
const MAX_LEASES_PER_CLIENT: usize = 16;

/// The session, the connection and what the client calls itself.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    session: String,
    connection: String,
    client: String,
}

#[derive(Clone, Debug)]
struct Lease {
    /// Seen, and either focused or used just now.
    foreground: bool,
    low_power: bool,
    /// The folders whose `vcs-status` the client shows.
    status_folders: Vec<String>,
    /// What it asks for of the scope `provider-status`: all providers (`None`)
    /// or one instance.
    provider_status: Vec<Option<String>>,
    updated: i64,
    expires: i64,
}

#[derive(Debug, Default)]
pub struct Leases {
    leases: Mutex<HashMap<Key, Lease>>,
    /// Counts the clients that came to be looked at.
    looks: watch::Sender<u64>,
}

impl Leases {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Lease>> {
        self.leases.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `reportClientActivity`.
    pub fn report(
        &self,
        session: &str,
        connection: &str,
        input: &ClientActivityReportInput,
        now: i64,
    ) {
        let ttl = input
            .ttl_ms
            .map_or(DEFAULT_TTL, f64::from)
            .clamp(MIN_TTL, MAX_TTL);
        let key = Key {
            session: session.to_owned(),
            connection: connection.to_owned(),
            client: input.client_id.as_str().to_owned(),
        };
        let lease = Lease {
            foreground: input.visible && (input.focused || input.recently_interacted),
            low_power: input.low_power_mode == Some(BackgroundBooleanState::True),
            status_folders: input
                .scopes
                .iter()
                .filter_map(|scope| match scope {
                    BackgroundScope::VcsStatus(status) => Some(status.cwd.clone()),
                    _ => None,
                })
                .collect(),
            provider_status: input
                .scopes
                .iter()
                .filter_map(|scope| match scope {
                    BackgroundScope::ProviderStatus(scope) => {
                        Some(scope.instance_id.as_ref().map(|id| id.as_str().to_owned()))
                    }
                    _ => None,
                })
                .collect(),
            updated: now,
            expires: now.saturating_add(ttl as i64),
        };
        let mut leases = self.lock();
        leases.retain(|_, lease| lease.expires > now);
        if !leases.contains_key(&key) {
            let same = |other: &Key| other.session == session && other.connection == connection;
            let held = leases.keys().filter(|other| same(other)).count();
            if held >= MAX_LEASES_PER_CLIENT
                && let Some(oldest) = leases
                    .iter()
                    .filter(|(other, _)| same(other))
                    .min_by_key(|(_, lease)| lease.updated)
                    .map(|(other, _)| other.clone())
            {
                leases.remove(&oldest);
            }
        }
        let same = |before: &Lease| {
            before.foreground
                && before.low_power == lease.low_power
                && before.provider_status == lease.provider_status
        };
        let looked = lease.foreground && !leases.get(&key).is_some_and(same);
        leases.insert(key, lease);
        drop(leases);
        if looked {
            self.looks.send_modify(|count| *count += 1);
        }
    }

    /// `removeRpcClient`: a socket that closed looks at nothing.
    pub fn remove(&self, session: &str, connection: &str) {
        self.lock()
            .retain(|key, _| key.session != session || key.connection != connection);
    }

    /// `shouldRunOpportunisticWork`: somebody is looking, on a device that does
    /// not ask for rest.
    pub fn somebody_looks(&self, now: i64, pause_on_low_power: bool) -> bool {
        self.lock().values().any(|lease| {
            lease.expires > now && lease.foreground && !(pause_on_low_power && lease.low_power)
        })
    }

    /// `shouldRunScopeWork` for `provider-status`: a lease asks for all
    /// providers or for this one, from a client that is not saving and is looked
    /// at unless the profile is `performance`.
    fn wants_provider_status(
        &self,
        instance: Option<&str>,
        now: i64,
        performance: bool,
        pause_on_low_power: bool,
    ) -> bool {
        self.lock().values().any(|lease| {
            lease.expires > now
                && (lease.provider_status.iter())
                    .any(|asked| asked.is_none() || asked.as_deref() == instance)
                && !(pause_on_low_power && lease.low_power)
                && (performance || lease.foreground)
        })
    }

    /// `shouldRunScopeWork` for the `vcs-status` of a folder: a client shows it,
    /// is not saving, and is looked at unless the profile is `performance`.
    pub fn shows_status(
        &self,
        folder: &str,
        now: i64,
        performance: bool,
        pause_on_low_power: bool,
    ) -> bool {
        self.lock().values().any(|lease| {
            lease.expires > now
                && lease.status_folders.iter().any(|shown| shown == folder)
                && !(pause_on_low_power && lease.low_power)
                && (performance || lease.foreground)
        })
    }
}

/// The preset the settings start from, as `resolveServerBackgroundActivitySettings`
/// names it in `profile`.
fn base_profile(settings: &ServerSettings) -> Profile {
    let activity = &settings.background_activity;
    let untouched = activity.profile == Selection::Balanced
        && activity.base_profile.is_none()
        && serde_json::to_value(&activity.overrides).is_ok_and(|set| set == serde_json::json!({}));
    match activity.profile {
        // Settings from before the profiles speak through the older field.
        _ if untouched => settings.background_activity_profile,
        Selection::Balanced => Profile::Balanced,
        Selection::Performance => Profile::Performance,
        Selection::BatterySaver => Profile::BatterySaver,
        Selection::Custom => activity.base_profile.unwrap_or(Profile::Balanced),
    }
}

/// `pauseWhenClientLowPower` of `resolveServerBackgroundActivitySettings`.
pub fn pauses_on_low_power(settings: &ServerSettings) -> bool {
    let activity = &settings.background_activity;
    let own = (activity.profile == Selection::Custom)
        .then_some(activity.overrides.pause_when_client_low_power)
        .flatten();
    own.unwrap_or(base_profile(settings) != Profile::Performance)
}

/// The leases with the settings and the clock that decide about them.
#[derive(Clone)]
pub struct Policy {
    pub leases: Arc<Leases>,
    pub env: talia_app::Need<Env>,
    pub settings: talia_app::Need<dyn SettingsReader>,
}

impl Policy {
    pub fn somebody_looks(&self) -> bool {
        let settings = self.settings.get().current();
        let now = self.env.get().clock.now_millis();
        self.leases
            .somebody_looks(now, pauses_on_low_power(&settings))
    }
}

impl BackgroundWork for Policy {
    fn host_work(&self) -> bool {
        // Upstream's host is never held back without its desktop app.
        true
    }

    fn status_work(&self, cwd: &str) -> bool {
        let settings = self.settings.get().current();
        let now = self.env.get().clock.now_millis();
        self.leases.shows_status(
            cwd,
            now,
            base_profile(&settings) == Profile::Performance,
            pauses_on_low_power(&settings),
        )
    }

    fn looks(&self) -> Option<watch::Receiver<u64>> {
        Some(self.leases.looks.subscribe())
    }

    fn provider_work(&self, instance: Option<&str>) -> bool {
        let settings = self.settings.get().current();
        let now = self.env.get().clock.now_millis();
        self.leases.wants_provider_status(
            instance,
            now,
            base_profile(&settings) == Profile::Performance,
            pauses_on_low_power(&settings),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn report(client: &str, over: Value) -> ClientActivityReportInput {
        let mut input = json!({
            "clientId": client, "clientKind": "web", "visible": true, "focused": true,
            "recentlyInteracted": false, "scopes": [], "observedAt": "2026-01-02T03:04:05.000Z",
        });
        if let (Value::Object(input), Value::Object(over)) = (&mut input, over) {
            input.extend(over);
        }
        serde_json::from_value(input).expect("a report")
    }

    #[test]
    fn it_is_told_when_a_client_comes_to_be_looked_at() {
        let leases = Leases::default();
        let mut looks = leases.looks.subscribe();
        let mut told = |over: Value, now| {
            leases.report("s", "c", &report("a", over), now);
            let told = looks.has_changed().expect("the leases are there");
            looks.borrow_and_update();
            told
        };
        assert!(told(json!({}), 0));
        assert!(!told(json!({}), 30_000), "it goes on");
        assert!(!told(json!({"visible": false}), 40_000));
        assert!(told(json!({}), 50_000));
        // The computer was asleep: the report from before has run out.
        assert!(told(json!({}), 500_000));
        assert!(told(
            json!({"scopes": [{"type": "provider-status"}]}),
            510_000
        ));
    }

    #[test]
    fn a_report_holds_for_its_time_which_is_bounded() {
        let leases = Leases::default();
        leases.report("s", "c", &report("a", json!({})), 0);
        assert!(leases.somebody_looks(44_999, true));
        assert!(!leases.somebody_looks(45_000, true));
        leases.report("s", "c", &report("a", json!({ "ttlMs": 10 })), 0);
        assert!(leases.somebody_looks(999, true));
        assert!(!leases.somebody_looks(1_000, true));
        leases.report("s", "c", &report("a", json!({ "ttlMs": 9_000_000 })), 0);
        assert!(leases.somebody_looks(119_999, true));
        assert!(!leases.somebody_looks(120_000, true));
    }

    #[test]
    fn hidden_idle_or_saving_clients_ask_for_nothing() {
        for over in [
            json!({ "visible": false }),
            json!({ "focused": false }),
            json!({ "lowPowerMode": "true" }),
        ] {
            let leases = Leases::default();
            leases.report("s", "c", &report("a", over.clone()), 0);
            assert!(!leases.somebody_looks(1, true), "{over}");
        }
        let leases = Leases::default();
        let used = json!({ "focused": false, "recentlyInteracted": true, "lowPowerMode": "true" });
        leases.report("s", "c", &report("a", used), 0);
        assert!(leases.somebody_looks(1, false));
    }

    #[test]
    fn one_connection_holds_sixteen_reports() {
        let leases = Leases::default();
        for index in 0..16 {
            let looks = index == 0;
            let over = json!({ "visible": looks });
            leases.report("s", "c", &report(&format!("tab-{index}"), over), index);
        }
        assert!(leases.somebody_looks(20, true));
        let hidden = report("tab-16", json!({ "visible": false }));
        // Another connection pushes nothing out; a seventeenth of this one does.
        leases.report("s", "other", &hidden, 16);
        assert!(leases.somebody_looks(20, true));
        leases.report("s", "c", &hidden, 17);
        assert!(!leases.somebody_looks(20, true));
    }

    /// Each case as upstream's `leaseMayRunScopedWork` answers it.
    #[test]
    fn provider_checks_run_for_a_lease_that_asks_and_looks() {
        let all = json!([{ "type": "provider-status" }]);
        let one = json!([{ "type": "provider-status", "instanceId": "codex" }]);
        let other = json!([{ "type": "server-config" }]);
        let wants = |over: Value, instance: Option<&str>, performance: bool| {
            let leases = Leases::default();
            leases.report("s", "c", &report("a", over), 0);
            leases.wants_provider_status(instance, 1, performance, true)
        };
        assert!(wants(json!({ "scopes": all.clone() }), None, false));
        assert!(wants(
            json!({ "scopes": all.clone() }),
            Some("claudeAgent"),
            false
        ));
        assert!(wants(
            json!({ "scopes": one.clone() }),
            Some("codex"),
            false
        ));
        assert!(!wants(
            json!({ "scopes": one.clone() }),
            Some("claudeAgent"),
            false
        ));
        assert!(!wants(json!({ "scopes": one }), None, false));
        assert!(!wants(json!({ "scopes": other }), None, false));
        let hidden = json!({ "scopes": all.clone(), "visible": false });
        assert!(!wants(hidden.clone(), None, false));
        assert!(wants(hidden, None, true));
        let saving = json!({ "scopes": all, "lowPowerMode": "true" });
        assert!(!wants(saving, None, true));
    }
}
