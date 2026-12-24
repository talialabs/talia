//! What the providers say about their subscription limits, read from `server.getConfig`, as the web
//! app's details card and its "usage low" notice show it (`usageLimits.ts`,
//! `ThreadDetailsUsage.logic.ts`). Recorded from upstream's own code by
//! `tests/upstream/limits.mjs`.
//!
//! The card's rows are recorded from the redesigned card's own code by
//! `tests/upstream/details_limits.mjs`.

use jiff::tz::TimeZone;
use serde_json::Value;
use std::cell::Cell;

use crate::time::{Millis, millis};
use crate::turns::banners::upcoming;
use crate::usage::pools::{self, Column, Place, Segment};

const MINUTE: Millis = 60_000;
const HOUR: Millis = 60 * MINUTE;
const DAY: Millis = 24 * HOUR;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Session,
    Weekly,
    Monthly,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: String,
    pub kind: Kind,
    pub label: String,
    /// 0 to 100.
    pub used: f64,
    pub resets_at: Option<Millis>,
    pub minutes: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limits {
    pub checked_at: Millis,
    pub windows: Vec<Window>,
    /// The server may not read the sign-in until the user allows it.
    pub needs_access: bool,
    /// Why there are none: `unsupported` or `probeFailed`, and what the provider says.
    pub unavailable: Option<(String, Option<String>)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub instance: String,
    pub driver: String,
    /// What the user calls it, empty without a name of its own.
    pub name: String,
    pub enabled: bool,
    pub installed: bool,
    pub ready: bool,
    pub available: bool,
    pub has_models: bool,
    pub email: String,
    /// The plan, as the provider names it.
    pub plan: String,
    pub workspace: String,
    /// The address of the hub its requests go through.
    pub endpoint: Option<String>,
    pub custom_endpoint: bool,
    pub limits: Option<Limits>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quota {
    pub instance: String,
    pub label: String,
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub accounts: Vec<Account>,
    /// The windows of HTTP sources.
    pub quotas: Vec<Quota>,
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn window(value: &Value) -> Option<Window> {
    let kind = match value["kind"].as_str()? {
        "session" => Kind::Session,
        "weekly" => Kind::Weekly,
        "monthly" => Kind::Monthly,
        "other" => Kind::Other,
        _ => return None,
    };
    Some(Window {
        id: value["id"].as_str()?.to_owned(),
        kind,
        label: value["label"].as_str()?.to_owned(),
        used: value["usedPercent"].as_f64()?,
        resets_at: value["resetsAt"].as_str().and_then(millis),
        minutes: value["windowDurationMins"].as_f64(),
    })
}

pub(crate) fn limits(value: &Value) -> Option<Limits> {
    let checked = value["checkedAt"].as_str()?;
    Some(Limits {
        checked_at: millis(checked)?,
        windows: list(value, "windows").iter().filter_map(window).collect(),
        needs_access: value["needsUsageAccess"].as_bool() == Some(true),
        unavailable: value["unavailable"]["reason"].as_str().map(|reason| {
            let message = value["unavailable"]["message"].as_str();
            (reason.to_owned(), message.map(str::to_owned))
        }),
    })
}

impl Reading {
    /// Reads the answer of `server.getConfig`.
    #[must_use]
    pub fn read(config: &Value) -> Self {
        let accounts = list(config, "providers").iter().map(|provider| {
            let auth = &provider["auth"];
            Account {
                instance: text(provider, "instanceId"),
                driver: text(provider, "driver"),
                name: text(provider, "displayName").trim().to_owned(),
                enabled: provider["enabled"].as_bool() == Some(true),
                installed: provider["installed"].as_bool() == Some(true),
                ready: provider["status"] == "ready",
                available: provider["availability"] != "unavailable",
                has_models: !list(provider, "models").is_empty(),
                email: text(auth, "email"),
                plan: text(auth, "label"),
                workspace: text(auth, "workspaceId"),
                endpoint: auth["endpoint"].as_str().map(str::to_owned),
                custom_endpoint: auth["type"] == "customEndpoint",
                limits: limits(&provider["usageLimits"]),
            }
        });
        let quotas = list(config, "usageLimitSources")
            .iter()
            .filter(|source| source["kind"] == "http")
            .flat_map(|source| list(source, "quotaAccounts"))
            .map(|account| Quota {
                instance: text(account, "providerInstanceId"),
                label: text(account, "label"),
                windows: list(account, "windows").iter().filter_map(window).collect(),
            });
        Self {
            accounts: accounts.collect(),
            quotas: quotas.collect(),
        }
    }

    #[must_use]
    pub fn account(&self, instance: &str) -> Option<&Account> {
        self.accounts.iter().find(|one| one.instance == instance)
    }
}

/// What the web app calls a driver (`PROVIDER_DISPLAY_NAMES`).
#[must_use]
pub fn driver_name(driver: &str) -> &str {
    match driver {
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "claudeAgent" => "Claude",
        "cursor" => "Grok Build",
        "grok" => "Grok Build (legacy ACP)",
        "fx" => "fx",
        "kiro" => "Kiro",
        "muse" => "Muse Code",
        "acpRegistry" => "ACP Registry",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        other => other,
    }
}

/// JavaScript's `Math.round`, for a share of a hundred.
fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

thread_local! {
    /// "Show usage consumed", set where the choices of this device are taken up.
    static SHOW_USED: Cell<bool> = const { Cell::new(false) };
}

/// Takes the "Show usage consumed" setting (`usageLimitsShowUsed`).
pub fn use_consumed(on: bool) {
    SHOW_USED.set(on);
}

#[must_use]
pub fn shows_used() -> bool {
    SHOW_USED.get()
}

/// The share to show of a window of which `left` percent remain (`usageLimitDisplayPercent`).
#[must_use]
pub fn share_shown(left: u8) -> u8 {
    if shows_used() {
        100u8.saturating_sub(left)
    } else {
        left
    }
}

/// `45% left`, or `55% used`.
#[must_use]
pub fn share_words(left: u8) -> String {
    let word = if shows_used() { "used" } else { "left" };
    format!("{}% {word}", share_shown(left))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to a hundred"
)]
fn percent(value: f64) -> u8 {
    value.clamp(0.0, 100.0) as u8
}

#[must_use]
pub fn left(window: &Window) -> u8 {
    percent(round(100.0 - window.used.clamp(0.0, 100.0)))
}

/// How much of the window's time has gone, 0 to 1.
#[expect(clippy::cast_precision_loss, reason = "times of this century")]
pub(crate) fn elapsed(window: &Window, now: Millis) -> Option<f64> {
    let length = window.minutes? * MINUTE as f64;
    let left = (window.resets_at? - now) as f64;
    (length > 0.0).then(|| ((length - left) / length).clamp(0.0, 1.0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    Ahead,
    On,
    Under,
}

pub(crate) fn pace_of(used: f64, elapsed: f64) -> Pace {
    let gap = used - elapsed * 100.0;
    if gap > 5.0 {
        Pace::Ahead
    } else if gap < -5.0 {
        Pace::Under
    } else {
        Pace::On
    }
}

/// How long until the quota is spent at the rate so far; none when the window resets first.
#[expect(clippy::cast_precision_loss, reason = "times of this century")]
fn run_out(window: &Window, now: Millis) -> Option<f64> {
    let resets_at = window.resets_at?;
    let share = elapsed(window, now)?;
    let gone = share * window.minutes? * MINUTE as f64;
    let used = window.used.clamp(0.0, 100.0);
    if used <= 0.0 || gone <= 0.0 {
        return None;
    }
    if used >= 100.0 {
        return Some(0.0);
    }
    let out = (100.0 - used) / used * gone;
    (out < (resets_at - now) as f64).then_some(out)
}

/// `1d 4h`, `2h 5m`, `3m`; under a minute that is left counts as one.
#[must_use]
pub fn duration(length: Millis) -> String {
    let length = length.max(0);
    let (days, hours) = (length / DAY, (length % DAY) / HOUR);
    let minutes = (length % HOUR) / MINUTE;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if length > 0 {
        format!("{}m", minutes.max(1))
    } else {
        "0m".to_owned()
    }
}

/// `runs out in about 40m`.
#[must_use]
pub fn runs_out_in(window: &Window, now: Millis) -> Option<String> {
    let out = run_out(window, now)?;
    if out < 60_000.0 {
        return Some("runs out now".to_owned());
    }
    #[expect(clippy::cast_possible_truncation, reason = "a length of time")]
    let out = out as Millis;
    Some(format!("runs out in about {}", duration(out)))
}

/// `resets in 2h 5m`.
#[must_use]
pub fn resets_in(window: &Window, now: Millis) -> Option<String> {
    let at = window.resets_at?;
    Some(if at <= now {
        "resets now".to_owned()
    } else if at - now < MINUTE {
        "Resets momentarily".to_owned()
    } else {
        format!("resets in {}", duration(at - now))
    })
}

/// Why an account shows no windows.
#[must_use]
pub fn notice(limits: &Limits) -> Option<String> {
    if limits.needs_access {
        return Some("Allow usage access to show this agent's limits.".to_owned());
    }
    if let Some((reason, message)) = &limits.unavailable {
        let fallback = match reason.as_str() {
            "unsupported" => Some("This account has no subscription limits."),
            "probeFailed" => Some("Could not read limits."),
            _ => None,
        };
        if let Some(fallback) = fallback {
            return Some(message.clone().unwrap_or_else(|| fallback.to_owned()));
        }
    }
    (limits.windows.is_empty()).then(|| "No limits reported.".to_owned())
}

/// How much a window worries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Warning,
    Error,
}

fn tone(left: u8, runs_out: bool) -> Tone {
    if left <= 10 {
        Tone::Error
    } else if left <= 20 || runs_out {
        Tone::Warning
    } else {
        Tone::Plain
    }
}

/// One session or week row of the details card (`ThreadDetailsUsage.tsx`).
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Unique among the card's rows.
    pub key: String,
    /// The window's name, as the server gave it.
    pub label: String,
    pub weekly: bool,
    /// The login a row of a pool's week is of: its name, or else the letters of its address.
    pub who: Option<String>,
    pub left: u8,
    /// The colour of the number, by what is left alone.
    pub tone: Tone,
    /// Spent faster than the time goes, so that it runs out before the reset.
    pub ahead: bool,
    /// `Session: 62% left`, `… across 3 accounts` for a pool.
    pub title: String,
    /// The login or account, where the row has one to tell.
    pub account: Option<String>,
    /// `On pace · 40% of the window left`
    pub pace: Option<String>,
    /// `Resets in 2h 5m`, and when.
    pub reset: Option<(String, Millis)>,
    /// `runs out in about 40m`; the web app's card does not say it.
    pub runs_out: Option<String>,
    /// `From Proxy, Signed-in accounts`
    pub from: Option<String>,
}

impl Row {
    /// What a screen reader says, with the time of the reset as `at` writes it.
    #[must_use]
    pub fn spoken(&self, at: impl Fn(Millis) -> String) -> String {
        let mut parts = vec![self.title.clone()];
        parts.extend(self.timing(at));
        parts.extend(self.runs_out.clone());
        parts.extend(self.account.clone());
        parts.join(". ")
    }

    /// The lines on pace, reset and source.
    #[must_use]
    pub fn timing(&self, at: impl Fn(Millis) -> String) -> Vec<String> {
        let reset = (self.reset.as_ref()).map(|(words, then)| format!("{words} · {}", at(*then)));
        [self.pace.clone(), reset, self.from.clone()]
            .into_iter()
            .flatten()
            .collect()
    }
}

/// What the folding row of a group says while it is shut.
#[derive(Clone, Debug, PartialEq)]
pub struct Shut {
    /// The name of the group's week, where it has one: the group is then shut until opened.
    pub weekly: Option<String>,
    /// Name, share left and colour of the windows it shows.
    pub shares: Vec<(String, u8, Tone)>,
    /// How many more there are.
    pub more: usize,
}

/// The windows of one provider, or of one quota of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// What the fold is remembered by.
    pub key: String,
    /// The provider's or login's name.
    pub label: String,
    /// The quota's name.
    pub account: Option<String>,
    /// How many logins are pooled.
    pub accounts: usize,
    /// Its rows stand by themselves, without a row that folds them.
    pub plain: bool,
    pub shut: Shut,
    pub rows: Vec<Row>,
}

