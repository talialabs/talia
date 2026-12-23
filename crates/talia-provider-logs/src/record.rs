//! Which records are kept, how large one may be and which file it goes to.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use talia_prims::js;

/// Of a serialized record, in bytes; of the strings and keys of an event, in
/// UTF-16 units.
pub(crate) const MAX_RECORD: usize = 64 * 1024;
const MAX_FIELDS: usize = 1_024;
const MAX_DEPTH: usize = 16;
/// `ATTACHMENT_ID_THREAD_SEGMENT_MAX_CHARS`.
const MAX_SEGMENT: usize = 80;
/// The file of records that belong to no thread.
const GLOBAL: &str = "_global";

/// Which side of the server a record is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    /// What passed between the agent and the server.
    Native,
    Canonical,
    Orchestration,
}

impl Stream {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Native => "NTIVE",
            Self::Canonical => "CANON",
            Self::Orchestration => "ORCH",
        }
    }
}

const TRANSIENT_EVENTS: &[&str] = &[
    "content.delta",
    "hook.progress",
    "item.updated",
    "task.progress",
    "thread.realtime.audio.delta",
    "tool.progress",
    "turn.proposed.delta",
];
const TRANSIENT_METHODS: &[&str] = &[
    "item/agentMessage/delta",
    "item/commandExecution/outputDelta",
    "item/fileChange/outputDelta",
    "item/plan/delta",
    "item/reasoning/summaryTextDelta",
    "item/reasoning/textDelta",
    "thread/realtime/outputAudio/delta",
    "thread/realtime/transcript/delta",
    "turn/diff/updated",
];
const TRANSIENT_ACP_UPDATES: &[&str] = &["agent_message_chunk", "agent_thought_chunk"];
const TRANSIENT_CURSOR_UPDATES: &[&str] = &[
    "text-delta",
    "thinking-delta",
    "token-delta",
    "shell-output-delta",
    "partial-tool-call",
];

/// The value under `key` when it is an object or an array, as JavaScript's
/// `typeof` has it.
fn object<'a>(of: &'a Value, key: &str) -> Option<&'a Value> {
    of.get(key)
        .filter(|value| value.is_object() || value.is_array())
}

fn text<'a>(of: &'a Value, key: &str) -> Option<&'a str> {
    of.get(key).and_then(Value::as_str)
}

fn among(list: &[&str], found: Option<&str>) -> bool {
    found.is_some_and(|found| list.contains(&found))
}

/// `shouldPersistProviderEvent`: deltas and other passing news are left out,
/// as what they add up to is recorded when it is whole.
#[must_use]
pub fn should_persist(stream: Stream, event: &Value) -> bool {
    if stream == Stream::Orchestration || !(event.is_object() || event.is_array()) {
        return true;
    }
    if among(TRANSIENT_EVENTS, text(event, "type")) {
        return false;
    }
    if stream != Stream::Native {
        return true;
    }
    let envelope = object(event, "event").unwrap_or(event);
    // Decoded frames preserve what the raw ones say.
    if text(envelope, "stage") == Some("raw") {
        return false;
    }
    let decoded = text(envelope, "stage") == Some("decoded");
    let native = object(envelope, "payload")
        .filter(|_| decoded)
        .unwrap_or(envelope);
    let method = text(native, "method");
    if among(TRANSIENT_METHODS, method)
        || method.is_some_and(|it| it.starts_with("claude/stream_event/content_block_delta/"))
    {
        return false;
    }
    let kind = text(native, "type");
    if kind == Some("system") && text(native, "subtype") == Some("thinking_tokens") {
        return false;
    }
    if kind == Some("message.part.delta") {
        return false;
    }
    if kind == Some("stream_event")
        && object(native, "event").and_then(|it| text(it, "type")) == Some("content_block_delta")
    {
        return false;
    }
    if kind == Some("interaction.update") {
        let Some(mut update) = object(native, "update") else {
            return true;
        };
        // Subagent updates arrive wrapped.
        if text(update, "type") == Some("tool-call-delta") {
            let Some(inner) = object(update, "taskUpdate") else {
                return true;
            };
            update = inner;
        }
        return !among(TRANSIENT_CURSOR_UPDATES, text(update, "type"));
    }
    let Some(payload) = object(native, "payload") else {
        return true;
    };
    if method == Some("session/update") {
        let update = object(payload, "update");
        return !among(
            TRANSIENT_ACP_UPDATES,
            update.and_then(|it| text(it, "sessionUpdate")),
        );
    }
    if kind == Some("message.part.updated") {
        let part = object(payload, "properties").and_then(|it| object(it, "part"));
        let Some(part) = part else {
            return true;
        };
        match text(part, "type") {
            Some("text" | "reasoning") => return false,
            // Running snapshots repeat growing output.
            Some("tool") => {
                if let Some(state) = object(part, "state") {
                    return text(state, "status") != Some("running");
                }
            }
            _ => {}
        }
    }
    true
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// What is left of the allowance of one record.
struct Left {
    characters: usize,
    fields: usize,
}

impl Left {
    fn take(&mut self, characters: usize) -> bool {
        let left = self.characters.checked_sub(characters);
        self.characters = left.unwrap_or(0);
        left.is_some()
    }

    fn member(&mut self, key: usize, value: &Value, depth: usize) -> bool {
        let Some(fields) = self.fields.checked_sub(1) else {
            return false;
        };
        self.fields = fields;
        self.take(key) && self.fits(value, depth + 1)
    }

    fn fits(&mut self, value: &Value, depth: usize) -> bool {
        match value {
            Value::String(text) => self.take(units(text)),
            Value::Array(items) => {
                depth <= MAX_DEPTH
                    && items.len() <= self.fields
                    && items.iter().enumerate().all(|(index, item)| {
                        let key = index.checked_ilog10().unwrap_or(0) as usize + 1;
                        self.member(key, item, depth)
                    })
            }
            Value::Object(map) => {
                depth <= MAX_DEPTH
                    && map
                        .iter()
                        .all(|(key, item)| self.member(units(key), item, depth))
            }
            _ => true,
        }
    }
}

/// `boundProviderEventForLogging`: the event itself, or its summary when it is
/// too large, too deep or has too many fields.
#[must_use]
pub fn bound(event: &Value) -> Cow<'_, Value> {
    let mut left = Left {
        characters: MAX_RECORD,
        fields: MAX_FIELDS,
    };
    if left.fits(event, 0) {
        Cow::Borrowed(event)
    } else {
        Cow::Owned(summarize(event))
    }
}

