//! What is left of the account's allowance (`codexUsageLimits.ts`).

use serde_json::{Map, Value, json};
use talia_codex_client::Error;
use talia_model::Timestamp;
use talia_prims::DateTimeUtc;
use talia_prims::datetime::{Disambiguation, Parts, Zone};

const SESSION_MINS: f64 = 300.0;
const WEEK_MINS: f64 = 10_080.0;
const MONTH_MINS: f64 = 43_200.0;

fn iso_of_seconds(seconds: &Value) -> Option<String> {
    let seconds = seconds.as_f64().filter(|at| at.is_finite() && *at > 0.0)?;
    // Whole milliseconds, as JavaScript's `Date` has them.
    #[allow(clippy::cast_possible_truncation)]
    let millis = (seconds * 1000.0) as i64;
    DateTimeUtc::from_millis(millis).map(DateTimeUtc::format_iso)
}

fn clamp(percent: f64) -> f64 {
    percent.clamp(0.0, 100.0)
}

/// `codexRateLimitsToWindows`: the windows of `usageLimits`.
pub fn windows(snapshot: &Value) -> Vec<Value> {
    // Limits of a single model are not the account's; old CLIs name no limit.
    if snapshot["limitId"]
        .as_str()
        .is_some_and(|id| !id.is_empty() && id != "codex")
    {
        return Vec::new();
    }
    let monthly = matches!(snapshot["planType"].as_str(), Some("free" | "go"));
    let first = if monthly { MONTH_MINS } else { SESSION_MINS };
    let mut windows = Vec::new();
    for (id, fallback) in [("primary", first), ("secondary", WEEK_MINS)] {
        let window = &snapshot[id];
        let Some(used) = window["usedPercent"].as_f64() else {
            continue;
        };
        let minutes = window["windowDurationMins"].as_f64().unwrap_or(fallback);
        let (kind, label) = match minutes {
            mins if mins >= MONTH_MINS => ("monthly", "Monthly"),
            mins if mins >= WEEK_MINS => ("weekly", "Weekly"),
            _ => ("session", "Session"),
        };
        let mut shown = json!({
            "id": id,
            "kind": kind,
            "label": label,
            "usedPercent": number(clamp(used)),
            "windowDurationMins": number(minutes),
        });
        if let Some(at) = iso_of_seconds(&window["resetsAt"]) {
            shown["resetsAt"] = json!(at);
        }
        windows.push(shown);
    }
    let individual = &snapshot["individualLimit"];
    if let Some(left) = individual["remainingPercent"].as_f64() {
        let mut shown = json!({
            "id": "individual",
            "kind": "monthly",
            "label": "Monthly credit limit",
            "usedPercent": number(clamp(100.0 - left)),
        });
        if let Some(at) = iso_of_seconds(&individual["resetsAt"]) {
            shown["resetsAt"] = json!(at);
        }
        windows.push(shown);
    }
    windows
}

/// `codexRateLimitsToLimits`, of an answer to `account/rateLimits/read`.
pub fn of_answer(answer: &Value, checked_at: &str) -> Value {
    let main = &answer["rateLimitsByLimitId"]["codex"];
    let snapshot = if main.is_null() {
        &answer["rateLimits"]
    } else {
        main
    };
    let mut windows = windows(snapshot);
    windows.sort_by_key(|window| {
        let kind = match window["kind"].as_str() {
            Some("session") => 0,
            Some("weekly") => 1,
            Some("monthly") => 2,
            _ => 3,
        };
        (kind, window["id"].as_str().map(str::to_owned))
    });
    let mut limits = json!({ "checkedAt": checked_at, "windows": windows });
    let credits = &answer["rateLimitResetCredits"];
    if !credits.is_null() {
        let available = credits["availableCount"].as_f64().unwrap_or(0.0);
        let mut shown = json!({ "availableCount": number(available.max(0.0)) });
        let expiries = { credits["credits"].as_array().into_iter().flatten() }
            .filter(|credit| credit["status"] == "available")
            .filter_map(|credit| credit["expiresAt"].as_f64());
        let next = expiries.reduce(f64::min);
        if let Some(at) = next.and_then(|at| iso_of_seconds(&json!(at))) {
            shown["nextExpiresAt"] = json!(at);
        }
        limits["resetCredits"] = shown;
    }
    limits
}

/// `makeUnavailableUsageLimits`.
pub fn unavailable(checked_at: &str, reason: &str, message: Option<&str>) -> Value {
    let mut unavailable = json!({ "reason": reason });
    if let Some(message) = message.filter(|message| !message.is_empty()) {
        unavailable["message"] = json!(message);
    }
    json!({ "checkedAt": checked_at, "windows": [], "unavailable": unavailable })
}

