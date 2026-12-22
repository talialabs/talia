//! What a permission request asks for: `parsePermissionRequest` and what it
//! takes from the tool call the agent announced before.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::js::{Object, filled, object, regex, text, trimmed};
use crate::model::{CallStatus, ToolCall, command_of, tool_call};
use crate::policy::{ChangedPaths, changed_paths};

pub struct Permission {
    pub kind: String,
    /// What the card shows, as the agent sent it.
    pub detail: Option<String>,
}

fn is_empty_record(value: &Value) -> bool {
    value.as_object().is_some_and(Object::is_empty)
}

fn is_command(request: &Object) -> bool {
    object(request.get("subject")).is_some_and(|subject| text(subject, "type") == Some("command"))
}

/// A request may name its tool call by id only; what it leaves out is as the
/// call had it (`withTrackedPermissionToolCall`).
#[must_use]
pub fn with_tracked(request: &Object, tracked: Option<&ToolCall>) -> Object {
    let mut request = request.clone();
    let Some(tracked) = tracked else {
        return request;
    };
    let command = is_command(&request);
    let mut call = object(request.get("toolCall")).cloned().unwrap_or_default();
    if !call.contains_key("title")
        && let Some(title) = tracked.data.get("title").filter(|title| title.is_string())
    {
        call.insert("title".to_owned(), title.clone());
    }
    if !call.contains_key("kind")
        && let Some(kind) = &tracked.kind
        && (!command || kind == "execute")
    {
        call.insert("kind".to_owned(), json!(kind));
    }
    if let Some(known) = tracked.data.get("rawInput") {
        let missing = call
            .get("rawInput")
            .is_none_or(|own| is_empty_record(own) && !known.is_null() && !is_empty_record(known));
        if missing {
            call.insert("rawInput".to_owned(), known.clone());
        }
    }
    let list = |key: &str| tracked.data.get(key).and_then(Value::as_array);
    if !call.contains_key("locations")
        && let Some(locations) = list("locations").filter(|list| !list.is_empty())
    {
        call.insert("locations".to_owned(), json!(locations));
    }
    if !call.contains_key("content")
        && let Some(content) = list("content")
    {
        let unknown = tracked.changed_paths == Some(ChangedPaths::Unknown);
        let known = |entry: &&Value| {
            let mut one = Object::new();
            one.insert("content".to_owned(), json!([entry]));
            unknown || changed_paths(&one) != ChangedPaths::Unknown
        };
        let content: Vec<&Value> = content.iter().filter(known).collect();
        if !content.is_empty() {
            call.insert("content".to_owned(), json!(content));
        }
    }
    request.insert("toolCall".to_owned(), Value::Object(call));
    request
}

/// Adds the files the tool call is known to change, for the policy
/// (`withTrackedChangedPaths`).
#[must_use]
pub fn with_changed_paths(request: &Object, tracked: Option<&ToolCall>) -> Object {
    let mut request = request.clone();
    let seen = tracked.and_then(|call| call.changed_paths.as_ref());
    let paths = match seen {
        None => return request,
        Some(ChangedPaths::Known(paths)) if paths.is_empty() => return request,
        Some(ChangedPaths::Known(paths)) => Some(paths),
        Some(ChangedPaths::Unknown) => None,
    };
    let mut call = object(request.get("toolCall")).cloned().unwrap_or_default();
    let own = match call.get("locations") {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(own)) => Some(own.clone()),
        Some(_) => None,
    };
    let locations = match (own, paths) {
        (Some(mut own), Some(paths)) => {
            own.extend(paths.iter().map(|path| json!({"path": path})));
            own
        }
        // No path can be read from this one.
        _ => vec![json!({"path": ""})],
    };
    call.insert("locations".to_owned(), Value::Array(locations));
    request.insert("toolCall".to_owned(), Value::Object(call));
    request
}

const PATH_KEYS: [&str; 8] = [
    "path",
    "filePath",
    "file_path",
    "relativePath",
    "filename",
    "fileName",
    "newPath",
    "oldPath",
];

fn path_of(value: Option<&Value>) -> Option<&str> {
    value?
        .as_str()
        .filter(|path| trimmed(Some(&json!(path))).is_some())
}

fn key_of(path: &str) -> &str {
    path.strip_prefix("file://").unwrap_or(path)
}

/// Every file a request names, in the order they are shown
/// (`extractPermissionFilePaths`).
#[must_use]
pub fn file_paths(call: &Object) -> Vec<String> {
    #[derive(Default)]
    struct Paths {
        shown: Vec<String>,
        seen: HashSet<String>,
    }
    impl Paths {
        fn add(&mut self, value: Option<&Value>) {
            if let Some(path) = path_of(value)
                && self.seen.insert(key_of(path).to_owned())
            {
                self.shown.push(path.to_owned());
            }
        }
        fn moved(&mut self, from: Option<&Value>, to: Option<&Value>) {
            if let (Some(from), Some(to)) = (path_of(from), path_of(to))
                && !self.seen.contains(key_of(from))
                && !self.seen.contains(key_of(to))
            {
                self.seen
                    .extend([key_of(from).to_owned(), key_of(to).to_owned()]);
                self.shown.push(format!("{from} -> {to}"));
            }
        }
    }
    let mut paths = Paths::default();
    let list = |key: &str| {
        call.get(key)
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
    };
    let diffs = || {
        list("content")
            .iter()
            .filter(|entry| entry["type"] == "diff")
    };
    let input = object(call.get("rawInput"));
    for change in diffs()
        .filter_map(|diff| diff["changes"].as_array())
        .flatten()
    {
        if change["operation"] == "move" {
            paths.moved(change.get("oldPath"), change.get("path"));
        }
    }
    if text(call, "kind") == Some("move")
        && let Some(input) = input
    {
        paths.moved(input.get("oldPath"), input.get("newPath"));
    }
    for location in list("locations") {
        paths.add(location.get("path"));
    }
    for diff in diffs() {
        let Some(changes) = diff["changes"].as_array() else {
            paths.add(diff.get("path"));
            continue;
        };
        for change in changes {
            if change["operation"] == "move" {
                paths.add(change.get("oldPath"));
            }
            paths.add(change.get("path"));
        }
    }
    if let Some(input) = input {
        for key in PATH_KEYS {
            paths.add(input.get(key));
        }
    }
    paths.shown
}

