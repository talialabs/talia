//! The usage page: the state, and what changes it.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::attached::Source;
use talia_native_client::time::Millis;
use talia_native_client::usage::{self, Ask, Usage, Window};
use talia_native_client::{Call, settings};

use super::Main;
use super::pages::Page;

/// A first scan of years of transcripts takes its time.
const SCAN: Duration = Duration::from_secs(10 * 60);

/// How soon after a read of the limits the page asks for another by itself.
const LIMITS_AGAIN: Millis = 5 * 60_000;

/// What the page shows: the subscription limits, or what the sessions count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Metric {
    #[default]
    Limits,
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

/// Where an answer about usage access was given.
#[derive(Debug)]
enum Saving {
    /// The page's question: the figures are read again once all is saved.
    Question(Millis),
    /// The switch on a login's card in the settings.
    Card(String),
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
    /// Why the last answer was not all saved.
    save_problem: Option<String>,
    /// And of the last switch on a card: of which login, and why.
    card_problem: Option<(String, String)>,
    /// This session may say what the agents may read; unknown until the server has said.
    may_answer: Option<bool>,
    /// The server is asked about this session.
    checking: bool,
    /// The time the limits are counted from: that of the last look, not a running clock.
    limits_now: Millis,
    limits_refreshing: bool,
    /// Before this the page asks for no limits by itself.
    limits_rest: Millis,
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
            save_problem: None,
            card_problem: None,
            may_answer: None,
            checking: false,
            limits_now: 0,
            limits_refreshing: false,
            limits_rest: 0,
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

    #[must_use]
    pub fn limits_now(&self) -> Millis {
        self.limits_now
    }

    #[must_use]
    pub fn limits_refreshing(&self) -> bool {
        self.limits_refreshing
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

    #[must_use]
    pub fn save_problem(&self) -> Option<&str> {
        self.save_problem.as_deref()
    }

    /// Why the switch on this login's card did not take.
    #[must_use]
    pub fn card_problem(&self, instance: &str) -> Option<&str> {
        let (of, words) = self.card_problem.as_ref()?;
        (of == instance).then_some(words.as_str())
    }
}

impl Main {
    pub fn open_usage(&mut self, now: Millis) {
        self.open_page(Page::Usage);
        self.usage.hovered = None;
        self.usage.save_problem = None;
        self.usage.may_answer = None;
        self.load_usage(now);
        if self.usage.metric == Metric::Limits {
            self.look_at_limits(now);
        }
        self.check_session();
    }

    /// Asks what this session may do, unless that is known or being asked.
    fn check_session(&mut self) {
        if self.usage.may_answer.is_some() || self.usage.checking {
            return;
        }
        self.usage.checking = true;
        self.get_file(
            Source::Own(usage::SESSION.to_owned()),
            |_| None,
            |main, file| {
                main.usage.checking = false;
                // A check that failed says nothing: the next read of the figures asks again.
                main.usage.may_answer = file
                    .ok()
                    .and_then(|file| serde_json::from_slice(&file.bytes).ok())
                    .map(|session| usage::may_answer(&session));
            },
        );
    }

    pub fn show_usage_metric(&mut self, metric: Metric, now: Millis) {
        if metric == Metric::Limits && self.usage.metric != metric {
            self.look_at_limits(now);
        }
        self.usage.metric = metric;
    }

    fn look_at_limits(&mut self, now: Millis) {
        self.usage.limits_now = now;
        if now >= self.usage.limits_rest {
            self.refresh_limits(now, true);
        }
    }

