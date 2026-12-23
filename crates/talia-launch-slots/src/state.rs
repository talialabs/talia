//! Accounts, who waits for a start on them and what holds them back
//! (`DelegateLaunches.ts:149-972`). Everything is a plain function of the time;
//! `service.rs` has the lock and the waiting.
//!
//! The order of upstream's `Map`s and `Set`s decides who is next, so they are
//! ordered here too.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;
use talia_contracts::{
    ServerProviderAuthStatus as AuthStatus,
    ServerProvidersItemUsageLimitsUnavailableReason as Reason,
};
use talia_kernel::{Credentials, QuotaBlock};
use talia_model::{ProviderInstanceId, RunAttemptId, ThreadId};
use tokio::sync::Notify;

use crate::pressure::{Event, OBSERVATION_MS, Pressure, spacing};
use crate::signal::{Cooldown, Signal, Timing};
use crate::usage::{
    Auth, Instance, OPENCODE, Report, Usage, Window, date, exhausted_window, is_set,
    window_limits_model,
};

/// An account without tasks and limits is forgotten after this.
const IDLE_MS: f64 = 5.0 * 60_000.0;

pub type JobId = u64;

/// A delegated task from when it asks until its start is over.
pub struct Job {
    checkout: Option<String>,
    instance: ProviderInstanceId,
    model: Option<String>,
    account: String,
    account_made: u64,
    attempt: RunAttemptId,
    parent: ThreadId,
    capacity: usize,
    arrival: u64,
    /// Parents take turns: the one that had the last goes behind the others.
    parent_turn: u64,
    /// Set once it was granted; it keeps its place if it has to wait again.
    grant_order: Option<u64>,
    ready: Arc<Notify>,
}

/// Who asks.
pub struct Ask {
    pub instance: ProviderInstanceId,
    pub model: Option<String>,
    pub parent: ThreadId,
    pub attempt: RunAttemptId,
    pub checkout: Option<String>,
    pub capacity: usize,
}

#[derive(Clone, Debug)]
enum Scope {
    Model(String),
    /// With its models, once a reading has shown them.
    Window {
        id: String,
        models: Option<Vec<String>>,
    },
}

impl Scope {
    fn window(window: &Window) -> Self {
        Self::Window {
            id: window.id.clone(),
            models: window.models.clone(),
        }
    }
}

/// A limit that was reached, until its reset or until a later reading shows
/// room.
#[derive(Clone, Debug)]
struct Hold {
    /// `None`: the whole account.
    scope: Option<Scope>,
    probe_until: Option<f64>,
    /// From before the start of the server: the account may have changed.
    candidate_until: Option<f64>,
    auth: Option<Auth>,
    at: f64,
    /// 0 when it is not known.
    reset: f64,
}

