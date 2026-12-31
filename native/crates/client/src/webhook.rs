//! A scheduled task that a webhook starts: what its form chooses and saves, and its address
//! (`scheduledTaskWebhook.ts`, `webhookAddress.ts` and the webhook parts of
//! `scheduledTasksSettings.logic.ts`).

use std::fmt;

use serde_json::{Map, Value, json};
use url::{Host, Url};

use crate::access::Secret;

pub const ROTATE: &str = "scheduledTasks.rotateWebhookToken";
/// Said where a webhook would be made or changed while Talia Connect is out: its address would let
/// somebody start an agent for longer than the machine lets this device in.
pub const WITHOUT_CONNECT: &str = "Talia Connect cannot be reached, and this machine lets this \
    device in without it for now. Webhooks cannot be made or changed from here until Talia Connect \
    can be reached again.";
/// Said there while the machine is reached over the port that is open at home for the devices of the
/// account: its address would be good for whoever reads it on that network.
pub const UNENCRYPTED: &str = "This device reaches the machine over the local network, where nothing \
    encrypts the address of a webhook. Make or change it on the machine itself, or move Talia \
    Connect to the top of the machine's routes and try again.";
/// What the prompt of a task becomes when a webhook is chosen before anything is written.
pub const DEFAULT_PROMPT: &str = "Handle this webhook:\n{{body}}";
pub const MAX_FILTERS: usize = 16;
const MAX_AGE_MINUTES: f64 = 24.0 * 60.0;

/// What a filter asks of the value at its path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Op {
    #[default]
    Equals,
    NotEquals,
    In,
    StartsWith,
    Exists,
}

impl Op {
    pub const ALL: [Self; 5] = [
        Self::Equals,
        Self::NotEquals,
        Self::In,
        Self::StartsWith,
        Self::Exists,
    ];

    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Equals => "equals",
            Self::NotEquals => "notEquals",
            Self::In => "in",
            Self::StartsWith => "startsWith",
            Self::Exists => "exists",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Equals => "equals",
            Self::NotEquals => "does not equal",
            Self::In => "is one of",
            Self::StartsWith => "starts with",
            Self::Exists => "exists",
        }
    }

    #[must_use]
    pub fn read(wire: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.wire() == wire)
    }
}

/// What is chosen of a webhook in the form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    /// "Require signature".
    pub signature: bool,
    /// The signature is written in base64, else in hex.
    pub base64: bool,
    /// The test of each filter, in the order of [`Texts::filters`].
    pub ops: Vec<Op>,
}

/// What is typed of a webhook into the form.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Texts {
    pub max_age: String,
    pub replay_key: String,
    pub coalesce_key: String,
    pub window: String,
    pub header: String,
    pub prefix: String,
    /// Write only: empty keeps the one the server has.
    pub secret: String,
    /// The path and the value of each filter.
    pub filters: Vec<(String, String)>,
}

impl fmt::Debug for Texts {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.debug_struct("Texts")
            .field("max_age", &self.max_age)
            .field("replay_key", &self.replay_key)
            .field("coalesce_key", &self.coalesce_key)
            .field("window", &self.window)
            .field("header", &self.header)
            .field("filters", &self.filters)
            .finish_non_exhaustive()
    }
}

