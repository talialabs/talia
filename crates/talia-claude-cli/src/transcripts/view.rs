//! Turning a chain of entries into the messages the SDK returns (`RO`, `Lke`,
//! `OO`), and a subagent's transcript (`s$`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::Entry;
use super::chain;
use super::load::{self, Delivered, Parsed, queued_field, text};
use super::locate::sorted_entries;

/// What the CLI writes when a request is stopped (`KM`).
const INTERRUPTIONS: [&str; 5] = [
    "[Request interrupted by user]",
    "[Request interrupted: the session ended before this agent finished. Nobody asked it to stop.]",
    "[Agent call interrupted: the process running this conversation stopped before this agent \
     finished, so it returned no result. Nobody asked it to stop.]",
    "[Request interrupted by user for tool use]",
    "[Tool call did not complete: the turn was ended to deliver the message that follows. Nothing \
     refused it; re-run it if still needed.]",
];

/// JavaScript's truthiness.
pub(super) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

fn is_true(entry: &Entry, key: &str) -> bool {
    entry.get(key) == Some(&Value::Bool(true))
}

fn kind(entry: &Entry) -> Option<&str> {
    text(entry, "type")
}

fn content(entry: &Entry) -> Option<&Value> {
    entry.get("message")?.get("content")
}

/// Whether an entry from someone other than the user is still shown (`_O`).
fn shown_origin(origin: Option<&Value>) -> bool {
    matches!(
        origin.and_then(|o| o.get("kind")).and_then(Value::as_str),
        Some("channel" | "observer" | "observer-activity" | "slack-ping" | "voice-call" | "peer")
    )
}

