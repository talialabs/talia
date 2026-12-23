//! What the providers say about their subscription limits, read from `server.getConfig`, as the web
//! app's details card and its "usage low" notice show it (`usageLimits.ts`,
//! `ThreadDetailsUsage.logic.ts`). Recorded from upstream's own code by
//! `tests/upstream/limits.mjs`.
//!
//! Not read: accounts pooled by a usage hub (`usageLimitSources` of kind `cliproxy`), and the
//! order of Antigravity's windows.

use serde_json::Value;
use std::cell::Cell;

use crate::time::{Millis, millis};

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

/// One window of the card.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    /// Unique among the card's tiles.
    pub key: String,
    /// The label on the tile: a model's weekly window has the model's name alone.
    pub label: String,
    pub left: u8,
    pub tone: Tone,
    pub runs_out: bool,
    /// `runs out in about 40m`.
    pub runs_out_text: Option<String>,
    /// `2h 5m`, the time until it resets.
    pub resets_in: Option<String>,
    /// It takes a row of its own.
    pub wide: bool,
    /// What the pointer over it says, a line each.
    pub detail: Vec<String>,
    /// What a screen reader says.
    pub spoken: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub driver: String,
    pub label: String,
    pub tiles: Vec<Tile>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Card {
    /// One row instead of tiles: `Unavailable`, or `Not linked` for a custom endpoint.
    Status { value: &'static str, notice: String },
    /// `hidden` windows stand behind "Show N more".
    Tiles { groups: Vec<Group>, hidden: usize },
}

struct Candidate<'a> {
    key: String,
    driver: &'a str,
    window: &'a Window,
    account_label: Option<&'a str>,
    runs_out: bool,
}

impl Candidate<'_> {
    fn weight(&self) -> (u8, bool) {
        (left(self.window), !self.runs_out)
    }
}