/// The form of a task's `schedule`; anything but a webhook's gives the form of a new one.
#[must_use]
pub fn opened(schedule: &Value) -> (Choices, Texts) {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let number = |value: &Value| value.as_u64().map(|n| n.to_string()).unwrap_or_default();
    let webhook = schedule["type"] == "webhook";
    let signature = webhook.then(|| &schedule["signature"]);
    let signature = signature.filter(|signature| signature.is_object());
    let mut choices = Choices {
        signature: signature.is_some(),
        base64: false,
        ops: Vec::new(),
    };
    let mut texts = Texts {
        header: "x-hub-signature-256".to_owned(),
        prefix: "sha256=".to_owned(),
        ..Texts::default()
    };
    if let Some(signature) = signature {
        choices.base64 = signature["encoding"] == "base64";
        texts.header = text(&signature["header"]);
        texts.prefix = text(&signature["prefix"]);
    }
    if !webhook {
        return (choices, texts);
    }
    texts.max_age = number(&schedule["maxDeliveryAgeMinutes"]);
    let dedupe = &schedule["dedupe"];
    texts.replay_key = text(&dedupe["replayKey"]);
    texts.coalesce_key = text(&dedupe["coalesceKey"]);
    texts.window = number(&dedupe["coalesceWindowSeconds"]);
    for filter in schedule["filters"].as_array().into_iter().flatten() {
        let Some(op) = filter["op"].as_str().and_then(Op::read) else {
            continue;
        };
        let value = match op {
            Op::Exists => String::new(),
            Op::In => (filter["value"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            _ => text(&filter["value"]),
        };
        choices.ops.push(op);
        texts.filters.push((text(&filter["path"]), value));
    }
    (choices, texts)
}

/// `body`, `headers` or `query`, and after it names with something in them.
fn is_path(path: &str) -> bool {
    let mut parts = path.split('.');
    matches!(parts.next(), Some("body" | "headers" | "query"))
        && parts.all(|part| !part.trim().is_empty())
}

/// `isWebhookDedupeTemplate`: at least one placeholder of the request, and no other braces pairs.
#[must_use]
pub fn is_template(template: &str) -> bool {
    let (mut found, mut rest, mut left) = (false, String::new(), template);
    while let Some(first) = left.chars().next() {
        if let Some(inner) = left.strip_prefix("{{")
            && let Some(end) = inner.find(['{', '}'])
            && inner[end..].starts_with("}}")
        {
            let expression = inner[..end].trim();
            if expression != "request" && !is_path(expression) {
                return false;
            }
            found = true;
            left = &inner[end + 2..];
            continue;
        }
        rest.push(first);
        left = &left[first.len_utf8()..];
    }
    found && !rest.contains("{{") && !rest.contains("}}")
}

/// The filters as the server takes them.
fn filters(choices: &Choices, texts: &Texts) -> Result<Vec<Value>, String> {
    if texts.filters.len() > MAX_FILTERS {
        return Err(format!("Use at most {MAX_FILTERS} filters."));
    }
    let rows = texts.filters.iter().enumerate();
    rows.map(|(index, (path, value))| {
        let op = choices.ops.get(index).copied().unwrap_or_default();
        let (path, number) = (path.trim(), index + 1);
        let path_is = is_path(path);
        let needs = format!("Filter {number} needs a path under body, headers or query");
        match op {
            Op::Exists if path_is => Ok(json!({"path": path, "op": op.wire()})),
            Op::Exists => Err(format!("{needs}.")),
            Op::In => {
                let values: Vec<&str> = (value.split(','))
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .collect();
                if !path_is || values.is_empty() {
                    return Err(format!("{needs}, and at least one value."));
                }
                Ok(json!({"path": path, "op": op.wire(), "value": values}))
            }
            _ if path_is => Ok(json!({"path": path, "op": op.wire(), "value": value})),
            _ => Err(format!("{needs}, and a value.")),
        }
    })
    .collect()
}

/// `parseMaxDeliveryAge`: blank is no limit.
fn max_age(typed: &str) -> Option<Value> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Some(Value::Null);
    }
    let minutes: f64 = typed.parse().ok()?;
    let whole = minutes.fract() == 0.0 && minutes > 0.0 && minutes <= MAX_AGE_MINUTES;
    #[expect(clippy::cast_possible_truncation, reason = "bounded above")]
    whole.then(|| json!(minutes as i64))
}

/// Whether the filter rows differ from those the form opened with.
fn filters_changed(saved: (&Choices, &Texts), now: (&Choices, &Texts)) -> bool {
    saved.1.filters.len() != now.1.filters.len()
        || (0..now.1.filters.len()).any(|at| {
            let op = now.0.ops.get(at);
            saved.0.ops.get(at) != op
                || saved.1.filters[at].0 != now.1.filters[at].0
                || (op != Some(&Op::Exists) && saved.1.filters[at].1 != now.1.filters[at].1)
        })
}

/// The `schedule` of `scheduledTasks.upsert`. `opened_on` is the task the form opened on and
/// `live` the same task as the server has it now; neither for a new task.
///
/// A save leaves untouched filters and dedupe out for the server to keep, which it can only do
/// while the task is still the webhook the form opened on.
///
/// # Errors
/// What the person has to put right.
pub fn schedule(
    choices: &Choices,
    texts: &Texts,
    opened_on: Option<&Value>,
    live: Option<&Value>,
) -> Result<Value, String> {
    let opened_schedule = opened_on.map_or(&Value::Null, |task| &task["schedule"]);
    let live_webhook = live.is_some_and(|task| task["schedule"]["type"] == "webhook");
    let send_all = live.is_some() && !(opened_schedule["type"] == "webhook" && live_webhook);
    let (saved_choices, saved) = opened(opened_schedule);
    let send_filters = send_all || filters_changed((&saved_choices, &saved), (choices, texts));
    let parsed = send_filters.then(|| filters(choices, texts)).transpose()?;
    let age = max_age(&texts.max_age)
        .ok_or_else(|| "Enter whole minutes from 1 to 1440, or leave it blank.".to_owned())?;
    let (replay, coalesce) = (texts.replay_key.trim(), texts.coalesce_key.trim());
    if !replay.is_empty() && !is_template(replay) {
        return Err("Duplicate request key must contain a valid request placeholder.".to_owned());
    }
    if !coalesce.is_empty() && !is_template(coalesce) {
        return Err("Coalesce key must contain a valid request placeholder.".to_owned());
    }
    let window = match texts.window.trim() {
        "" => None,
        typed => {
            let seconds = typed.parse::<f64>().ok();
            let seconds = seconds
                .filter(|one| one.fract() == 0.0 && (10.0..=3600.0).contains(one))
                .ok_or("Coalesce window must be whole seconds from 10 to 3600.")?;
            #[expect(clippy::cast_possible_truncation, reason = "bounded above")]
            Some(seconds as i64)
        }
    };
    let signature = if choices.signature {
        let header = texts.header.trim();
        let secret = texts.secret.trim();
        let stored = live_webhook && live.is_some_and(|task| task["webhook"]["hasSecret"] == true);
        if header.is_empty() || (secret.is_empty() && !stored) {
            return Err("Enter the signature header and secret.".to_owned());
        }
        let encoding = if choices.base64 { "base64" } else { "hex" };
        let mut signature = json!({"header": header, "encoding": encoding, "prefix": texts.prefix});
        if !secret.is_empty() {
            signature["secret"] = secret.into();
        }
        signature
    } else {
        Value::Null
    };
    let mut schedule = json!({
        "type": "webhook",
        "signature": signature,
        "maxDeliveryAgeMinutes": age,
    });
    let changed = texts.replay_key != saved.replay_key
        || texts.coalesce_key != saved.coalesce_key
        || texts.window != saved.window;
    if send_all || changed {
        let mut dedupe = Map::new();
        if !replay.is_empty() {
            dedupe.insert("replayKey".to_owned(), replay.into());
        }
        if !coalesce.is_empty() {
            dedupe.insert("coalesceKey".to_owned(), coalesce.into());
        }
        if let Some(window) = window {
            dedupe.insert("coalesceWindowSeconds".to_owned(), window.into());
        }
        schedule["dedupe"] = dedupe.into();
    }
    if let Some(parsed) = parsed {
        schedule["filters"] = parsed.into();
    }
    Ok(schedule)
}