/// What a reading says about a hold.
enum Verdict {
    Unchanged,
    Over,
    Holds(Box<Hold>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// It may start, but did not yet: it can still wait for its folder.
    Granted,
    Starting,
    /// Of a login that is gone.
    Stale,
}

#[derive(Clone, Debug)]
struct Launch {
    launched_at: f64,
    accepted_at: Option<f64>,
    phase: Phase,
    checkout: Option<String>,
}

struct Account {
    /// Tells it from an account that had its key before and was dropped.
    made: u64,
    login: Option<(Auth, f64)>,
    quota: Option<Hold>,
    pressure: Pressure,
    model_resets: IndexMap<String, Hold>,
    pending: Vec<JobId>,
    launches: IndexMap<RunAttemptId, Launch>,
}

impl Default for Account {
    fn default() -> Self {
        Self {
            made: 0,
            login: None,
            quota: None,
            pressure: Pressure::Healthy,
            model_resets: IndexMap::new(),
            pending: Vec::new(),
            launches: IndexMap::new(),
        }
    }
}

/// The instances with their accounts, and the readings of each account.
struct Readings {
    accounts: IndexMap<ProviderInstanceId, String>,
    latest: IndexMap<String, Vec<Report>>,
}

/// The models of OpenCode Go, whose key has limits of its own.
const GO: &str = "opencode-go/";

/// `launchKey`: OpenCode takes a model from the provider in its name, and each
/// has credentials of its own.
fn launch_key(binding: &str, model: Option<&str>) -> String {
    let provider = model.and_then(|model| model.split_once('/'));
    match provider {
        Some((provider, _)) if binding.starts_with("opencode:") && provider != OPENCODE => {
            format!("{binding}\0{provider}")
        }
        _ => binding.to_owned(),
    }
}

/// `openCodePools`: the accounts a budget is for.
fn open_code_pools(instance: &ProviderInstanceId, window: &Window) -> Vec<String> {
    let binding = open_code_key(instance);
    let of = |model: &str| launch_key(&binding, Some(model));
    let mut pools: Vec<String> = match (&window.models, &window.providers) {
        (Some(models), _) => models.iter().map(|model| of(model)).collect(),
        (None, Some(providers)) => providers.iter().map(|id| of(&format!("{id}/"))).collect(),
        (None, None) => vec![of(GO)],
    };
    let mut seen = HashSet::new();
    pools.retain(|pool| seen.insert(pool.clone()));
    pools
}

fn open_code_key(instance: &ProviderInstanceId) -> String {
    format!("opencode:\0{instance}")
}

/// `quotaDeadline`
fn quota_deadline(hold: Option<&Hold>) -> f64 {
    hold.map_or(0.0, |hold| hold.probe_until.unwrap_or(0.0).max(hold.reset))
}

/// `reconcileQuota`: what readings say about a hold. A turn's own words can
/// make it longer, only a whole reading ends it.
fn reconcile(hold: &Hold, reports: &[Report], now: f64) -> Verdict {
    let mut next = Some(hold.clone());
    let mut changed = false;
    let mut confirmed_at = hold.at;
    for report in reports {
        if let Some(auth) = &hold.auth
            && report.time() > hold.at
            && auth.is_replaced_by(&report.auth)
        {
            return Verdict::Over;
        }
        let Some(usage) = &report.usage else {
            continue;
        };
        let checked_at = date(Some(&usage.checked_at));
        if checked_at <= hold.at {
            continue;
        }
        // A subscription check says nothing of a limit stored for an API key.
        if hold.candidate_until.is_some()
            && report.auth.kind.as_deref() == Some("apiKey")
            && report.auth.is_authenticated()
            && usage.unavailable == Some(Reason::Unsupported)
        {
            return Verdict::Over;
        }
        // A workspace lists its plan and all budgets, so what is not there is
        // no limit. Elsewhere it has to be seen refilled.
        let workspace = !matches!(hold.scope, Some(Scope::Model(_)))
            && report.driver == OPENCODE
            && usage
                .credential
                .as_ref()
                .is_some_and(|credential| credential.starts_with("workspace:"));
        if !workspace && usage.windows.is_empty() {
            continue;
        }
        let confirmed = !report.partial
            && match usage.unavailable {
                None => true,
                Some(reason) => workspace && reason == Reason::Unsupported,
            };
        let mut windows = usage.windows.iter();
        let window = match &hold.scope {
            None => exhausted_window(report, now),
            Some(Scope::Model(model)) => windows.find(|window| {
                !window_limits_model(&window.id, None)
                    && window_limits_model(&window.id, Some(model))
            }),
            Some(Scope::Window { id, .. }) => windows.find(|window| window.id == *id),
        };
        if hold.scope.is_some() && window.is_none() && !workspace {
            continue;
        }
        if confirmed {
            confirmed_at = checked_at;
        }
        let exhausted = window.filter(|window| {
            let reset = window.reset();
            !(window.used_percent < 100.0 || reset <= now)
        });
        let Some(window) = exhausted else {
            if confirmed {
                next = None;
                changed = true;
            }
            continue;
        };
        let reset = window.reset();
        let known = next.as_ref().map_or(0.0, |hold| hold.reset);
        if !reset.is_finite() || (!confirmed && reset <= known) {
            continue;
        }
        changed = true;
        next = Some(Hold {
            scope: hold.scope.as_ref().map(|scope| match scope {
                Scope::Model(model) => Scope::Model(model.clone()),
                Scope::Window { .. } => Scope::window(window),
            }),
            probe_until: None,
            candidate_until: None,
            auth: Some(report.auth.clone()),
            at: confirmed_at,
            reset,
        });
    }
    match next {
        _ if !changed => Verdict::Unchanged,
        Some(hold) => Verdict::Holds(Box::new(hold)),
        None => Verdict::Over,
    }
}

/// What a start may learn of the login before the next reading is published
/// (`provider` of `accountKey`). An instance that shares its limits with no
/// other has to wait for the reading.
fn shown_login(instance: Option<&Instance>) -> Option<&Report> {
    instance
        .filter(|instance| instance.driver != OPENCODE && instance.credentials.is_some())
        .map(|instance| &instance.shown)
}

impl Account {
    /// `updateLogin`
    fn update_login(&mut self, report: &Report) {
        if !report.auth.is_authenticated() {
            return;
        }
        let at = report.time();
        let previous = self.login.take();
        if let Some((_, before)) = &previous
            && at <= *before
        {
            self.login = previous;
            return;
        }
        let previous = previous.map(|(auth, _)| auth);
        let switched = previous
            .as_ref()
            .is_some_and(|previous| previous.is_replaced_by(&report.auth));
        if !switched {
            self.login = Some((report.auth.clone().over(previous), at));
            return;
        }
        // What the previous login accepted says nothing about this one. A start
        // that was not accepted still holds a worker.
        self.launches
            .retain(|_, launch| launch.accepted_at.is_none());
        for launch in self.launches.values_mut() {
            launch.phase = Phase::Stale;
        }
        // One from before the start of the server waits for its reading.
        if self
            .quota
            .as_ref()
            .is_some_and(|quota| quota.candidate_until.is_none())
        {
            self.quota = None;
        }
        self.model_resets.clear();
        if !matches!(self.pressure, Pressure::Limited(limited) if limited.is_probe) {
            self.pressure = Pressure::Healthy;
        }
        self.login = Some((report.auth.clone(), at));
    }

    /// `recentLaunches`
    fn recent(&self) -> usize {
        let launches = self.launches.values();
        launches
            .filter(|launch| launch.phase == Phase::Starting)
            .count()
    }

