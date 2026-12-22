//! Settings, limits, accounts and the servers this app knows: the state, and what changes it.

use std::collections::HashMap;

use serde_json::{Value, json};
use talia_native_client::limits::{self, Account, Card, Low, Reading};
use talia_native_client::settings::{self, Config};
use talia_native_client::time::Millis;
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Follow, News};

use super::Main;

/// A thread counts as recent for this long, when a provider to switch to is chosen.
const RECENT: Millis = 30 * 24 * 60 * 60 * 1000;

#[derive(Default)]
pub struct State {
    /// The server's configuration as last heard.
    config: Config,
    /// What `config` says of the providers' limits.
    reading: Reading,
    /// The card shows the folded limits.
    pub limits_open: bool,
    /// The low-usage notices put away, with the reset of the window each was about.
    dismissed: HashMap<String, Option<Millis>>,
}

impl State {
    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }

    #[must_use]
    pub fn reading(&self) -> &Reading {
        &self.reading
    }

    /// The configuration changed.
    fn reread(&mut self) {
        self.reading = Reading::read(self.config.value());
    }
}

impl Main {
    /// Follows the server's configuration from now on: every new connection asks again.
    pub fn watch_config(&mut self) {
        let follow = Follow::always(settings::SUBSCRIBE, settings::subscribe());
        self.follow(follow, |main, news| {
            if let News::Values(events) = news {
                for event in &events {
                    main.configured(event);
                }
            }
        });
    }

    /// Takes one item of the configuration's stream. Scenes and tests give their own.
    pub fn configured(&mut self, event: &Value) {
        if self.settings.config.apply(event) {
            self.settings.reread();
        }
    }

    /// A whole configuration at once, for scenes and tests.
    pub fn set_config(&mut self, config: &Value) {
        self.configured(&json!({ "version": 1, "type": "snapshot", "config": config }));
    }

    /// The card's limits for the open thread.
    #[must_use]
    pub fn limits_card(&self, now: Millis) -> Option<Card> {
        if !self.settings.config.loaded() {
            return None;
        }
        let chosen = self.selection()?;
        Some(limits::card(
            &self.settings.reading,
            &chosen.instance_id,
            Some(&chosen.model),
            self.settings.limits_open,
            now,
        ))
    }

    /// The notice that the open thread's session runs low, unless it was put away.
    #[must_use]
    pub fn low_limit(&self, now: Millis) -> Option<Low> {
        let chosen = self.selection()?;
        let reading = &self.settings.reading;
        let low = limits::low(reading, &chosen.instance_id, Some(&chosen.model), now)?;
        // Judged by when the usage was read: a later read is what can show a new window.
        let put_away = self
            .settings
            .dismissed
            .get(&low.key)
            .is_some_and(|reset| reset.is_none_or(|reset| low.checked_at < reset));
        (!put_away).then_some(low)
    }

    pub fn dismiss_low(&mut self, key: &str, resets_at: Option<Millis>) {
        self.settings.dismissed.insert(key.to_owned(), resets_at);
    }

    /// The provider the notice offers to go over to. Not while a turn runs.
    #[must_use]
    pub fn switch_target(&self) -> Option<&Account> {
        if self.is_running() {
            return None;
        }
        let current = &self.selection()?.instance_id;
        let newest = self
            .view
            .shell
            .threads
            .iter()
            .map(|thread| thread.at)
            .max()?;
        limits::switch_to(&self.settings.reading, current, |instance| {
            let recent = |at: Millis| newest - at <= RECENT;
            self.view
                .shell
                .threads
                .iter()
                .filter(|thread| thread.provider == instance && recent(thread.at))
                .count()
        })
    }

    /// The next message goes to `instance`, with the model the server would pick there.
    pub fn switch_provider(&mut self, instance: &str) {
        let catalog = self.settings.config.catalog();
        let Some(provider) = catalog.provider(instance) else {
            return;
        };
        let models = &self.settings.config.value()["providers"];
        let default = models
            .as_array()
            .into_iter()
            .flatten()
            .find(|one| one["instanceId"] == instance)
            .and_then(|one| one["models"].as_array())
            .and_then(|models| {
                models
                    .iter()
                    .find(|model| model["isDefault"] == json!(true))
            })
            .and_then(|model| model["slug"].as_str());
        let slug = default.or_else(|| provider.models.first().map(|model| model.slug.as_str()));
        let Some(slug) = slug.map(str::to_owned) else {
            return;
        };
        self.change_model(|selection| {
            *selection = ModelSelection {
                instance_id: instance.to_owned(),
                model: slug,
                options: Vec::new(),
            };
        });
    }
}
