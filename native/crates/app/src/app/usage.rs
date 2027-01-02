//! The usage page: the state, and what changes it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::time::Millis;
use talia_native_client::usage::{self, Ask, Provider, Usage, Window};
use talia_native_client::{Call, NOT_REACHED, settings};

use super::Main;
use super::pages::Page;

/// A first scan of years of transcripts takes its time.
const SCAN: Duration = Duration::from_secs(10 * 60);

/// How soon after a read of the limits the page asks for another by itself.
const LIMITS_AGAIN: Millis = 5 * 60_000;
/// And after one that brought nothing.
const FAILED_AGAIN: Millis = 30_000;

/// As the web app says of a setting the server dropped.
pub(super) const UNSUPPORTED: &str =
    "This environment does not support this setting. Update talia on it.";

/// What the chart, the shares and the table under the limits measure.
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

/// How far a read of the figures is (`usageSummary` of the web app's `server.ts`): what the server
/// saved, then what it reads now, then the sources it was still busy with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Saved,
    Read,
    Settle,
}

/// The tag of a refusal because this session may not read the figures.
const NOT_ALLOWED: &str = "EnvironmentAuthorizationError";

/// Where an answer about usage access was given.
#[derive(Debug)]
enum Saving {
    /// The page's question: the figures are read again once all is saved.
    Question(Millis),
    /// The switch on a login's card in the settings.
    Card(String),
}

/// Which of the two charts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartOf {
    Page,
    Model,
}

/// The model whose details are open, and what counts of it alone.
#[derive(Debug)]
pub struct Picked {
    pub provider: Provider,
    pub name: String,
}

/// An answer and the window it is about.
#[derive(Debug)]
pub struct Shown {
    pub window: Window,
    pub usage: Usage,
    summary: Value,
    /// Which answer this is.
    pub number: u64,
}

impl Shown {
    #[must_use]
    pub fn summary(&self) -> &Value {
        &self.summary
    }
}

/// Where the pointer is in a chart, and how wide the chart is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pointer {
    pub at: [f32; 2],
    pub width: f32,
}

#[derive(Debug)]
pub struct State {
    pub metric: Metric,
    pub breakdown: Breakdown,
    days: u16,
    /// The column of the chart under the pointer.
    pub hovered: Option<usize>,
    pub pointer: Pointer,
    /// And of the chart of one model.
    pub model_hovered: Option<usize>,
    pub model_pointer: Pointer,
    picked: Option<Picked>,
    /// The providers left out of the page, in their fixed order.
    hidden: Vec<Provider>,
    /// The list of providers is open.
    filtering: bool,
    /// The select of the period in a narrow header is open.
    picking: bool,
    /// The page has stood in the window, and its going gives the keyboard back.
    pub(crate) stood: bool,
    /// Kept while another period is read.
    shown: Option<Shown>,
    /// Counts the reads, so that an old answer is dropped.
    asked: u64,
    /// Counts the answers, of which one read may have three.
    answers: u64,
    /// The end of the period that was last asked for.
    asked_at: Millis,
    /// New prices are read before the period is.
    rates_pending: bool,
    /// The read that followed new prices.
    rates_round: u64,
    pub(super) many: super::usage_many::State,
    loading: bool,
    problem: Option<String>,
    /// Agents whose switch is off in the access question.
    declined: HashSet<String>,
    saving: usize,
    /// Why the last answer was not all saved.
    save_problem: Option<String>,
    /// And of the last switch on a card: of which login, and why.
    card_problem: Option<(String, bool, String)>,
    /// What the question's failed writes asked for.
    unsaved: Vec<(String, bool)>,
    /// The window of the read that is left out after a failed save, until the question is gone.
    read_owed: Option<Millis>,
    /// The login whose address is shown.
    email_shown: Option<String>,
    /// This session may say what the agents may read; unknown until the server has said.
    may_answer: Option<bool>,
    /// And may write the settings.
    pub(super) may_write: Option<bool>,
    /// And may read the server's files.
    may_files: Option<bool>,
    may_write_files: Option<bool>,
    /// The dialog of own prices; kept while something in it is not saved.
    pub(super) prices: Option<Box<super::usage_rest::Editor>>,
    pub(super) prices_open: bool,
    /// Writes of prices here, by the screen that asked: its number and what came of it.
    pub(super) price_writes: std::collections::BTreeMap<String, (u64, super::usage_rest::Outcome)>,
    /// How many saves this screen has asked for.
    pub(super) price_tries: u64,
    /// The server is asked about this session.
    checking: bool,
    /// The time the limits are counted from: that of the last look, and then once a minute while
    /// they are on the screen (`limits_clock.rs`).
    pub(super) limits_now: Millis,
    pub(super) limits_refreshing: bool,
    /// How many answers of it are still to come.
    limits_awaited: usize,
    /// What was asked for because of a reset.
    pub(super) resets: super::limits_clock::Resets,
    pub(super) reads: super::limits_clock::Reads,
    /// When each login was read before the last reading was asked for.
    limits_before: HashMap<String, Millis>,
    /// Before this the page asks for no limits by itself.
    limits_rest: Millis,
    /// The open pop-up of one login's part of a bar.
    pub(super) segment: super::usage_segment::State,
}