/// The session and week rows of a thread's details card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    /// The server may not read the sign-in until the user allows it: a row that says so.
    pub needs_access: bool,
    /// Why there are no windows: a row "Unavailable".
    pub unavailable: Option<String>,
    /// All groups are of one provider, whose name the folding row then leaves out.
    pub one_provider: bool,
    pub groups: Vec<Group>,
}

struct Pooled {
    left: u8,
    pace: Option<Pace>,
    time_left: Option<u8>,
    /// Logins of the provider, with this window or not.
    columns: usize,
    members: Vec<Segment>,
}

/// A window of the card before it is read: of the thread's login, of a quota, or of a pool.
struct Entry {
    key: String,
    driver: String,
    account: Option<String>,
    window: Window,
    pool: Option<Pooled>,
}

/// A window at a moment (`limitReading`).
struct Moment {
    left: u8,
    pace: Option<Pace>,
    time_left: Option<u8>,
    /// Which login's reset comes next, in a pool.
    next: Option<usize>,
    ahead: bool,
}

/// How much of the window's time is left, in a hundred.
#[must_use]
pub fn time_left(window: &Window, now: Millis) -> Option<u8> {
    elapsed(window, now).map(|gone| percent(round((1.0 - gone) * 100.0)))
}

/// Whether the window is spent faster than it elapses.
#[must_use]
pub fn pace(window: &Window, now: Millis) -> Option<Pace> {
    elapsed(window, now).map(|gone| pace_of(window.used, gone))
}

