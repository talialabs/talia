//! What the limits are drawn from, on the usage page and wherever else they stand
//! (`UsageLimitsPooled.tsx`): those of every login, pooled by provider, from the server's
//! configuration (`collectLimitAccounts`, `collectLimitPools`, `collectLimitNotices`). Recorded
//! from upstream's own code by `tests/upstream/pools.mjs`.
//!
//! Several environments are pooled as one: a login signed in on two of them is one account.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::limits::{self, Checks, Kind, Pace, Window};
use crate::time::{Millis, millis};

pub mod panel;

/// Has the server read the limits again.
pub const REFRESH: &str = "server.refreshProviders";

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

/// One environment to pool: its id, what it is called, and its `server.getConfig`, `Null` until it
/// has said it.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub config: &'a Value,
    /// What is read again there after a reset.
    pub checks: Checks,
}

/// One login's share of a window.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub driver: String,
    /// What the user or the source calls the account.
    pub name: Option<String>,
    /// Of the account's e-mail address.
    pub initials: Option<String>,
    /// The address itself, which is shown only once it is asked for. Empty where none is known.
    pub email: String,
    /// Which login it is: the [`Offer::login`] of its reset credits.
    pub login: String,
    pub accent: Option<String>,
    pub plan: Option<String>,
    /// The environments it is signed in on, or else the source that reports it.
    pub place: String,
    pub signed_in: bool,
    pub remaining: u8,
    /// How much of the window's time is left, in a hundred.
    pub time_left: Option<u8>,
    /// `resets in 2h 5m`.
    pub resets: Option<String>,
    /// `↻ 2h 5m`.
    pub refill: Option<String>,
    pub resets_at: Option<Millis>,
    /// What comes back to this login when the window resets, of its own quota.
    pub refills: f64,
    /// What comes back to the pool then.
    pub restores: u8,
    /// Banked reset credits.
    pub credits: u64,
    /// The login's window as it counts for the pool.
    pub window: Window,
    /// When it was read.
    pub read_at: Millis,
}

impl Segment {
    /// What stands for the account.
    #[must_use]
    pub fn who(&self) -> String {
        { self.name.clone().or_else(|| self.initials.clone()) }
            .unwrap_or_else(|| limits::driver_name(&self.driver).to_owned())
    }