impl Default for State {
    fn default() -> Self {
        Self {
            metric: Metric::default(),
            breakdown: Breakdown::default(),
            days: 30,
            hovered: None,
            pointer: Pointer::default(),
            model_hovered: None,
            model_pointer: Pointer::default(),
            picked: None,
            hidden: Vec::new(),
            filtering: false,
            picking: false,
            stood: false,
            shown: None,
            asked: 0,
            answers: 0,
            asked_at: 0,
            rates_pending: false,
            rates_round: 0,
            many: super::usage_many::State::default(),
            loading: false,
            problem: None,
            declined: HashSet::new(),
            saving: 0,
            save_problem: None,
            card_problem: None,
            unsaved: Vec::new(),
            read_owed: None,
            email_shown: None,
            may_answer: None,
            may_write: None,
            may_files: None,
            may_write_files: None,
            prices: None,
            price_writes: std::collections::BTreeMap::new(),
            price_tries: 0,
            prices_open: false,
            checking: false,
            limits_now: 0,
            limits_refreshing: false,
            limits_awaited: 0,
            resets: super::limits_clock::Resets::default(),
            reads: super::limits_clock::Reads::default(),
            limits_before: HashMap::new(),
            limits_rest: 0,
            segment: super::usage_segment::State::default(),
        }
    }
}

impl State {
    pub(super) fn set_days(&mut self, days: u16) {
        self.days = days;
    }

    pub(super) fn picked_closed(&mut self) {
        self.picked = None;
    }

    #[must_use]
    pub fn days(&self) -> u16 {
        self.days
    }

    #[must_use]
    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    #[must_use]
    pub fn picked(&self) -> Option<&Picked> {
        self.picked.as_ref()
    }

    #[must_use]
    pub fn hidden(&self) -> &[Provider] {
        &self.hidden
    }

    #[must_use]
    pub fn picking(&self) -> bool {
        self.picking
    }

    #[must_use]
    pub fn filtering(&self) -> bool {
        self.filtering
    }

    #[must_use]
    pub fn many(&self) -> &super::usage_many::State {
        &self.many
    }

    pub(super) fn asked(&self) -> u64 {
        self.asked
    }

    pub(super) fn asked_at(&self) -> Millis {
        self.asked_at
    }

    pub(super) fn rates_pending(&self) -> bool {
        self.rates_pending
    }

    pub(super) fn rates_round(&self) -> u64 {
        self.rates_round
    }