fn read_window(window: &Window, pool: Option<&Pooled>, now: Millis) -> Moment {
    let Some(pool) = pool else {
        let pace = pace(window, now);
        let time = time_left(window, now);
        let left = left(window);
        return Moment {
            left,
            pace,
            time_left: time,
            next: None,
            ahead: ahead(pace, left, time),
        };
    };
    // The week of several logins counts each of them once.
    let mut left = pool.left;
    if window.kind == Kind::Weekly && pool.columns > 1 {
        let used: f64 = pool.members.iter().map(|one| one.window.used).sum();
        #[expect(clippy::cast_precision_loss, reason = "a few logins")]
        let mean = used / pool.members.len() as f64;
        left = percent(round(100.0 - mean));
    }
    let pooled = pool.members.len() > 1;
    let next = { pool.members.iter().enumerate() }
        .filter(|(_, one)| one.window.resets_at.is_some_and(|at| at > now))
        .filter(|(_, one)| !pooled || one.restores > 0)
        .min_by_key(|(_, one)| one.window.resets_at)
        .map(|(at, _)| at);
    let until = next.and_then(|at| time_left(&pool.members[at].window, now));
    Moment {
        left,
        pace: pool.pace,
        time_left: pool.time_left,
        next,
        ahead: ahead(pool.pace, left, until),
    }
}

/// A pooled limit can be ahead on average but refill before it runs out.
fn ahead(pace: Option<Pace>, left: u8, until_reset: Option<u8>) -> bool {
    pace == Some(Pace::Ahead)
        && left > 0
        && until_reset.is_some_and(|until| left < until && until < 100)
}

/// The two letters of a name that is an address.
fn letters(name: &str) -> String {
    let mut parts = name.split('@');
    let mut first = || parts.next().and_then(|one| one.chars().next());
    let both: String = [first(), first()].into_iter().flatten().collect();
    both.to_uppercase()
}