/// The address a webhook is called at, as it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    /// It holds the secret of the webhook.
    pub shown: Secret,
    pub copyable: bool,
    pub note: Option<&'static str>,
}

/// `webhookAddress` of a task's `webhook`, for the server at `origin`. None for a task without one.
///
/// The web app's notes also offer its maker's hosted service, which this app has nothing of.
#[must_use]
pub fn address(task: &Value, origin: &str) -> Option<Address> {
    let endpoint = &task["webhook"];
    let path = endpoint["path"].as_str()?;
    if let Some(url) = endpoint["url"].as_str() {
        return Some(Address {
            shown: Secret::new(url),
            copyable: true,
            note: None,
        });
    }
    let Some(url) = Url::parse(origin)
        .ok()
        .and_then(|base| base.join(path).ok())
    else {
        return Some(Address {
            shown: Secret::new(path),
            copyable: false,
            note: None,
        });
    };
    let here = match url.host() {
        Some(Host::Domain(name)) => name.trim_end_matches('.') == "localhost",
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    };
    Some(Address {
        note: Some(if here {
            "Only this computer can call this address."
        } else {
            "Works wherever this environment's address is reachable, for example over Tailscale \
             or your own proxy."
        }),
        shown: Secret::new(String::from(url)),
        copyable: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upstream() -> Value {
        serde_json::from_str(include_str!("../tests/upstream/expected/webhook.json"))
            .expect("the answers")
    }

    #[test]
    fn a_form_saves_what_the_web_app_saves() {
        let answers = upstream();
        for case in answers["saves"].as_array().expect("saves") {
            let text = |key: &str| case["texts"][key].as_str().unwrap().to_owned();
            let choices = Choices {
                signature: case["choices"]["signature"] == true,
                base64: case["choices"]["base64"] == true,
                ops: (case["choices"]["ops"].as_array().unwrap().iter())
                    .map(|op| Op::read(op.as_str().unwrap()).unwrap())
                    .collect(),
            };
            let texts = Texts {
                max_age: text("maxAge"),
                replay_key: text("replayKey"),
                coalesce_key: text("coalesceKey"),
                window: text("window"),
                header: text("header"),
                prefix: text("prefix"),
                secret: text("secret"),
                filters: serde_json::from_value(case["texts"]["filters"].clone()).unwrap(),
            };
            let saved = &case["saved"];
            let opened_on = (!saved.is_null()).then(|| json!({"schedule": saved}));
            let live = case["liveType"].as_str().map(|kind| {
                json!({"schedule": {"type": kind}, "webhook": {"hasSecret": case["hasSecret"]}})
            });
            let said = schedule(&choices, &texts, opened_on.as_ref(), live.as_ref());
            let said = match said {
                Ok(schedule) => json!({ "schedule": schedule }),
                Err(error) => json!({ "error": error }),
            };
            assert_eq!(said, case["result"], "{case}");
        }
    }

    #[test]
    fn templates_and_addresses_are_read_as_the_web_app_reads_them() {
        let answers = upstream();
        for case in answers["templates"].as_array().expect("templates") {
            let template = case[0].as_str().unwrap();
            assert_eq!(is_template(template), case[1] == true, "{template}");
        }
        for case in answers["addresses"].as_array().expect("addresses") {
            let task = json!({"webhook": {"path": case["path"], "url": case["url"]}});
            let said = address(&task, case["origin"].as_str().unwrap()).unwrap();
            assert_eq!(said.shown.reveal(), case["address"], "{case}");
            assert_eq!(said.copyable, case["copyable"] == true, "{case}");
            let here = said.note.map(|note| note.starts_with("Only this computer"));
            assert_eq!(here, case["here"].as_bool(), "{case}");
        }
    }
}