    /// Gives up waiting for the last read, for a newer one.
    pub(super) fn stop_waiting(&mut self) {
        self.loading = false;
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

    /// What the last reading of the limits brought has arrived.
    #[must_use]
    pub fn limits_settled(&self) -> bool {
        self.reads.settled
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
        let (of, _, words) = self.card_problem.as_ref()?;
        (of == instance).then_some(words.as_str())
    }

    #[must_use]
    pub fn email_shown(&self, instance: &str) -> bool {
        self.email_shown.as_deref() == Some(instance)
    }
}

impl Main {
    /// In the place of the panes, and of the settings if they are open: not of what is written in
    /// them and not saved, before which the person is asked.
    pub fn open_usage(&mut self, now: Millis) {
        if self.writing_in_settings() {
            self.ask_to_see_usage(now);
            return;
        }
        if self.settings_page().is_some() {
            self.close_settings();
        }
        self.forget_credit_question();
        self.close_segment();
        self.open_page(Page::Usage);
        self.usage.hovered = None;
        self.usage.save_problem = None;
        self.usage.may_answer = None;
        self.usage.picked = None;
        self.usage.may_write = None;
        self.usage.may_files = None;
        self.usage.may_write_files = None;
        self.usage.filtering = false;
        self.usage.picking = false;
        self.usage.many.opened();
        self.recall_usage_view();
        self.prices_opened_page();
        self.load_usage(now);
        let hidden = self.usage.hidden.clone();
        self.look_at_limits(now, &hidden);
        self.check_session();
    }

    /// The session has `providers:manage`, as far as the server has said.
    #[must_use]
    pub fn may_manage_providers(&self) -> bool {
        self.usage.may_answer == Some(true)
    }

    /// Whether the server has said that, or could not be asked.
    pub(crate) fn says_who_manages(&self) -> bool {
        self.may_answer_providers().is_some()
    }

    /// The same, and whether it is still being asked (`None`) or the asking failed.
    pub(super) fn may_answer_providers(&self) -> Option<Result<bool, ()>> {
        match self.usage.may_answer {
            Some(may) => Some(Ok(may)),
            None if self.usage.checking => None,
            None => Some(Err(())),
        }
    }

    /// What the server said this session may do with the providers. Scenes give their own.
    pub fn may_manage(&mut self, may: Option<bool>) {
        self.usage.may_answer = may;
        self.session_answered();
    }

    /// For tests, as [`Main::may_manage`]: whether the session has `settings:write`.
    #[doc(hidden)]
    pub fn may_write(&mut self, may: Option<bool>) {
        self.usage.may_write = may;
    }

    /// For tests, as [`Main::may_manage`]: whether the session has `filesystem:read`.
    #[doc(hidden)]
    pub fn may_read(&mut self, may: Option<bool>) {
        self.usage.may_files = may;
    }

    /// The server has said that the session does not have `providers:manage`: the providers are
    /// then only shown.
    #[must_use]
    pub fn providers_read_only(&self) -> bool {
        self.usage.may_answer == Some(false)
    }

    /// The server has said that this session may not write files: an open one is only read.
    #[must_use]
    pub fn files_read_only(&self) -> bool {
        self.usage.may_write_files == Some(false)
    }

    /// The session may read the server's files, as far as the server has said.
    #[must_use]
    pub fn may_read_files(&self) -> bool {
        self.usage.may_files == Some(true)
    }

    /// The session has `settings:write`, as far as the server has said.
    #[must_use]
    pub fn may_write_settings(&self) -> bool {
        self.usage.may_write == Some(true)
    }

    /// Whether it has it; none until it is known.
    #[must_use]
    pub(super) fn settings_write_answer(&self) -> Option<bool> {
        self.usage.may_write
    }

    /// Asks what this session may do, unless that is known or being asked.
    pub(super) fn check_session(&mut self) {
        if self.usage.may_answer.is_some() || self.usage.checking {
            return;
        }
        self.usage.checking = true;
        self.with_session(|main, session| {
            main.usage.checking = false;
            // A check that failed says nothing: the next read of the figures asks again.
            main.usage.may_answer = session.as_ref().map(usage::may_answer);
            main.usage.may_write = session.as_ref().map(usage::may_write_settings);
            main.usage.may_files = session.as_ref().map(usage::may_read_files);
            main.usage.may_write_files = session.as_ref().map(usage::may_write_files);
            main.session_answered();
        });
    }

    /// What this session may do is being asked.
    pub(super) fn checks_session(&self) -> bool {
        self.usage.checking
    }