fn row(
    key: String,
    window: &Window,
    pool: Option<&Pooled>,
    member: Option<&Segment>,
    account: Option<&str>,
    now: Millis,
) -> Row {
    let read = read_window(window, pool, now);
    let accounts = pool.map_or(1, |pool| pool.members.len());
    // The logins a pool or a row of its week is read from.
    let from: Vec<&Segment> = match (member, pool) {
        (Some(one), _) => vec![one],
        (None, Some(pool)) => pool.members.iter().collect(),
        (None, None) => Vec::new(),
    };
    let mut sources: Vec<&str> = Vec::new();
    for one in from.iter().filter(|one| !one.signed_in) {
        if !one.place.is_empty() && !sources.contains(&one.place.as_str()) {
            sources.push(&one.place);
        }
    }
    if from.iter().any(|one| one.signed_in) {
        sources.push("Signed-in accounts");
    }
    let (who, identity) = member.map_or((None, None), |one| match &one.name {
        Some(name) if !name.contains('@') => (Some(name.clone()), Some(name.clone())),
        name => {
            let letters = name
                .as_deref()
                .map(letters)
                .or_else(|| one.initials.clone());
            let said = letters.as_ref().map(|letters| format!("Account {letters}"));
            (letters, said)
        }
    });
    let next = match (pool, read.next) {
        (Some(pool), next) => next.map(|at| &pool.members[at]),
        (None, _) => None,
    };
    let resets_at = match pool {
        Some(_) => next.and_then(|one| one.window.resets_at),
        None => window.resets_at,
    };
    let reset = resets_at.filter(|at| *at > now).map(|at| {
        let length = duration(at - now);
        let words = match next {
            Some(one) if accounts > 1 => format!("+{}% in {length}", one.restores),
            _ => format!("Resets in {length}"),
        };
        (words, at)
    });
    let pace = read.pace.zip(read.time_left).map(|(pace, time)| {
        let words = match pace {
            Pace::Ahead => "Ahead of pace",
            Pace::On => "On pace",
            Pace::Under => "Under pace",
        };
        format!("{words} · {time}% of the window left")
    });
    let mut title = format!("{}: {}", window.label, share_words(read.left));
    if accounts > 1 {
        title = format!("{title} across {accounts} accounts");
    }
    Row {
        key,
        label: window.label.clone(),
        weekly: window.kind == Kind::Weekly,
        who,
        left: read.left,
        tone: tone(read.left, false),
        ahead: read.ahead,
        title,
        account: identity.or_else(|| account.map(str::to_owned)),
        pace,
        reset,
        runs_out: pool.is_none().then(|| runs_out_in(window, now)).flatten(),
        from: (!sources.is_empty()).then(|| format!("From {}", sources.join(", "))),
    }
}

/// When, as the line of a reset says it, on this computer's clock (`formatUpcomingTimestamp`).
#[must_use]
pub fn clock_time(then: Millis, now: Millis) -> String {
    upcoming(then, now, &TimeZone::system())
}

/// Which hub accounts serve a model: those that list it, else every account of the driver
/// (`hubRoutes`).
pub(crate) fn routes<'a>(
    sources: &'a [Value],
    driver: &'a str,
    model: Option<&str>,
) -> impl Fn(&Value) -> bool + 'a {
    // The mark of a long context is no part of the id a hub routes, nor is how hard to think.
    let full = model.map(|model| {
        let cut = model.len().saturating_sub(4);
        match model.get(cut..) {
            Some(mark) if mark.eq_ignore_ascii_case("[1m]") => &model[..cut],
            _ => model,
        }
        .to_owned()
    });
    let base = full.as_deref().map(|full| {
        let open = full.strip_suffix(')').and_then(|rest| {
            let after = rest.rfind(')').map_or(0, |at| at + 1);
            rest[after..].find('(').map(|at| after + at)
        });
        open.map_or(full, |at| &full[..at]).to_owned()
    });
    fn serves(account: &Value, id: &str) -> bool {
        list(account, "models").iter().any(|one| one == id)
    }
    let all = || sources.iter().flat_map(|source| list(source, "accounts"));
    let slug = match &base {
        Some(base) if all().any(|one| serves(one, base)) => Some(base.clone()),
        _ => full,
    };
    let listed = move |account: &Value| slug.as_deref().is_some_and(|slug| serves(account, slug));
    let serving: Vec<String> = all()
        .filter(|one| listed(one))
        .map(|one| text(one, "driver"))
        .collect();
    move |account| {
        let own = account["driver"] == driver;
        match account["models"].as_array() {
            // No model is listed by any: an id such as "opus" is an alias no hub lists.
            models if serving.is_empty() => own && models.is_none_or(|all| !all.is_empty()),
            Some(_) => listed(account),
            // Its models could not be read, so it may serve this one too.
            None => own || serving.iter().any(|one| account["driver"] == one.as_str()),
        }
    }
}

/// The pooled accounts of `sources`, the hubs a login without limits of its own is sent to
/// (`hubPool`).
fn hub_pool(
    config: &Value,
    sources: &[Value],
    driver: &str,
    model: Option<&str>,
    now: Millis,
) -> Option<Vec<Entry>> {
    let routes = routes(sources, driver, model);
    let routed: Vec<Value> = sources
        .iter()
        .map(|source| {
            let mut source = source.clone();
            if let Some(accounts) = source["accounts"].as_array_mut() {
                accounts.retain(|one| routes(one));
            }
            source
        })
        .collect();
    let readable: Vec<&Value> = routed
        .iter()
        .flat_map(|source| list(source, "accounts"))
        .filter(|one| limits(&one["usageLimits"]).is_some_and(|one| notice(&one).is_none()))
        .collect();
    if readable.is_empty() {
        return None;
    }
    // A signed-in login joins the pool only as a fresher reading of an account the hub routes to.
    let signed_in: Vec<&Value> = list(config, "providers")
        .iter()
        .filter(|provider| {
            let auth = &provider["auth"];
            readable.iter().any(|account| {
                account["driver"] == provider["driver"]
                    && account["workspaceId"] == auth["workspaceId"]
                    && account["email"].as_str().is_some_and(|email| {
                        auth["email"]
                            .as_str()
                            .is_some_and(|own| own.to_lowercase() == email.to_lowercase())
                    })
            })
        })
        .collect();
    let built = serde_json::json!({"providers": signed_in, "usageLimitSources": routed});
    let place = Place {
        id: "thread-details",
        label: "",
        config: &built,
    };
    let view = pools::read(&[place], &[], now);
    if view.pools.is_empty() {
        return None;
    }
    let entries = view.pools.into_iter().flat_map(|pool| {
        let driver = pool.driver;
        pool.windows.into_iter().map(move |one| {
            let columns = one.columns.len();
            let members = one.columns.into_iter().filter_map(|column| match column {
                Column::Segment(segment) => Some(*segment),
                Column::Cap(_) | Column::Empty => None,
            });
            Entry {
                key: one.key,
                driver: driver.clone(),
                account: None,
                window: Window {
                    id: one.id,
                    kind: one.kind,
                    label: one.name,
                    used: f64::from(100 - one.remaining),
                    resets_at: None,
                    minutes: None,
                },
                pool: Some(Pooled {
                    left: one.remaining,
                    pace: one.pace,
                    time_left: one.time_left,
                    columns,
                    members: members.collect(),
                }),
            }
        })
    });
    Some(entries.collect())
}

