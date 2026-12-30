//! What an account has left: how Claude's answers read
//! (`claudeUsageLimits.ts`), how what turns report is laid over the last check
//! (`provider-core/server/usageLimits.ts`), and the command that shows it.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};
use talia_contracts::DateTimeUtc;
use talia_prims::{collate, js};

const SESSION_MINS: u64 = 5 * 60;
const WEEK_MINS: u64 = 7 * 24 * 60;
/// How long after a reset a provider may go on naming it: a reading from before
/// that does not count as one after the reset.
pub(crate) const LATE: i64 = 20_000;
/// The stream's name for the allowance of the first model-scoped window.
const OVERAGE_INCLUDED: &str = "seven_day_overage_included";

/// In the order the windows are listed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Session,
    Weekly,
    Monthly,
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub id: String,
    pub kind: Kind,
    pub label: String,
    #[serde(serialize_with = "number")]
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_duration_mins: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_ids: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    Unsupported,
    ProbeFailed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unavailable {
    pub reason: Reason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub checked_at: String,
    pub windows: Vec<Window>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero_spend_cap: Option<bool>,
    /// Tells the account or key the limits are of from another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_credits: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<Unavailable>,
    /// Where else the account's usage can be seen, as `{label, url}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_usage: Option<Value>,
    /// The person has not let talia read the account's usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_usage_access: Option<bool>,
}

/// A whole number is written without a fraction, as JavaScript writes it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a percentage lies between 0 and 100"
)]
fn number<S: Serializer>(value: &f64, out: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 {
        out.serialize_i64(*value as i64)
    } else {
        out.serialize_f64(*value)
    }
}

fn clamp_percent(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

fn sorted(mut windows: Vec<Window>) -> Vec<Window> {
    windows.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| collate::locale_compare(&a.id, &b.id))
    });
    windows
}

fn unavailable(checked_at: &str, reason: Reason) -> Limits {
    Limits {
        checked_at: checked_at.to_owned(),
        windows: Vec::new(),
        zero_spend_cap: None,
        credential_fingerprint: None,
        reset_credits: None,
        unavailable: Some(Unavailable {
            reason,
            message: None,
        }),
        external_usage: None,
        needs_usage_access: None,
    }
}

fn iso(millis: f64) -> Option<String> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "`new Date` drops the fraction, and refuses what is out of range"
    )]
    let millis = millis as i64;
    DateTimeUtc::from_epoch_millis(millis).map(|at| at.to_string())
}

fn iso_from_seconds(value: &Value) -> Option<String> {
    let seconds = value.as_f64()?;
    (seconds.is_finite() && seconds > 0.0)
        .then(|| iso(seconds * 1000.0))
        .flatten()
}

fn iso_from_text(value: &Value) -> Option<String> {
    let text = value.as_str().filter(|text| !text.is_empty())?;
    DateTimeUtc::parse(text).ok().map(|at| at.to_string())
}

/// `claudeScopedWindowId`: the display name, with each run of other characters
/// than `a-z0-9` made one underscore.
fn scoped_id(name: &str) -> String {
    let mut id = "seven_day_".to_owned();
    let mut gap = false;
    for c in js::to_lower_case(name).chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            id.push(c);
            gap = false;
        } else if !gap {
            id.push('_');
            gap = true;
        }
    }
    id
}

fn plan_window(id: &str, used: f64, resets_at: Option<String>) -> Option<Window> {
    let (kind, label, minutes) = match id {
        "five_hour" => (Kind::Session, "Session", SESSION_MINS),
        "seven_day" => (Kind::Weekly, "Weekly", WEEK_MINS),
        _ => return None,
    };
    Some(Window {
        id: id.to_owned(),
        kind,
        label: label.to_owned(),
        used_percent: clamp_percent(used),
        resets_at,
        window_duration_mins: Some(minutes),
        model_ids: None,
        provider_ids: None,
    })
}

fn scoped_window(name: &str, used: f64, resets_at: Option<String>) -> Window {
    Window {
        id: scoped_id(name),
        kind: Kind::Weekly,
        label: name.to_owned(),
        used_percent: clamp_percent(used),
        resets_at,
        window_duration_mins: Some(WEEK_MINS),
        model_ids: None,
        provider_ids: None,
    }
}