    /// Asks again where there is an answer already, which holds until the new one is there.
    pub(super) fn recheck_session(&mut self) {
        if self.usage.may_answer.is_none() || self.usage.checking {
            return;
        }
        self.usage.checking = true;
        self.with_session(|main, session| {
            main.usage.checking = false;
            if let Some(session) = &session {
                main.usage.may_answer = Some(usage::may_answer(session));
                main.usage.may_write = Some(usage::may_write_settings(session));
                main.usage.may_files = Some(usage::may_read_files(session));
                main.usage.may_write_files = Some(usage::may_write_files(session));
                main.session_answered();
            }
        });
    }

    /// Lets go of what was open on the providers page before the session was told "no".
    fn session_answered(&mut self) {
        if !self.providers_read_only() {
            return;
        }
        self.leave_usage_sources();
        self.leave_generators();
        self.close_add_provider();
        self.keep_provider();
        self.cancel_adding_model();
        self.close_model_editor();
    }

    pub fn show_usage_metric(&mut self, metric: Metric) {
        self.usage.metric = metric;
        self.keep_usage_view();
    }

    /// Opens the details of one model of the figures that are shown.
    pub fn pick_usage_model(&mut self, provider: Provider, name: &str) {
        self.usage.model_hovered = None;
        self.usage.picked = Some(Picked {
            provider,
            name: name.to_owned(),
        });
    }

    pub fn close_usage_model(&mut self) {
        self.usage.picked = None;
    }

    pub fn pick_usage_period(&mut self, open: bool) {
        self.usage.picking = open;
    }

    pub fn filter_usage(&mut self, open: bool) {
        self.usage.filtering = open;
    }

    /// Leaves these providers out of the figures and the limits.
    pub fn hide_usage_providers(&mut self, mut hidden: Vec<Provider>) {
        hidden.sort_unstable();
        hidden.dedup();
        self.usage.hovered = None;
        self.usage.hidden = hidden;
        if let Some(shown) = &mut self.usage.shown {
            shown.usage = usage::read(&shown.summary, &self.usage.hidden);
        }
        self.keep_usage_view();
    }

    /// `hidden`: what the page leaves out, which may be another machine's.
    pub(super) fn look_at_limits(&mut self, now: Millis, hidden: &[Provider]) {
        self.usage.limits_now = now;
        let rest = if self.limits_came_to_nothing() {
            self.usage.limits_rest - LIMITS_AGAIN + FAILED_AGAIN
        } else {
            self.usage.limits_rest
        };
        if now >= rest {
            self.refresh_limits(now, true, hidden);
        }
    }

    /// When each login of this machine was read last.
    fn limits_read_at(&self) -> HashMap<String, Millis> {
        let place = usage::pools::Place {
            id: "",
            label: "",
            config: self.server_config().value(),
            checks: talia_native_client::limits::Checks::default(),
        };
        usage::pools::read_at(&[place], &[])
    }

    /// No login has a newer reading than before the last one was asked for.
    fn limits_came_to_nothing(&self) -> bool {
        let before = &self.usage.limits_before;
        let now = self.limits_read_at();
        !now.is_empty() && now.iter().all(|(login, at)| before.get(login) == Some(at))
    }

    /// Has the server read the limits again: `fresh` when the user asked. `hidden`: as above.
    pub fn refresh_limits(&mut self, now: Millis, automatic: bool, hidden: &[Provider]) {
        self.see_resets(hidden, now);
        self.read_limits(now, !automatic, !automatic, Vec::new());
    }

    /// The same because a window was reset: a recent read is from before that and does not do.
    /// `instances`: of these alone, or of all and of the sources too where there are none.
    pub(super) fn refresh_after_reset(&mut self, now: Millis, instances: Vec<String>) {
        self.read_limits(now, true, false, instances);
    }