    /// What a screen reader says.
    #[must_use]
    pub fn spoken(&self) -> String {
        let name = { self.name.as_deref().or(self.initials.as_deref()) }.unwrap_or(&self.driver);
        let mut parts = if self.window.passed {
            vec![format!(
                "{name}: {}",
                limits::after_reset(self.window.checks)
            )]
        } else {
            let share = format!("{name}: {}", limits::share_words(self.remaining));
            [Some(share), self.resets.clone()]
                .into_iter()
                .flatten()
                .collect()
        };
        if let Some(left) = self.time_left {
            parts.push(format!("{left}% of the window left"));
        }
        if self.credits > 0 {
            let word = if self.credits == 1 {
                "credit"
            } else {
                "credits"
            };
            parts.push(format!("{} reset {word} banked", self.credits));
        }
        parts.join(", ")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Column {
    Segment(Box<Segment>),
    /// A monthly spend cap of nothing, which has no share.
    Cap(Option<String>),
    /// This account has no such window.
    Empty,
}

/// One window of a provider, over all its logins.
#[derive(Clone, Debug, PartialEq)]
pub struct PoolWindow {
    pub key: String,
    /// The first login's window: its id, kind and name, as the provider gave them.
    pub id: String,
    pub kind: Kind,
    pub name: String,
    /// How much of the window's time is left, over the logins that have a clock.
    pub time_left: Option<u8>,
    /// None where the window is the provider's only one and needs no name.
    pub label: Option<String>,
    pub description: Option<&'static str>,
    pub remaining: u8,
    /// Every login's window was reset and not read since: nothing is known of what is left.
    pub passed: bool,
    /// And one of them is read again by itself.
    pub checks: bool,
    pub pace: Option<Pace>,
    /// What the next reset brings back to the pool, and how long until then: `(12, "2h 5m")`.
    pub refill: Option<(u8, String)>,
    pub columns: Vec<Column>,
}

impl PoolWindow {
    /// Whether this login has a part of it.
    #[must_use]
    pub fn has(&self, login: &str) -> bool {
        { self.columns.iter() }
            .any(|column| matches!(column, Column::Segment(one) if one.login == login))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pool {
    pub driver: String,
    pub accounts: usize,
    pub windows: Vec<PoolWindow>,
}

/// A provider whose usage is to be seen elsewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub driver: String,
    pub label: String,
    pub url: String,
    pub message: Option<String>,
    pub accounts: Vec<String>,
}

/// A quota's window: name, share left, when it resets.
pub type QuotaWindow = (String, u8, Option<String>);

/// The quotas an HTTP source reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quotas {
    pub label: String,
    /// Each account with its windows.
    pub accounts: Vec<(String, Vec<QuotaWindow>)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub pools: Vec<Pool>,
    pub notices: Vec<String>,
    pub links: Vec<Link>,
    pub quotas: Vec<Quotas>,
}

impl View {
    /// There is something beside notices.
    #[must_use]
    pub fn has_limits(&self) -> bool {
        !(self.pools.is_empty() && self.links.is_empty() && self.quotas.is_empty())
    }
}

/// What is sent to redeem a credit, and the environment it is sent to.
type Input = (String, Value);

/// What one login reports of its limits.
#[derive(Clone)]
struct Report {
    limits: limits::Limits,
    zero_cap: bool,
    fingerprint: String,
    credits: Option<u64>,
}

fn report(value: &Value) -> Option<Report> {
    Some(Report {
        limits: limits::limits(value)?,
        zero_cap: value["zeroSpendCap"] == true,
        fingerprint: text(value, "credentialFingerprint").to_owned(),
        credits: value["resetCredits"]["availableCount"].as_u64(),
    })
}

impl Report {
    /// Why it has no windows to show (`limitsNotice` of `usageLimits.ts`).
    fn failure(&self) -> Option<String> {
        if let Some((reason, message)) = &self.limits.unavailable {
            let fallback = match reason.as_str() {
                "unsupported" => Some("This account has no subscription limits."),
                "probeFailed" => Some("Could not read limits."),
                _ => None,
            };
            if let Some(fallback) = fallback {
                return Some(message.clone().unwrap_or_else(|| fallback.to_owned()));
            }
        }
        (self.limits.windows.is_empty()).then(|| "No limits reported.".to_owned())
    }

    /// As the page words it, which also knows of access not yet given (`usageLimitsCopy.ts`).
    fn notice(&self) -> Option<String> {
        if self.limits.needs_access {
            return Some("Allow usage access to show this agent's limits.".to_owned());
        }
        self.failure()
    }
}

#[derive(Clone)]
struct Account {
    /// Which login of the list this is, also when an instance signs in to another one.
    login: String,
    /// What may be redeemed for it: the credits, and what to send.
    redeem: Option<(Value, Input)>,
    /// Tells it apart from the others, also in the order of equals.
    key: String,
    driver: String,
    name: Option<String>,
    email: String,
    plan: Option<String>,
    accent: Option<String>,
    /// Where it is signed in: each environment's id and name.
    places: Vec<(String, String)>,
    source: Option<String>,
    /// It is read again after a reset, on one machine or another.
    checks: bool,
    report: Report,
}

fn some(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

/// The providers that say something of their limits (`providersWithLimits`).
fn providers<'a>(config: &'a Value, hidden: &'a [&str]) -> impl Iterator<Item = &'a Value> {
    list(config, "providers").iter().filter(|provider| {
        provider["enabled"] == true
            && provider["installed"] == true
            && provider["availability"] != "unavailable"
            && provider["usageLimits"].is_object()
            && !hidden.contains(&text(provider, "driver"))
    })
}

/// The usage limit sources, without the accounts of hidden providers.
fn sources<'a>(config: &'a Value, hidden: &[&str]) -> Vec<(&'a Value, Vec<&'a Value>)> {
    list(config, "usageLimitSources")
        .iter()
        .filter_map(|source| {
            let all = list(source, "accounts");
            let shown: Vec<_> = { all.iter() }
                .filter(|account| !hidden.contains(&text(account, "driver")))
                .collect();
            (!(shown.is_empty() && !all.is_empty())).then_some((source, shown))
        })
        .collect()
}

/// Tells one login from another across instances and sources (`accountKeyResolver`).
struct Keys {
    workspaces: HashMap<String, HashSet<String>>,
}

fn login(driver: &str, email: &str, report: Option<&Report>) -> Option<String> {
    let email = email.trim().to_lowercase();
    if !email.is_empty() {
        return Some(format!("{driver}:{email}"));
    }
    let print = &report?.fingerprint;
    (!print.is_empty()).then(|| format!("{driver}:credential:{print}"))
}

impl Keys {
    fn of(
        &self,
        driver: &str,
        email: &str,
        workspace: &str,
        report: Option<&Report>,
    ) -> Option<String> {
        let key = login(driver, email, report)?;
        if !workspace.is_empty() {
            return Some(format!("{key}:{workspace}"));
        }
        match self.workspaces.get(&key) {
            None => Some(key),
            Some(known) if known.len() == 1 => {
                known.iter().next().map(|one| format!("{key}:{one}"))
            }
            Some(_) => None,
        }
    }

    fn provider(&self, provider: &Value) -> Option<String> {
        let auth = &provider["auth"];
        let report = report(&provider["usageLimits"]);
        self.of(
            text(provider, "driver"),
            text(auth, "email"),
            text(auth, "workspaceId"),
            report.as_ref(),
        )
    }

    fn hub(&self, account: &Value) -> Option<String> {
        let report = report(&account["usageLimits"]);
        self.of(
            text(account, "driver"),
            text(account, "email"),
            text(account, "workspaceId"),
            report.as_ref(),
        )
    }

    /// From every enabled login, also the ones that cannot be read.
    fn read(places: &[Place<'_>], hidden: &[&str]) -> Self {
        let mut workspaces: HashMap<String, HashSet<String>> = HashMap::new();
        for place in places {
            Self::add(&mut workspaces, place.config, hidden);
        }
        Self { workspaces }
    }

    fn add(workspaces: &mut HashMap<String, HashSet<String>>, config: &Value, hidden: &[&str]) {
        let native = list(config, "providers")
            .iter()
            .filter(|one| one["enabled"] == true && !hidden.contains(&text(one, "driver")))
            .map(|one| (one, &one["auth"]));
        let hubs = sources(config, hidden)
            .into_iter()
            .flat_map(|(_, accounts)| accounts)
            .map(|one| (one, one));
        for (one, auth) in native.chain(hubs) {
            let report = report(&one["usageLimits"]);
            let key = login(text(one, "driver"), text(auth, "email"), report.as_ref());
            let workspace = text(auth, "workspaceId");
            if let Some(key) = key.filter(|_| !workspace.is_empty()) {
                workspaces
                    .entry(key)
                    .or_default()
                    .insert(workspace.to_owned());
            }
        }
    }
}

fn native_row(keys: &Keys, place: &str, provider: &Value) -> String {
    keys.provider(provider)
        .unwrap_or_else(|| format!("{place}:{}", text(provider, "instanceId")))
}

/// The same hub in two environments is one only when it is elsewhere: what a machine reaches as
/// itself names another service on each (`hubIdentity`).
fn hub_identity(place: &str, source: &Value) -> String {
    let endpoint = source["endpoint"].as_str();
    let host = endpoint.and_then(host_of);
    match (endpoint, host) {
        (Some(endpoint), Some(host)) if !is_own(&host) => endpoint.to_owned(),
        _ => format!("{place}:{}", text(source, "id")),
    }
}

/// The host of an `http` address, as the web app's pattern takes it.
fn host_of(endpoint: &str) -> Option<String> {
    let rest =
        { endpoint.strip_prefix("http://") }.or_else(|| endpoint.strip_prefix("https://"))?;
    let (host, rest) = if let Some(inner) = rest.strip_prefix('[') {
        let at = inner.find(']')?;
        let within = &inner[..at];
        if within.is_empty()
            || !(within.chars()).all(|one| one.is_ascii_hexdigit() || ":.".contains(one))
        {
            return None;
        }
        (&rest[..at + 2], &rest[at + 2..])
    } else {
        let at = rest.find([':', '/', '?', '#', '@']).unwrap_or(rest.len());
        (&rest[..at], &rest[at..])
    };
    if host.is_empty() {
        return None;
    }
    let rest = match rest.strip_prefix(':') {
        Some(port) => {
            let digits = port.chars().take_while(char::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            &port[digits..]
        }
        None => rest,
    };
    (rest.is_empty() || rest.starts_with('/')).then(|| host.to_owned())
}

/// A host that names the machine itself, or every address of it.
fn is_own(host: &str) -> bool {
    let host = host.to_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let loopback = bare == "localhost"
        || bare == "::1"
        || bare == "0:0:0:0:0:0:0:1"
        || bare
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|one| one.is_loopback());
    let wildcard = matches!(bare, "0.0.0.0" | "::" | "0:0:0:0:0:0:0:0");
    let dotted = host.trim_end_matches('.').ends_with(".localhost");
    let mapped = host.strip_prefix("[::ffff:").is_some_and(|rest| {
        rest.starts_with("127.")
            || rest.len() > 4
                && rest.starts_with("7f")
                && rest.as_bytes()[2..4].iter().all(u8::is_ascii_hexdigit)
                && rest.as_bytes()[4] == b':'
    });
    loopback || wildcard || dotted || mapped
}

/// The key of a hub's account among its source's, and in the list of all. `hub`: what names the
/// source.
fn hub_key(hub: &str, account: &Value) -> String {
    let mut key = format!("{hub}:{}", text(account, "id"));
    let workspace = text(account, "workspaceId");
    if !workspace.is_empty() {
        key.push(':');
        key.push_str(workspace);
    }
    key
}

/// A hub names an account after its file.
fn hub_name(id: &str) -> &str {
    let cut = id.len().saturating_sub(5);
    match id.get(cut..) {
        Some(end) if end.eq_ignore_ascii_case(".json") => &id[..cut],
        _ => id,
    }
}

/// The accounts in the order they are first seen, one per login.
#[derive(Default)]
struct Accounts {
    rows: Vec<(String, Account)>,
    /// Which report's reset credits and plan count: the freshest that has them.
    credits: HashMap<String, (Millis, u64)>,
    plans: HashMap<String, (Millis, String)>,
    /// `hubRedeems`, `creditSources` and the redeem that is taken where neither says.
    hub_redeems: HashMap<String, (Millis, Input)>,
    credit_sources: HashMap<String, (Millis, Value, Option<Input>)>,
    first_redeems: HashMap<String, Input>,
}

impl Accounts {
    /// What one report says may be redeemed (`merge` of `collectLimitAccounts`).
    fn redeemable(&mut self, row: &str, checked: Millis, credits: &Value, input: Option<Input>) {
        if let Some(input) = &input
            && input.1["sourceId"].is_string()
            && self
                .hub_redeems
                .get(row)
                .is_none_or(|seen| checked > seen.0)
        {
            self.hub_redeems
                .insert(row.to_owned(), (checked, input.clone()));
        }
        if let Some(input) = &input {
            (self.first_redeems.entry(row.to_owned())).or_insert_with(|| input.clone());
        }
        if credits.is_object() && (self.credit_sources.get(row)).is_none_or(|seen| checked > seen.0)
        {
            self.credit_sources
                .insert(row.to_owned(), (checked, credits.clone(), input));
        }
    }

    fn redeem(&self, row: &str) -> Option<(Value, Input)> {
        let (_, credits, own) = self.credit_sources.get(row)?;
        let hub = self.hub_redeems.get(row).map(|one| one.1.clone());
        let input = hub.or_else(|| own.clone())?;
        Some((credits.clone(), input))
    }

    fn merge(&mut self, row: String, next: Account) {
        let checked = next.report.limits.checked_at;
        if let Some(credits) = next.report.credits
            && self.credits.get(&row).is_none_or(|seen| checked > seen.0)
        {
            self.credits.insert(row.clone(), (checked, credits));
        }
        if let Some(plan) = &next.plan
            && self.plans.get(&row).is_none_or(|seen| checked > seen.0)
        {
            self.plans.insert(row.clone(), (checked, plan.clone()));
        }
        let Some((_, previous)) = self.rows.iter_mut().find(|(key, _)| *key == row) else {
            self.rows.push((row, next));
            return;
        };
        // A hub's e-mail address names the account better than the driver's own name does.
        let hub_email = [&*previous, &next]
            .iter()
            .any(|one| one.places.is_empty() && !one.email.is_empty());
        let called = limits::driver_name(&previous.driver);
        let is_driver =
            |name: &str| called != previous.driver && name.to_lowercase() == called.to_lowercase();
        let name = [&previous.name, &next.name]
            .into_iter()
            .flatten()
            .find(|name| !is_driver(name))
            .or(previous.name.as_ref())
            .or(next.name.as_ref())
            .cloned()
            .filter(|name| !(hub_email && is_driver(name)));
        previous.name = name;
        previous.plan = { self.plans.get(&row).map(|one| one.1.clone()) }
            .or_else(|| previous.plan.take())
            .or(next.plan);
        previous.accent = previous.accent.take().or(next.accent);
        for place in next.places {
            if !previous.places.iter().any(|one| one.0 == place.0) {
                previous.places.push(place);
            }
        }
        previous.source = if previous.places.is_empty() {
            previous.source.take().or(next.source)
        } else {
            None
        };
        previous.checks |= next.checks;
        if checked > previous.report.limits.checked_at {
            previous.report = next.report;
        }
        previous.report.credits = self.credits.get(&row).map(|one| one.1);
    }
}

fn accounts(places: &[Place<'_>], hidden: &[&str]) -> Vec<Account> {
    let keys = Keys::read(places, hidden);
    let mut all = Accounts::default();
    for place in places {
        for provider in providers(place.config, hidden) {
            let Some(report) = report(&provider["usageLimits"]) else {
                continue;
            };
            if report.failure().is_some() {
                continue;
            }
            let auth = &provider["auth"];
            let row = native_row(&keys, place.id, provider);
            let input = json!({"instanceId": text(provider, "instanceId")});
            let credits = &provider["usageLimits"]["resetCredits"];
            let input = Some((place.id.to_owned(), input));
            all.redeemable(&row, report.limits.checked_at, credits, input);
            let account = Account {
                redeem: None,
                login: String::new(),
                key: format!("{}:{}", place.id, text(provider, "instanceId")),
                driver: text(provider, "driver").to_owned(),
                name: some(text(provider, "displayName").trim()),
                email: text(auth, "email").to_owned(),
                plan: some(text(auth, "label")),
                accent: some(text(provider, "accentColor")),
                places: vec![(place.id.to_owned(), place.label.to_owned())],
                source: None,
                checks: place.checks.of(text(provider, "driver")),
                report,
            };
            all.merge(row, account);
        }
    }
    let several = places.len() > 1;
    for place in places {
        for (source, theirs) in sources(place.config, hidden) {
            let label = text(source, "label");
            let label = if several {
                format!("{} · {label}", place.label)
            } else {
                label.to_owned()
            };
            for account in theirs {
                let Some(report) = report(&account["usageLimits"]) else {
                    continue;
                };
                if report.failure().is_some() {
                    continue;
                }
                let email = text(account, "email").to_owned();
                let resolved = keys.hub(account);
                // An account with an identity has a key of its own in every environment.
                let own = format!("{}:{}", place.id, text(source, "id"));
                let elsewhere = hub_identity(place.id, source);
                let key = hub_key(if resolved.is_some() { &own } else { &elsewhere }, account);
                let row = resolved.unwrap_or_else(|| hub_key(&elsewhere, account));
                let credits = &account["usageLimits"]["resetCredits"];
                let input = credits["nextCreditId"].as_str().map(|credit| {
                    let sent = json!({"sourceId": text(source, "id"),
                                      "accountId": text(account, "id"), "creditId": credit});
                    (place.id.to_owned(), sent)
                });
                all.redeemable(&row, report.limits.checked_at, credits, input);
                let one = Account {
                    redeem: None,
                    login: String::new(),
                    key,
                    driver: text(account, "driver").to_owned(),
                    name: email
                        .is_empty()
                        .then(|| hub_name(text(account, "id")).to_owned()),
                    email,
                    plan: some(text(account, "plan")),
                    accent: None,
                    places: Vec::new(),
                    source: some(&label),
                    checks: place.checks.sources,
                    report,
                };
                all.merge(row, one);
            }
        }
    }
    let mut found = Vec::with_capacity(all.rows.len());
    for (row, mut account) in std::mem::take(&mut all.rows) {
        account.redeem = all.redeem(&row);
        account.login = format!("{row}\n{}", account.email.trim().to_lowercase());
        found.push(account);
    }
    found
}

/// The accounts with their windows as they are drawn: of each login the newest reading, which may
/// be from before a reset.
fn drawn(mut accounts: Vec<Account>, now: Millis) -> Vec<Account> {
    for account in &mut accounts {
        let checks = account.checks;
        let limits = &mut account.report.limits;
        let windows = std::mem::take(&mut limits.windows).into_iter();
        limits.windows = windows.map(|one| one.drawn(now, checks)).collect();
    }
    accounts
}

fn kind_order(kind: Kind) -> u8 {
    match kind {
        Kind::Session => 0,
        Kind::Weekly => 1,
        Kind::Monthly => 2,
        Kind::Other => 3,
    }
}

/// Antigravity has a session and a weekly window for each family of models.
fn family(window: &Window) -> (u8, String) {
    let label = window.label.trim().to_lowercase();
    let before = match label.find(" · ") {
        Some(at) if at > 0 => Some(&label[..at]),
        _ => { label.strip_suffix(" session") }.or_else(|| label.strip_suffix(" weekly")),
    };
    let before = before.map(str::trim).filter(|one| !one.is_empty());
    let prefix = { window.id.rsplit_once('-') }
        .filter(|(before, after)| !before.is_empty() && !after.is_empty())
        .map(|(before, _)| before.to_lowercase());
    let key = prefix
        .clone()
        .or_else(|| {
            before
                .filter(|one| *one != "antigravity")
                .map(str::to_owned)
        })
        .unwrap_or_else(|| window.id.to_lowercase());
    let id = |name: &str| {
        prefix
            .as_deref()
            .is_some_and(|one| one == name || one.starts_with(&format!("{name}-")))
    };
    if id("gemini")
        || label == "session"
        || label == "weekly"
        || label.starts_with("gemini ")
        || before.is_some_and(|one| one.starts_with("gemini"))
    {
        return (0, prefix.unwrap_or_else(|| "gemini".to_owned()));
    }
    if id("3p")
        || label.starts_with("claude and gpt ")
        || before.is_some_and(|one| one.contains("claude") || one.contains("gpt"))
    {
        return (1, prefix.unwrap_or_else(|| "3p".to_owned()));
    }
    (2, key)
}

pub(crate) fn compare(driver: &str, left: &Window, right: &Window) -> std::cmp::Ordering {
    let kinds = kind_order(left.kind).cmp(&kind_order(right.kind));
    if driver != "antigravity" {
        return kinds;
    }
    { family(left).cmp(&family(right)) }
        .then(kinds)
        .then_with(|| left.id.cmp(&right.id))
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Session => "session",
        Kind::Weekly => "weekly",
        Kind::Monthly => "monthly",
        Kind::Other => "other",
    }
}

/// Codex names its windows by slot; its credit cap is an allowance of its own.
fn pool_key(driver: &str, window: &Window) -> String {
    if driver == "codex" && window.id != "individual" {
        kind_name(window.kind).to_owned()
    } else {
        format!("{}:{}", kind_name(window.kind), window.id)
    }
}

/// How large a plan is beside the smallest, where the provider says so.
fn capacity(account: &Account, kind: Kind) -> Option<f64> {
    let plan = account.plan.as_deref()?;
    match (account.driver.as_str(), kind) {
        ("codex", Kind::Session | Kind::Weekly) => match plan {
            "ChatGPT Plus Subscription" => Some(1.0),
            "ChatGPT Pro 100 Subscription" => Some(5.0),
            "ChatGPT Pro 200 Subscription" => Some(20.0),
            _ => None,
        },
        ("claudeAgent", Kind::Session) => match plan {
            "Pro" => Some(1.0),
            "Max" => Some(5.0),
            "Ultra" => Some(20.0),
            _ => None,
        },
        _ => None,
    }
}

/// One login's window, and what comes back to it at the reset.
#[derive(Clone)]
struct Member<'a> {
    account: &'a Account,
    window: Window,
    refills: f64,
}

/// A spent week also stops the session, whatever the session's own count says.
fn member<'a>(account: &'a Account, reported: &Window, now: Millis) -> Member<'a> {
    let spent = (reported.kind == Kind::Session)
        .then(|| {
            account.report.limits.windows.iter().find(|one| {
                one.used >= 100.0
                    && match account.driver.as_str() {
                        "claudeAgent" => one.id == "seven_day",
                        "codex" => one.kind == Kind::Weekly,
                        _ => false,
                    }
            })
        })
        .flatten();
    let Some(spent) = spent else {
        return Member {
            account,
            window: reported.clone(),
            refills: reported.used,
        };
    };
    let cutoff = now.max(account.report.limits.checked_at);
    let mut window = Window {
        used: 100.0,
        resets_at: None,
        // Being held back is no spending of the session, so it has no pace.
        minutes: None,
        passed: false,
        checks: false,
        ..reported.clone()
    };
    let mut refills = 0.0;
    if reported.passed {
        // Its own reset is behind it: only the week's holds it back.
        if let Some(weekly) = spent.resets_at.filter(|at| *at > cutoff) {
            (window.resets_at, refills) = (Some(weekly), 100.0);
        }
    } else if let (Some(weekly), Some(session)) = (spent.resets_at, reported.resets_at)
        && weekly > cutoff
        && session > cutoff
    {
        (window.resets_at, refills) = if session <= weekly {
            (spent.resets_at, 100.0)
        } else if reported.used >= 100.0 {
            (reported.resets_at, 100.0)
        } else {
            (spent.resets_at, 100.0 - reported.used.clamp(0.0, 100.0))
        };
    }
    Member {
        account,
        window,
        refills,
    }
}