    /// `limit`
    fn refuse(&mut self, now: f64, until: f64) {
        let recent = self.recent();
        self.pressure = self.pressure.after(now, Event::Refused { until, recent });
    }

    /// `modelBlocked`
    fn blocks_model(&self, model: Option<&str>) -> bool {
        let Some(model) = model.filter(|model| !model.is_empty()) else {
            return false;
        };
        self.model_resets.contains_key(model)
            || self.model_resets.values().any(|hold| match &hold.scope {
                Some(Scope::Window { id, models }) => match models {
                    Some(models) => models.iter().any(|one| one == model),
                    None => window_limits_model(id, Some(model)),
                },
                _ => false,
            })
    }
}

/// Everything the launches of this server know.
#[derive(Default)]
pub struct State {
    accounts: IndexMap<String, Account>,
    jobs: HashMap<JobId, Job>,
    /// Which account an instance had last, and with which credentials.
    known: HashMap<ProviderInstanceId, (Credentials, String)>,
    sequence: u64,
    accounts_made: u64,
}

impl State {
    fn next(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    fn account(&mut self, key: &str) -> &mut Account {
        if !self.accounts.contains_key(key) {
            self.accounts_made += 1;
            let account = Account {
                made: self.accounts_made,
                ..Account::default()
            };
            self.accounts.insert(key.to_owned(), account);
        }
        &mut self.accounts[key]
    }

    /// `accountKey`: whose limits an instance uses.
    fn account_key(&mut self, id: &ProviderInstanceId, instances: &[Instance]) -> String {
        let individual = format!("instance:\0{id}");
        let Some(instance) = instances.iter().find(|instance| instance.id == *id) else {
            return individual;
        };
        if instance.driver == OPENCODE {
            return open_code_key(id);
        }
        let Some(credentials) = &instance.credentials else {
            return individual;
        };
        let owner = if credentials.kept_here {
            "t3"
        } else {
            "provider"
        };
        let shared = format!(
            "binding:\0{}\0{owner}\0{}",
            instance.driver, credentials.key
        );
        if credentials.kept_here {
            return shared;
        }
        let known = self.known.get(id);
        let known = known.filter(|(of, _)| of == credentials);
        let known = known.map(|(_, key)| key.clone());
        let auth = &instance.shown.auth;
        let is_unknown = auth.status == AuthStatus::Unknown;
        // A check that failed does not say what kind of login it is. It is the
        // one it was.
        if is_unknown
            && auth.kind.is_none()
            && auth.endpoint.is_none()
            && let Some(known) = known
        {
            return known;
        }
        let own_key = ["apiKey", "customEndpoint", "bedrock", "vertex"];
        let is_shared = auth.endpoint.is_none()
            && !auth
                .kind
                .as_ref()
                .is_some_and(|kind| own_key.contains(&kind.as_str()))
            && (is_unknown
                || auth.email.is_some()
                || auth.workspace.is_some()
                || auth.profile.is_some());
        let key = if is_shared { shared } else { individual };
        let previous = known.filter(|known| *known != key);
        let previous = previous.and_then(|known| self.accounts.get(&known));
        if let Some(previous) = previous.filter(|previous| previous.login.is_none()) {
            // It only now turned out what kind of login this is.
            let (quota, pressure) = (previous.quota.clone(), previous.pressure);
            let account = self.account(&key);
            if let Some(quota) = quota
                && account
                    .quota
                    .as_ref()
                    .is_none_or(|own| quota.reset > own.reset)
            {
                account.quota = Some(quota);
            }
            let takes = match (account.pressure, pressure) {
                (Pressure::Healthy, _) => true,
                (Pressure::Limited(own), Pressure::Limited(other)) => {
                    !other.is_probe && other.blocked_until > own.blocked_until
                }
                (Pressure::Limited(_), Pressure::Healthy) => false,
            };
            if takes {
                account.pressure = pressure;
            }
        }
        let known = (credentials.clone(), key.clone());
        self.known.insert(id.clone(), known);
        key
    }

    fn wait_on(&mut self, key: &str, id: JobId) {
        let account = self.account(key);
        account.pending.push(id);
        let made = account.made;
        if let Some(job) = self.jobs.get_mut(&id) {
            key.clone_into(&mut job.account);
            job.account_made = made;
        }
    }

    /// `movePending`: tasks wait on the account their instance has now.
    fn move_pending(&mut self, binding: impl Fn(&ProviderInstanceId) -> Option<String>) {
        let mut at = 0;
        while let Some((key, account)) = self.accounts.get_index(at) {
            let (key, waiting) = (key.clone(), account.pending.clone());
            for id in waiting {
                let Some(job) = self.jobs.get(&id) else {
                    continue;
                };
                let Some(binding) = binding(&job.instance) else {
                    continue;
                };
                let next = launch_key(&binding, job.model.as_deref());
                if next == key {
                    continue;
                }
                self.accounts[&key].pending.retain(|other| *other != id);
                self.wait_on(&next, id);
            }
            at += 1;
        }
    }

    /// `accountSnapshots`
    fn readings(&mut self, instances: &[Instance]) -> Readings {
        let mut accounts = IndexMap::new();
        for instance in instances {
            let key = self.account_key(&instance.id, instances);
            accounts.insert(instance.id.clone(), key);
        }
        let mut latest: IndexMap<String, Vec<Report>> = IndexMap::new();
        for report in instances.iter().flat_map(|instance| &instance.reports) {
            let key = &accounts[&report.instance];
            match &report.usage {
                Some(usage) if report.driver == OPENCODE => {
                    let go = launch_key(key, Some(GO));
                    for (pool, windows) in self.budgets(key, &report.instance, usage) {
                        let source = report.workspace.as_ref().filter(|_| pool != go);
                        let usage = Usage {
                            windows,
                            ..source.unwrap_or(usage).clone()
                        };
                        let report = Report {
                            usage: Some(usage),
                            ..report.clone()
                        };
                        latest.insert(pool, vec![report]);
                    }
                }
                _ => latest.entry(key.clone()).or_default().push(report.clone()),
            }
        }
        for reports in latest.values_mut().filter(|reports| reports.len() > 1) {
            let login = {
                let mut signed_in: Vec<&Report> = reports
                    .iter()
                    .filter(|report| report.auth.is_authenticated())
                    .collect();
                signed_in.sort_by(|a, b| b.time().total_cmp(&a.time()));
                signed_in.first().map(|report| report.auth.clone())
            };
            if let Some(login) = login {
                reports.retain(|report| !report.auth.is_replaced_by(&login));
            }
            let at = |report: &Report| {
                let usage = report.usage.as_ref();
                usage.map(|usage| usage.checked_at.clone())
            };
            reports.sort_by_key(|report| at(report).unwrap_or_default());
            // From the last whole reading on: what turns said later can only
            // add to it.
            let whole = reports.iter().rposition(|report| {
                !report.partial
                    && report.usage.as_ref().is_some_and(|usage| {
                        !usage.windows.is_empty() && usage.unavailable.is_none()
                    })
            });
            reports.drain(..whole.unwrap_or(0));
        }
        Readings { accounts, latest }
    }

    /// The budgets of an OpenCode workspace by the account each is for. One can
    /// be for several providers, or for some models of each.
    fn budgets(
        &mut self,
        key: &str,
        instance: &ProviderInstanceId,
        usage: &Usage,
    ) -> IndexMap<String, Vec<Window>> {
        let mut pools: IndexMap<String, Vec<Window>> = IndexMap::new();
        pools.insert(launch_key(key, Some(GO)), Vec::new());
        let mut held: HashMap<String, Hold> = HashMap::new();
        let beneath = format!("{key}\0");
        // Another workspace may not have a budget for a provider at all.
        for (pool, account) in &self.accounts {
            if account.model_resets.is_empty() || (pool != key && !pool.starts_with(&beneath)) {
                continue;
            }
            for (id, hold) in &account.model_resets {
                held.insert(id.clone(), hold.clone());
            }
            // When the providers could not be listed, a budget for everything
            // names none.
            let windows = usage.windows.iter().filter(|window| {
                window.providers.as_ref().is_some_and(Vec::is_empty)
                    && account.model_resets.contains_key(&window.id)
            });
            pools.insert(pool.clone(), windows.cloned().collect());
        }
        for window in &usage.windows {
            for pool in open_code_pools(instance, window) {
                // A budget can be for other models from one reading to the next.
                if let Some(previous) = held.get(&window.id)
                    && window.used_percent >= 100.0
                    && self
                        .accounts
                        .get(&pool)
                        .is_none_or(|account| !account.model_resets.contains_key(&window.id))
                {
                    let resets = &mut self.account(&pool).model_resets;
                    resets.insert(window.id.clone(), previous.clone());
                }
                pools.entry(pool).or_default().push(window.clone());
            }
        }
        pools
    }

    /// `reconcileModels`
    fn reconcile_models(&mut self, key: &str, reports: &[Report], now: f64, since: f64) {
        let mut since = since;
        let account = self.account(key);
        let held: Vec<String> = account.model_resets.keys().cloned().collect();
        for id in held {
            let hold = &account.model_resets[&id];
            since = since.min(hold.at);
            match reconcile(hold, reports, now) {
                Verdict::Unchanged => {}
                Verdict::Holds(next) => {
                    account.model_resets.insert(id, *next);
                }
                Verdict::Over => {
                    account.model_resets.shift_remove(&id);
                    if !account.pending.is_empty() {
                        account.refuse(now, now);
                    }
                }
            }
        }
        // At the start of the server the failed instance is known but not for
        // which model: the account's own windows say it.
        for report in reports {
            let Some(usage) = &report.usage else { continue };
            for window in &usage.windows {
                let resets = &self.account(key).model_resets;
                if window.used_percent < 100.0 || resets.contains_key(&window.id) {
                    continue;
                }
                let is_budget = report.driver == OPENCODE
                    && (window.models.is_some() || window.providers.is_some());
                if !is_budget && window_limits_model(&window.id, None) {
                    continue;
                }
                // Claude can show a used-up window before the failure names the
                // model.
                if date(Some(&usage.checked_at)) <= since {
                    if is_budget {
                        continue;
                    }
                    let reset = window.reset();
                    let hold = resets.values().find(|hold| match &hold.scope {
                        Some(Scope::Model(model)) => {
                            hold.reset == reset && window_limits_model(&window.id, Some(model))
                        }
                        _ => false,
                    });
                    if let Some(hold) = hold {
                        let hold = Hold {
                            scope: Some(Scope::window(window)),
                            ..hold.clone()
                        };
                        let resets = &mut self.account(key).model_resets;
                        resets.insert(window.id.clone(), hold);
                    }
                    continue;
                }
                let asked = Hold {
                    scope: Some(Scope::window(window)),
                    probe_until: None,
                    candidate_until: None,
                    auth: None,
                    at: since,
                    reset: 0.0,
                };
                let Verdict::Holds(next) = reconcile(&asked, reports, now) else {
                    continue;
                };
                if !is_set(next.reset) {
                    continue;
                }
                let pools = if is_budget {
                    open_code_pools(&report.instance, window)
                } else {
                    vec![key.to_owned()]
                };
                for pool in pools {
                    let resets = &mut self.account(&pool).model_resets;
                    resets.insert(window.id.clone(), (*next).clone());
                }
            }
        }
    }

    /// The list of instances changed: a reading, another login, a reset that
    /// was bought. True when the dispatcher has to look again.
    pub fn instances_changed(&mut self, instances: &[Instance], now: f64) -> bool {
        if self.accounts.is_empty() {
            return false;
        }
        let Readings { accounts, latest } = self.readings(instances);
        self.move_pending(|id| accounts.get(id).cloned());
        for (key, reports) in latest {
            let Some(account) = self.accounts.get_mut(&key) else {
                continue;
            };
            for report in &reports {
                account.update_login(report);
            }
            let hold = account.quota.clone();
            let since = hold.as_ref().map_or(f64::INFINITY, |hold| hold.at);
            self.reconcile_models(&key, &reports, now, since);
            let Some(hold) = hold else { continue };
            let account = self.account(&key);
            match reconcile(&hold, &reports, now) {
                Verdict::Unchanged => {}
                Verdict::Holds(quota) => {
                    let is_refused =
                        matches!(account.pressure, Pressure::Limited(state) if !state.is_probe);
                    if is_set(quota.reset) && !is_refused {
                        account.refuse(now, now);
                    }
                    account.quota = Some(*quota);
                }
                Verdict::Over => {
                    account.quota = None;
                    account.pressure = account.pressure.after(now, Event::QuotaOpened);
                }
            }
        }
        true
    }

    /// `nextJob`: one that has to wait again, else the oldest of the parent
    /// whose turn it is.
    fn next_job(&self, account: &Account, busy: &HashSet<String>) -> Option<JobId> {
        let mut heads: IndexMap<&ThreadId, (JobId, &Job)> = IndexMap::new();
        let mut again: Option<(JobId, u64)> = None;
        for id in &account.pending {
            let Some(job) = self.jobs.get(id) else {
                continue;
            };
            if job.checkout.as_ref().is_some_and(|one| busy.contains(one))
                || account.blocks_model(job.model.as_deref())
            {
                continue;
            }
            if let Some(order) = job.grant_order {
                if again.is_none_or(|(_, first)| order < first) {
                    again = Some((*id, order));
                }
                continue;
            }
            let first = heads.get(&job.parent);
            if first.is_none_or(|(_, first)| job.arrival < first.arrival) {
                heads.insert(&job.parent, (*id, job));
            }
        }
        if let Some((id, _)) = again {
            return Some(id);
        }
        // The first of the smallest, as upstream's loop finds it.
        let heads = heads.values();
        let next = heads.min_by_key(|(_, job)| job.parent_turn);
        next.map(|(id, _)| *id)
    }

    /// One look of the dispatcher: grants what may start now and says when to
    /// look again at the latest (infinite: when something changes).
    pub fn dispatch(&mut self, now: f64) -> f64 {
        let mut deadline = f64::INFINITY;
        // A slow start gives up its place among all after a while, but not
        // among those of its account until it is accepted.
        let mut occupied = 0;
        let mut starting: HashMap<String, usize> = HashMap::new();
        let mut busy: HashSet<String> = HashSet::new();
        for (key, account) in &mut self.accounts {
            let mut observed = Vec::new();
            account.launches.retain(|_, launch| {
                busy.extend(launch.checkout.clone());
                let until = launch.accepted_at.unwrap_or(launch.launched_at) + OBSERVATION_MS;
                if until > now {
                    deadline = deadline.min(until);
                }
                if launch.accepted_at.is_some() {
                    if until <= now {
                        observed.push(launch.launched_at);
                    }
                    return until > now;
                }
                if until > now {
                    occupied += 1;
                } else if launch.phase == Phase::Granted {
                    return true;
                }
                if launch.phase != Phase::Stale {
                    *starting.entry(key.clone()).or_default() += 1;
                }
                true
            });
            for launched_at in observed {
                let success = Event::Success { launched_at };
                account.pressure = account.pressure.after(now, success);
            }
        }
        // An account that got a start goes to the end, where this loop meets it
        // again: the accounts take turns until none can start another.
        let mut at = 0;
        while let Some((key, account)) = self.accounts.get_index_mut(at) {
            let key = key.clone();
            let resets: Vec<(String, f64)> = account
                .model_resets
                .iter()
                .map(|(id, hold)| (id.clone(), hold.reset))
                .collect();
            for (id, reset) in resets {
                if reset > now {
                    deadline = deadline.min(reset);
                } else {
                    account.model_resets.shift_remove(&id);
                    account.refuse(now, now);
                }
            }
            let blocked_until = quota_deadline(account.quota.as_ref());
            if blocked_until > now {
                deadline = deadline.min(blocked_until);
                at += 1;
                continue;
            }
            if account
                .quota
                .as_ref()
                .is_some_and(|hold| is_set(hold.reset))
            {
                account.quota = None;
                account.pressure = account.pressure.after(now, Event::QuotaOpened);
            }
            if account.pending.is_empty() {
                if account.recent() == 0 && account.model_resets.is_empty() {
                    let idle_at = match account.pressure {
                        Pressure::Healthy => now,
                        Pressure::Limited(state) => state.blocked_until + IDLE_MS,
                    };
                    if idle_at > now {
                        deadline = deadline.min(idle_at);
                    } else {
                        account.pressure = Pressure::Healthy;
                        let candidate =
                            account.quota.as_ref().and_then(|hold| hold.candidate_until);
                        if let Some(until) = candidate.filter(|until| *until > now) {
                            deadline = deadline.min(until);
                        } else if account.launches.is_empty() {
                            self.accounts.shift_remove(&key);
                            continue;
                        }
                    }
                }
                at += 1;
                continue;
            }
            if let Pressure::Limited(state) = account.pressure {
                if account.recent() >= state.limit {
                    at += 1;
                    continue;
                }
                // Grants are spaced too, or one opening would send a whole
                // batch after its folders.
                let mut next_at = state.next_at;
                for launch in account.launches.values() {
                    if launch.phase == Phase::Granted {
                        next_at = next_at.max(launch.launched_at + spacing(state.limit));
                    }
                }
                if next_at > now {
                    deadline = deadline.min(next_at);
                    at += 1;
                    continue;
                }
            }
            let next = self.next_job(&self.accounts[&key], &busy);
            let local = starting.get(&key).copied().unwrap_or(0);
            let free = |id: &JobId| {
                let capacity = self.jobs[id].capacity;
                occupied < capacity && local < capacity
            };
            let Some(id) = next.filter(free) else {
                at += 1;
                continue;
            };
            self.grant(&key, id, now);
            occupied += 1;
            starting.insert(key, local + 1);
            busy.extend(self.jobs[&id].checkout.clone());
            deadline = deadline.min(now + OBSERVATION_MS);
        }
        deadline
    }

    fn grant(&mut self, key: &str, id: JobId, now: f64) {
        let order = self.sequence + 1;
        let Some(mut account) = self.accounts.shift_remove(key) else {
            return;
        };
        account.pending.retain(|other| *other != id);
        let Some(job) = self.jobs.get_mut(&id) else {
            self.accounts.insert(key.to_owned(), account);
            return;
        };
        let launch = Launch {
            launched_at: now,
            accepted_at: None,
            phase: Phase::Granted,
            checkout: job.checkout.clone(),
        };
        account.launches.insert(job.attempt.clone(), launch);
        job.ready.notify_one();
        if job.grant_order.is_none() {
            job.grant_order = Some(order);
            self.sequence = order;
            let parent = job.parent.clone();
            for other in &account.pending {
                if let Some(other) = self.jobs.get_mut(other)
                    && other.parent == parent
                {
                    other.parent_turn = order;
                }
            }
        }
        self.accounts.insert(key.to_owned(), account);
    }

    /// `quotaBlocks`
    pub fn quota_blocks(&mut self, instances: &[Instance], now: f64) -> Vec<QuotaBlock> {
        let mut blocked = Vec::new();
        for instance in instances {
            let key = self.account_key(&instance.id, instances);
            if instance.driver != OPENCODE {
                let Some(account) = self.accounts.get(&key) else {
                    continue;
                };
                if quota_deadline(account.quota.as_ref()) > now {
                    blocked.push((instance.id.clone(), None));
                    continue;
                }
                if account.model_resets.is_empty() {
                    continue;
                }
            }
            // A run keeps the name its parent typed, which can be an alias.
            for model in &instance.models {
                let pool = self.accounts.get(&launch_key(&key, Some(model)));
                if pool.is_some_and(|pool| {
                    quota_deadline(pool.quota.as_ref()) > now || pool.blocks_model(Some(model))
                }) {
                    blocked.push((instance.id.clone(), Some(model.clone())));
                }
            }
        }
        blocked
    }

    /// The first half of `acquire`: the task waits from here on.
    pub fn enqueue(&mut self, ask: Ask, instances: &[Instance]) -> (JobId, Arc<Notify>) {
        let binding = self.account_key(&ask.instance, instances);
        self.move_pending(|id| (*id == ask.instance).then(|| binding.clone()));
        let key = launch_key(&binding, ask.model.as_deref());
        let instance = instances.iter().find(|one| one.id == ask.instance);
        let account = self.account(&key);
        if let Some(shown) = shown_login(instance) {
            account.update_login(shown);
        }
        let arrival = self.next();
        let ready = Arc::new(Notify::new());
        let job = Job {
            checkout: ask.checkout,
            instance: ask.instance,
            model: ask.model,
            account: key.clone(),
            account_made: 0,
            attempt: ask.attempt,
            parent: ask.parent,
            capacity: ask.capacity,
            arrival,
            parent_turn: arrival,
            grant_order: None,
            ready: Arc::clone(&ready),
        };
        self.jobs.insert(arrival, job);
        self.wait_on(&key, arrival);
        (arrival, ready)
    }

    /// The task's start is over, or nobody waits for it any more.
    pub fn leave(&mut self, id: JobId) {
        let Some(job) = self.jobs.remove(&id) else {
            return;
        };
        let Some(account) = self.accounts.get_mut(&job.account) else {
            return;
        };
        if account.pending.contains(&id) {
            account.pending.retain(|other| *other != id);
        } else if account
            .launches
            .get(&job.attempt)
            .is_some_and(|launch| launch.accepted_at.is_none())
        {
            account.launches.shift_remove(&job.attempt);
        }
    }

    /// The first half of `retry`: back into the queue, without a gap that a
    /// younger task could use.
    pub fn enqueue_again(&mut self, id: JobId, instances: &[Instance]) -> Option<Arc<Notify>> {
        let job = self.jobs.get(&id)?;
        let (instance, attempt) = (job.instance.clone(), job.attempt.clone());
        let (before, model) = (job.account.clone(), job.model.clone());
        let binding = self.account_key(&instance, instances);
        if let Some(account) = self.accounts.get_mut(&before) {
            account.launches.shift_remove(&attempt);
        }
        self.move_pending(|id| (*id == instance).then(|| binding.clone()));
        let key = launch_key(&binding, model.as_deref());
        let ready = Arc::new(Notify::new());
        let job = self.jobs.get_mut(&id)?;
        job.ready = Arc::clone(&ready);
        self.wait_on(&key, id);
        Some(ready)
    }

    /// `valid`: whether a granted task may start now, which it then does.
    /// The second is whether the dispatcher has to look again.
    pub fn begin(&mut self, id: JobId, instances: &[Instance], now: f64) -> (bool, bool) {
        const NO: (bool, bool) = (false, false);
        let Some(job) = self.jobs.get(&id) else {
            return NO;
        };
        let (instance, attempt) = (job.instance.clone(), job.attempt.clone());
        let (key, capacity, model) = (job.account.clone(), job.capacity, job.model.clone());
        let made = job.account_made;
        let binding = self.account_key(&instance, instances);
        if launch_key(&binding, model.as_deref()) != key {
            return NO;
        }
        let account = self.accounts.get_mut(&key);
        let Some(account) = account.filter(|account| account.made == made) else {
            return NO;
        };
        if let Some(shown) = shown_login(instances.iter().find(|one| one.id == instance)) {
            account.update_login(shown);
        }
        let quota = account.quota.as_ref();
        if quota.is_some_and(|hold| is_set(hold.reset)) || account.blocks_model(model.as_deref()) {
            return NO;
        }
        match account.launches.get(&attempt).map(|launch| launch.phase) {
            None | Some(Phase::Stale) => return NO,
            Some(Phase::Starting) => return (true, false),
            Some(Phase::Granted) => {}
        }
        if let Pressure::Limited(state) = account.pressure
            && (state.next_at > now || account.recent() >= state.limit)
        {
            return NO;
        }
        // Waiting for a folder can take longer than the place is kept. Those
        // whose folder comes free are counted in that order, not as granted.
        let (mut occupied, mut local) = (0, 0);
        for (owner, account) in &self.accounts {
            for launch in account.launches.values() {
                if launch.accepted_at.is_some() || launch.phase == Phase::Granted {
                    continue;
                }
                if launch.launched_at + OBSERVATION_MS > now {
                    occupied += 1;
                }
                if *owner == key && launch.phase == Phase::Starting {
                    local += 1;
                }
            }
        }
        if occupied >= capacity || local >= capacity {
            return NO;
        }
        let account = &mut self.accounts[&key];
        account.pressure = account.pressure.after(now, Event::Launch);
        if let Some(launch) = account.launches.get_mut(&attempt) {
            launch.launched_at = now;
            launch.phase = Phase::Starting;
            launch.checkout = None;
        }
        (true, true)
    }

    /// True when the dispatcher has to look again; so for all that follow.
    pub fn accepted(&mut self, attempt: &RunAttemptId, now: f64) -> bool {
        for account in self.accounts.values_mut() {
            let Some(launch) = account.launches.get_mut(attempt) else {
                continue;
            };
            if launch.accepted_at.is_some() {
                continue;
            }
            if launch.phase == Phase::Stale {
                account.launches.shift_remove(attempt);
            } else {
                launch.accepted_at = Some(now);
            }
            return true;
        }
        false
    }

    pub fn finish(&mut self, attempt: &RunAttemptId, succeeded: bool, now: f64) -> bool {
        for account in self.accounts.values_mut() {
            let Some(launch) = account.launches.shift_remove(attempt) else {
                continue;
            };
            if succeeded && launch.phase != Phase::Stale {
                let launched_at = launch.launched_at;
                let success = Event::Success { launched_at };
                account.pressure = account.pressure.after(now, success);
            }
            return true;
        }
        false
    }

    /// `observe`
    pub fn observe(&mut self, signal: &Signal<'_>, instances: &[Instance], now: f64) -> bool {
        let Some(Timing { at, until, reset }) = signal.timing else {
            return false;
        };
        let cooldown = signal.cooldown.as_ref();
        let reset = match cooldown {
            Some(cooldown) => cooldown.account_reset.unwrap_or(0.0),
            None => reset,
        };
        let instance = instances.iter().find(|one| one.id == *signal.instance);
        if signal.is_restored
            && !signal.has_reset
            && instance.is_none_or(|instance| instance.driver != "claudeAgent")
        {
            return false;
        }
        // Claude can report an account's limit beside a model's without a time.
        let is_quota = signal.is_restored
            || reset > now
            || cooldown.is_some_and(|cooldown| cooldown.is_account_limited)
            || (cooldown.is_none() && signal.is_usage_limit);
        let Readings { accounts, latest } = self.readings(instances);
        let binding = match accounts.get(signal.instance) {
            Some(key) => key.clone(),
            None => self.account_key(signal.instance, instances),
        };
        let key = launch_key(&binding, signal.model);
        let current = latest.get(&key);
        let account = self.account(&key);
        for report in current.into_iter().flatten() {
            account.update_login(report);
        }
        let shown = instance.map(|instance| &instance.shown.auth);
        let login = account.login.as_ref().map(|(auth, _)| auth);
        let auth = login.or(shown).cloned();
        let retry_login = auth.as_ref().filter(|_| signal.is_running);
        let retry_login =
            retry_login.and_then(|auth| Some((auth.email.as_deref()?, auth.workspace.as_deref()?)));
        let is_current = signal.session.and_then(|ask| ask(retry_login));
        if is_current == Some(false) {
            return true;
        }
        // A session can know of a new login before its instance was checked.
        if !signal.is_restored
            && !(is_current == Some(true) && retry_login.is_some())
            && let (Some(shown), Some(auth)) = (shown, &auth)
            && shown.is_replaced_by(auth)
        {
            return true;
        }
        if !is_quota && cooldown.is_none() {
            account.refuse(now, until);
            return true;
        }
        // A stored failure names an instance, not the login it has now: only
        // the account's own windows can say until when.
        let is_awaiting =
            signal.is_restored && instance.is_some_and(|instance| instance.awaiting_first_check);
        let known_reset = Some(reset).filter(|reset| is_set(*reset));
        let hold = Hold {
            scope: None,
            candidate_until: signal.is_restored.then_some(reset),
            probe_until: is_awaiting.then(|| {
                known_reset
                    .unwrap_or(f64::INFINITY)
                    .min(now + OBSERVATION_MS)
            }),
            auth: auth.clone().filter(|_| !signal.is_restored),
            at,
            reset: if signal.is_restored { 0.0 } else { reset },
        };
        if let Some(Cooldown {
            model,
            window,
            reset: Some(end),
            ..
        }) = cooldown
        {
            let id = window.as_ref().unwrap_or(model);
            let before = account.model_resets.get(id).map_or(0.0, |hold| hold.reset);
            if *end > now.max(before) {
                let scope = match window {
                    Some(id) => Scope::Window {
                        id: id.clone(),
                        models: None,
                    },
                    None => Scope::Model(model.clone()),
                };
                let hold = Hold {
                    scope: Some(scope),
                    probe_until: None,
                    candidate_until: None,
                    auth,
                    at,
                    reset: *end,
                };
                account.model_resets.insert(id.clone(), hold);
            }
        }
        if let Some(current) = current {
            self.reconcile_models(&key, current, now, at);
        }
        if !is_quota {
            return true;
        }
        let quota = match current.map(|current| reconcile(&hold, current, now)) {
            None | Some(Verdict::Unchanged) => Some(hold),
            Some(Verdict::Holds(hold)) => Some(*hold),
            Some(Verdict::Over) => None,
        };
        let has_reset = quota.as_ref().is_some_and(|quota| is_set(quota.reset));
        let is_held = quota.is_some();
        let account = self.account(&key);
        if let Some(quota) = quota {
            account.quota = Some(match account.quota.take() {
                None => quota,
                Some(previous) if quota.reset > previous.reset => quota,
                Some(previous) if !is_set(previous.reset) && !is_set(quota.reset) => {
                    let probe_until = previous
                        .probe_until
                        .unwrap_or(0.0)
                        .max(quota.probe_until.unwrap_or(0.0));
                    let candidate = previous.candidate_until.filter(|_| signal.is_restored);
                    let candidate = candidate.map(|until| until.max(reset));
                    let newer = if previous.at > quota.at {
                        previous
                    } else {
                        quota
                    };
                    Hold {
                        candidate_until: candidate.or(newer.candidate_until),
                        probe_until: Some(probe_until),
                        ..newer
                    }
                }
                Some(previous) => previous,
            });
        }
        if !signal.is_restored || has_reset {
            account.refuse(now, until);
        } else if is_held {
            account.pressure = account.pressure.after(now, Event::Probe);
        }
        true
    }
}