    fn read_limits(&mut self, now: Millis, fresh: bool, by_hand: bool, instances: Vec<String>) {
        // The look at the session that failed is made again.
        self.check_session();
        if self.usage.limits_refreshing {
            return;
        }
        self.usage.limits_refreshing = true;
        self.usage.limits_now = now;
        self.usage.limits_before = self.limits_read_at();
        self.usage.resets.asked(now, instances.is_empty());
        // Only what the person asked for says anything about a credit that may be used.
        let due = if by_hand {
            self.credit_refresh_begins(now)
        } else {
            Vec::new()
        };
        // Where a lock may open, the answer has to list the providers, as a full check's does.
        let payload = if due.is_empty() {
            json!({"limitsOnly": true, "fresh": fresh})
        } else {
            json!({"fresh": true, "workspaceSnapshotsOnDemand": true})
        };
        let payloads: Vec<Value> = if instances.is_empty() {
            vec![payload]
        } else {
            let one = |id: String| json!({"limitsOnly": true, "fresh": fresh, "instanceId": id});
            instances.into_iter().map(one).collect()
        };
        self.usage.limits_awaited = payloads.len();
        let mut due = Some(due);
        for payload in payloads {
            let due = due.take().unwrap_or_default();
            let call = Call::read(usage::pools::REFRESH, payload).within(SCAN);
            self.call(call, move |main, answer| {
                match answer {
                    Ok(answer) => {
                        main.credit_refreshed(&due, &answer);
                        main.usage.resets.answered();
                        main.usage.limits_rest = now + LIMITS_AGAIN;
                    }
                    // The server never heard it, or could not say what came of it.
                    Err(refusal) if refusal.tag == NOT_REACHED => {}
                    Err(_) => {
                        main.usage.resets.refused();
                        main.usage.limits_rest = now + LIMITS_AGAIN;
                    }
                }
                main.usage.limits_awaited = main.usage.limits_awaited.saturating_sub(1);
                if main.usage.limits_awaited == 0 {
                    // What it read arrives with the configuration.
                    main.usage.limits_refreshing = false;
                    main.usage.resets.stirred();
                }
            });
        }
    }

    pub fn show_usage_days(&mut self, days: u16, now: Millis) {
        self.usage.days = days;
        self.usage.hovered = None;
        self.keep_usage_view();
        self.load_usage(now);
    }

    /// The window that ends now, read again. Without figures of it, what the server saved comes
    /// first.
    pub fn load_usage(&mut self, now: Millis) {
        self.begin_usage(now, false);
    }

    /// `anew`: nothing saved will do.
    fn begin_usage(&mut self, now: Millis, anew: bool) {
        self.usage.read_owed = None;
        self.usage.asked_at = now;
        self.usage.rates_pending = false;
        let window = Window::local(self.usage.days, now);
        self.usage.asked += 1;
        self.usage.loading = true;
        self.usage.problem = None;
        let held = { self.usage.shown.as_ref() }.is_some_and(|shown| shown.window == window);
        let step = if anew || held {
            Step::Read
        } else {
            Step::Saved
        };
        self.ask_usage(window, step);
    }

    fn ask_usage(&mut self, window: Window, step: Step) {
        let filter = self.server_config().settings().get("usageModelFilter");
        let mut payload = window.payload(filter);
        match step {
            Step::Saved => payload["provisional"] = true.into(),
            Step::Read => {}
            Step::Settle => payload["awaitRefresh"] = true.into(),
        }
        let call = Call::read(usage::SUMMARY, payload).within(SCAN);
        let asked = self.usage.asked;
        self.call(call, move |main, answer| {
            if main.usage.asked != asked {
                return;
            }
            let next = match (&answer, step) {
                // An older server reads at once, and that is the end of it.
                (Ok(summary), Step::Saved) if usage::refreshing(summary) => Some(Step::Read),
                (Ok(summary), Step::Read) if usage::refreshing(summary) => Some(Step::Settle),
                (Err(_), Step::Saved) => Some(Step::Read),
                _ => None,
            };
            match answer {
                Ok(summary) => {
                    let usage = usage::read(&summary, &main.usage.hidden);
                    // Nothing yet is not "no usage".
                    if next.is_none() || usage.sessions > 0.0 || usage.mismatch.is_some() {
                        main.usage.answers += 1;
                        main.usage.shown = Some(Shown {
                            window: window.clone(),
                            usage,
                            summary,
                            number: main.usage.answers,
                        });
                    }
                }
                Err(_) if next.is_some() => {}
                Err(refusal) => {
                    // Figures of the same period stay, marked as older with the reason.
                    let same = |shown: &Shown| shown.window.days == window.days;
                    if refusal.tag == NOT_ALLOWED || !main.usage.shown.as_ref().is_some_and(same) {
                        main.usage.shown = None;
                    }
                    main.usage.problem = Some(refusal.text);
                }
            }
            if let Some(step) = next {
                main.ask_usage(window, step);
                return;
            }
            main.usage.loading = false;
            main.check_session();
        });
    }