/// `GM`: a message that says a request was stopped.
fn is_interruption(entry: &Entry) -> bool {
    let starts = |text: &str| INTERRUPTIONS.iter().any(|mark| text.starts_with(mark));
    if kind(entry) != Some("user") {
        return false;
    }
    match content(entry) {
        Some(Value::String(text)) => starts(text),
        Some(Value::Array(blocks)) => {
            !blocks.is_empty()
                && blocks.iter().all(|block| {
                    let field = |key: &str| block.get(key).and_then(Value::as_str);
                    let text = match field("type") {
                        Some("text") => field("text"),
                        Some("tool_result")
                            if block.get("is_error") == Some(&Value::Bool(true)) =>
                        {
                            field("content")
                        }
                        _ => None,
                    };
                    text.is_some_and(starts)
                })
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Record,
    Output,
    Caveat,
}

/// `mF`: which part of a local command a message is.
fn local_command(entry: &Entry) -> Option<Command> {
    if entry.contains_key("promptSource") {
        return None;
    }
    let text = match content(entry)? {
        Value::String(text) => text.as_str(),
        Value::Array(blocks) => blocks
            .iter()
            .rev()
            .find(|block| block.get("type").and_then(Value::as_str) == Some("text"))?
            .get("text")?
            .as_str()?,
        _ => return None,
    };
    [
        ("<command-name>", Command::Record),
        ("<local-command-stdout>", Command::Output),
        ("<local-command-stderr>", Command::Output),
        ("<local-command-caveat>", Command::Caveat),
    ]
    .into_iter()
    .find(|(tag, _)| text.starts_with(tag))
    .map(|(_, part)| part)
}

/// `Pke`: the records and output of local commands that ran to their end.
fn completed_commands(entries: &[&Entry]) -> HashSet<usize> {
    let mut completed = HashSet::new();
    for (at, entry) in entries.iter().enumerate() {
        if kind(entry) != Some("user")
            || !truthy(entry.get("isMeta"))
            || local_command(entry) != Some(Command::Caveat)
        {
            continue;
        }
        let mut recorded = false;
        for (at, later) in entries.iter().enumerate().skip(at + 1) {
            if kind(later) == Some("assistant") {
                break;
            }
            if kind(later) != Some("user") || truthy(later.get("isMeta")) {
                continue;
            }
            match local_command(later) {
                Some(Command::Record) if !recorded => recorded = true,
                Some(Command::Output) if recorded => {}
                _ => break,
            }
            completed.insert(at);
        }
    }
    completed
}

/// `kke`: for each entry, whether a reply comes before the next prompt.
fn replied(entries: &[&Entry], completed: &HashSet<usize>) -> Vec<bool> {
    let mut replied = vec![false; entries.len()];
    let mut reply_next = false;
    for (at, entry) in entries.iter().enumerate().rev() {
        replied[at] = reply_next;
        let tool_result = kind(entry) == Some("user")
            && truthy(entry.get("parentUuid"))
            && content(entry)
                .and_then(Value::as_array)
                .is_some_and(|blocks| {
                    blocks.iter().any(|block| {
                        block.get("type").and_then(Value::as_str) == Some("tool_result")
                    })
                });
        if kind(entry) == Some("assistant") || tool_result || is_interruption(entry) {
            reply_next = true;
        } else if kind(entry) == Some("user")
            && !truthy(entry.get("isMeta"))
            && !truthy(entry.get("isCompactSummary"))
            && !completed.contains(&at)
        {
            reply_next = false;
        }
    }
    replied
}

/// `Ike`: whether each queued command with a delivery record was taken in.
fn delivery_flags(entries: &[&Entry], delivered: &Delivered) -> HashMap<usize, bool> {
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (at, entry) in entries.iter().enumerate() {
        let key = match queued_field(entry, "delivery_id") {
            Some(id) => Some(format!("delivery:{id}")),
            None => queued_field(entry, "source_uuid").map(|uuid| format!("uuid:{uuid}")),
        };
        if let Some(key) = key.filter(|key| delivered.contains_key(key)) {
            groups.entry(key).or_default().push(at);
        }
    }
    let mut flags = HashMap::new();
    for (key, group) in groups {
        if key.starts_with("delivery:") {
            for at in group {
                let uuid = text(entries[at], "uuid").unwrap_or_default();
                flags.insert(at, delivered.contains_key(&format!("entry:{uuid}")));
            }
            continue;
        }
        let count = delivered.get(&key).copied().unwrap_or(0);
        let first = group.len().saturating_sub(count);
        for (index, at) in group.into_iter().enumerate() {
            flags.insert(at, index >= first);
        }
    }
    flags
}

/// Who a queued command came from (`mM`).
fn command_origin(attachment: &Entry, origin: Option<&Value>) -> Option<Value> {
    let notification = || {
        let mut origin = Map::new();
        origin.insert("kind".into(), "task-notification".into());
        Value::Object(origin)
    };
    let mode = text(attachment, "commandMode");
    let origin = origin
        .map(normalised_origin)
        .or_else(|| (mode == Some("task-notification")).then(notification));
    let run = text(attachment, "runId").filter(|run| valid_id(run));
    match (origin, run) {
        (Some(Value::Object(mut origin)), Some(run))
            if text(&origin, "kind") == Some("task-notification")
                && !origin.contains_key("runId") =>
        {
            origin.insert("runId".into(), run.into());
            Some(Value::Object(origin))
        }
        (origin, _) => origin,
    }
}

/// `eTe`, what a tool call or run id may be.
fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

/// `mC`: a task notification keeps only the fields it may show.
fn normalised_origin(origin: &Value) -> Value {
    let Some(map) = origin
        .as_object()
        .filter(|map| text(map, "kind") == Some("task-notification"))
    else {
        return origin.clone();
    };
    let mut shown = Map::new();
    shown.insert("kind".into(), "task-notification".into());
    for key in ["subkind", "fireReason", "producer"] {
        if let Some(value) = map.get(key) {
            shown.insert(key.into(), value.clone());
        }
    }
    if let Some(run) = text(map, "runId").filter(|run| valid_id(run)) {
        shown.insert("runId".into(), run.into());
    }
    if text(map, "taskKind") == Some("mcp-task") {
        shown.insert("taskKind".into(), "mcp-task".into());
    }
    Value::Object(shown)
}

/// `Dke`: a queued command that was read becomes a user message.
fn as_message(entry: &Entry, keep_meta: bool, uuids: &mut HashSet<String>) -> Option<Entry> {
    if kind(entry) != Some("attachment") {
        return None;
    }
    let attachment = entry.get("attachment")?.as_object()?;
    // `fF`: an origin is an object naming its kind.
    let origin = attachment
        .get("origin")
        .filter(|origin| origin.get("kind").is_some_and(Value::is_string));
    let prompt = attachment
        .get("prompt")
        .filter(|prompt| prompt.is_string() || prompt.is_array())?;
    // `aF`: a forwarded command is not the user's.
    let forwarded = attachment
        .get("forwardedIntent")
        .and_then(|intent| intent.get("lineage"))
        .and_then(Value::as_str)
        .is_some_and(|lineage| !lineage.is_empty());
    let meta = truthy(attachment.get("isMeta"));
    if text(attachment, "type") != Some("queued_command")
        || (meta && !keep_meta && !shown_origin(origin))
        || forwarded
    {
        return None;
    }
    let own = text(entry, "uuid").unwrap_or_default();
    let uuid = text(attachment, "source_uuid")
        .filter(|source| !source.is_empty())
        .unwrap_or(own);
    if uuid != own && uuids.contains(uuid) {
        return None;
    }
    uuids.insert(uuid.to_owned());

    let mut message = Map::new();
    message.insert("role".into(), "user".into());
    message.insert("content".into(), prompt.clone());
    let mut user = Map::new();
    user.insert("type".into(), "user".into());
    user.insert("uuid".into(), uuid.into());
    let copy = |user: &mut Entry, key: &str| {
        if let Some(value) = entry.get(key) {
            user.insert(key.into(), value.clone());
        }
    };
    copy(&mut user, "parentUuid");
    copy(&mut user, "sessionId");
    copy(&mut user, "timestamp");
    user.insert("message".into(), Value::Object(message));
    user.insert("isMeta".into(), meta.into());
    if let Some(origin) = command_origin(attachment, origin) {
        user.insert("origin".into(), origin);
    }
    user.insert("isQueuedCommand".into(), true.into());
    copy(&mut user, "isSidechain");
    copy(&mut user, "teamName");
    Some(user)
}

struct Normalise<'a> {
    keep_meta: bool,
    /// The queued commands after the leaf, which are always shown.
    trailing: HashSet<&'a str>,
    delivered: &'a Delivered,
}

impl Normalise<'_> {
    /// `RO`.
    fn apply<'e>(&self, entries: &[&'e Entry]) -> Vec<Cow<'e, Entry>> {
        let completed = completed_commands(entries);
        let replied = replied(entries, &completed);
        let flags = delivery_flags(entries, self.delivered);
        let mut uuids: HashSet<String> = entries
            .iter()
            .filter_map(|entry| text(entry, "uuid").map(str::to_owned))
            .collect();
        entries
            .iter()
            .enumerate()
            .map(|(at, entry)| {
                if completed.contains(&at) {
                    let mut entry = (*entry).clone();
                    entry.insert("isCompletedLocalCommand".into(), true.into());
                    return Cow::Owned(entry);
                }
                let read = flags.get(&at).copied().unwrap_or_else(|| {
                    let uuid = text(entry, "uuid").unwrap_or_default();
                    replied[at] || self.trailing.contains(uuid)
                });
                read.then(|| as_message(entry, self.keep_meta, &mut uuids))
                    .flatten()
                    .map_or(Cow::Borrowed(*entry), Cow::Owned)
            })
            .collect()
    }
}