const SUMMARY_FIELDS: &[&str] = &[
    "provider",
    "protocol",
    "kind",
    "providerSessionId",
    "direction",
    "stage",
    "type",
    "subtype",
    "method",
    "id",
    "threadId",
    "turnId",
    "requestId",
    "session_id",
    "status",
    "is_error",
    "api_error_status",
    "terminal_reason",
    "stop_reason",
    "operation",
    "code",
    "willRetry",
    "message",
    "event",
    "payload",
    "params",
    "result",
    "thread",
    "turn",
    "error",
    "turns",
    "items",
    "content",
];

fn summary(value: &Value, depth: usize, left: &mut Left) -> Value {
    match value {
        Value::String(text) => {
            let length = units(text);
            if length > left.characters.min(1_024) {
                return serde_json::json!({ "omittedCharacters": length });
            }
            left.characters -= length;
            value.clone()
        }
        Value::Array(items) => serde_json::json!({ "itemCount": items.len() }),
        Value::Object(map) => {
            let mut kept = Map::new();
            kept.insert("truncated".to_owned(), true.into());
            if depth >= 6 {
                return kept.into();
            }
            for &key in SUMMARY_FIELDS {
                if left.fields == 0 {
                    break;
                }
                let Some(nested) = map.get(key) else {
                    continue;
                };
                left.fields -= 1;
                kept.insert(key.to_owned(), summary(nested, depth + 1, left));
            }
            kept.into()
        }
        _ => value.clone(),
    }
}

/// `summarizeProviderEvent`: the fields that say what an event was, with long
/// strings and arrays counted and not shown.
#[must_use]
pub fn summarize(event: &Value) -> Value {
    let mut left = Left {
        characters: 8 * 1024,
        fields: 128,
    };
    summary(event, 0, &mut left)
}

/// `toSafeThreadAttachmentSegment`.
fn safe_segment(thread: &str) -> Option<String> {
    let mut segment = String::new();
    for found in js::trim(thread).to_lowercase().chars() {
        match found {
            'a'..='z' | '0'..='9' | '_' => segment.push(found),
            _ if !segment.ends_with('-') => segment.push('-'),
            _ => {}
        }
    }
    let ends = |found: char| found == '-' || found == '_';
    let mut segment = segment.trim_matches(ends).to_owned();
    segment.truncate(MAX_SEGMENT);
    let kept = segment.trim_end_matches(ends).len();
    segment.truncate(kept);
    match segment.as_str() {
        "" => None,
        "pending" => Some("_pending".to_owned()),
        _ => Some(segment),
    }
}

/// `resolveThreadSegment`.
pub(crate) fn thread_segment(thread: Option<&str>) -> String {
    let Some(raw) = thread else {
        return GLOBAL.to_owned();
    };
    let Some(mut segment) = safe_segment(raw) else {
        return GLOBAL.to_owned();
    };
    // Delegated thread ids share a prefix longer than the segment, so ids that
    // may be cut get a hash.
    if units(raw) > MAX_SEGMENT {
        segment.push('-');
        for byte in &Sha256::digest(raw.as_bytes())[..8] {
            let _ = write!(segment, "{byte:02x}");
        }
    }
    segment
}

/// What the names of the files of the log at `path` start with: `events.` for
/// `events.log`.
pub(crate) fn prefix(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default();
    format!("{}.", stem.to_string_lossy())
}

/// `providerThreadLogPath`: the file of `thread` in the log at `path`.
#[must_use]
pub fn thread_log_path(path: &Path, thread: &str) -> PathBuf {
    let folder = path.parent().unwrap_or(Path::new("."));
    let segment = thread_segment(Some(thread));
    folder.join(format!("{}{segment}.log", prefix(path)))
}