/// The session and week rows of the card for a thread on `instance` with `model`
/// (`resolveThreadDetailsLimits` and `ThreadDetailsUsage`). Only this login's numbers, or else
/// those of the hubs it goes through. None where the server never reported limits.
#[must_use]
pub fn details(
    reading: &Reading,
    config: &Value,
    instance: &str,
    model: Option<&str>,
    now: Millis,
) -> Option<Details> {
    let account = reading.account(instance);
    let driver = account.map_or("", |account| account.driver.as_str());
    let own = account.and_then(|account| account.limits.clone());
    let mut details = Details::default();
    let mut entries = Vec::new();
    if let Some((account, mut own)) = account.zip(own.clone()) {
        if account.driver == "antigravity" {
            own.windows.sort_by(|a, b| pools::compare(driver, a, b));
        }
        let why = notice(&own);
        // Another hub's accounts are not the ones this login spends (`instanceHubs`).
        let hubs: Vec<Value> = account
            .endpoint
            .as_deref()
            .map_or_else(Vec::new, |endpoint| {
                let sources = list(config, "usageLimitSources").iter();
                sources
                    .filter(|source| source["origin"] == endpoint)
                    .cloned()
                    .collect()
            });
        let pool = (why.is_some() && !hubs.is_empty())
            .then(|| hub_pool(config, &hubs, driver, model, now))
            .flatten();
        match pool {
            Some(pool) => entries = pool,
            None => {
                details.needs_access = own.needs_access;
                details.unavailable = why.clone().filter(|_| !own.needs_access);
                if why.is_none() {
                    entries.extend(own.windows.into_iter().map(|window| Entry {
                        key: window.id.clone(),
                        driver: driver.to_owned(),
                        account: None,
                        window,
                        pool: None,
                    }));
                }
            }
        }
    }
    let quotas = reading.quotas.iter().filter(|one| one.instance == instance);
    let mut quoted = false;
    for (index, quota) in quotas.enumerate() {
        for window in &quota.windows {
            quoted = true;
            entries.push(Entry {
                key: format!("quota-{index}-{}", window.id),
                driver: driver.to_owned(),
                account: Some(quota.label.clone()),
                window: window.clone(),
                pool: None,
            });
        }
    }
    if quoted {
        details.unavailable = None;
    }
    if own.is_none() && !quoted {
        return None;
    }
    // By provider and quota, in the order they come.
    let mut groups: Vec<Vec<Entry>> = Vec::new();
    for entry in entries {
        let same = |group: &&mut Vec<Entry>| {
            (group.first())
                .is_some_and(|one| one.driver == entry.driver && one.account == entry.account)
        };
        match groups.iter_mut().find(same) {
            Some(group) => group.push(entry),
            None => groups.push(vec![entry]),
        }
    }
    let drivers: Vec<&str> = (groups.iter())
        .filter_map(|group| group.first())
        .map(|one| one.driver.as_str())
        .collect();
    details.one_provider = drivers.windows(2).all(|two| two[0] == two[1]) && !drivers.is_empty();
    let alone = groups.len() == 1;
    details.groups = { groups.iter() }
        .filter_map(|entries| group(entries, account, alone, now))
        .collect();
    Some(details)
}

fn group(entries: &[Entry], provider: Option<&Account>, alone: bool, now: Millis) -> Option<Group> {
    let first = entries.first()?;
    let own = provider.is_some_and(|one| one.driver == first.driver);
    let count = first.pool.as_ref().map_or(1, |pool| pool.columns);
    // Only Claude's own windows tell its general week from a model's by the id.
    let weeklies: Vec<&Entry> = entries
        .iter()
        .filter(|one| {
            one.window.kind == Kind::Weekly
                && (one.account.is_some()
                    || one.driver != "claudeAgent"
                    || one.window.id == "seven_day")
        })
        .collect();
    let weekly = weeklies.first().copied();
    let shown: Vec<&Entry> = match weekly {
        Some(weekly) => vec![weekly],
        None => entries
            .iter()
            .take(if entries.len() > 3 { 2 } else { 3 })
            .collect(),
    };
    let more = weekly.map_or(entries.len(), |_| weeklies.len()) - shown.len();
    let shares = shown.iter().map(|one| {
        let read = read_window(&one.window, one.pool.as_ref(), now);
        (
            one.window.label.clone(),
            read.left,
            tone(read.left, read.ahead),
        )
    });
    let shut = Shut {
        weekly: weekly.map(|one| one.window.label.clone()),
        shares: shares.collect(),
        more,
    };
    let rows = entries.iter().flat_map(|entry| {
        let account = entry.account.as_deref();
        let weekly = entry.window.kind == Kind::Weekly;
        match &entry.pool {
            // The week of several logins has a row for each.
            Some(pool) if weekly && pool.columns > 1 => (pool.members.iter().enumerate())
                .map(|(at, one)| {
                    let key = format!("{}-{at}", entry.key);
                    row(key, &one.window, None, Some(one), account, now)
                })
                .collect(),
            pool => vec![row(
                entry.key.clone(),
                &entry.window,
                pool.as_ref(),
                None,
                account,
                now,
            )],
        }
    });
    let named = provider
        .filter(|_| own && first.pool.is_none())
        .map(|one| one.name.clone())
        .filter(|name| !name.is_empty());
    let label = named.unwrap_or_else(|| match first.driver.as_str() {
        "" => "Usage limits".to_owned(),
        driver => driver_name(driver).to_owned(),
    });
    Some(Group {
        key: serde_json::json!([first.driver, first.account]).to_string(),
        label,
        account: first.account.clone(),
        accounts: count,
        plain: alone
            && first.account.is_none()
            && count == 1
            && (first.pool.is_none() || own)
            && entries.len() <= 2,
        shut,
        rows: rows.collect(),
    })
}