/// `OO`: the message as the SDK returns it.
fn sdk_message(entry: &Entry, parent_tool: Option<&str>, parent_agent: Option<&str>) -> Value {
    let mut message = Map::new();
    let copy = |from: &str, to: &str, message: &mut Entry| {
        if let Some(value) = entry.get(from) {
            message.insert(to.into(), value.clone());
        }
    };
    copy("type", "type", &mut message);
    copy("uuid", "uuid", &mut message);
    copy("sessionId", "session_id", &mut message);
    copy("message", "message", &mut message);
    message.insert("parent_tool_use_id".into(), parent_tool.into());
    message.insert("parent_agent_id".into(), parent_agent.into());
    if is_true(entry, "interruptedByShutdown") {
        message.insert("interruptedByShutdown".into(), true.into());
    }
    if text(entry, "toolDenialUnanswered") == Some("stream-closed") {
        message.insert("toolDenialUnanswered".into(), "stream-closed".into());
    }
    if is_true(entry, "isCompactSummary") {
        message.insert("isCompactSummary".into(), true.into());
    }
    if is_true(entry, "isMeta")
        || is_true(entry, "isCompactSummary")
        || is_true(entry, "isVisibleInTranscriptOnly")
    {
        message.insert("is_meta".into(), true.into());
    }
    for flag in ["isQueuedCommand", "isCompletedLocalCommand"] {
        if is_true(entry, flag) {
            message.insert(flag.into(), true.into());
        }
    }
    copy("timestamp", "timestamp", &mut message);
    if let Some(origin) = entry.get("origin").filter(|origin| !origin.is_null()) {
        let origin = normalised_origin(origin);
        if truthy(Some(&origin)) {
            message.insert("origin".into(), origin);
        }
    }
    Value::Object(message)
}