regex!(BEFORE, r#"[\s"'`(\[]$"#);
regex!(AFTER, r#"^(?:$|[\s"'`)\]:,;?!]|\.(?:$|[\s"'`)\]]))"#);

/// `titleNamesReadPath`
fn names_path(title: &str, path: &str) -> bool {
    let generic = talia_prims::js::trim(title).to_lowercase();
    let key = key_of(path);
    let edges = |text: &str| talia_prims::js::trim(text) != text;
    if matches!(generic.as_str(), "read file" | "read files")
        || key.is_empty()
        || edges(path)
        || edges(key)
    {
        return false;
    }
    title.match_indices(key).any(|(at, _)| {
        let before = &title[..at];
        (before.is_empty() || BEFORE.is_match(before)) && AFTER.is_match(&title[at + key.len()..])
    })
}

const GENERIC: [&str; 5] = [
    "Ran command",
    "Changed files",
    "Read file",
    "Searched files",
    "Tool",
];

/// `parsePermissionRequest`
#[must_use]
pub fn parse(request: &Object) -> Permission {
    let empty = Object::new();
    let sent = object(request.get("toolCall")).unwrap_or(&empty);
    let call = tool_call(sent, Some(CallStatus::Pending));
    let subject = object(request.get("subject")).filter(|_| is_command(request));
    let kind = if subject.is_some() {
        "execute"
    } else {
        trimmed(sent.get("kind")).unwrap_or("unknown")
    };
    let title = sent
        .get("title")
        .filter(|title| !title.is_null())
        .or(request.get("title"));
    let title = title
        .and_then(Value::as_str)
        .filter(|title| filled(talia_prims::js::trim(title)).is_some());
    let command = subject
        .and_then(|subject| path_of(subject.get("command")))
        .map(str::to_owned)
        .or_else(|| {
            let call = call.as_ref()?;
            let known = call.command.clone()?;
            let sent = command_of(sent.get("rawInput"), title, call.kind.as_deref(), true);
            Some(sent.unwrap_or(known))
        });
    let changed = || {
        let changes = matches!(kind, "edit" | "delete" | "move");
        let paths = if changes {
            file_paths(sent)
        } else {
            Vec::new()
        };
        (!paths.is_empty()).then(|| paths.join("\n"))
    };
    let read = || {
        let paths = if kind == "read" {
            file_paths(sent)
        } else {
            Vec::new()
        };
        match (&paths[..], title) {
            ([], _) => None,
            ([path], Some(title)) if names_path(title, path) => Some(title.to_owned()),
            _ => Some(
                paths
                    .iter()
                    .map(|path| format!("Read {path}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
        }
    };
    let shown = || {
        let shown = call.as_ref()?.title.clone()?;
        if GENERIC.contains(&shown.as_str()) {
            return None;
        }
        let same = title.filter(|title| talia_prims::js::trim(title) == shown);
        Some(same.map_or(shown.clone(), str::to_owned))
    };
    let detail = command
        .or_else(changed)
        .or_else(read)
        .or_else(shown)
        .or_else(|| title.map(str::to_owned))
        .or_else(|| {
            call.as_ref()
                .and_then(|call| call.detail.clone().or(call.title.clone()))
        })
        .or_else(|| text(request, "sessionId").map(|id| format!("Session {id}")));
    Permission {
        kind: kind.to_owned(),
        detail: detail.filter(|detail| !detail.is_empty()),
    }
}

/// The kind of card a request is shown as (`providerRequestKind`).
#[must_use]
pub fn card_kind(kind: &str) -> &'static str {
    match kind {
        "read" | "search" | "fetch" => "file-read",
        "edit" | "delete" | "move" => "file-change",
        _ => "command",
    }
}

/// The agent's option for an answer (`selectPermissionOptionId`).
#[must_use]
pub fn option_of(options: &[Value], decision: &str) -> Option<String> {
    let of = |kind: &str| {
        let option = options.iter().find(|option| option["kind"] == kind)?;
        option["optionId"].as_str().map(str::to_owned)
    };
    match decision {
        // An agent may offer only the one, and "cancelled" would stop the turn.
        "acceptForSession" => of("allow_always").or_else(|| of("allow_once")),
        "accept" => of("allow_once"),
        _ => of("reject_once"),
    }
}

/// `null` stands for no option: the request is given up.
#[must_use]
pub fn outcome(option: Option<String>) -> Value {
    match option {
        Some(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}