/// `codexRateLimitsFailureMessage`.
pub fn failure(error: &Error) -> String {
    match error {
        Error::Request(error) => {
            format!("Codex could not read usage (JSON-RPC {}).", error.code)
        }
        Error::Spawn { .. } => "Codex could not be started to read usage.".to_owned(),
        Error::Exited { .. } => "Codex exited before it could report usage.".to_owned(),
        _ => NO_ANSWER.to_owned(),
    }
}

pub const NO_ANSWER: &str = "Codex did not answer the usage request.";

/// A number as JavaScript writes it: whole ones without a fraction.
fn number(value: f64) -> Value {
    #[allow(clippy::cast_possible_truncation)]
    if value.fract() == 0.0 && value.abs() < 9e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// `codexRateLimitsToUpdate`: the windows that changed.
pub fn changed(snapshot: &Value, before: Option<&Value>) -> Vec<Value> {
    let before = before.map(windows).unwrap_or_default();
    let mut windows = windows(snapshot);
    windows.retain(|window| !before.contains(window));
    windows
}

/// `mergeCodexRateLimits`: a notification names only what changed.
pub fn merge(before: Option<&Value>, update: &Value) -> Option<Value> {
    if update["limitId"]
        .as_str()
        .is_some_and(|id| !id.is_empty() && id != "codex")
    {
        return before.cloned();
    }
    let Some(before) = before.and_then(Value::as_object) else {
        return Some(update.clone());
    };
    let mut merged: Map<String, Value> = before.clone();
    for key in [
        "limitId",
        "planType",
        "rateLimitReachedType",
        "primary",
        "secondary",
        "individualLimit",
    ] {
        if let Some(value) = update.get(key) {
            merged.insert(key.to_owned(), value.clone());
        }
    }
    Some(Value::Object(merged))
}

/// A used-up allowance, and when it can be used again if that is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exhausted {
    pub reset_at: Option<String>,
}

/// `activeCodexUsageLimit`.
pub fn exhausted(snapshot: Option<&Value>, now: Option<Timestamp>) -> Option<Exhausted> {
    let mut windows = windows(snapshot?);
    if windows.iter().any(|window| window["id"] != "individual") {
        windows.retain(|window| window["id"] != "individual");
    }
    let mut latest: Option<String> = None;
    for window in windows {
        if window["usedPercent"]
            .as_f64()
            .is_none_or(|used| used < 100.0)
        {
            continue;
        }
        // Every used-up window has to open again first.
        let Some(at) = window["resetsAt"].as_str() else {
            return Some(Exhausted { reset_at: None });
        };
        let millis = |at: &str| DateTimeUtc::parse(at).map(DateTimeUtc::millis);
        if now.is_some_and(|now| millis(at) <= Some(now.epoch_millis())) {
            continue;
        }
        if latest
            .as_deref()
            .is_none_or(|latest| millis(at) > millis(latest))
        {
            latest = Some(at.to_owned());
        }
    }
    latest.map(|at| Exhausted { reset_at: Some(at) })
}

/// `codexMessageResetAt`: the time Codex writes into an error, in its own zone.
pub fn reset_in_text(message: &str, failed_at: Timestamp, zone: &Zone) -> Option<String> {
    regex!(
        RESET,
        r"[Tt]ry again at (?:([A-Z][a-z]{2}) ([0-9]{1,2})(?:st|nd|rd|th), ([0-9]{4}) )?([0-9]{1,2}):([0-9]{2}) ([AP]M)\."
    );
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let found = RESET.captures(message)?;
    let number = |index: usize| found.get(index)?.as_str().parse::<i64>().ok();
    let failed = DateTimeUtc::from_millis(failed_at.epoch_millis())?;
    let mut at: Parts = zone.parts(failed);
    if let Some(month) = found.get(1) {
        let month = MONTHS.iter().position(|name| *name == month.as_str())?;
        at.month = i64::try_from(month + 1).ok()?;
        at.day = number(2)?;
        at.year = number(3)?;
    }
    let half = if &found[6] == "PM" { 12 } else { 0 };
    at.hour = number(4)? % 12 + half;
    at.minute = number(5)?;
    at.second = 0;
    at.millisecond = 0;
    let reset = zone.resolve(at, Disambiguation::Later)?;
    // Codex leaves the seconds out, so the next minute is the first one after.
    let reset = reset.checked_add_millis(60_000)?;
    (reset.millis() > failed.millis()).then(|| reset.format_iso())
}