    /// Has the server read the limits again: `fresh` when the user asked.
    pub fn refresh_limits(&mut self, now: Millis, automatic: bool) {
        // The look at the session that failed: the Limits tab reads nothing else that would
        // make it again.
        self.check_session();
        if self.usage.limits_refreshing {
            return;
        }
        self.usage.limits_refreshing = true;
        self.usage.limits_now = now;
        let payload = json!({"limitsOnly": true, "fresh": !automatic});
        let call = Call::read(usage::pools::REFRESH, payload).within(SCAN);
        self.call(call, move |main, _| {
            // What it read arrives with the configuration.
            main.usage.limits_refreshing = false;
            main.usage.limits_rest = now + LIMITS_AGAIN;
        });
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
            main.check_session();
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

    /// The agents that wait for the user's leave to be read, when this session may give it.
    #[must_use]
    pub fn usage_asks(&self) -> Vec<Ask> {
        match &self.usage.shown {
            Some(shown) if self.usage.may_answer == Some(true) => {
                usage::asks(&shown.summary, self.server_config().value())
            }
            _ => Vec::new(),
        }
    }

    pub fn toggle_usage_ask(&mut self, instance: &str) {
        if !self.usage.declined.remove(instance) {
            self.usage.declined.insert(instance.to_owned());
        }
    }

    /// "Allow" saves every switch as it stands, "Don't allow" refuses all, of the agents in `drawn`:
    /// those the pressed button stood under, and of them those still open. `now`: the figures are
    /// read again once all is saved.
    pub fn answer_usage_asks(&mut self, allow: bool, drawn: &[String], now: Millis) {
        if self.usage.saving > 0 {
            return;
        }
        let answers: VecDeque<(Ask, bool)> = { self.usage_asks().into_iter() }
            .filter(|ask| drawn.contains(&ask.instance))
            .map(|ask| {
                let allowed = allow && !self.usage.declined.contains(&ask.instance);
                (ask, allowed)
            })
            .collect();
        if answers.is_empty() {
            return;
        }
        self.usage.save_problem = None;
        self.usage.saving = answers.len();
        self.save_usage_access(answers, Saving::Question(now));
    }

    /// The switch "Usage access" on a login's card in the settings.
    pub fn set_usage_access(&mut self, instance: &str, driver: &str, allowed: bool) {
        if self.usage.saving > 0 {
            return;
        }
        let ask = Ask {
            instance: instance.to_owned(),
            driver: driver.to_owned(),
            name: String::new(),
        };
        self.usage.card_problem = None;
        self.usage.saving = 1;
        let of = Saving::Card(instance.to_owned());
        self.save_usage_access(VecDeque::from([(ask, allowed)]), of);
    }

    /// One after another, as the web app's writes of the settings go. Each entry is made from the
    /// settings as they are when it is sent, so that it does not undo what another window wrote
    /// meanwhile, and a question answered there is left alone. The replies are not taken for the
    /// settings: the configuration's stream says those, in their order.
    fn save_usage_access(&mut self, mut waiting: VecDeque<(Ask, bool)>, of: Saving) {
        let payload = loop {
            let Some((ask, allowed)) = waiting.pop_front() else {
                // After a failure the question stays, with the words: a read that fails too
                // would take both away.
                if let Saving::Question(now) = of
                    && self.usage.save_problem.is_none()
                {
                    self.load_usage(now);
                }
                return;
            };
            let config = self.server_config().value();
            if matches!(of, Saving::Question(_)) && !usage::still_asked(config, &ask.instance) {
                self.usage.saving = self.usage.saving.saturating_sub(1);
                continue;
            }
            break usage::answer(config, &ask, allowed);
        };
        let call = Call::change(settings::UPDATE, payload);
        self.call(call, move |main, answer| {
            main.usage.saving = main.usage.saving.saturating_sub(1);
            if let Err(refusal) = answer {
                let words = format!("Could not save usage access: {}", refusal.text);
                match &of {
                    Saving::Question(_) => {
                        main.usage.save_problem.get_or_insert(words);
                    }
                    Saving::Card(instance) => {
                        main.usage.card_problem = Some((instance.clone(), words));
                    }
                }
            }
            main.save_usage_access(waiting, of);
        });
    }
}
