//! Background activity: the profile and the intervals behind it (`backgroundActivitySettings.ts`,
//! `SettingsPanels.logic.ts`, `BackgroundActivitySettings.tsx`). Held against the web app's own code
//! (`tests/upstream/diagnostics.mjs`). Intervals are milliseconds, as on the wire.

use serde_json::{Map, Value, json};

use crate::settings;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    #[default]
    Balanced,
    Performance,
    BatterySaver,
}

impl Profile {
    pub const ALL: [Self; 3] = [Self::Balanced, Self::Performance, Self::BatterySaver];

    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::Performance => "performance",
            Self::BatterySaver => "battery-saver",
        }
    }

    #[must_use]
    pub fn read(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.word() == word)
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::BatterySaver => "Battery saver",
        }
    }

    #[must_use]
    pub fn about(self) -> &'static str {
        match self {
            Self::Balanced => "Pauses probes for idle clients, locked hosts, or low power mode.",
            Self::Performance => {
                "Allows scoped background probes while any subscribed client remains connected."
            }
            Self::BatterySaver => {
                "Also pauses background probes when the host or client is on battery."
            }
        }
    }
}

/// An interval of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interval {
    GitFetch,
    ProviderHealth,
    HostActive,
    HostIdle,
}

impl Interval {
    pub const ALL: [Self; 4] = [
        Self::GitFetch,
        Self::ProviderHealth,
        Self::HostActive,
        Self::HostIdle,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::GitFetch => "automaticGitFetchInterval",
            Self::ProviderHealth => "providerHealthRefreshInterval",
            Self::HostActive => "hostPowerMonitorActiveInterval",
            Self::HostIdle => "hostPowerMonitorIdleInterval",
        }
    }

    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::GitFetch => "Git fetch interval",
            Self::ProviderHealth => "Provider health interval",
            Self::HostActive => "Host power monitor",
            Self::HostIdle => "Idle host monitor",
        }
    }

    #[must_use]
    pub fn about(self) -> &'static str {
        match self {
            Self::GitFetch => "Refresh remote branch status in the background.",
            Self::ProviderHealth => {
                "Refresh provider availability, versions, and auth state. Model catalog updates \
                 follow Provider update checks."
            }
            Self::HostActive => "Poll host power state while clients are active.",
            Self::HostIdle => "Poll host power state when no foreground client is active.",
        }
    }

    /// The fewest seconds and the step of the buttons.
    #[must_use]
    pub fn bounds(self) -> (u64, u64) {
        match self {
            Self::GitFetch => (0, 5),
            Self::ProviderHealth => (0, 30),
            Self::HostActive => (5, 5),
            Self::HostIdle => (5, 30),
        }
    }
}

/// A rule that pauses the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    HostLocked,
    HostLowPower,
    ClientLowPower,
    OnBattery,
}

impl Pause {
    pub const ALL: [Self; 4] = [
        Self::HostLocked,
        Self::HostLowPower,
        Self::ClientLowPower,
        Self::OnBattery,
    ];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::HostLocked => "pauseWhenHostLocked",
            Self::HostLowPower => "pauseWhenHostLowPower",
            Self::ClientLowPower => "pauseWhenClientLowPower",
            Self::OnBattery => "pauseWhenOnBattery",
        }
    }

    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::HostLocked => "Pause when host is locked",
            Self::HostLowPower => "Pause on host low power",
            Self::ClientLowPower => "Pause on client low power",
            Self::OnBattery => "Pause on battery",
        }
    }
}

/// What is in force: a profile with what was changed in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activity {
    pub profile: Profile,
    intervals: [u64; 4],
    pauses: [bool; 4],
}

fn preset(profile: Profile) -> Activity {
    let (intervals, pauses) = match profile {
        Profile::Performance => (
            [15_000, 60_000, 30_000, 120_000],
            [true, false, false, false],
        ),
        Profile::Balanced => (
            [30_000, 300_000, 30_000, 300_000],
            [true, true, true, false],
        ),
        Profile::BatterySaver => ([0, 900_000, 60_000, 600_000], [true, true, true, true]),
    };
    Activity {
        profile,
        intervals,
        pauses,
    }
}

impl Activity {
    /// Whole seconds, as the dialog shows them.
    #[must_use]
    pub fn seconds(&self, interval: Interval) -> u64 {
        (self.intervals[interval as usize] + 500) / 1_000
    }

    #[must_use]
    pub fn pauses(&self, pause: Pause) -> bool {
        self.pauses[pause as usize]
    }

    /// Whether it is more than its profile: the list then says "Advanced".
    #[must_use]
    pub fn custom(&self) -> bool {
        *self != preset(self.profile)
    }