/// What a `rate_limit_event`'s `rate_limit_info` says of one window. Its
/// utilization is 0 to 1. An unnamed overage bucket is dropped until a check
/// has named it.
pub fn event_window(info: &Value, overage_included: Option<&str>) -> Option<Window> {
    let limit = info["rateLimitType"].as_str()?;
    let used = info["utilization"].as_f64()? * 100.0;
    let resets_at = iso_from_seconds(&info["resetsAt"]);
    match (limit, overage_included) {
        (OVERAGE_INCLUDED, Some(name)) => Some(scoped_window(name, used, resets_at)),
        _ => plan_window(limit, used, resets_at),
    }
}

fn percent_of(used: &Value, limit: &Value) -> Option<f64> {
    let (used, limit) = (used.as_f64()?, limit.as_f64()?);
    if used < 0.0 || limit <= 0.0 {
        return None;
    }
    let percent = used / limit * 100.0;
    percent.is_finite().then(|| clamp_percent(percent))
}

/// An amount of money as `get_usage` writes it: minor units, currency and the
/// power of ten between them.
fn money(value: &Value) -> Option<(f64, &str, u64)> {
    let amount = value["amount_minor"].as_u64()?;
    let currency = value["currency"].as_str().filter(|text| !text.is_empty())?;
    let exponent = value["exponent"].as_u64()?;
    #[expect(
        clippy::cast_precision_loss,
        reason = "JavaScript reads the amount as a double"
    )]
    Some((amount as f64, currency, exponent))
}

/// The monthly spend: from the budget, whose ratio is exact, else from the
/// extra usage.
fn spend_percent(limits: &Value) -> Option<f64> {
    let spend = &limits["spend"];
    if spend["enabled"] == true
        && let (Some((used, of, exponent)), Some((limit, in_, scale))) =
            (money(&spend["used"]), money(&spend["limit"]))
        && !js::trim(of).is_empty()
        && js::trim(of) == js::trim(in_)
        && exponent == scale
        && limit > 0.0
    {
        return Some(clamp_percent(used / limit * 100.0));
    }
    let extra = &limits["extra_usage"];
    if extra["is_enabled"] != true {
        return None;
    }
    percent_of(&extra["used_credits"], &extra["monthly_limit"])
        .or_else(|| extra["utilization"].as_f64())
        .filter(|percent| percent.is_finite() && *percent >= 0.0)
        .map(clamp_percent)
}

/// What the answer to `get_usage` comes to, and the display name the stream's
/// overage bucket belongs to. Its percentages are 0 to 100.
pub fn response_limits(response: &Value, checked_at: &str) -> (Limits, Option<String>) {
    let available = response["rate_limits_available"] == true;
    let limits = &response["rate_limits"];
    if !available || !limits.is_object() {
        let reason = if available {
            Reason::ProbeFailed
        } else {
            Reason::Unsupported
        };
        return (unavailable(checked_at, reason), None);
    }
    let mut windows = Vec::new();
    for id in ["five_hour", "seven_day"] {
        let window = &limits[id];
        if let Some(used) = window["utilization"].as_f64() {
            let resets_at = iso_from_text(&window["resets_at"]);
            windows.extend(plan_window(id, used, resets_at));
        }
    }
    let mut overage_included = None;
    for entry in limits["model_scoped"].as_array().into_iter().flatten() {
        let (Some(name), Some(used)) = (
            entry["display_name"].as_str(),
            entry["utilization"].as_f64(),
        ) else {
            continue;
        };
        windows.push(scoped_window(
            name,
            used,
            iso_from_text(&entry["resets_at"]),
        ));
        overage_included.get_or_insert_with(|| name.to_owned());
    }
    if let Some(used_percent) = spend_percent(limits) {
        windows.push(Window {
            id: "monthly_spend".to_owned(),
            kind: Kind::Monthly,
            label: "Monthly spend".to_owned(),
            used_percent,
            resets_at: None,
            window_duration_mins: None,
            model_ids: None,
            provider_ids: None,
        });
    }
    let extra = &limits["extra_usage"];
    let limits = Limits {
        checked_at: checked_at.to_owned(),
        windows: sorted(windows),
        reset_credits: None,
        credential_fingerprint: None,
        zero_spend_cap: (extra["is_enabled"] == true
            && extra["monthly_limit"].as_f64() == Some(0.0))
        .then_some(true),
        unavailable: None,
        external_usage: None,
        needs_usage_access: None,
    };
    (limits, overage_included)
}

/// A check whose `get_usage` did not answer.
pub fn failed(checked_at: &str) -> Limits {
    unavailable(checked_at, Reason::ProbeFailed)
}