/// JavaScript's `Math.round` of a share of a hundred.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to a hundred"
)]
fn round(value: f64) -> u8 {
    (value + 0.5).floor().clamp(0.0, 100.0) as u8
}

/// Neumaier's compensated sum, so that the order of the accounts changes no rounding.
fn sum(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let (mut sum, mut lost) = (0.0_f64, 0.0_f64);
    for value in values {
        let next = sum + value;
        lost += if sum.abs() >= value.abs() {
            sum - next + value
        } else {
            value - next + sum
        };
        sum = next;
    }
    sum + lost
}

const CURSOR: [(&str, &str, &str); 3] = [
    (
        "totalPercentUsed",
        "Overall",
        "All usage on your plan this billing cycle.",
    ),
    (
        "autoPercentUsed",
        "Cursor Models",
        "Grok, Composer, and Auto use this allowance.",
    ),
    (
        "apiPercentUsed",
        "Other Models",
        "Usage allowance for third-party models such as Claude, GPT, and Gemini.",
    ),
];

struct Pooled<'a> {
    id: String,
    members: Vec<Member<'a>>,
}

fn timed(until: Millis, now: Millis) -> String {
    limits::duration(until - now)
}

fn pool_window(
    driver: &str,
    pooled: &Pooled<'_>,
    accounts: &[Account],
    now: Millis,
) -> Option<PoolWindow> {
    let first = &pooled.members.first()?.window;
    let kind = first.kind;
    // One unknown plan makes plans no measure, and every login counts once.
    let weights: Option<Vec<f64>> = { pooled.members.iter() }
        .map(|one| capacity(one.account, kind))
        .collect();
    let weights = weights.unwrap_or_else(|| vec![1.0; pooled.members.len()]);
    let total: f64 = weights.iter().sum();
    let weighted = pooled.members.iter().zip(&weights);
    let used = sum(weighted
        .clone()
        .map(|(one, weight)| one.window.used * weight)
        .collect())
        / total;
    let clocked: Vec<(f64, f64, f64)> = weighted
        .clone()
        .filter_map(|(one, &weight)| {
            limits::elapsed(&one.window, now).map(|share| (one.window.used, share, weight))
        })
        .collect();
    let clock: f64 = clocked.iter().map(|one| one.2).sum();
    let gone =
        (!clocked.is_empty()).then(|| clocked.iter().map(|one| one.1 * one.2).sum::<f64>() / clock);
    let pace = gone.map(|gone| {
        let used: f64 = clocked.iter().map(|one| one.0 * one.2).sum::<f64>() / clock;
        limits::pace_of(used, gone)
    });
    let mut resets: Vec<(&Member<'_>, Millis, u8)> = weighted
        .filter_map(|(one, weight)| {
            let restores = round(one.refills * weight / total);
            one.window.resets_at.map(|at| (one, at, restores))
        })
        .collect();
    resets.sort_by_key(|one| one.1);
    let columns: Vec<Column> = accounts
        .iter()
        .map(|account| {
            let Some(one) = pooled
                .members
                .iter()
                .find(|one| one.account.key == account.key)
            else {
                return if kind == Kind::Monthly && account.report.zero_cap {
                    Column::Cap(account.name.clone())
                } else {
                    Column::Empty
                };
            };
            let reset = resets
                .iter()
                .find(|reset| reset.0.account.key == account.key);
            let window = &one.window;
            let resets_text = limits::resets_in(window, now);
            let refill = window.resets_at.map(|at| {
                if window.passed {
                    limits::not_read(window.checks).to_owned()
                } else if at - now >= 60_000 {
                    format!("↻ {}", timed(at, now))
                } else {
                    resets_text.clone().unwrap_or_default()
                }
            });
            Column::Segment(Box::new(Segment {
                driver: driver.to_owned(),
                name: account.name.clone(),
                initials: initials(&account.email),
                email: account.email.trim().to_owned(),
                login: account.login.clone(),
                accent: account.accent.clone(),
                plan: account.plan.clone(),
                place: if account.places.is_empty() {
                    account.source.clone().unwrap_or_default()
                } else {
                    let all: Vec<&str> = account.places.iter().map(|one| one.1.as_str()).collect();
                    all.join(", ")
                },
                signed_in: !account.places.is_empty(),
                remaining: limits::left(window),
                time_left: limits::elapsed(window, now).map(|gone| round((1.0 - gone) * 100.0)),
                resets: resets_text,
                refill,
                resets_at: window.resets_at,
                refills: reset.map_or(0.0, |_| one.refills),
                restores: reset.map_or(0, |reset| reset.2),
                credits: account.report.credits.unwrap_or_default(),
                window: window.clone(),
                read_at: account.report.limits.checked_at,
            }))
        })
        .collect();
    let next = resets.iter().find(|reset| reset.1 > now && reset.2 > 0);
    let refill = next
        .filter(|_| columns.len() > 1)
        .map(|reset| (reset.2, timed(reset.1, now)));
    Some(PoolWindow {
        key: pooled.id.clone(),
        id: first.id.clone(),
        kind,
        name: first.label.clone(),
        time_left: gone.map(|gone| round((1.0 - gone) * 100.0)),
        label: Some(first.label.clone()),
        description: None,
        remaining: round(100.0 - used.clamp(0.0, 100.0)),
        passed: pooled.members.iter().all(|one| one.window.passed),
        checks: pooled.members.iter().any(|one| one.window.checks),
        pace,
        refill,
        columns,
    })
}

fn initials(email: &str) -> Option<String> {
    if email.is_empty() {
        return None;
    }
    let mut parts = email.split('@');
    let mut first = || parts.next().and_then(|one| one.chars().next());
    let both: String = [first(), first()].into_iter().flatten().collect();
    Some(if both.is_empty() {
        "?".to_owned()
    } else {
        both.to_uppercase()
    })
}

/// Cursor's windows have names of their own, and its total says nothing beside its two parts.
fn cursor(windows: &mut Vec<PoolWindow>, pooled: &[Pooled<'_>]) {
    let has = |id: &str| {
        windows
            .iter()
            .any(|one| one.key.ends_with(&format!(":{id}")))
    };
    let twice = windows.len() == 2
        && pooled.iter().any(|total| {
            total.id.ends_with(":totalPercentUsed")
                && pooled.iter().any(|auto| {
                    auto.id.ends_with(":autoPercentUsed")
                        && total.members.len() == auto.members.len()
                        && total.members.iter().all(|one| {
                            one.account.report.limits.windows.iter().any(|other| {
                                other.id == "autoPercentUsed"
                                    && other.used.total_cmp(&one.window.used).is_eq()
                                    && other.resets_at == one.window.resets_at
                            })
                        })
                })
        });
    let hide = (has("autoPercentUsed") && has("apiPercentUsed")) || twice;
    let only = windows.len() == 1;
    windows.retain(|one| !(hide && one.key.ends_with(":totalPercentUsed")));
    let rank = |key: &str| {
        { CURSOR.iter() }
            .position(|one| key.ends_with(&format!(":{}", one.0)))
            .unwrap_or(CURSOR.len())
    };
    windows.sort_by_key(|one| rank(&one.key));
    for window in windows {
        let Some(&(id, label, description)) = CURSOR.get(rank(&window.key)) else {
            continue;
        };
        if (only && id == "totalPercentUsed") || twice {
            window.label = None;
        } else {
            window.label = Some(label.to_owned());
            window.description = Some(description);
        }
    }
}

fn pools(accounts: Vec<Account>, now: Millis) -> Vec<Pool> {
    let mut drivers: Vec<(String, Vec<Account>)> = Vec::new();
    for account in accounts {
        match drivers.iter_mut().find(|one| one.0 == account.driver) {
            Some(one) => one.1.push(account),
            None => drivers.push((account.driver.clone(), vec![account])),
        }
    }
    drivers
        .into_iter()
        .map(|(driver, mut accounts)| {
            // Those that reset the first window soonest come first.
            let first = { accounts.iter() }
                .flat_map(|one| &one.report.limits.windows)
                .min_by(|a, b| compare(&driver, a, b))
                .map(|one| pool_key(&driver, one));
            let reset = |account: &Account| {
                { account.report.limits.windows.iter() }
                    .find(|one| Some(pool_key(&driver, one)) == first)
                    .and_then(|one| member(account, one, now).window.resets_at)
                    .unwrap_or(Millis::MAX)
            };
            let name = |one: &Account| {
                let name = one.name.as_deref();
                let name = name.or_else(|| Some(one.email.as_str()).filter(|one| !one.is_empty()));
                name.unwrap_or(&one.key).to_lowercase()
            };
            accounts.sort_by_cached_key(|one| (reset(one), name(one), one.key.clone()));
            let mut pooled: Vec<Pooled<'_>> = Vec::new();
            for account in &accounts {
                for reported in &account.report.limits.windows {
                    let one = member(account, reported, now);
                    let mut key = pool_key(&driver, &one.window);
                    let taken = pooled.iter().any(|pool| {
                        pool.id == key && pool.members.iter().any(|m| m.account.key == account.key)
                    });
                    if taken {
                        key = format!("{}:{}", kind_name(one.window.kind), one.window.id);
                    }
                    match pooled.iter_mut().find(|pool| pool.id == key) {
                        Some(pool) => pool.members.push(one),
                        None => pooled.push(Pooled {
                            id: key,
                            members: vec![one],
                        }),
                    }
                }
            }
            pooled.sort_by(|a, b| match (a.members.first(), b.members.first()) {
                (Some(a), Some(b)) => compare(&driver, &a.window, &b.window),
                _ => std::cmp::Ordering::Equal,
            });
            let mut windows: Vec<PoolWindow> = pooled
                .iter()
                .filter_map(|one| pool_window(&driver, one, &accounts, now))
                .collect();
            if driver == "cursor" {
                cursor(&mut windows, &pooled);
            }
            Pool {
                accounts: accounts.len(),
                driver,
                windows,
            }
        })
        .collect()
}

/// The hubs' accounts whose read failed and that nothing else shows as a row, each by the place of
/// its environment, its source and itself.
fn unshown_failures(places: &[Place<'_>], hidden: &[&str]) -> HashSet<(usize, usize, usize)> {
    let keys = Keys::read(places, hidden);
    let readable =
        |value: &Value| report(&value["usageLimits"]).is_some_and(|one| one.failure().is_none());
    let row = |place: &str, source: &Value, account: &Value| {
        keys.hub(account)
            .unwrap_or_else(|| hub_key(&hub_identity(place, source), account))
    };
    let mut shown: HashSet<String> = HashSet::new();
    for place in places {
        shown.extend(
            providers(place.config, hidden)
                .filter(|one| readable(one))
                .map(|one| native_row(&keys, place.id, one)),
        );
        for (source, accounts) in sources(place.config, hidden) {
            for account in accounts.into_iter().filter(|one| readable(one)) {
                shown.insert(row(place.id, source, account));
            }
        }
    }
    let mut failed = HashSet::new();
    for (at, place) in places.iter().enumerate() {
        for (number, (source, accounts)) in sources(place.config, hidden).into_iter().enumerate() {
            for (of, account) in accounts.into_iter().enumerate() {
                let why = &account["usageLimits"]["unavailable"]["reason"];
                if why == "probeFailed" && shown.insert(row(place.id, source, account)) {
                    failed.insert((at, number, of));
                }
            }
        }
    }
    failed
}

fn notices(places: &[Place<'_>], hidden: &[&str]) -> Vec<String> {
    let failed = unshown_failures(places, hidden);
    let mut said: Vec<String> = Vec::new();
    let mut say = |notice: String| {
        if !said.contains(&notice) {
            said.push(notice);
        }
    };
    for (at, place) in places.iter().enumerate() {
        let of = |subject: &str| {
            if places.len() > 1 {
                format!("{} · {subject}", place.label)
            } else {
                subject.to_owned()
            }
        };
        for provider in providers(place.config, hidden) {
            let Some(report) = report(&provider["usageLimits"]) else {
                continue;
            };
            // A bare "unsupported" means there are none; a link to elsewhere says it itself.
            if let Some((reason, message)) = &report.limits.unavailable
                && reason == "unsupported"
                && (message.is_none() || provider["usageLimits"]["externalUsage"].is_object())
            {
                continue;
            }
            if let Some(notice) = report.notice() {
                let name = text(provider, "displayName").trim();
                let name = if name.is_empty() {
                    text(provider, "driver")
                } else {
                    name
                };
                say(format!("{}: {notice}", of(name)));
            }
        }
        for (number, (source, accounts)) in sources(place.config, hidden).into_iter().enumerate() {
            let label = of(text(source, "label"));
            let reported = if source["kind"] == "http" {
                list(source, "quotaAccounts").len()
            } else {
                accounts.len()
            };
            let unread: Vec<_> = { list(source, "unreadProviders").iter() }
                .filter_map(Value::as_str)
                .collect();
            if let Some(error) = source["error"].as_str() {
                say(format!("{label}: {error}"));
            } else if accounts.is_empty() && !unread.is_empty() {
                say(format!(
                    "{label}: No Codex, Claude, or Grok accounts. Skipped {}.",
                    unread.join(", ")
                ));
            } else if reported == 0 {
                say(format!("{label}: No accounts reported."));
            }
            for (index, account) in accounts.iter().enumerate() {
                if !failed.contains(&(at, number, index)) {
                    continue;
                }
                let Some(report) = report(&account["usageLimits"]) else {
                    continue;
                };
                let name = match text(account, "email") {
                    "" => hub_name(text(account, "id")),
                    email => email,
                };
                if let Some(notice) = report.notice() {
                    say(format!("{label} · {name}: {notice}"));
                }
            }
        }
    }
    said
}

fn links(places: &[Place<'_>], hidden: &[&str]) -> Vec<Link> {
    let mut links: Vec<Link> = Vec::new();
    let all = places
        .iter()
        .flat_map(|place| providers(place.config, hidden).map(move |one| (place.label, one)));
    for (place, provider) in all {
        let external = &provider["usageLimits"]["externalUsage"];
        let (Some(label), Some(url)) = (external["label"].as_str(), external["url"].as_str())
        else {
            continue;
        };
        if provider["auth"]["status"] != "authenticated" {
            continue;
        }
        let name = provider["displayName"].as_str();
        let name = name.unwrap_or_else(|| text(provider, "instanceId"));
        let account = format!("{name} on {place}");
        let message = provider["usageLimits"]["unavailable"]["message"].as_str();
        let driver = text(provider, "driver");
        match { links.iter_mut() }.find(|one| one.driver == driver && one.url == url) {
            Some(link) => {
                link.label = label.to_owned();
                if link.message.is_none() {
                    link.message = message.map(str::to_owned);
                }
                if !link.accounts.contains(&account) {
                    link.accounts.push(account);
                }
            }
            None => links.push(Link {
                driver: driver.to_owned(),
                label: label.to_owned(),
                url: url.to_owned(),
                message: message.map(str::to_owned),
                accounts: vec![account],
            }),
        }
    }
    links
}

fn quotas(places: &[Place<'_>], now: Millis) -> Vec<Quotas> {
    let checks = places.iter().any(|place| place.checks.sources);
    // Each hub once, as last read, and the environments that have it.
    let mut all: Vec<(String, &Value, Vec<&str>)> = Vec::new();
    for place in places {
        let theirs = list(place.config, "usageLimitSources")
            .iter()
            .filter(|source| source["kind"] == "http" && !list(source, "quotaAccounts").is_empty());
        for source in theirs {
            let key = hub_identity(place.id, source);
            let checked = |one: &Value| millis(text(one, "checkedAt")).unwrap_or_default();
            match all.iter_mut().find(|one| one.0 == key) {
                Some((_, seen, labels)) => {
                    if checked(source) > checked(seen) {
                        *seen = source;
                    }
                    if !labels.contains(&place.label) {
                        labels.push(place.label);
                    }
                }
                None => all.push((key, source, vec![place.label])),
            }
        }
    }
    all.into_iter()
        .map(|(_, source, labels)| {
            let label = text(source, "label");
            Quotas {
                label: match labels.as_slice() {
                    [one] if places.len() > 1 => format!("{one} · {label}"),
                    _ => label.to_owned(),
                },
                accounts: list(source, "quotaAccounts")
                    .iter()
                    .map(|account| {
                        let windows = list(account, "windows")
                            .iter()
                            .filter_map(limits::window)
                            .map(|one| one.drawn(now, checks))
                            .map(|one| {
                                let resets = limits::resets_in(&one, now);
                                (one.label.clone(), limits::left(&one), resets)
                            });
                        (text(account, "label").to_owned(), windows.collect())
                    })
                    .collect(),
            }
        })
        .collect()
}

/// A window on the tab whose reset has passed and that still names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overdue {
    pub reset: Millis,
    /// Whose it is; none for an account of a source, which is read with all of them.
    pub instance: Option<String>,
}

/// Those windows: also where the tab shows another time or none, as for a session while its week
/// is spent.
#[must_use]
pub fn overdue(config: &Value, hidden: &[&str], now: Millis) -> Vec<Overdue> {
    let of = |instance: Option<String>, windows: Vec<Window>| {
        windows
            .into_iter()
            .map(move |one| one.drawn(now, true))
            .filter(|one| one.passed)
            .filter_map(move |one| {
                Some(Overdue {
                    reset: one.resets_at?,
                    instance: instance.clone(),
                })
            })
    };
    let theirs = |one: &Value| report(&one["usageLimits"]).map(|report| report.limits);
    let providers = providers(config, hidden).filter_map(|one| {
        let read = theirs(one)?;
        let instance = text(one, "instanceId").to_owned();
        Some(of(Some(instance), read.windows))
    });
    let sources = { sources(config, hidden).into_iter() }
        .flat_map(|(_, all)| all)
        .filter_map(theirs)
        .map(|read| of(None, read.windows));
    let quotas = { list(config, "usageLimitSources").iter() }
        .filter(|source| source["kind"] == "http")
        .flat_map(|source| list(source, "quotaAccounts"))
        .map(|account| {
            let windows = list(account, "windows").iter().filter_map(limits::window);
            of(None, windows.collect())
        });
    { providers.flatten() }
        .chain(sources.flatten())
        .chain(quotas.flatten())
        .collect()
}

/// When a hub was read last, if this machine has one: a read of it makes a call for every account.
#[must_use]
pub fn hub_read(config: &Value) -> Option<Millis> {
    let hubs = list(config, "usageLimitSources").iter();
    hubs.filter(|source| source["kind"] == "cliproxy")
        .map(|source| millis(text(source, "checkedAt")).unwrap_or_default())
        .max()
}

/// When each login that is shown was read last, by its [`Offer::login`].
#[must_use]
pub fn read_at(places: &[Place<'_>], hidden: &[&str]) -> HashMap<String, Millis> {
    let accounts = accounts(places, hidden).into_iter();
    accounts
        .map(|one| (one.login, one.report.limits.checked_at))
        .collect()
}

/// A reading that is older than this says from when it is. Longer than any interval of the
/// settings between two.
const OLD: Millis = 30 * 60_000;

/// Of a provider's logins those whose reading is not of now, by name, and the oldest one's time:
/// those for which `failed` is true, else those that are old.
#[must_use]
pub fn unread(
    pool: &Pool,
    now: Millis,
    failed: impl Fn(&Segment) -> bool,
) -> Option<(bool, Vec<String>, Millis)> {
    let mut logins: Vec<&Segment> = Vec::new();
    for window in &pool.windows {
        for column in &window.columns {
            if let Column::Segment(one) = column
                && !logins.iter().any(|seen| seen.login == one.login)
            {
                logins.push(one);
            }
        }
    }
    let of = |which: &dyn Fn(&Segment) -> bool| {
        let found: Vec<&&Segment> = logins.iter().filter(|one| which(one)).collect();
        let oldest = found.iter().map(|one| one.read_at).min()?;
        Some((found.iter().map(|one| one.who()).collect(), oldest))
    };
    if let Some((names, at)) = of(&|one| failed(one)) {
        return Some((true, names, at));
    }
    let (names, at) = of(&|one| now - one.read_at > OLD)?;
    Some((false, names, at))
}

/// What the tab shows of the environments' answers of `server.getConfig` at `now`. `hidden`: the
/// drivers of the providers the user hides.
#[must_use]
pub fn read(places: &[Place<'_>], hidden: &[&str], now: Millis) -> View {
    View {
        pools: pools(drawn(accounts(places, hidden), now), now),
        notices: notices(places, hidden),
        links: links(places, hidden),
        quotas: quotas(places, now),
    }
}

/// The pools by what was read, also where a reset has passed since: for what decides something.
#[must_use]
pub(crate) fn as_read(places: &[Place<'_>], hidden: &[&str], now: Millis) -> Vec<Pool> {
    pools(accounts(places, hidden), now)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn segment(one: &Segment) -> Value {
        json!({"spoken": one.spoken(), "remaining": one.remaining, "timeLeft": one.time_left,
            "refill": one.refill, "refillPercent": one.refills, "restores": one.restores,
            "plan": one.plan, "name": one.name, "initials": one.initials,
            "signedIn": one.signed_in, "via": one.place, "credits": one.credits})
    }

    fn written(view: &View) -> Value {
        let pools: Vec<_> = view
            .pools
            .iter()
            .map(|pool| {
                let windows: Vec<_> = pool
                    .windows
                    .iter()
                    .map(|window| {
                        let columns: Vec<_> = window
                            .columns
                            .iter()
                            .map(|column| match column {
                                Column::Segment(one) => segment(one),
                                Column::Cap(name) => json!({"cap": name}),
                                Column::Empty => Value::Null,
                            })
                            .collect();
                        let pace = window.pace.map(|one| match one {
                            Pace::Ahead => "ahead",
                            Pace::On => "on",
                            Pace::Under => "under",
                        });
                        json!({"label": window.label, "description": window.description,
                    "remaining": window.remaining, "pace": pace, "refill": window.refill,
                    "columns": columns})
                    })
                    .collect();
                json!({"driver": pool.driver, "accounts": pool.accounts, "windows": windows})
            })
            .collect();
        let links: Vec<_> = view
            .links
            .iter()
            .map(|link| {
                json!({"label": link.label, "url": link.url, "driver": link.driver,
                "message": link.message, "accounts": link.accounts})
            })
            .collect();
        let quotas: Vec<_> = view
            .quotas
            .iter()
            .map(|source| {
                let accounts: Vec<_> = source
                    .accounts
                    .iter()
                    .map(|(label, windows)| json!({"label": label, "windows": windows}))
                    .collect();
                json!({"label": source.label, "accounts": accounts})
            })
            .collect();
        json!({"pools": pools, "notices": view.notices, "links": links, "quotas": quotas})
    }

    /// JavaScript writes a whole number without its ".0".
    fn whole(value: &Value) -> Value {
        match value {
            Value::Number(number) => number.as_f64().map_or(Value::Null, Value::from),
            Value::Array(all) => all.iter().map(whole).collect(),
            Value::Object(all) => Value::Object(
                all.iter()
                    .map(|(key, one)| (key.clone(), whole(one)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn config(email: &str, checked: &str, used: u8, resets: &Value) -> Value {
        json!({"providers": [{"instanceId": "claudeAgent", "driver": "claudeAgent",
            "displayName": "Work", "enabled": true, "installed": true, "status": "ready",
            "auth": {"status": "authenticated", "email": email},
            "usageLimits": {"checkedAt": checked, "windows": [
                {"id": "seven_day", "kind": "weekly", "label": "Weekly", "usedPercent": used,
                    "resetsAt": resets, "windowDurationMins": 10_080}]}}]})
    }

    fn shown(configs: &[&Value], now: Millis) -> PoolWindow {
        let places: Vec<Place<'_>> = (configs.iter().zip(["here", "there"]))
            .map(|(config, id)| Place {
                id,
                label: id,
                config,
                checks: Checks {
                    instances: true,
                    sources: false,
                },
            })
            .collect();
        read(&places, &[], now).pools.remove(0).windows.remove(0)
    }

    #[test]
    fn a_window_that_was_reset_since_its_reading_counts_as_not_used() {
        let now = millis("2026-12-21T08:00:00.000Z").expect("a time");
        let reset = json!("2026-12-21T03:00:00.000Z");
        let old = config("a@example.com", "2026-12-20T22:00:00.000Z", 100, &reset);
        let window = shown(&[&old], now);
        assert!(window.passed);
        assert_eq!(
            (window.remaining, window.pace, window.time_left),
            (100, None, None)
        );
        let Column::Segment(one) = &window.columns[0] else {
            panic!("a part");
        };
        assert_eq!(one.spoken(), "Work: reset, checking…");
        assert_eq!(overdue(&old, &[], now).len(), 1);
        assert_eq!(overdue(&old, &["claudeAgent"], now), []);
        // Another account's is what it was, and the pool counts the reset one as whole.
        let later = json!("2026-12-23T03:00:00.000Z");
        let other = config("b@example.com", "2026-12-21T07:59:00.000Z", 40, &later);
        let window = shown(&[&old, &other], now);
        assert!(!window.passed);
        assert_eq!(window.remaining, 80);
        // A reading after it that still names the old one is no newer number.
        let read = config("a@example.com", "2026-12-21T07:59:00.000Z", 100, &reset);
        assert!(shown(&[&read], now).passed);
        assert_eq!(overdue(&read, &[], now).len(), 1);
        // What decides something takes the reading.
        let place = Place {
            id: "here",
            label: "here",
            config: &old,
            checks: Checks::default(),
        };
        let real = as_read(&[place], &[], now).remove(0).windows.remove(0);
        assert_eq!((real.remaining, real.passed), (0, false));
    }

    #[test]
    fn of_two_machines_with_one_account_the_newer_reading_counts() {
        let now = millis("2026-12-21T08:00:00.000Z").expect("a time");
        let reset = json!("2026-12-21T03:00:00.000Z");
        let old = config("a@example.com", "2026-12-20T22:00:00.000Z", 100, &reset);
        let next = json!("2026-12-28T03:00:00.000Z");
        let new = config("a@example.com", "2026-12-21T07:59:00.000Z", 5, &next);
        for both in [[&old, &new], [&new, &old]] {
            let window = shown(&both, now);
            assert_eq!(window.columns.len(), 1);
            assert_eq!((window.remaining, window.passed), (95, false));
        }
    }

    #[test]
    fn the_pools_are_the_web_apps() {
        let said: Value =
            serde_json::from_str(include_str!("../../tests/upstream/expected/pools.json"))
                .expect("expectations");
        let now = said["now"].as_i64().expect("a time");
        for (name, case) in said["cases"].as_object().expect("cases") {
            let place = Place {
                id: "env",
                label: "This machine",
                config: &case["config"],
                checks: Checks::default(),
            };
            let view = read(&[place], &[], now);
            assert_eq!(whole(&written(&view)), whole(&case["said"]), "{name}");
        }
        for (name, case) in said["together"].as_object().expect("cases") {
            let places: Vec<Place<'_>> = list(case, "places")
                .iter()
                .map(|one| Place {
                    id: text(one, "id"),
                    label: text(one, "label"),
                    config: &one["config"],
                    checks: Checks::default(),
                })
                .collect();
            let view = read(&places, &[], now);
            assert_eq!(whole(&written(&view)), whole(&case["said"]), "{name}");
        }
    }
}

/// One reset credit that can be used (`resetCreditChoices`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub driver: String,
    /// The login it belongs to: a question asked about one is not answered for another.
    pub login: String,
    /// Whose it is, and through what.
    pub who: String,
    pub summary: String,
    /// How many of it are banked.
    pub count: u64,
    /// What using it does.
    pub about: String,
    /// What the button says.
    pub action: &'static str,
    /// What the server is sent.
    pub input: Value,
    /// The environment it is sent to (`redeem.environmentId`): upstream's choice where an account
    /// is known to several.
    pub machine: String,
}

impl Offer {
    /// Whether this is what `other` was: the same credits of the same login, sent to the same
    /// place. The time until they expire goes on meanwhile and changes nothing.
    #[must_use]
    pub fn is_still(&self, other: &Self) -> bool {
        let told = |one: &Self| Self {
            summary: String::new(),
            ..one.clone()
        };
        told(self) == told(other)
    }

    /// The instance, or the source's account, that is redeemed for.
    #[must_use]
    pub fn target(&self) -> &str {
        let instance = text(&self.input, "instanceId");
        if instance.is_empty() {
            text(&self.input, "accountId")
        } else {
            instance
        }
    }
}

/// The driver, the name, the plan and the masked e-mail: the address itself is not written out.
fn whose(account: &Account) -> String {
    let driver = limits::driver_name(&account.driver);
    let mut parts = vec![driver.to_owned()];
    let name = account.name.clone().filter(|name| name != driver);
    let parted = [name, account.plan.clone(), initials(&account.email)];
    parts.extend(parted.into_iter().flatten());
    if let Some(source) = &account.source {
        parts.push(format!("via {source}"));
    }
    parts.join(" · ")
}

/// `· expires in 3d 4h`, where it is still to come.
fn expiry(value: &Value, word: &str, now: Millis) -> String {
    let at = value.as_str().and_then(millis);
    at.filter(|at| *at > now).map_or_else(String::new, |at| {
        format!(" · {word} in {}", limits::duration(at - now))
    })
}

/// One way to use a login's banked credits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub summary: String,
    pub count: u64,
    /// What using it does.
    pub about: String,
    /// What the button says.
    pub action: &'static str,
    /// What the server is sent.
    pub input: Value,
}

/// What `credits` offer to use now, sent as `input` (`resetCreditChoices`): in few words where
/// `compact`, as in the pop-up of an account.
fn choices(credits: &Value, input: &Value, now: Millis, compact: bool) -> Vec<Choice> {
    if let Some(options) = credits["options"].as_array()
        && input["instanceId"].is_string()
    {
        let usable = options.iter().filter_map(|one| {
            let count = one["availableCount"].as_u64().unwrap_or(0);
            if count == 0 || text(one, "creditId").is_empty() {
                return None;
            }
            let mut sent = input.clone();
            sent["creditId"] = one["creditId"].clone();
            let label = text(one, "label");
            let until = expiry(&one["expiresAt"], "expires", now);
            Some(Choice {
                summary: format!("{label} · {count} left{until}"),
                count,
                about: format!(
                    "{label}: {} This cannot be undone.",
                    text(one, "description")
                ),
                action: "Use",
                input: sent,
            })
        });
        return usable.collect();
    }
    let count = credits["availableCount"].as_u64().unwrap_or(0);
    if count == 0 {
        return Vec::new();
    }
    let summary = if compact {
        let until = expiry(&credits["nextExpiresAt"], "expires", now);
        format!("{count} banked{until}")
    } else {
        let word = if count == 1 { "credit" } else { "credits" };
        let until = expiry(&credits["nextExpiresAt"], "next expires", now);
        format!("{count} reset {word} banked{until}")
    };
    vec![Choice {
        summary,
        count,
        about: "This redeems one credit on your account and clears the current rate-limit \
                windows. It cannot be undone."
            .to_owned(),
        action: "Use reset",
        input: input.clone(),
    }]
}

/// The reset credits of the logins that are shown, in their order.
#[must_use]
pub fn offers(places: &[Place<'_>], hidden: &[&str], now: Millis) -> Vec<Offer> {
    let mut found: Vec<Offer> = Vec::new();
    for account in accounts(places, hidden) {
        let Some((credits, (machine, input))) = &account.redeem else {
            continue;
        };
        if credits["availableCount"].as_u64().unwrap_or(0) == 0 {
            continue;
        }
        let mut who = whose(&account);
        // A source's label says its environment already.
        if places.len() > 1
            && account.source.is_none()
            && let Some(place) = places.iter().find(|one| one.id == machine)
        {
            who = format!("{who} · on {}", place.label);
        }
        for choice in choices(credits, input, now, true) {
            let sent = &choice.input;
            if { found.iter() }.any(|seen| seen.input == *sent && seen.machine == *machine) {
                continue;
            }
            found.push(Offer {
                driver: account.driver.clone(),
                login: account.login.clone(),
                who: who.clone(),
                summary: choice.summary,
                count: choice.count,
                about: choice.about,
                action: choice.action,
                input: choice.input,
                machine: machine.clone(),
            });
        }
    }
    // Two logins that read alike are told apart by their instance. A hub's account may be named
    // after its address, which is not said: those are counted.
    let alike: Vec<Option<usize>> = { found.iter() }
        .map(|one| {
            let mut logins: Vec<&str> = Vec::new();
            for other in found.iter().filter(|other| other.who == one.who) {
                if !logins.contains(&other.login.as_str()) {
                    logins.push(&other.login);
                }
            }
            let at = logins.iter().position(|login| *login == one.login)?;
            (logins.len() > 1).then_some(at + 1)
        })
        .collect();
    for (one, alike) in found.iter_mut().zip(alike) {
        if let Some(at) = alike {
            let target = one.target();
            one.who = if target.contains('@') {
                format!("{} · {at}", one.who)
            } else {
                format!("{} · {target}", one.who)
            };
        }
    }
    found
}

/// The instance, or the source's account, that `input` redeems for.
#[must_use]
pub fn redeemed_for<'a>(config: &'a Value, input: &Value) -> Option<&'a Value> {
    if input["sourceId"].is_string() {
        let mut sources = list(config, "usageLimitSources").iter();
        let source = sources.find(|one| one["id"] == input["sourceId"])?;
        let mut accounts = list(source, "accounts").iter();
        accounts.find(|one| one["id"] == input["accountId"])
    } else {
        let mut providers = list(config, "providers").iter();
        providers.find(|one| one["instanceId"] == input["instanceId"])
    }
}

/// When the limits of what `input` redeems for were last read; none where that reading failed.
#[must_use]
pub fn checked_at(config: &Value, input: &Value) -> Option<Millis> {
    let found = redeemed_for(config, input)?;
    let read = limits::limits(&found["usageLimits"])?;
    let failed = (read.unavailable.as_ref()).is_some_and(|(reason, _)| reason == "probeFailed");
    (!failed).then_some(read.checked_at)
}

#[cfg(test)]
mod offer_tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_offer_says_whose_it_is_and_until_when_without_the_address() {
        let limits = json!({"checkedAt": "2026-12-23T10:00:00.000Z", "windows": [
            {"id": "w", "kind": "weekly", "label": "Weekly", "usedPercent": 40}],
            "resetCredits": {"availableCount": 2, "nextCreditId": "c1",
                "nextExpiresAt": "2026-12-26T16:00:00.000Z"}});
        let config = json!({"providers": [], "usageLimitSources": [{"id": "hub", "label": "Hub",
            "accounts": [{"id": "a.json", "driver": "codex", "email": "keeper@example.com",
                "plan": "Plus", "usageLimits": limits}]}]});
        let now = millis("2026-12-23T12:00:00.000Z").unwrap_or_default();
        let places = [Place {
            id: "here",
            label: "Here",
            config: &config,
            checks: Checks::default(),
        }];
        let found = offers(&places, &[], now);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].who, "Codex · Plus · KE · via Hub");
        assert_eq!(found[0].summary, "2 banked · expires in 3d 4h");
        // The time that is left goes on, and the question stays the same one.
        let later = offers(&places, &[], now + 3_600_000).remove(0);
        assert!(later != found[0] && later.is_still(&found[0]));
        // Two that read alike are told apart without the address in the hub's name for them.
        let mut second = config.clone();
        let accounts = &mut second["usageLimitSources"][0]["accounts"];
        let mut other = accounts[0].clone();
        accounts[0]["id"] = json!("codex-keeper@example.com.json");
        other["id"] = json!("codex-kevin@example.com.json");
        other["email"] = json!("kevin@example.com");
        accounts.as_array_mut().expect("accounts").push(other);
        let places = [Place {
            id: "here",
            label: "Here",
            config: &second,
            checks: Checks::default(),
        }];
        let two = offers(&places, &[], now);
        assert_eq!(two.len(), 2);
        assert!(two.iter().all(|one| !one.who.contains('@')), "{two:?}");
        assert_ne!(two[0].who, two[1].who);
        let mut fewer = later;
        fewer.count = 1;
        assert!(!fewer.is_still(&found[0]));
        assert_eq!(
            found[0].input,
            json!({"sourceId": "hub", "accountId": "a.json", "creditId": "c1"})
        );
        assert_eq!(
            checked_at(&config, &found[0].input),
            millis("2026-12-23T10:00:00.000Z")
        );
    }
}