/// Lower case, with each run of other signs as one `_`.
fn token(name: &str) -> String {
    let mut out = String::new();
    for sign in name.to_lowercase().chars() {
        if sign.is_ascii_alphanumeric() {
            out.push(sign);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out
}

/// A session under a quarter left (`resolveLowLimitSignal`).
#[derive(Clone, Debug, PartialEq)]
pub struct Low {
    /// What a dismissal is remembered by, until the window resets.
    pub key: String,
    pub driver: String,
    pub window: Window,
    /// When the usage was read.
    pub checked_at: Millis,
}

const LOW: u8 = 25;

fn low_window(window: &Window) -> bool {
    left(window) < LOW
}

/// The session window of an account's own login, else its shortest window.
#[must_use]
pub fn own_session(account: &Account) -> Option<&Window> {
    let limits = account.limits.as_ref()?;
    if notice_of_report(limits).is_some() {
        return None;
    }
    limits.windows.iter().min_by_key(|window| window.kind)
}

/// `usageLimits.ts`' own `limitsNotice`, which does not know of usage access.
fn notice_of_report(limits: &Limits) -> Option<()> {
    let unavailable = limits
        .unavailable
        .as_ref()
        .is_some_and(|(reason, _)| reason == "unsupported" || reason == "probeFailed");
    (unavailable || limits.windows.is_empty()).then_some(())
}

/// The accounts of a driver that have limits, one for each login, the freshest reading of it.
fn logins<'a>(reading: &'a Reading, driver: &str) -> Vec<&'a Account> {
    let mut logins: Vec<&Account> = Vec::new();
    let usable = reading.accounts.iter().filter(|one| {
        one.driver == driver
            && one.enabled
            && one.installed
            && one.available
            && one
                .limits
                .as_ref()
                .is_some_and(|limits| notice_of_report(limits).is_none())
    });
    for account in usable {
        let same = logins.iter_mut().find(|other| {
            !account.email.trim().is_empty()
                && other
                    .email
                    .trim()
                    .eq_ignore_ascii_case(account.email.trim())
                && other.workspace == account.workspace
        });
        match same {
            Some(other) => {
                let checked = |one: &Account| one.limits.as_ref().map(|limits| limits.checked_at);
                if checked(account) > checked(other) {
                    *other = account;
                }
            }
            None => logins.push(account),
        }
    }
    logins
}

/// How big a plan is among those of its driver, where the providers have said.
fn capacity(account: &Account, kind: Kind) -> Option<f64> {
    let plan = account.plan.as_str();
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

struct Pool<'a> {
    key: String,
    members: Vec<(&'a Account, Window)>,
}

/// When a session that a spent week blocks can be used again, if the clocks tell.
fn opens_again(weekly: &Window, session: &Window, cutoff: Millis) -> Option<Millis> {
    let weekly_reset = weekly.resets_at.filter(|at| *at > cutoff)?;
    let session_reset = session.resets_at.filter(|at| *at > cutoff)?;
    if session_reset > weekly_reset && session.used >= 100.0 {
        return Some(session_reset);
    }
    Some(weekly_reset)
}

/// The windows of several logins as one each: the used share weighted by the size of their plans,
/// with the earliest reset.
fn pooled(accounts: &[&Account], now: Millis) -> Vec<Window> {
    let mut pools: Vec<Pool<'_>> = Vec::new();
    for &account in accounts {
        let Some(limits) = &account.limits else {
            continue;
        };
        for reported in &limits.windows {
            // Claude's weekly window, or Codex', spent: its session is spent too.
            let spent = |window: &&Window| {
                window.used >= 100.0
                    && match account.driver.as_str() {
                        "claudeAgent" => window.id == "seven_day",
                        "codex" => window.kind == Kind::Weekly,
                        _ => false,
                    }
            };
            let blocked = (reported.kind == Kind::Session)
                .then(|| limits.windows.iter().find(spent))
                .flatten();
            let mut window = reported.clone();
            if let Some(weekly) = blocked {
                window.used = 100.0;
                window.minutes = None;
                window.resets_at = opens_again(weekly, reported, limits.checked_at.max(now));
            }
            let slot = format!("{:?}:{}", window.kind, window.id);
            let mut key = if account.driver == "codex" && window.id != "individual" {
                format!("{:?}", window.kind)
            } else {
                slot.clone()
            };
            let has = |pool: &Pool<'_>| {
                pool.members
                    .iter()
                    .any(|(other, _)| other.instance == account.instance)
            };
            if pools.iter().any(|pool| pool.key == key && has(pool)) {
                key = slot;
            }
            match pools.iter_mut().find(|pool| pool.key == key) {
                Some(pool) => pool.members.push((account, window)),
                None => pools.push(Pool {
                    key,
                    members: vec![(account, window)],
                }),
            }
        }
    }
    let mut windows: Vec<Window> = pools
        .into_iter()
        .map(|pool| {
            let first = &pool.members[0].1;
            let weights: Vec<Option<f64>> = pool
                .members
                .iter()
                .map(|(account, _)| capacity(account, first.kind))
                .collect();
            let known = weights.iter().all(Option::is_some);
            let weights = weights
                .iter()
                .map(|weight| weight.filter(|_| known).unwrap_or(1.0));
            let (mut used, mut total) = (0.0, 0.0);
            for ((_, window), weight) in pool.members.iter().zip(weights) {
                used += window.used * weight;
                total += weight;
            }
            let resets = pool
                .members
                .iter()
                .filter_map(|(_, window)| window.resets_at);
            Window {
                id: first.id.clone(),
                kind: first.kind,
                label: first.label.clone(),
                used: 100.0 - round(100.0 - (used / total).clamp(0.0, 100.0)),
                resets_at: resets.min(),
                minutes: None,
            }
        })
        .collect();
    windows.sort_by_key(|window| window.kind);
    windows
}

