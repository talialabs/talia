//! The usage page: the state, and what changes it.

use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::time::Millis;
use talia_native_client::usage::{self, Ask, Usage, Window};
use talia_native_client::{Call, settings};

use super::Main;
use super::pages::Page;

/// A first scan of years of transcripts takes its time.
const SCAN: Duration = Duration::from_secs(10 * 60);

/// What the figures count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Metric {
    #[default]
    Cost,
    Tokens,
}

/// What the table below lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Breakdown {
    #[default]
    Model,
    Time,
}

/// An answer and the window it is about.
#[derive(Debug)]
pub struct Shown {
    pub window: Window,
    pub usage: Usage,
    summary: Value,
}

#[derive(Debug)]
pub struct State {
    pub metric: Metric,
    pub breakdown: Breakdown,
    days: u16,
    /// The column of the chart under the pointer.
    pub hovered: Option<usize>,
    /// Kept while another period is read.
    shown: Option<Shown>,
    /// Counts the reads, so that an old answer is dropped.
    asked: u64,
    loading: bool,
    problem: Option<String>,
    /// Agents whose switch is off in the access question.
    declined: HashSet<String>,
    saving: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            metric: Metric::default(),
            breakdown: Breakdown::default(),
            days: 30,
            hovered: None,
            shown: None,
            asked: 0,
            loading: false,
            problem: None,
            declined: HashSet::new(),
            saving: 0,
        }
    }
}

impl State {
    #[must_use]
    pub fn days(&self) -> u16 {
        self.days
    }

    #[must_use]
    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    /// A read is under way.
    #[must_use]
    pub fn loading(&self) -> bool {
        self.loading
    }

    /// Why there are no figures.
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    #[must_use]
    pub fn declined(&self, instance: &str) -> bool {
        self.declined.contains(instance)
    }

    /// An answer to the access question is being saved.
    #[must_use]
    pub fn saving(&self) -> bool {
        self.saving > 0
    }
}

impl Main {
    pub fn open_usage(&mut self, now: Millis) {
        self.open_page(Page::Usage);
        self.usage.hovered = None;
        self.load_usage(now);
    }

    pub fn show_usage_days(&mut self, days: u16, now: Millis) {
        self.usage.days = days;
        self.usage.hovered = None;
        self.load_usage(now);
    }

    /// The window that ends now, read again.
    pub fn load_usage(&mut self, now: Millis) {
        let window = Window::local(self.usage.days, now);
        let filter = self.server_config().settings().get("usageModelFilter");
        let call = Call::read(usage::SUMMARY, window.payload(filter)).within(SCAN);
        self.usage.asked += 1;
        self.usage.loading = true;
        self.usage.problem = None;
        let asked = self.usage.asked;
        self.call(call, move |main, answer| {
            if main.usage.asked != asked {
                return;
            }
            main.usage.loading = false;
            match answer {
                Ok(summary) => {
                    let usage = usage::read(&summary, &[]);
                    main.usage.shown = Some(Shown {
                        window,
                        usage,
                        summary,
                    });
                }
                Err(refusal) => {
                    main.usage.shown = None;
                    main.usage.problem = Some(refusal.text);
                }
            }
        });
    }

    /// The refresh button: new prices first, then the window anew.
    pub fn refresh_usage(&mut self, now: Millis) {
        if self.usage.loading {
            return;
        }
        self.usage.loading = true;
        let call = Call::read(usage::RATES, json!({}));
        self.call(call, move |main, _| {
            // A price list that cannot be read is no reason not to count.
            main.load_usage(now);
        });
    }

    /// The agents that wait for the user's leave to be read.
    #[must_use]
    pub fn usage_asks(&self) -> Vec<Ask> {
        match &self.usage.shown {
            Some(shown) => usage::asks(&shown.summary, self.server_config().value()),
            None => Vec::new(),
        }
    }

    pub fn toggle_usage_ask(&mut self, instance: &str) {
        if !self.usage.declined.remove(instance) {
            self.usage.declined.insert(instance.to_owned());
        }
    }

    /// "Allow" saves every switch as it stands, "Don't allow" refuses all. `now`: the figures are
    /// read again once all is saved.
    pub fn answer_usage_asks(&mut self, allow: bool, now: Millis) {
        if self.usage.saving > 0 {
            return;
        }
        let asks = self.usage_asks();
        self.usage.saving = asks.len();
        for ask in asks {
            let allowed = allow && !self.usage.declined.contains(&ask.instance);
            let payload = usage::answer(self.server_config().value(), &ask, allowed);
            let call = Call::change(settings::UPDATE, payload);
            self.call(call, move |main, answer| {
                main.usage.saving = main.usage.saving.saturating_sub(1);
                match answer {
                    Ok(settings) => {
                        // As the configuration's stream will say it; the question is gone at once.
                        main.configured(&json!({"type": "settingsUpdated",
                            "payload": {"settings": settings}}));
                    }
                    Err(refusal) => {
                        main.notice =
                            Some(format!("Could not save usage access: {}", refusal.text));
                    }
                }
                if main.usage.saving == 0 {
                    main.load_usage(now);
                }
            });
        }
    }
}
