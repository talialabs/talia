//! What `agy` writes about its subagents in its profile, read as upstream's
//! `AntigravityChildWork.ts` reads it. `agy` writes these files while they are
//! read, so a file that is missing, cut off or not what it should be has the
//! meaning upstream gives it, which is not the same for every file. Everything
//! here blocks.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde_json::{Map, Value};
use talia_acp::regex;
use talia_prims::datetime::{DateTimeUtc, Zone, date_parse_in};

/// The longest record of one thing that is read.
pub(crate) const MAX_STEP_BYTES: u64 = 1024 * 1024;
/// How much of a transcript's end is read at most.
pub(crate) const TRANSCRIPT_BYTES: u64 = 256 * 1024;
/// What is read of its end first, for the last line alone.
const LAST_LINE_BYTES: u64 = 64 * 1024;
const MAX_MESSAGE_FILES: usize = 8_192;
const MAX_INBOX_DIRECTORY_FILES: usize = 16_384;
pub(crate) const MAX_DETACHED_CHILDREN: usize = 1_024;

pub(crate) const HIGH_PRIORITY: &str = "MESSAGE_PRIORITY_HIGH";
pub(crate) const LOW_PRIORITY: &str = "MESSAGE_PRIORITY_LOW";

regex!(NATIVE_ID, r"^[A-Za-z0-9-]{1,64}$");

/// Whether `id` may name a folder or a file of the profile.
pub(crate) fn is_native_id(id: &str) -> bool {
    NATIVE_ID.is_match(id)
}

type Object = Map<String, Value>;

// The decoders below are upstream's schemas: a field that may be absent has
// to be what it says when it is there, `null` included, or the whole record
// does not count. `None` is that case.

fn text(object: &Object, key: &str) -> Option<Option<String>> {
    match object.get(key) {
        None => Some(None),
        Some(Value::String(text)) => Some(Some(text.clone())),
        Some(_) => None,
    }
}

fn flag(object: &Object, key: &str) -> Option<Option<bool>> {
    match object.get(key) {
        None => Some(None),
        Some(value) => value.as_bool().map(Some),
    }
}

fn nested<'a>(object: &'a Object, key: &str) -> Option<Option<&'a Object>> {
    match object.get(key) {
        None => Some(None),
        Some(value) => value.as_object().map(Some),
    }
}

