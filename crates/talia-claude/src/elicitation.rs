//! What an MCP server asks a person through Claude, and the answer that goes
//! back: upstream's `claudeMcpElicitationAcceptance` and what it takes of
//! `provider/CodexMcpElicitation.ts`. The card is in `session/permissions.rs`.
//!
//! The card collects consent only: a person approves or refuses, and types
//! nothing. A form that needs more than that is cancelled without a card, and
//! so is a page to sign in on. A form's own defaults are not used: they could
//! grant what nobody saw.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};
use talia_claude_cli::ElicitationRequest;
use talia_prims::js;

/// One field of a form (`McpElicitationFormField`).
struct Field<'a> {
    name: &'a str,
    kind: Option<&'a str>,
    title: Option<&'a str>,
    description: Option<&'a str>,
    /// What can be chosen, in order.
    choices: Vec<&'a str>,
}

struct Form<'a> {
    fields: Vec<Field<'a>>,
    required: Vec<&'a str>,
}

/// A text that may be absent or null; `None` for anything else.
fn optional<'a>(object: &'a Map<String, Value>, key: &str) -> Option<Option<&'a str>> {
    match object.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(text)) => Some(Some(text)),
        Some(_) => None,
    }
}

/// A list of texts that may be absent or null.
fn texts(value: Option<&Value>) -> Option<Option<Vec<&str>>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(Value::Array(items)) => Some(Some(
            items.iter().map(Value::as_str).collect::<Option<_>>()?,
        )),
        Some(_) => None,
    }
}

fn field<'a>(name: &'a str, field: &'a Value) -> Option<Field<'a>> {
    let field = field.as_object()?;
    let listed = texts(field.get("enum"))?;
    texts(field.get("enumNames"))?;
    let titled = match field.get("oneOf") {
        None | Some(Value::Null) => None,
        Some(Value::Array(options)) => Some(
            options
                .iter()
                .map(|option| {
                    let option = option.as_object()?;
                    optional(option, "title")?;
                    option.get("const")?.as_str()
                })
                .collect::<Option<Vec<_>>>()?,
        ),
        Some(_) => return None,
    };
    Some(Field {
        name,
        kind: optional(field, "type")?,
        title: optional(field, "title")?,
        description: optional(field, "description")?,
        choices: titled.or(listed).unwrap_or_default(),
    })
}

/// The form of a request (`mcpElicitationFormFields`). Nothing for a page, and
/// for a schema that is not a form one can read.
fn form(request: &ElicitationRequest) -> Option<Form<'_>> {
    if request.mode.as_deref() == Some("url") {
        return None;
    }
    let schema = request.requested_schema.as_ref()?.as_object()?;
    let fields = match schema.get("properties") {
        None => Vec::new(),
        Some(Value::Object(properties)) => properties
            .iter()
            .map(|(name, value)| field(name, value))
            .collect::<Option<_>>()?,
        Some(_) => return None,
    };
    Some(Form {
        fields,
        required: texts(schema.get("required"))?.unwrap_or_default(),
    })
}

#[derive(PartialEq, Eq)]
enum Persist {
    ForSession,
    Always,
}

/// `mcpElicitationPersistenceDecision`.
fn persists(value: &str) -> Option<Persist> {
    let value = js::to_lower_case(value);
    if value.contains("session") {
        return Some(Persist::ForSession);
    }
    ["always", "permanent", "forever", "persistent"]
        .iter()
        .any(|word| value.contains(word))
        .then_some(Persist::Always)
}

/// Whether a choice is a plain yes, for this time.
fn approves_once(value: &str) -> bool {
    static YES: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r"^(?:once|accept|approve|allow)(?:[_\s-]*(?:once(?:[_\s-]*only)?|this[_\s-]*time))?$",
        )
        .ok()
    });
    let value = js::trim(value).to_ascii_lowercase();
    YES.as_ref().is_some_and(|yes| yes.is_match(&value)) && persists(&value).is_none()
}

/// Whether a yes to this boolean field would be remembered.
fn remembers(field: &Field<'_>) -> bool {
    persists(field.name).is_some()
        || js::to_lower_case(field.name) == "persist"
        || persists(field.title.unwrap_or_default()).is_some()
        || persists(field.description.unwrap_or_default()).is_some()
}