    /// The refresh button: new prices first, then the window anew.
    pub fn refresh_usage(&mut self, now: Millis) {
        if self.usage.loading {
            return;
        }
        self.usage.loading = true;
        self.usage.rates_pending = true;
        let call = Call::read(usage::RATES, json!({}));
        self.call(call, move |main, answer| {
            // A price list that cannot be read is no reason not to count.
            if let Err(refusal) = &answer {
                main.say_denied("Model prices were not refreshed", refusal);
            }
            main.usage.rates_round = main.usage.asked + 1;
            main.begin_usage(now, true);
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
        self.usage.unsaved.clear();
        self.usage.read_owed = None;
        self.usage.saving = answers.len();
        self.save_usage_access(answers, Saving::Question(now));
    }

    /// The switch "Usage access" on a login's card in the settings.
    pub fn set_usage_access(&mut self, instance: &str, driver: &str, allowed: bool) {
        // A login that has gone meanwhile is not written anew.
        if self.usage.saving > 0 || !usage::has_login(self.server_config().value(), instance) {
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
                if let Saving::Question(now) = of {
                    if self.usage.save_problem.is_none() {
                        self.load_usage(now);
                    } else {
                        self.usage.read_owed = Some(now);
                        self.usage_settings_arrived();
                    }
                }
                return;
            };
            let config = self.server_config().value();
            if matches!(of, Saving::Question(_)) && !usage::still_asked(config, &ask.instance) {
                self.usage.saving = self.usage.saving.saturating_sub(1);
                continue;
            }
            let payload = usage::answer(config, &ask, allowed);
            break (ask.instance, allowed, payload);
        };
        let (instance, allowed, payload) = payload;
        let call = Call::change(settings::UPDATE, payload);
        self.call(call, move |main, answer| {
            main.usage.saving = main.usage.saving.saturating_sub(1);
            let failed = match answer {
                Err(refusal) => Some(refusal.text),
                Ok(saved) => {
                    usage::access_dropped(&saved, &instance).then(|| UNSUPPORTED.to_owned())
                }
            };
            if let Some(why) = failed {
                let words = format!("Could not save usage access: {why}");
                match &of {
                    Saving::Question(_) => {
                        main.usage.save_problem.get_or_insert(words);
                        main.usage.unsaved.push((instance, allowed));
                    }
                    Saving::Card(of) => {
                        main.usage.card_problem = Some((of.clone(), allowed, words));
                    }
                }
            }
            main.save_usage_access(waiting, of);
        });
    }

    /// The settings were read anew: a save said to have failed may have taken after all, and a
    /// question that waits for no one any more gives way to the figures.
    pub(crate) fn usage_settings_arrived(&mut self) {
        self.usage.resets.stirred();
        self.prices_settings_arrived();
        let config = self.server_config().value();
        let took = (self.usage.card_problem.as_ref())
            .is_some_and(|(instance, allowed, _)| usage::access_is(config, instance, *allowed));
        let unsaved: Vec<(String, bool)> = { self.usage.unsaved.iter() }
            .filter(|(instance, allowed)| !usage::access_is(config, instance, *allowed))
            .cloned()
            .collect();
        if took {
            self.usage.card_problem = None;
        }
        self.usage.unsaved = unsaved;
        if self.usage.unsaved.is_empty() {
            self.usage.save_problem = None;
        }
        if let Some(now) = self.usage.read_owed
            && self.usage.saving == 0
            && self.usage_asks().is_empty()
        {
            self.usage.save_problem = None;
            self.load_usage(now);
        }
    }

    /// What was said on a card belongs to that visit of the settings.
    pub(crate) fn usage_settings_opened(&mut self) {
        self.usage.card_problem = None;
        self.usage.email_shown = None;
    }

    pub fn toggle_login_email(&mut self, instance: &str) {
        let shown = self.usage.email_shown(instance);
        self.usage.email_shown = (!shown).then(|| instance.to_owned());
    }
}