/// `QF`.
pub(super) fn session_messages(parsed: &Parsed) -> Vec<Value> {
    let entries: Vec<&Entry> = parsed.entries.iter().collect();
    let mut chain = chain::chain(&entries);
    let trailing = chain::queued_after(&entries, &chain);
    let normalise = Normalise {
        keep_meta: false,
        trailing: trailing
            .iter()
            .filter_map(|entry| text(entry, "uuid"))
            .collect(),
        delivered: &parsed.delivered,
    };
    chain.entries.extend(trailing);
    normalise
        .apply(&chain.entries)
        .iter()
        // `Lke`.
        .filter(|entry| {
            matches!(kind(entry), Some("user" | "assistant"))
                && (!truthy(entry.get("isMeta")) || shown_origin(entry.get("origin")))
                && !truthy(entry.get("isSidechain"))
                && !truthy(entry.get("teamName"))
        })
        .map(|entry| sdk_message(entry, None, None))
        .collect()
}

/// The first `agent-<id>.jsonl` under the folder, in `readdir` order (`r$`).
fn agent_file(folder: &Path, name: &str) -> Option<PathBuf> {
    for entry in sorted_entries(folder).ok()? {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_file() && entry.file_name().to_str() == Some(name) {
            return Some(entry.path());
        }
        if kind.is_dir()
            && let Some(found) = agent_file(&entry.path(), name)
        {
            return Some(found);
        }
    }
    None
}

/// The chain from the last message up (`CIe`, `AIe`).
fn agent_chain(entries: &[Entry]) -> Vec<&Entry> {
    let uuid = |entry: &Entry| text(entry, "uuid").map(str::to_owned);
    let by_uuid: HashMap<String, &Entry> = entries
        .iter()
        .filter_map(|entry| Some((uuid(entry)?, entry)))
        .collect();
    let leaf = entries
        .iter()
        .rfind(|entry| matches!(kind(entry), Some("user" | "assistant")));
    let mut seen = HashSet::new();
    let mut line: Vec<&Entry> = std::iter::successors(leaf, |entry| {
        text(entry, "parentUuid").and_then(|up| by_uuid.get(up).copied())
    })
    .take_while(|entry| seen.insert(uuid(entry)))
    .collect();
    line.reverse();
    line
}

/// `s$` and `HO`, given the session's own transcript.
pub(super) fn subagent_messages(session: &Path, agent_id: &str) -> Vec<Value> {
    let folder = session.with_extension("").join("subagents");
    let Some(file) = agent_file(&folder, &format!("agent-{agent_id}.jsonl")) else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(&file) else {
        return Vec::new();
    };
    let sidecar = std::fs::read(file.with_extension("meta.json"))
        .ok()
        .and_then(|bytes| talia_json::parse(&String::from_utf8_lossy(&bytes)).ok())
        .unwrap_or_default();
    let field = |key: &str| sidecar.get(key).and_then(Value::as_str);
    let parent_tool = field("toolUseId").filter(|id| valid_id(id));
    // `RS`: letters, digits, `_` and `-`.
    let parent_agent = field("parentAgentId").filter(|id| valid_id(id) && !id.contains(['.', ':']));

    let entries: Vec<Entry> = load::lines(&bytes)
        .filter(|entry| {
            matches!(kind(entry), Some("user" | "assistant" | "attachment"))
                && text(entry, "uuid").is_some()
        })
        .collect();
    let normalise = Normalise {
        keep_meta: true,
        trailing: HashSet::new(),
        delivered: &Delivered::new(),
    };
    normalise
        .apply(&agent_chain(&entries))
        .iter()
        .filter(|entry| matches!(kind(entry), Some("user" | "assistant")))
        .map(|entry| sdk_message(entry, parent_tool, parent_agent))
        .collect()
}