/// Whether a thread that started with the account `own` can go on with `chosen` in the same session.
/// Else the next message hands it over, and until then the limits that count are its own account's
/// (`resolveComposerProviderSelection`).
#[must_use]
pub fn goes_on_with(config: &Value, own: &str, chosen: &str) -> bool {
    let find = |id: &str| {
        list(config, "providers")
            .iter()
            .find(|one| one["instanceId"] == id)
    };
    if own == chosen {
        return true;
    }
    let (Some(own), Some(chosen)) = (find(own), find(chosen)) else {
        return false;
    };
    let session = &own["continuation"]["groupKey"];
    own["driver"] == chosen["driver"]
        && chosen["enabled"] == true
        && chosen["availability"] != "unavailable"
        && if session.is_string() {
            *session == chosen["continuation"]["groupKey"]
        } else {
            // Without it, one's history must not get into another profile of Google's.
            own["driver"] != "antigravity"
        }
}

/// The notice for the thread's provider and model, when its session is under a quarter left.
#[must_use]
pub fn low(reading: &Reading, instance: &str, model: Option<&str>, now: Millis) -> Option<Low> {
    let account = reading.account(instance)?;
    let driver = account.driver.as_str();
    let logins = logins(reading, driver);
    let past = |window: &Window| window.resets_at.is_some_and(|at| at <= now);
    let (window, checked_at) = if logins.len() <= 1
        && let Some(window) = own_session(account)
    {
        let checked = account.limits.as_ref().map(|limits| limits.checked_at);
        (window.clone(), checked)
    } else {
        // Of Claude's weekly windows, the one of the chosen model stands for the whole week.
        let selected = format!("_{}_", token(model.unwrap_or_default()));
        let scoped: Vec<String> = logins
            .iter()
            .filter_map(|one| one.limits.as_ref())
            .flat_map(|limits| &limits.windows)
            .filter(|window| {
                driver == "claudeAgent"
                    && window
                        .id
                        .strip_prefix("seven_day_")
                        .is_some_and(|scope| selected.contains(&format!("_{scope}_")))
            })
            .map(|window| window.id.clone())
            .collect();
        let applies = |window: &Window| {
            !past(window)
                && (driver != "claudeAgent"
                    || if window.id.starts_with("seven_day_") {
                        scoped.contains(&window.id)
                    } else {
                        window.id != "seven_day" || scoped.is_empty()
                    })
        };
        let applicable: Vec<Account> = logins
            .iter()
            .map(|one| {
                let mut one = (*one).clone();
                if let Some(limits) = &mut one.limits {
                    limits.windows.retain(applies);
                }
                one
            })
            .collect();
        let applicable: Vec<&Account> = applicable.iter().collect();
        let window = pooled(&applicable, now).into_iter().min_by_key(left)?;
        let checked = logins
            .iter()
            .filter_map(|one| one.limits.as_ref())
            .map(|limits| limits.checked_at)
            .max();
        (window, checked)
    };
    if !low_window(&window) || past(&window) {
        return None;
    }
    Some(Low {
        key: format!("{instance}\u{0}{}", window.id),
        driver: driver.to_owned(),
        window,
        checked_at: checked_at?,
    })
}

