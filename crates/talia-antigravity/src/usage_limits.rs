//! What `agy usage --json` says an account has left, as `usageLimits`
//! (`antigravityUsageOutputToLimits`, `sortUsageWindows`).

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use talia_prims::{DateTimeUtc, collate, js};

pub(crate) const SIGN_IN: &str = "Sign in with Google to see Antigravity limits.";
pub(crate) const FAILED: &str =
    "Could not read Antigravity limits. Refresh provider status to retry.";
pub(crate) const UPDATE: &str = "Update Antigravity to 1.5.22 or newer to see limits.";

/// An optional field that may be left out but not be `null`, as the schema
/// reads it.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

#[derive(Deserialize)]
struct Output {
    status: String,
    command: Command,
}

#[derive(Deserialize)]
struct Command {
    name: String,
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct Group {
    #[serde(default, deserialize_with = "present")]
    name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    buckets: Option<Vec<Bucket>>,
}

#[derive(Deserialize)]
struct Bucket {
    id: String,
    #[serde(default, deserialize_with = "present")]
    name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    window: Option<String>,
    #[serde(default, deserialize_with = "present")]
    remaining_fraction: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    reset_time: Option<String>,
}

/// `makeUnavailableUsageLimits`
pub(crate) fn unavailable(checked_at: &str, reason: &str, message: Option<&str>) -> Value {
    let mut why = json!({"reason": reason});
    if let Some(message) = message {
        why["message"] = json!(message);
    }
    json!({"checkedAt": checked_at, "windows": [], "unavailable": why})
}

/// `familyName` of a group: "Gemini Models" is "Gemini".
fn family_of(name: &str) -> &str {
    for short in ["gemini", "claude and gpt"] {
        let Some((head, tail)) = name.split_at_checked(short.len()) else {
            continue;
        };
        let rest = js::trim_start(tail);
        if head.eq_ignore_ascii_case(short)
            && rest.len() < tail.len()
            && rest.eq_ignore_ascii_case("models")
        {
            return head;
        }
    }
    name
}

struct Window {
    id: String,
    kind: &'static str,
    label: String,
    shown: Value,
}

fn window(group: &str, bucket: Bucket) -> Option<Window> {
    let fraction = bucket.remaining_fraction.filter(|it| it.is_finite())?;
    let known = match bucket.window.as_deref() {
        Some("5h") => Some(("session", "Session", 5 * 60)),
        Some("weekly") => Some(("weekly", "Weekly", 7 * 24 * 60)),
        _ => None,
    };
    let family = if !group.is_empty() {
        group
    } else if bucket.id.starts_with("gemini-") {
        "Gemini"
    } else if bucket.id.starts_with("3p-") {
        "Claude and GPT"
    } else {
        "Antigravity"
    };
    let kind = known.map_or("other", |(kind, ..)| kind);
    let label = match known {
        Some((_, label, _)) if family.to_lowercase() == "gemini" => label.to_owned(),
        Some((kind, ..)) => format!("{family} {kind}"),
        None => {
            let named = bucket.name.as_deref().map(js::trim);
            let named = named.filter(|name| !name.is_empty()).unwrap_or("quota");
            format!("{family} {named}")
        }
    };
    let used = ((1.0 - fraction) * 100.0).clamp(0.0, 100.0);
    let mut shown = json!({
        "id": bucket.id,
        "kind": kind,
        "label": label,
        "usedPercent": used,
    });
    // An untouched bucket reports the Unix epoch: its window has not started.
    let resets = bucket.reset_time.as_deref().and_then(DateTimeUtc::parse);
    if let Some(at) = resets.filter(|at| at.millis() > 0) {
        shown["resetsAt"] = json!(at.format_iso());
    }
    if let Some((.., minutes)) = known {
        shown["windowDurationMins"] = json!(minutes);
    }
    Some(Window {
        id: bucket.id,
        kind,
        label,
        shown,
    })
}

/// `antigravityWindowGroup`: Gemini's windows first, then those of the others.
fn group_of(window: &Window) -> (u8, String) {
    let label = js::trim(&window.label).to_lowercase();
    // `^(.+?)(?: · .+| session| weekly)$`
    let dotted = label
        .find(" · ")
        .filter(|at| *at > 0 && at + " · ".len() < label.len());
    let named = dotted.map(|at| label[..at].to_owned()).or_else(|| {
        [" session", " weekly"]
            .iter()
            .find_map(|end| label.strip_suffix(end))
            .filter(|rest| !rest.is_empty())
            .map(str::to_owned)
    });
    let named = named.map(|name| js::trim(&name).to_owned());
    // `^(.+)-[^-]+$`
    let prefix = window
        .id
        .rsplit_once('-')
        .filter(|(prefix, last)| !prefix.is_empty() && !last.is_empty())
        .map(|(prefix, _)| prefix.to_lowercase());
    let key = prefix
        .clone()
        .or_else(|| named.clone().filter(|name| name != "antigravity"))
        .unwrap_or_else(|| window.id.to_lowercase());
    let of = |family: &str| {
        prefix
            .as_deref()
            .and_then(|prefix| prefix.strip_prefix(family))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    };
    let named_has = |part: &str| named.as_deref().is_some_and(|name| name.contains(part));
    if of("gemini")
        || label == "session"
        || label == "weekly"
        || label.starts_with("gemini ")
        || named
            .as_deref()
            .is_some_and(|name| name.starts_with("gemini"))
    {
        return (0, prefix.unwrap_or_else(|| "gemini".to_owned()));
    }
    if of("3p") || label.starts_with("claude and gpt ") || named_has("claude") || named_has("gpt") {
        return (1, prefix.unwrap_or_else(|| "3p".to_owned()));
    }
    (2, key)
}

fn kind_order(kind: &str) -> u8 {
    match kind {
        "session" => 0,
        "weekly" => 1,
        _ => 3,
    }
}

/// `JSON.parse` of the output: of a key said twice the last value counts, and
/// a fraction too large for a number is left out, as `Infinity` is.
fn parsed(text: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    let mut value = talia_json::parse(text).ok()?;
    let groups = value.pointer_mut("/command/data/groups");
    for group in groups.and_then(Value::as_array_mut).into_iter().flatten() {
        let buckets = group.get_mut("buckets").and_then(Value::as_array_mut);
        for bucket in buckets.into_iter().flatten() {
            if let Some(bucket) = bucket.as_object_mut()
                && bucket.get("remaining_fraction") == Some(&Value::Null)
            {
                bucket.shift_remove("remaining_fraction");
            }
        }
    }
    Some(value)
}

/// What the output of `agy usage --json` comes to, and whether it has windows.
pub(crate) fn of_output(stdout: &str, checked_at: &str) -> (Value, bool) {
    let decoded = parsed(js::trim(stdout)).and_then(|value| Output::deserialize(value).ok());
    let decoded = decoded.filter(|it| it.status == "SUCCESS" && it.command.name == "usage");
    let Some(decoded) = decoded else {
        return (unavailable(checked_at, "probeFailed", Some(FAILED)), false);
    };
    let mut windows = Vec::new();
    for group in decoded.command.data.groups {
        let name = group.name.as_deref().map(|name| family_of(js::trim(name)));
        let name = name.unwrap_or("").to_owned();
        for bucket in group.buckets.unwrap_or_default() {
            windows.extend(window(&name, bucket));
        }
    }
    if windows.is_empty() {
        let message = "Antigravity did not return usable quota information.";
        return (unavailable(checked_at, "probeFailed", Some(message)), false);
    }
    windows.sort_by(|a, b| {
        let ((rank_a, key_a), (rank_b, key_b)) = (group_of(a), group_of(b));
        rank_a
            .cmp(&rank_b)
            .then_with(|| collate::locale_compare(&key_a, &key_b))
            .then_with(|| kind_order(a.kind).cmp(&kind_order(b.kind)))
            .then_with(|| collate::locale_compare(&a.id, &b.id))
    });
    let windows: Vec<Value> = windows.into_iter().map(|window| window.shown).collect();
    let mut limits = Map::new();
    limits.insert("checkedAt".to_owned(), json!(checked_at));
    limits.insert("windows".to_owned(), json!(windows));
    (Value::Object(limits), true)
}
