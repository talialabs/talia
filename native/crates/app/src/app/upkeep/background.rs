//! Background activity: the row of the page Maintenance and its dialog.

use talia_native_client::settings;
use talia_native_client::upkeep::background::{self, Activity, Interval, Pause, Profile};

use super::super::Main;
use super::Field;

impl Main {
    #[must_use]
    pub fn background_activity(&self) -> Activity {
        Activity::read(&self.upkeep_settings())
    }

    /// `keepAwakeWhileAgentsWork`, on unless the server says otherwise.
    #[must_use]
    pub fn keeps_awake(&self) -> bool {
        self.upkeep_settings()["keepAwakeWhileAgentsWork"] != false
    }

    pub fn set_keeps_awake(&mut self, on: bool) {
        self.save_upkeep(settings::patch("keepAwakeWhileAgentsWork", on.into()));
    }

    /// `autoUpdateProviders`, off unless the server says otherwise.
    #[must_use]
    pub fn auto_updates_providers(&self) -> bool {
        self.upkeep_settings()["autoUpdateProviders"] == true
    }

    pub fn set_auto_updates_providers(&mut self, on: bool) {
        if self.may_manage_providers() {
            self.save_upkeep(settings::patch("autoUpdateProviders", on.into()));
        }
    }

    /// Whether the health check's interval is another than its profile's.
    #[must_use]
    pub fn health_interval_changed(&self) -> bool {
        let health = Interval::ProviderHealth;
        let profiles = background::default_seconds(&self.upkeep_settings(), health);
        self.background_activity().seconds(health) != profiles
    }

    pub fn reset_provider_health_interval(&mut self) {
        if !self.may_write_settings() {
            return;
        }
        let health = Interval::ProviderHealth;
        self.upkeep.drafts[Field::Interval(health).at()].typed = false;
        let payload = background::reset_interval(&self.upkeep_settings(), health);
        self.save_upkeep(payload);
    }

    /// A typed interval of the health check is sent when its page goes without a click.
    pub(in super::super) fn commit_health_interval(&mut self) {
        self.upkeep_commit(Field::Interval(Interval::ProviderHealth));
    }

    pub fn choose_background_profile(&mut self, profile: Profile) {
        self.save_upkeep(background::choose(profile));
    }

    /// "Advanced" of the list, or the button beside it.
    pub fn open_background_dialog(&mut self) {
        self.upkeep.background = true;
        self.fill_upkeep();
    }

    #[must_use]
    pub fn background_dialog_open(&self) -> bool {
        self.upkeep.background
    }

    pub fn close_background_dialog(&mut self) {
        for interval in Interval::ALL {
            self.upkeep_commit(Field::Interval(interval));
        }
        self.upkeep.background = false;
        self.close_choice();
    }

    pub fn choose_shared_policy(&mut self, profile: Profile) {
        let payload = background::choose_policy(&self.upkeep_settings(), profile);
        self.save_upkeep(payload);
    }

    pub fn set_background_pause(&mut self, pause: Pause, on: bool) {
        let payload = background::set_pause(&self.upkeep_settings(), pause, on);
        self.save_upkeep(payload);
    }

    pub fn set_background_interval(&mut self, interval: Interval, seconds: u64) {
        let (fewest, _) = interval.bounds();
        if seconds.max(fewest) == self.background_activity().seconds(interval) {
            self.fill_upkeep();
            return;
        }
        let payload = background::set_interval(&self.upkeep_settings(), interval, seconds);
        self.save_upkeep(payload);
    }

    /// The buttons beside a field: one step down or up.
    pub fn step_background_interval(&mut self, interval: Interval, up: bool) {
        let (fewest, step) = interval.bounds();
        let now = self.background_activity().seconds(interval);
        let next = if up {
            now.saturating_add(step)
        } else {
            now.saturating_sub(step).max(fewest)
        };
        self.upkeep.drafts[Field::Interval(interval).at()].typed = false;
        self.set_background_interval(interval, next);
    }
}