/// The limits an instance shows, and what is needed to lay a later report over
/// them.
#[derive(Debug, Default)]
pub struct Published {
    limits: Option<Limits>,
    /// Once turns have reported over a check: that check, if there was one.
    reported_over: Option<Option<Box<Limits>>>,
    /// When each window that a turn changed was reported.
    reported_at: HashMap<String, String>,
    /// Counts the reports that changed something.
    reports: u64,
}

impl Published {
    pub fn limits(&self) -> Option<&Limits> {
        self.limits.as_ref()
    }

    pub fn reports(&self) -> u64 {
        self.reports
    }

    /// When the window `id` of the `shown` limits was read: a turn reports only
    /// some, and the others stay as old as the check they are from.
    pub(crate) fn read_at<'a>(&'a self, shown: &'a Limits, id: &str) -> &'a str {
        let Some(check) = &self.reported_over else {
            return &shown.checked_at;
        };
        let reported = self.reported_at.get(id);
        reported
            .or(check.as_ref().map(|check| &check.checked_at))
            .unwrap_or(&shown.checked_at)
    }

    /// `usageReports`: the last check, if one read the limits, then what turns
    /// changed since, by the time they said so. True for the latter, which name
    /// only some windows.
    pub fn readings(&self, driver: &str) -> Vec<(Limits, bool)> {
        let Some(limits) = &self.limits else {
            return Vec::new();
        };
        let Some(check) = &self.reported_over else {
            return vec![(limits.clone(), false)];
        };
        // `planUsageWindows`: Codex spends its credits after the plan's windows.
        let has_plan = driver == "codex"
            && limits
                .windows
                .iter()
                .any(|window| window.id == "primary" || window.id == "secondary");
        let mut later: Vec<(Limits, bool)> = Vec::new();
        for window in &limits.windows {
            if has_plan && window.id == "individual" {
                continue;
            }
            let Some(at) = self.reported_at.get(&window.id) else {
                continue;
            };
            if check.as_ref().is_some_and(|check| *at <= check.checked_at) {
                continue;
            }
            match later
                .iter_mut()
                .find(|(limits, _)| limits.checked_at == *at)
            {
                Some((limits, _)) => limits.windows.push(window.clone()),
                None => later.push((
                    Limits {
                        checked_at: at.clone(),
                        windows: vec![window.clone()],
                        zero_spend_cap: None,
                        credential_fingerprint: None,
                        reset_credits: None,
                        external_usage: None,
                        unavailable: None,
                        needs_usage_access: None,
                    },
                    true,
                )),
            }
        }
        let check = check.as_ref().map(|check| (Limits::clone(check), false));
        check.into_iter().chain(later).collect()
    }

    /// Takes a check's limits for what they are, forgetting what came before:
    /// also what an account that was signed in before had left.
    pub fn replace(&mut self, probed: Option<Limits>) {
        self.limits = probed;
        self.reported_over = None;
        self.reported_at.clear();
    }

    /// `applyUsageLimitsUpdate`: windows a turn reported, merged by id. Says
    /// whether anything changed.
    pub fn report(&mut self, windows: &[Window], checked_at: &str) -> bool {
        let unsupported = self
            .limits
            .as_ref()
            .and_then(|limits| limits.unavailable.as_ref())
            .is_some_and(|unavailable| unavailable.reason == Reason::Unsupported);
        if windows.is_empty() || unsupported {
            return false;
        }
        let mut merged = self
            .limits
            .as_ref()
            .map_or_else(Vec::new, |limits| limits.windows.clone());
        let mut changed = false;
        for window in windows {
            let mut next = window.clone();
            next.used_percent = clamp_percent(next.used_percent);
            let existing = merged.iter().position(|old| old.id == next.id);
            if let Some(old) = existing.map(|at| &merged[at]) {
                if next.resets_at.is_none() {
                    next.resets_at.clone_from(&old.resets_at);
                }
                next.window_duration_mins = next.window_duration_mins.or(old.window_duration_mins);
            }
            if existing.is_some_and(|at| merged[at] == next) {
                continue;
            }
            self.reported_at
                .insert(next.id.clone(), checked_at.to_owned());
            match existing {
                Some(at) => merged[at] = next,
                None => merged.push(next),
            }
            changed = true;
        }
        if !changed {
            return false;
        }
        let previous = self.limits.take();
        if self.reported_over.is_none() || previous.is_none() {
            self.reported_over = Some(previous.clone().map(Box::new));
        }
        let (zero_spend_cap, reset_credits, unavailable) = match previous {
            Some(previous) => (
                previous.zero_spend_cap.filter(|cap| *cap),
                previous.reset_credits,
                previous.unavailable,
            ),
            None => (
                None,
                None,
                Some(Unavailable {
                    reason: Reason::ProbeFailed,
                    message: None,
                }),
            ),
        };
        self.limits = Some(Limits {
            checked_at: checked_at.to_owned(),
            windows: sorted(merged),
            zero_spend_cap,
            credential_fingerprint: None,
            reset_credits,
            unavailable,
            external_usage: None,
            needs_usage_access: None,
        });
        self.reports += 1;
        true
    }