/// Whether a window meters the model; none when nothing tells.
fn meters(driver: &str, window: &Window, model: Option<&str>) -> Option<bool> {
    let model = model?;
    match window.id.strip_prefix("seven_day_") {
        Some(scope) if driver == "claudeAgent" => {
            Some(format!("_{}_", token(model)).contains(&format!("_{scope}_")))
        }
        _ => Some(true),
    }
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

/// The rows shown before "Show N more": those that meter the thread's model, else the two nearest
/// their limit, one for each period. A row near its limit or running out always shows.
fn shown(rows: &[Candidate<'_>], model: Option<&str>) -> Vec<bool> {
    let meters: Vec<Option<bool>> = rows
        .iter()
        .map(|row| meters(row.driver, row.window, model))
        .collect();
    let known = !meters.contains(&None) && meters.contains(&Some(true));
    let mut kept = if known {
        meters.iter().map(|one| *one == Some(true)).collect()
    } else {
        let mut nearest: Vec<usize> = (0..rows.len()).collect();
        nearest.sort_by_key(|&index| left(rows[index].window));
        let first_of_its_kind = |&index: &usize| {
            let kind = rows[index].window.kind;
            nearest
                .iter()
                .find(|&&other| rows[other].window.kind == kind)
                == Some(&index)
        };
        let (per_period, rest): (Vec<usize>, Vec<usize>) =
            nearest.iter().partition(|&index| first_of_its_kind(index));
        let mut kept = vec![false; rows.len()];
        for index in per_period.into_iter().chain(rest).take(2) {
            kept[index] = true;
        }
        kept
    };
    for (index, row) in rows.iter().enumerate() {
        if tone(left(row.window), row.runs_out) != Tone::Plain {
            kept[index] = true;
        }
    }
    kept
}

fn tile(candidate: &Candidate<'_>, now: Millis) -> Tile {
    let window = candidate.window;
    let left = left(window);
    let runs_out = candidate.runs_out;
    let time_left = elapsed(window, now).map(|share| percent(round((1.0 - share) * 100.0)));
    let pace = elapsed(window, now).map(|share| pace_of(window.used, share));
    let runs_out_text = runs_out.then(|| runs_out_in(window, now)).flatten();
    let resets_in = window
        .resets_at
        .filter(|at| *at > now)
        .map(|at| duration(at - now));
    let reset = resets_in.as_ref().map(|left| format!("Resets in {left}"));
    let weekly = window.minutes.is_some_and(|minutes| minutes >= 24.0 * 60.0)
        || window.label.to_lowercase().contains("week");
    let model = (weekly && window.id.starts_with("seven_day_"))
        .then(|| model_of(&window.label))
        .flatten();
    let label = model.unwrap_or(&window.label).to_owned();
    let pace_words = pace.map(|pace| match pace {
        Pace::Ahead => "Ahead of pace",
        Pace::On => "On pace",
        Pace::Under => "Under pace",
    });
    let mut detail = vec![format!("{}: {}", window.label, share_words(left))];
    detail.extend(candidate.account_label.map(str::to_owned));
    detail.extend(runs_out_text.clone());
    detail.extend(pace_words.map(str::to_owned));
    detail.extend(time_left.map(|share| format!("{share}% of the window left")));
    detail.extend(reset.clone());
    detail.push("Open usage".to_owned());
    let spoken = [
        Some(format!("{}: {}", window.label, share_words(left))),
        candidate.account_label.map(str::to_owned),
        runs_out_text.clone(),
        pace_words
            .filter(|_| runs_out_text.is_none())
            .map(str::to_owned),
        reset,
    ];
    let spoken: Vec<String> = spoken.into_iter().flatten().collect();
    Tile {
        key: candidate.key.clone(),
        wide: label.chars().count() > 9 || label.contains('·'),
        label,
        left,
        tone: tone(left, runs_out),
        runs_out,
        runs_out_text,
        resets_in,
        detail,
        spoken: spoken.join(", "),
    }
}

/// `Fable` of `Weekly · Fable`.
fn model_of(label: &str) -> Option<&str> {
    let start = label
        .get(..6)
        .filter(|word| word.eq_ignore_ascii_case("weekly"))?;
    let rest = label[start.len()..].trim_start().strip_prefix('·')?;
    let rest = rest.trim_start();
    (!rest.is_empty()).then_some(rest)
}

/// Why a provider with a custom endpoint has no pooled limits.
fn pool_notice(account: &Account) -> Option<String> {
    if !account.custom_endpoint || !account.email.trim().is_empty() {
        return None;
    }
    let name = if account.name.is_empty() {
        driver_name(&account.driver)
    } else {
        &account.name
    };
    Some(format!(
        "{name} runs through a custom endpoint. Add its usage provider in Settings → Providers → \
         Usage providers to see the limits of the accounts behind it."
    ))
}

/// The card's "Usage limits" for a thread on `instance` with `model`. `open` shows the folded rows.
#[must_use]
pub fn card(
    reading: &Reading,
    instance: &str,
    model: Option<&str>,
    open: bool,
    now: Millis,
) -> Card {
    let account = reading.account(instance);
    let own = account.and_then(|account| account.limits.as_ref());
    let own_notice = match own {
        Some(limits) => notice(limits),
        None => Some("This provider has not reported usage limits.".to_owned()),
    };
    let driver = account.map_or("", |account| account.driver.as_str());
    let candidate = |key: String, window, account_label| Candidate {
        key,
        driver,
        window,
        account_label,
        runs_out: left(window) > 0 && run_out(window, now).is_some(),
    };
    let windows = own.filter(|_| own_notice.is_none()).map(|own| &own.windows);
    let mut rows: Vec<Candidate<'_>> = windows
        .into_iter()
        .flatten()
        .map(|window| candidate(window.id.clone(), window, None))
        .collect();
    let quotas = reading.quotas.iter().filter(|one| one.instance == instance);
    let mut quota_rows = false;
    for (index, quota) in quotas.enumerate() {
        for window in &quota.windows {
            quota_rows = true;
            let key = format!("quota-{index}-{}", window.id);
            rows.push(candidate(key, window, Some(quota.label.as_str())));
        }
    }
    let pooled = own_notice
        .is_some()
        .then(|| account.and_then(pool_notice))
        .flatten();
    let status_notice = (!quota_rows)
        .then(|| pooled.clone().or_else(|| own_notice.clone()))
        .flatten();
    if status_notice.is_some() || rows.is_empty() {
        return Card::Status {
            value: if pooled.is_some() {
                "Not linked"
            } else {
                "Unavailable"
            },
            notice: status_notice.unwrap_or_else(|| "No usage windows reported.".to_owned()),
        };
    }
    let kept = shown(&rows, model);
    let hidden = kept.iter().filter(|kept| !**kept).count();
    let mut shown: Vec<&Candidate<'_>> = rows
        .iter()
        .zip(&kept)
        .filter(|(_, kept)| open || **kept)
        .map(|(row, _)| row)
        .collect();
    // Groups and their windows, the tightest first.
    shown.sort_by_key(|row| row.weight());
    let mut groups: Vec<Group> = Vec::new();
    for row in shown {
        let tile = tile(row, now);
        match groups.iter_mut().find(|group| group.driver == row.driver) {
            Some(group) => group.tiles.push(tile),
            None => groups.push(Group {
                driver: row.driver.to_owned(),
                label: match account {
                    Some(account) if !account.name.is_empty() => account.name.clone(),
                    _ => driver_name(row.driver).to_owned(),
                },
                tiles: vec![tile],
            }),
        }
    }
    Card::Tiles { groups, hidden }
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
    fn a_model_week_has_the_models_name() {
        assert_eq!(model_of("Weekly · Fable"), Some("Fable"));
        assert_eq!(model_of("Weekly"), None);
        assert_eq!(model_of("Sé"), None);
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
            for (key, open) in [("card", false), ("open", true)] {
                let ours = said(&card(&reading, instance, model, open, now));
                assert_eq!(ours, one[key], "{name}: {key}");
            }
            let ours = low(&reading, instance, model, now).map(|low| {
                json!({"window": low.window.id, "left": left(&low.window),
                    "resetsAt": low.window.resets_at, "checkedAt": low.checked_at})
            });
            assert_eq!(ours.unwrap_or(Value::Null), one["low"], "{name}: low");
            let ours = switch_to(&reading, instance, |_| 0).map(|account| account.instance.clone());
            assert_eq!(json!(ours), one["switchTo"], "{name}: switch");
        }
    }

    /// A card as the recording writes it.
    fn said(card: &Card) -> Value {
        match card {
            Card::Status { value, notice } => json!({"status": value, "notice": notice}),
            Card::Tiles { groups, hidden } => {
                let groups: Vec<Value> = groups
                    .iter()
                    .map(|group| {
                        let tiles: Vec<Value> = group
                            .tiles
                            .iter()
                            .map(|tile| {
                                let tone = match tile.tone {
                                    Tone::Plain => None,
                                    Tone::Warning => Some("warning"),
                                    Tone::Error => Some("error"),
                                };
                                json!({"label": tile.label, "left": tile.left, "tone": tone,
                                    "runsOut": tile.runs_out, "wide": tile.wide,
                                    "runsOutText": tile.runs_out_text, "resetsIn": tile.resets_in})
                            })
                            .collect();
                        json!({"tiles": tiles})
                    })
                    .collect();
                json!({"hidden": hidden, "groups": groups})
            }
        }
    }
}