/// Another ready provider to move to: of another driver, whose session is not low; the one that ran
/// the most recent threads first (`recent` counts them by instance), then the roomiest.
#[must_use]
pub fn switch_to<'a>(
    reading: &'a Reading,
    current: &str,
    recent: impl Fn(&str) -> usize,
) -> Option<&'a Account> {
    let driver = &reading.account(current)?.driver;
    let mut candidates: Vec<(&Account, usize, i16)> = reading
        .accounts
        .iter()
        .filter(|one| {
            one.driver != *driver
                && one.enabled
                && one.installed
                && one.ready
                && one.available
                && one.has_models
        })
        .filter_map(|one| {
            let window = own_session(one);
            if window.is_some_and(low_window) {
                return None;
            }
            let remaining = window.map_or(-1, |window| i16::from(left(window)));
            Some((one, recent(&one.instance), remaining))
        })
        .collect();
    candidates.sort_by_key(|(_, threads, remaining)| std::cmp::Reverse((*threads, *remaining)));
    candidates.first().map(|(account, _, _)| *account)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const NOW: Millis = 1_797_854_400_000;

    fn at(minutes: i64) -> String {
        jiff::Timestamp::from_millisecond(NOW + minutes * MINUTE)
            .expect("a time")
            .to_string()
    }

    #[test]
    fn a_time_is_written_in_two_units() {
        assert_eq!(duration(0), "0m");
        assert_eq!(duration(1), "1m");
        assert_eq!(duration(2 * HOUR + 5 * MINUTE), "2h 5m");
        assert_eq!(duration(3 * DAY + 4 * HOUR), "3d 4h");
    }

    #[test]
    fn a_thread_goes_on_only_with_an_account_of_the_same_session() {
        let one = |id: &str, driver: &str, group: Option<&str>| {
            json!({"instanceId": id, "driver": driver, "enabled": id != "off",
                "continuation": {"groupKey": group}})
        };
        let config = json!({"providers": [
            one("work", "claudeAgent", Some("home")),
            one("spare", "claudeAgent", Some("home")),
            one("other", "claudeAgent", Some("elsewhere")),
            one("off", "claudeAgent", Some("home")),
            one("codex", "codex", Some("home")),
            one("google", "antigravity", None),
            one("google_two", "antigravity", None),
        ]});
        let goes = |own: &str, chosen: &str| goes_on_with(&config, own, chosen);
        assert!(goes("work", "work") && goes("work", "spare"));
        assert!(!goes("work", "other") && !goes("work", "off") && !goes("work", "codex"));
        assert!(goes("google", "google") && !goes("google", "google_two"));
        assert!(goes("gone", "gone") && !goes("gone", "work"));
    }

    #[test]
    fn two_logins_of_one_driver_are_pooled() {
        let account = |instance: &str, email: &str, used: u8| {
            json!({"instanceId": instance, "driver": "claudeAgent", "enabled": true,
                "installed": true, "status": "ready", "auth": {"email": email},
                "usageLimits": {"checkedAt": at(-1), "windows": [
                    {"id": "five_hour", "kind": "session", "label": "Session",
                     "usedPercent": used, "resetsAt": at(60), "windowDurationMins": 300}]}})
        };
        let one = json!({"providers": [account("a", "a@x", 90)]});
        let reading = Reading::read(&one);
        assert_eq!(
            low(&reading, "a", None, NOW).map(|low| left(&low.window)),
            Some(10)
        );
        // The second login has room, so together they are not low.
        let two = json!({"providers": [account("a", "a@x", 90), account("b", "b@x", 0)]});
        let reading = Reading::read(&two);
        assert_eq!(low(&reading, "a", None, NOW), None);
        // Twice the same login is one.
        let same = json!({"providers": [account("a", "a@x", 90), account("b", "a@x", 90)]});
        let reading = Reading::read(&same);
        assert!(low(&reading, "a", None, NOW).is_some());
    }

    #[test]
    fn upstreams_own_code_says_the_same() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/limits.json"))
                .expect("recorded answers");
        let now = recorded["now"].as_i64().expect("a time");
        for one in recorded["answers"].as_array().expect("cases") {
            let name = one["name"].as_str().expect("a name");
            let reading = Reading::read(&one["config"]);
            let instance = one["config"]["providers"][0]["instanceId"]
                .as_str()
                .expect("an id");
            let model = one["model"].as_str();
            let ours = low(&reading, instance, model, now).map(|low| {
                json!({"window": low.window.id, "left": left(&low.window),
                    "resetsAt": low.window.resets_at, "checkedAt": low.checked_at})
            });
            assert_eq!(ours.unwrap_or(Value::Null), one["low"], "{name}: low");
            let ours = switch_to(&reading, instance, |_| 0).map(|account| account.instance.clone());
            assert_eq!(json!(ours), one["switchTo"], "{name}: switch");
        }
    }

    #[test]
    fn the_cards_rows_are_those_of_the_redesigned_card() {
        let recorded: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/details_limits.json"
        ))
        .expect("recorded answers");
        let now = recorded["now"].as_i64().expect("a time");
        for one in recorded["answers"].as_array().expect("cases") {
            let name = one["name"].as_str().expect("a name");
            use_consumed(one["showUsed"] == true);
            let reading = Reading::read(&one["config"]);
            let instance = one["instance"].as_str().expect("an id");
            let model = one["model"].as_str();
            let ours = details(&reading, &one["config"], instance, model, now);
            let ours = ours.as_ref().map_or(Value::Null, written);
            assert_eq!(ours, one["card"], "{name}");
        }
        use_consumed(false);
    }

    /// The rows as the recording writes them.
    fn written(details: &Details) -> Value {
        let tone = |tone: Tone| match tone {
            Tone::Plain => None,
            Tone::Warning => Some("warning"),
            Tone::Error => Some("error"),
        };
        let groups: Vec<Value> = (details.groups.iter())
            .map(|group| {
                let shares: Vec<Value> = (group.shut.shares.iter())
                    .map(|(label, left, ink)| json!([label, left, tone(*ink)]))
                    .collect();
                let rows: Vec<Value> = (group.rows.iter())
                    .map(|row| {
                        let reset = row.reset.as_ref().map(|(words, at)| json!([words, at]));
                        json!({"label": row.label, "weekly": row.weekly, "who": row.who,
                            "left": row.left, "tone": tone(row.tone), "ahead": row.ahead,
                            "title": row.title, "account": row.account, "pace": row.pace,
                            "reset": reset, "from": row.from})
                    })
                    .collect();
                json!({"key": group.key, "label": group.label, "account": group.account,
                    "accounts": group.accounts, "plain": group.plain,
                    "shut": {"weekly": group.shut.weekly, "shares": shares,
                             "more": group.shut.more},
                    "rows": rows})
            })
            .collect();
        json!({"access": details.needs_access, "unavailable": details.unavailable,
            "oneProvider": details.one_provider, "groups": groups})
    }
}