    /// `resolveUsageLimitsAfterProbe`: what a check found, without undoing what
    /// turns reported after it was asked.
    pub fn checked(&mut self, probed: Option<Limits>) {
        let Some(published) = &self.limits else {
            return self.replace(probed);
        };
        if let Some(unavailable) = &published.unavailable
            && (unavailable.reason != Reason::ProbeFailed || self.reported_over.is_none())
        {
            return self.replace(probed);
        }
        let failed = |limits: &Limits| {
            limits
                .unavailable
                .as_ref()
                .is_some_and(|unavailable| unavailable.reason == Reason::ProbeFailed)
        };
        if probed.as_ref().is_some_and(failed) {
            return;
        }
        let Some(probed) = probed else {
            return self.replace(None);
        };
        // Both are `toISOString` times, so the text sorts as the time does.
        if probed.unavailable.is_some()
            || probed.needs_usage_access.is_some()
            || published.checked_at <= probed.checked_at
        {
            return self.replace(Some(probed));
        }
        let checked_at = published.checked_at.clone();
        // A turn that reported during the check supersedes only its windows.
        let older = self.reported_over.as_ref().is_some_and(|under| {
            under.as_ref().is_none_or(|under| {
                under.unavailable.is_some() || under.checked_at < probed.checked_at
            })
        });
        let windows = if older {
            let mut windows = probed.windows.clone();
            let mut kept = HashSet::new();
            for window in &published.windows {
                let at = self.reported_at.get(&window.id);
                if at.is_none_or(|at| *at <= probed.checked_at) {
                    continue;
                }
                kept.insert(window.id.clone());
                match windows.iter_mut().find(|other| other.id == window.id) {
                    Some(other) => other.clone_from(window),
                    None => windows.push(window.clone()),
                }
            }
            self.reported_at.retain(|id, _| kept.contains(id));
            self.reported_over = Some(Some(Box::new(probed.clone())));
            sorted(windows)
        } else {
            published.windows.clone()
        };
        self.limits = Some(Limits {
            checked_at,
            windows,
            ..probed
        });
    }
}

/// The command the composer answers itself by showing the limits.
const COMMAND: &str = "usage-limits";

/// `withUsageLimitsCommands`: offered for every instance of a driver of which
/// one that works has limits.
///
/// `sources` are the drivers the usage limit sources read, `*` for any.
pub fn add_command(providers: &mut [Value], sources: &BTreeSet<String>) {
    let mut supported: HashSet<String> = providers
        .iter()
        .filter(|provider| {
            provider["enabled"] == true
                && provider["installed"] == true
                && provider["availability"] != "unavailable"
                && provider["usageLimits"].is_object()
        })
        .filter_map(|provider| provider["driver"].as_str().map(str::to_owned))
        .collect();
    supported.extend(sources.iter().cloned());
    let any = sources.contains("*");
    // `get_mut`, as an index would write `null` where there was nothing.
    let add = |holder: &mut Value| {
        let Some(commands) = holder
            .get_mut("slashCommands")
            .and_then(Value::as_array_mut)
        else {
            return;
        };
        commands.retain(|command| command["name"] != COMMAND);
        commands.push(json!({
            "name": COMMAND,
            "description": "Show this provider's usage limits",
        }));
    };
    for provider in providers {
        if !any
            && !provider["driver"]
                .as_str()
                .is_some_and(|driver| supported.contains(driver))
        {
            continue;
        }
        add(provider);
        if let Some(folders) = provider
            .get_mut("workspaceSnapshots")
            .and_then(Value::as_array_mut)
        {
            folders.iter_mut().for_each(add);
        }
    }
}