    /// `resolveServerBackgroundActivitySettings`, of the server's settings.
    #[must_use]
    pub fn read(settings: &Value) -> Self {
        let own = &settings["backgroundActivity"];
        let profile = own["profile"].as_str().unwrap_or("balanced");
        let unchanged = profile == "balanced"
            && own["baseProfile"].is_null()
            && own["overrides"].as_object().is_none_or(Map::is_empty);
        // The fields that were there before `backgroundActivity`.
        let old = settings["backgroundActivityProfile"]
            .as_str()
            .and_then(Profile::read)
            .unwrap_or_default();
        let fetch = settings["automaticGitFetchInterval"].as_u64();
        let health = settings["providerHealthRefreshInterval"].as_u64();
        let balanced = preset(Profile::Balanced);
        let has_old = old != Profile::Balanced
            || fetch.is_some_and(|one| one != balanced.intervals[0])
            || health.is_some_and(|one| one != balanced.intervals[1]);
        if unchanged && has_old {
            let mut activity = preset(old);
            activity.intervals[0] = fetch.unwrap_or(balanced.intervals[0]);
            activity.intervals[1] = health.unwrap_or(balanced.intervals[1]);
            return activity;
        }
        let mut activity = preset(base_of(own));
        if profile != "custom" {
            return activity;
        }
        let overrides = &own["overrides"];
        for interval in Interval::ALL {
            if let Some(value) = overrides[interval.key()].as_u64() {
                activity.intervals[interval as usize] = value;
            }
        }
        for pause in Pause::ALL {
            if let Some(value) = overrides[pause.key()].as_bool() {
                activity.pauses[pause as usize] = value;
            }
        }
        activity
    }

    fn overrides(&self) -> Map<String, Value> {
        let mut all = Map::new();
        for interval in Interval::ALL {
            let value = self.intervals[interval as usize];
            all.insert(interval.key().to_owned(), json!(value));
        }
        for pause in Pause::ALL {
            all.insert(pause.key().to_owned(), json!(self.pauses(pause)));
        }
        all
    }
}

fn base_of(own: &Value) -> Profile {
    let profile = own["profile"].as_str().unwrap_or("balanced");
    let word = if profile == "custom" {
        own["baseProfile"].as_str().unwrap_or("balanced")
    } else {
        profile
    };
    Profile::read(word).unwrap_or_default()
}

fn patch(profile: &str, base: Option<Profile>, overrides: Map<String, Value>) -> Value {
    let mut own = json!({"schemaVersion": 1, "profile": profile, "overrides": overrides});
    if let Some(base) = base {
        own["baseProfile"] = base.word().into();
    }
    settings::patch("backgroundActivity", own)
}

/// A profile chosen in the row, which also is "Reset all" when it is the balanced one.
#[must_use]
pub fn choose(profile: Profile) -> Value {
    patch(profile.word(), None, Map::new())
}

/// "Shared policy" of the dialog: the profile under what was changed.
#[must_use]
pub fn choose_policy(settings: &Value, profile: Profile) -> Value {
    let now = Activity::read(settings);
    let base = preset(now.profile);
    let changed = now
        .overrides()
        .into_iter()
        .filter(|(key, value)| base.overrides().get(key) != Some(value))
        .collect();
    patch("custom", Some(profile), changed)
}

/// One field of the dialog: all that is in force is written, with this one changed.
fn change(settings: &Value, key: &str, value: Value) -> Value {
    let mut all = Activity::read(settings).overrides();
    all.insert(key.to_owned(), value);
    let base = base_of(&settings["backgroundActivity"]);
    patch("custom", Some(base), all)
}

#[must_use]
pub fn set_interval(settings: &Value, interval: Interval, seconds: u64) -> Value {
    let milliseconds = seconds.max(interval.bounds().0).saturating_mul(1_000);
    change(settings, interval.key(), json!(milliseconds))
}

#[must_use]
pub fn set_pause(settings: &Value, pause: Pause, on: bool) -> Value {
    change(settings, pause.key(), json!(on))
}

/// All that is in force, for another server.
#[must_use]
pub fn whole(settings: &Value) -> Value {
    let now = Activity::read(settings);
    if now.custom() {
        patch("custom", Some(now.profile), now.overrides())
    } else {
        choose(now.profile)
    }
}

/// The seconds of the profile in force: what one interval goes back to.
#[must_use]
pub fn default_seconds(settings: &Value, interval: Interval) -> u64 {
    preset(Activity::read(settings).profile).seconds(interval)
}

/// One interval given back to its profile: all else that is in force is written.
#[must_use]
pub fn reset_interval(settings: &Value, interval: Interval) -> Value {
    let mut all = Activity::read(settings).overrides();
    all.remove(interval.key());
    let base = base_of(&settings["backgroundActivity"]);
    patch("custom", Some(base), all)
}

/// Whether the row has anything to reset.
#[must_use]
pub fn changed(settings: &Value) -> bool {
    let own = &settings["backgroundActivity"];
    !own.is_null()
        && !(own["profile"] == "balanced"
            && own["baseProfile"].is_null()
            && own["overrides"].as_object().is_none_or(Map::is_empty))
}

/// What the list shows: a profile's word or `advanced`, and the line under the name.
#[must_use]
pub fn row(settings: &Value) -> (&'static str, String) {
    let now = Activity::read(settings);
    if now.custom() {
        let about = format!(
            "Uses custom intervals. Shared policy: {}.",
            now.profile.label()
        );
        ("advanced", about)
    } else {
        (now.profile.word(), now.profile.about().to_owned())
    }
}