/// What to send when a person approves. `None` when the card, which only asks
/// for consent, cannot answer the request.
pub fn acceptance(request: &ElicitationRequest) -> Option<Value> {
    let form = form(request)?;
    let mut content = Map::new();
    for field in &form.fields {
        let chosen = field.choices.iter().find(|value| approves_once(value));
        if let Some(value) = chosen {
            content.insert(field.name.to_owned(), (*value).into());
        } else if field.kind == Some("boolean") && remembers(field) {
            content.insert(field.name.to_owned(), false.into());
        }
    }
    form.required
        .iter()
        .all(|name| content.contains_key(*name))
        .then_some(Value::Object(content))
}

// The SDK drops the server's `_meta.persist`, so the schema is the only sign of
// a choice for the session. Refuse unless the choice says so plainly.
const SCOPE_WORDS: &[&str] = &[
    "current", "during", "entire", "for", "in", "only", "session", "the", "this", "whole",
];

const APPROVING_WORDS: &[&str] = &[
    "accept",
    "accepted",
    "allow",
    "allowed",
    "approve",
    "approved",
    "enable",
    "enabled",
    "grant",
    "granted",
    "ok",
    "permit",
    "permitted",
    "persist",
    "remember",
    "trust",
    "trusted",
    "unblock",
    "unblocked",
    "yes",
];

const NEGATING_WORDS: &[&str] = &[
    "ban",
    "banned",
    "block",
    "blocked",
    "cancel",
    "canceled",
    "cancelled",
    "cannot",
    "cant",
    "decline",
    "declined",
    "deny",
    "denied",
    "disable",
    "disabled",
    "disallow",
    "disallowed",
    "dismiss",
    "dismissed",
    "dont",
    "forbid",
    "forbidden",
    "never",
    "no",
    "not",
    "prevent",
    "prevented",
    "prohibit",
    "prohibited",
    "refuse",
    "refused",
    "reject",
    "rejected",
    "revoke",
    "revoked",
    "skip",
    "skipped",
    "stop",
    "wont",
];

/// `isApprovingSessionChoice`: whole words only, camelCase split first, so that
/// "unblock" is not read as a refusal.
fn approves_for_session(value: &str) -> bool {
    if persists(value) != Some(Persist::ForSession) {
        return false;
    }
    let mut spaced = String::new();
    let mut previous = ' ';
    for ch in value.chars().filter(|ch| !matches!(ch, '\'' | '’')) {
        if previous.is_ascii_lowercase() && ch.is_ascii_uppercase() {
            spaced.push(' ');
        }
        spaced.push(ch);
        previous = ch;
    }
    let lower = js::to_lower_case(&spaced);
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_ascii_lowercase())
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() || words.iter().any(|word| NEGATING_WORDS.contains(word)) {
        return false;
    }
    words.iter().all(|word| SCOPE_WORDS.contains(word))
        || words.iter().any(|word| APPROVING_WORDS.contains(word))
}

/// `mcpElicitationOffersSessionApproval`.
pub fn offers_session(request: &ElicitationRequest) -> bool {
    form(request).is_some_and(|form| {
        form.fields
            .iter()
            .flat_map(|field| &field.choices)
            .any(|value| approves_for_session(value))
    })
}

/// What the card says besides the server's own message: who asks, and what can
/// be answered.
pub fn presentation(request: &ElicitationRequest, session: bool) -> Map<String, Value> {
    let name = request.display_name.as_ref().or(request.title.as_ref());
    let option = |decision: &str, label: &str| json!({ "decision": decision, "label": label });
    let mut options = vec![option("cancel", "Cancel"), option("decline", "Decline")];
    if session {
        options.push(option("acceptForSession", "Always allow this session"));
    }
    options.push(option("accept", "Approve"));
    let mut shown = Map::new();
    let name = name.unwrap_or(&request.server_name);
    shown.insert("appName".into(), name.clone().into());
    shown.insert("options".into(), options.into());
    shown
}