/// `JSON.parse`, of a text that has to be an object.
fn object(json: &str) -> Option<Object> {
    match talia_json::parse(json).ok()? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

/// One message of a conversation's inbox.
pub(crate) struct Message {
    pub sender: String,
    pub timestamp: Option<String>,
    pub priority: Option<String>,
    pub content: Option<String>,
    /// `sourceMetadata.conversationId`
    pub source: Option<String>,
    /// `sourceMetadata.tool.conversationId`
    pub tool_conversation: Option<String>,
    /// `sourceMetadata.tool.toolCall`
    pub call: Option<Call>,
}

/// The call that sent a message.
pub(crate) struct Call {
    pub id: String,
    pub name: String,
    /// JSON.
    pub arguments: Option<String>,
}

fn call(record: &Object) -> Option<Call> {
    Some(Call {
        id: text(record, "id")??,
        name: text(record, "name")??,
        arguments: text(record, "argumentsJson")?,
    })
}

fn message(json: &str) -> Option<Message> {
    let record = object(json)?;
    let metadata = nested(&record, "sourceMetadata")?;
    let tool = metadata
        .map(|it| nested(it, "tool"))
        .unwrap_or(Some(None))?;
    let launch = tool
        .map(|it| nested(it, "toolCall"))
        .unwrap_or(Some(None))?;
    Some(Message {
        sender: text(&record, "sender")??,
        timestamp: text(&record, "timestamp")?,
        priority: text(&record, "priority")?,
        content: text(&record, "content")?,
        source: metadata
            .map(|it| text(it, "conversationId"))
            .unwrap_or(Some(None))?,
        tool_conversation: tool
            .map(|it| text(it, "conversationId"))
            .unwrap_or(Some(None))?,
        call: match launch {
            Some(launch) => Some(call(launch)?),
            None => None,
        },
    })
}

/// The record of a subagent that `agy` keeps beside its parent's.
pub(crate) struct ChildRecord {
    pub state: Option<String>,
    /// `subagentDescriptor.role`
    pub role: Option<String>,
}

impl ChildRecord {
    pub fn killed(&self) -> bool {
        self.state.as_deref() == Some("SUBAGENT_STATE_KILLED")
    }
}

/// A worker of the roster in `swarm/members.json`.
pub(crate) struct SwarmMember {
    pub killed: bool,
    pub parked: bool,
    pub stopped: bool,
    pub working: bool,
}

/// The workers of a session by their conversation, in the roster's order.
pub(crate) type Roster = IndexMap<String, SwarmMember>;

fn roster(json: &str, root: &str) -> Option<Roster> {
    let record = object(json)?;
    let mut roster = Roster::new();
    let Some(members) = nested(&record, "members")? else {
        return Some(roster);
    };
    for member in members.values() {
        let member = member.as_object()?;
        let conversation = text(member, "conversation_id")?;
        let role = text(member, "role")?;
        let killed = flag(member, "killed")?;
        let desired = text(member, "desired_state")?;
        let phase = text(member, "phase")?;
        let wake = text(member, "wake_mode")?;
        let Some(conversation) = conversation else {
            continue;
        };
        if conversation == root
            || !is_native_id(&conversation)
            || role.as_deref() == Some("coordinator")
        {
            continue;
        }
        let is = |state: &Option<String>, what: &str| state.as_deref() == Some(what);
        let may_run = |state: &Option<String>| state.as_deref().is_none_or(|it| it == "RUNNING");
        let killed = killed == Some(true) || is(&desired, "KILLED") || is(&phase, "KILLED");
        roster.insert(
            conversation,
            SwarmMember {
                killed,
                parked: is(&wake, "mentions") || is(&wake, "anything"),
                stopped: is(&desired, "STOPPED") || is(&phase, "STOPPED"),
                working: !killed && is(&wake, "working") && may_run(&desired) && may_run(&phase),
            },
        );
    }
    Some(roster)
}

/// One line of a conversation's `transcript.jsonl`.
#[derive(PartialEq)]
pub(crate) struct Step {
    pub index: f64,
    pub source: Option<String>,
    pub kind: String,
    pub status: Option<String>,
    pub created_at: Option<String>,
    pub thinking: Option<String>,
    pub content: Option<String>,
    pub error: Option<String>,
    pub model: Option<String>,
    /// The calls of a planner's response: the name and the arguments.
    pub tool_calls: Option<Vec<(String, Option<Value>)>>,
    pub truncated: Option<Vec<String>>,
}

/// The largest whole number a double holds exactly.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

fn tool_call(value: &Value) -> Option<(String, Option<Value>)> {
    let record = value.as_object()?;
    Some((text(record, "name")??, record.get("args").cloned()))
}

/// `TranscriptLine`: `None` for a line that is cut off or is something else.
pub(crate) fn step(line: &str) -> Option<Step> {
    let record = object(line)?;
    let index = record.get("step_index")?.as_f64()?;
    if index < 0.0 || index.fract() != 0.0 || index > MAX_SAFE_INTEGER {
        return None;
    }
    let tool_calls = match record.get("tool_calls") {
        None => None,
        Some(calls) => Some(
            calls
                .as_array()?
                .iter()
                .map(tool_call)
                .collect::<Option<Vec<_>>>()?,
        ),
    };
    let truncated = match record.get("truncated_fields") {
        None => None,
        Some(fields) => Some(
            fields
                .as_array()?
                .iter()
                .map(|field| field.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?,
        ),
    };
    Some(Step {
        index,
        source: text(&record, "source")?,
        kind: text(&record, "type")??,
        status: text(&record, "status")?,
        created_at: text(&record, "created_at")?,
        thinking: text(&record, "thinking")?,
        content: text(&record, "content")?,
        error: text(&record, "error")?,
        model: text(&record, "model")?,
        tool_calls,
        truncated,
    })
}

/// An inbox that could not be read in full, which proves nothing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Unreadable;

/// What the parent's inbox says of its children.
pub(crate) struct ParentInbox {
    /// When each child last reported; a report with no time is the latest.
    /// The system's notices that name no child are under `None`.
    pub reported: IndexMap<Option<String>, f64>,
    /// When `agy` last said that it stopped every subagent.
    pub stopped_at: Option<f64>,
}

// `agy` writes one of these to the parent when a server restart or the user's
// Stop ends every subagent and background task. It leaves the stopped
// children's records ALIVE.
const STOP_REASONS: [&str; 2] = [
    "stopped due to server restart",
    "stopped due to user force cancellation",
];

/// A child's idle report quotes its last response, so only a notice that names
/// no child counts.
fn is_stop_notice(message: &Message) -> bool {
    let content = message.content.as_deref().unwrap_or("");
    message.sender == "system"
        && message.source.is_none()
        && content.starts_with("[Notice]")
        && STOP_REASONS.iter().any(|reason| content.contains(reason))
}

/// Whether `path` is where it says, with no link on the way
/// (`antigravityManagedPath`).
pub(crate) fn managed(root: &Path, parts: &[&str], file: bool) -> Option<(PathBuf, Metadata)> {
    let mut path = root.to_owned();
    let mut last = None;
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let info = fs::symlink_metadata(&path).ok()?;
        let fits = if file && index + 1 == parts.len() {
            info.is_file()
        } else {
            info.is_dir()
        };
        if !fits {
            return None;
        }
        last = Some(info);
    }
    (fs::canonicalize(&path).ok()? == path).then_some((path, last?))
}

/// Opens a file, not what a link put there since it was looked at names.
pub(crate) fn open(path: &Path) -> io::Result<File> {
    let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
    OpenOptions::new()
        .read(true)
        .custom_flags(i32::try_from(flags.bits()).unwrap_or_default())
        .open(path)
}

/// The text of a whole file as Node reads it, or `None` for one that is not a
/// file of at most `limit` bytes.
fn read_small(path: &Path, limit: u64) -> Option<String> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > limit {
        return None;
    }
    let file = open(path).ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() || info.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The bytes of an open file from `start` to where it ended when `size` was
/// read.
pub(crate) fn read_from(file: &mut File, start: u64, size: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(size.saturating_sub(start))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The names in a folder, in the order Node lists them.
fn names(directory: &Path) -> io::Result<Vec<std::ffi::OsString>> {
    let mut names = fs::read_dir(directory)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort_unstable();
    Ok(names)
}

fn is_message_name(name: &std::ffi::OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    bytes.ends_with(b".json") && name != "read.json"
}

/// The records of one instance's profile.
pub(crate) struct Records {
    /// The profile's folder, with no link on the way.
    root: PathBuf,
    /// The zone of a time that names none.
    zone: Zone,
}

impl Records {
    /// `None` when there is no profile.
    pub fn open(profile: &Path) -> Option<Self> {
        Some(Self {
            root: fs::canonicalize(profile).ok()?,
            zone: Zone::system(),
        })
    }

    /// The profile's folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `Date.parse` in milliseconds, or `missing` when there is no time.
    pub fn message_time(&self, message: &Message, missing: f64) -> f64 {
        let time = message.timestamp.as_deref();
        let millis = time.and_then(|time| date_parse_in(time, &self.zone));
        // Every time a date can name is exact in a double.
        millis.map_or(missing, |millis| millis as f64)
    }

    /// `parseTranscriptTimestamp`, in milliseconds.
    pub fn step_time(&self, step: &Step) -> Option<i64> {
        let time = step.created_at.as_deref()?;
        DateTimeUtc::parse_in(time, &self.zone).map(DateTimeUtc::millis)
    }

    /// A file or folder of one conversation.
    fn of(&self, conversation: &str, rest: &[&str], file: bool) -> Option<(PathBuf, Metadata)> {
        let mut parts = vec![
            "antigravity-acp",
            "brain",
            conversation,
            ".system_generated",
        ];
        parts.extend_from_slice(rest);
        managed(&self.root, &parts, file)
    }

    /// Every message of a conversation's inbox. One past a bound, or one that
    /// cannot be read, and nothing is known.
    pub fn inbox(&self, conversation: &str) -> Result<Vec<Message>, Unreadable> {
        let Some((directory, _)) = self.of(conversation, &["messages"], false) else {
            return Ok(Vec::new());
        };
        let mut all = names(&directory).map_err(|_| Unreadable)?;
        all.retain(|name| is_message_name(name));
        if all.len() > MAX_MESSAGE_FILES {
            return Err(Unreadable);
        }
        all.iter()
            .map(|name| {
                let raw = read_small(&directory.join(name), MAX_STEP_BYTES);
                raw.and_then(|raw| message(&raw)).ok_or(Unreadable)
            })
            .collect()
    }

    /// What the inbox of `session` says of its children (`readParentInbox`).
    pub fn parent_inbox(&self, session: &str) -> Result<ParentInbox, Unreadable> {
        let mut reported = IndexMap::new();
        let mut stopped_at = None::<f64>;
        for message in self.inbox(session)? {
            // A child that ends its turn without `send_message` is reported by
            // a notice that names it only in its metadata.
            let child = if message.sender == "system" {
                message.source.clone()
            } else {
                Some(message.sender.clone())
            };
            let time = self.message_time(&message, f64::INFINITY);
            let known = reported.entry(child).or_insert(f64::NEG_INFINITY);
            *known = known.max(time);
            if is_stop_notice(&message) {
                let at = self.message_time(&message, f64::NAN);
                if !at.is_nan() {
                    stopped_at = Some(stopped_at.map_or(at, |known| known.max(at)));
                }
            }
        }
        Ok(ParentInbox {
            reported,
            stopped_at,
        })
    }

    /// The children recorded beside `session`; `None` when that cannot be
    /// read, or there are too many.
    pub fn child_ids(&self, session: &str) -> Option<Vec<String>> {
        let (directory, _) = self.of(session, &["subagents"], false)?;
        let ids: Vec<String> = names(&directory)
            .ok()?
            .into_iter()
            .filter_map(|name| {
                name.into_string()
                    .ok()?
                    .strip_suffix(".json")
                    .map(str::to_owned)
            })
            .filter(|id| is_native_id(id))
            .collect();
        (ids.len() <= MAX_DETACHED_CHILDREN).then_some(ids)
    }

    /// The record of `child` beside `session`.
    pub fn child(&self, session: &str, child: &str) -> Option<ChildRecord> {
        let name = format!("{child}.json");
        let (path, info) = self.of(session, &["subagents", &name], true)?;
        if info.len() > MAX_STEP_BYTES {
            return None;
        }
        let record = object(&String::from_utf8_lossy(&fs::read(path).ok()?))?;
        if text(&record, "conversationId")?.is_some_and(|own| own != child) {
            return None;
        }
        let descriptor = nested(&record, "subagentDescriptor")?;
        Some(ChildRecord {
            state: text(&record, "state")?,
            role: descriptor
                .map(|it| text(it, "role"))
                .unwrap_or(Some(None))?,
        })
    }

    /// The roster of the swarm of `session`; empty when there is none or it
    /// cannot be read.
    pub fn roster(&self, session: &str) -> Roster {
        let read = || {
            let (path, info) = self.of(session, &["swarm", "members.json"], true)?;
            if info.len() > MAX_STEP_BYTES {
                return None;
            }
            roster(&String::from_utf8_lossy(&fs::read(path).ok()?), session)
        };
        read().unwrap_or_default()
    }

    /// The transcript of `session`.
    pub fn transcript(&self, session: &str) -> Option<PathBuf> {
        let found = self.of(session, &["logs", "transcript.jsonl"], true)?;
        Some(found.0)
    }

    /// The last line of the transcript; `None` when it is cut off, is longer
    /// than what is read, or there is none.
    pub fn last_step(&self, session: &str) -> Option<Step> {
        let mut file = open(&self.transcript(session)?).ok()?;
        let info = file.metadata().ok()?;
        if !info.is_file() || info.len() == 0 {
            return None;
        }
        for cap in [LAST_LINE_BYTES, TRANSCRIPT_BYTES] {
            let start = info.len().saturating_sub(cap);
            let bytes = read_from(&mut file, start, info.len()).ok()?;
            let end = bytes
                .iter()
                .rposition(|&byte| byte != b'\n' && byte != b'\r')
                .map_or(0, |last| last + 1);
            if end == 0 {
                if start == 0 {
                    return None;
                }
                continue;
            }
            let bytes = &bytes[..end];
            let newline = bytes.iter().rposition(|&byte| byte == b'\n');
            if newline.is_none() && start > 0 {
                continue;
            }
            let line = &bytes[newline.map_or(0, |at| at + 1)..];
            return step(&String::from_utf8_lossy(line));
        }
        None
    }

    /// Whether a high-priority message waits unread; `None` when the inbox
    /// cannot be read in full.
    pub fn unread_waking(&self, session: &str) -> Option<bool> {
        let Some((directory, _)) = self.of(session, &["messages"], false) else {
            return Some(false);
        };
        let entries = names(&directory).ok()?;
        let messages: Vec<_> = entries
            .iter()
            .filter(|name| is_message_name(name))
            .collect();
        if messages.is_empty() {
            return Some(false);
        }
        if messages.len() > MAX_INBOX_DIRECTORY_FILES {
            return None;
        }
        let mut receipts = Object::new();
        if entries.iter().any(|name| name == "read.json") {
            let raw = read_small(&directory.join("read.json"), MAX_STEP_BYTES)?;
            receipts = object(&raw)?;
            if !receipts.values().all(Value::is_boolean) {
                return None;
            }
        }
        let read = |id: &str| receipts.get(id).and_then(Value::as_bool) == Some(true);
        let unread: Vec<_> = messages
            .into_iter()
            .filter(|name| {
                let name = name.to_string_lossy();
                !read(name.strip_suffix(".json").unwrap_or(&name))
            })
            .collect();
        if unread.is_empty() {
            return Some(false);
        }
        if unread.len() > MAX_MESSAGE_FILES {
            return None;
        }
        let mut unreadable = false;
        for name in unread {
            let decoded = read_small(&directory.join(name), MAX_STEP_BYTES).and_then(|raw| {
                let record = object(&raw)?;
                Some((text(&record, "id")?, text(&record, "priority")?))
            });
            let Some((id, priority)) = decoded else {
                unreadable = true;
                continue;
            };
            if id.is_some_and(|id| read(&id)) {
                continue;
            }
            if priority.as_deref() == Some(HIGH_PRIORITY) {
                return Some(true);
            }
        }
        (!unreadable).then_some(false)
    }

    /// `agy` keeps a stopped child ALIVE and resumes it only on a waking
    /// message, whatever its last step. So a child is stopped when its newest
    /// step predates the stop notice and nothing woke it since. `created_at`
    /// has whole seconds: a step in the notice's second, or an unreadable
    /// record, stays at work (`stoppedByNotice`).
    pub fn stopped_by_notice(
        &self,
        child: &str,
        inbox: &[Message],
        stopped_at: Option<f64>,
        known: Option<Step>,
    ) -> bool {
        let Some(stopped_at) = stopped_at else {
            return false;
        };
        let second = (stopped_at / 1000.0).floor() * 1000.0;
        // A low-priority notice (its killed task's report) arrives after the
        // stop without waking it.
        let woken = inbox.iter().any(|message| {
            message.priority.as_deref() != Some(LOW_PRIORITY)
                && self.message_time(message, f64::INFINITY) >= second
        });
        if woken {
            return false;
        }
        let Some(last) = known.or_else(|| self.last_step(child)) else {
            return false;
        };
        let Some(at) = self.step_time(&last) else {
            return false;
        };
        if at as f64 >= second || self.unread_waking(child) != Some(false) {
            return false;
        }
        // A wake taken from the inbox between the two reads leaves no unread
        // message but appends a step.
        self.last_step(child).is_some_and(|after| {
            after.index == last.index && after.kind == last.kind && after.status == last.status
        })
    }
}
