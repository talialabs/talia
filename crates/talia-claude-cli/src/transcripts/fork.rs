//! `forkSession` (`qH`, `JH`, `mIe`): a copy of a session with fresh ids,
//! written beside it.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use icu_properties::CodePointMapData;
use icu_properties::props::GeneralCategory;
use serde_json::{Map, Value};
use talia_prims::{Clock, DateTimeUtc, js};

use super::chain::{self, source_uuid};
use super::load::{lines, text};
use super::locate::{Found, WINDOW, is_uuid};
use super::view::truthy;
use super::{Entry, Transcripts, blocking};
use crate::ids::Ids;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForkOptions {
    /// The project the session is in; without it every project is searched.
    pub dir: Option<PathBuf>,
    /// The last message the copy keeps, by its uuid.
    pub up_to_message_id: Option<String>,
    pub title: Option<String>,
}

/// The messages are the SDK's.
#[derive(Debug, thiserror::Error)]
pub enum ForkError {
    #[error("Invalid sessionId: {0}")]
    InvalidSessionId(String),
    #[error("Session {session} not found{}", in_directory(.directory))]
    NotFound {
        session: String,
        directory: Option<PathBuf>,
    },
    #[error("Session {0} has no messages to fork")]
    NoMessages(String),
    #[error("Message {message} not found in session {session}")]
    MessageNotFound { message: String, session: String },
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

fn in_directory(directory: &Option<PathBuf>) -> String {
    directory
        .as_ref()
        .map(|d| format!(" in project directory for {}", d.display()))
        .unwrap_or_default()
}

pub(super) async fn fork_session(
    store: &Transcripts,
    session_id: &str,
    options: ForkOptions,
    ids: Arc<dyn Ids>,
    clock: Arc<dyn Clock>,
) -> Result<String, ForkError> {
    if !is_uuid(session_id) {
        return Err(ForkError::InvalidSessionId(session_id.to_owned()));
    }
    let directory = options.dir.clone().filter(|d| !d.as_os_str().is_empty());
    let Some(found) = store.find_session(session_id, directory.as_deref()).await else {
        return Err(ForkError::NotFound {
            session: session_id.to_owned(),
            directory,
        });
    };
    let session_id = session_id.to_owned();
    blocking(move || {
        let bytes = std::fs::read(&found.file)?;
        let fork = Fork {
            session: &session_id,
            ids: ids.as_ref(),
            now: DateTimeUtc::now(clock.as_ref()).format_iso(),
        };
        fork.write(&found, &bytes, &options)
    })
    .await
}

/// What `cIe` takes from the source file.
#[derive(Default)]
struct Source {
    entries: Vec<Entry>,
    content_replacements: Vec<Value>,
    relocated_cwd: Option<String>,
    history_suppressed: bool,
    atis_latch: Option<String>,
    tools_used: Option<Vec<Value>>,
}

impl Source {
    fn read(bytes: &[u8], session: &str) -> Self {
        let mut source = Self::default();
        for mut entry in lines(bytes) {
            let kind = text(&entry, "type").unwrap_or_default();
            if matches!(
                kind,
                "user" | "assistant" | "attachment" | "system" | "progress"
            ) && text(&entry, "uuid").is_some()
            {
                source.entries.push(entry);
                continue;
            }
            if kind == "history-suppression" {
                source.history_suppressed = true;
                continue;
            }
            if text(&entry, "sessionId") != Some(session) {
                continue;
            }
            match kind {
                "atis-latch" => {
                    if let Some(atis) = text(&entry, "atis")
                        && atis.bytes().all(|byte| byte.is_ascii_graphic())
                    {
                        source.atis_latch = Some(atis.to_owned());
                    }
                }
                "tools-used" => {
                    if let Some(Value::Array(tools)) = entry.shift_remove("tools") {
                        let named = |tool: &Value| tool.as_str().is_some_and(|t| !t.is_empty());
                        source.tools_used = Some(tools.into_iter().filter(named).collect());
                    }
                }
                "content-replacement" => {
                    if let Some(Value::Array(list)) = entry.shift_remove("replacements") {
                        source
                            .content_replacements
                            .extend(list.into_iter().filter(Value::is_object));
                    }
                }
                "relocated" => {
                    if let Some(cwd) = text(&entry, "relocatedCwd").filter(|cwd| !cwd.is_empty()) {
                        source.relocated_cwd = Some(cwd.to_owned());
                    }
                }
                _ => {}
            }
        }
        source
    }
}

fn uuid_of(entry: &Entry) -> &str {
    text(entry, "uuid").unwrap_or_default()
}

fn parent_of(entry: &Entry) -> Option<&str> {
    text(entry, "parentUuid").filter(|parent| !parent.is_empty())
}

/// Fields a copy does not keep (`ZH`).
const DROPPED: [&str; 8] = [
    "teamName",
    "agentName",
    "sessionKind",
    "slug",
    "sourceToolAssistantUUID",
    "summarizedTurnPromptUuids",
    "droppedPromptUuids",
    "turnAttributionKey",
];

fn without_origin_fields(entry: &mut Entry) {
    entry.insert("isSidechain".into(), false.into());
    for key in DROPPED {
        entry.shift_remove(key);
    }
}

fn first_positions(entries: &[Entry]) -> HashMap<&str, usize> {
    let mut positions = HashMap::new();
    for (at, entry) in entries.iter().enumerate() {
        positions.entry(uuid_of(entry)).or_insert(at);
    }
    positions
}

/// `hO`: the entry with the uuid, or the queued command that copied it.
fn find_message(entries: &[&Entry], uuid: &str) -> Option<usize> {
    entries
        .iter()
        .position(|entry| uuid_of(entry) == uuid)
        .or_else(|| {
            entries
                .iter()
                .position(|entry| source_uuid(entry) == Some(uuid))
        })
}

/// The uuids a compaction says it kept (`dF`).
fn preserved_uuids(entry: &Entry) -> Vec<&str> {
    let metadata = entry.get("compactMetadata");
    let messages = metadata
        .and_then(|m| m.get("preservedMessages")?.get("uuids")?.as_array())
        .into_iter()
        .flatten();
    let segment = metadata.and_then(|m| m.get("preservedSegment"));
    let ends = ["headUuid", "tailUuid"]
        .into_iter()
        .filter_map(|key| segment?.get(key));
    messages.chain(ends).filter_map(Value::as_str).collect()
}

/// Which entries of the cut `mIe` leaves out.
struct Pruning<'a> {
    slice: &'a [Entry],
    by_uuid: HashMap<&'a str, &'a Entry>,
    /// The ancestors of the cut's last entry and of its chain.
    live: HashSet<&'a str>,
    positions: HashMap<&'a str, usize>,
    start: usize,
    left_out: HashSet<String>,
}

impl Pruning<'_> {
    /// `UO`.
    fn may_leave(&self, uuid: &str) -> bool {
        !self.live.contains(uuid) && self.positions.get(uuid).is_none_or(|at| *at >= self.start)
    }

    /// `WH`: the entry, its ancestors, then whatever hung from those.
    fn leave(&mut self, uuid: &str) {
        let mut next = self.by_uuid.get(uuid).copied();
        while let Some(entry) = next
            && self.may_leave(uuid_of(entry))
            && self.left_out.insert(uuid_of(entry).to_owned())
        {
            next = parent_of(entry).and_then(|up| self.by_uuid.get(up).copied());
        }
        for entry in self.slice {
            if parent_of(entry).is_some_and(|up| self.left_out.contains(up)) {
                self.left_out.insert(uuid_of(entry).to_owned());
            }
        }
    }
}

struct Fork<'a> {
    session: &'a str,
    ids: &'a dyn Ids,
    /// `new Date().toISOString()`.
    now: String,
}

impl Fork<'_> {
    /// `mIe`: drops from a cut the branches a resume of the copy would follow
    /// instead of the one that ends at the cut.
    fn prune(&self, slice: Vec<Entry>) -> Vec<Entry> {
        let Some(last) = slice.last() else {
            return slice;
        };
        let cleaned: Vec<Entry> = slice
            .iter()
            .map(|entry| {
                let mut entry = entry.clone();
                without_origin_fields(&mut entry);
                entry
            })
            .collect();
        // A child of the last entry, so that the chain ends there.
        let mut sentinel = Map::new();
        sentinel.insert("type".into(), "system".into());
        sentinel.insert("uuid".into(), self.ids.uuid().into());
        sentinel.insert("parentUuid".into(), uuid_of(last).into());
        for key in ["sessionId", "timestamp"] {
            if let Some(value) = last.get(key) {
                sentinel.insert(key.into(), value.clone());
            }
        }
        let with_sentinel: Vec<&Entry> = cleaned.iter().chain([&sentinel]).collect();
        let wanted = chain::chain(&with_sentinel);
        let positions = first_positions(&slice);
        let Some(start) = wanted
            .entries
            .first()
            .and_then(|first| positions.get(uuid_of(first)).copied())
        else {
            return slice;
        };
        let wanted: HashSet<&str> = wanted.entries.iter().map(|e| uuid_of(e)).collect();
        let by_uuid: HashMap<&str, &Entry> = slice.iter().map(|e| (uuid_of(e), e)).collect();
        let mut live = HashSet::new();
        for uuid in std::iter::once(uuid_of(last)).chain(wanted.iter().copied()) {
            let mut next = by_uuid.get(uuid).copied();
            while let Some(entry) = next
                && live.insert(uuid_of(entry))
            {
                next = parent_of(entry).and_then(|up| by_uuid.get(up).copied());
            }
        }
        let mut pruning = Pruning {
            slice: &slice,
            by_uuid,
            live,
            positions,
            start,
            left_out: HashSet::new(),
        };
        for entry in &slice {
            if text(entry, "type") == Some("system")
                && text(entry, "subtype") == Some("compact_boundary")
                && pruning.may_leave(uuid_of(entry))
                && !preserved_uuids(entry)
                    .iter()
                    .any(|kept| pruning.live.contains(kept))
            {
                pruning.leave(uuid_of(entry));
            }
        }
        loop {
            let rest: Vec<&Entry> = cleaned
                .iter()
                .filter(|entry| !pruning.left_out.contains(uuid_of(entry)))
                .collect();
            let got = chain::chain(&rest);
            if got.entries.len() == wanted.len()
                && got.entries.iter().all(|e| wanted.contains(uuid_of(e)))
            {
                break;
            }
            match got.terminal.filter(|uuid| pruning.may_leave(uuid)) {
                Some(terminal) => pruning.leave(terminal),
                None => break,
            }
        }
        let left_out = pruning.left_out;
        slice
            .into_iter()
            .filter(|entry| !left_out.contains(uuid_of(entry)))
            .collect()
    }

    /// The source up to the message, by the chain when it is on it.
    fn cut(&self, mut entries: Vec<Entry>, message: &str) -> Result<Vec<Entry>, ForkError> {
        let not_found = || ForkError::MessageNotFound {
            message: message.to_owned(),
            session: self.session.to_owned(),
        };
        let end = {
            let all: Vec<&Entry> = entries.iter().collect();
            let line = chain::chain(&all).entries;
            let positions = first_positions(&entries);
            let after = line
                .iter()
                .filter_map(|entry| positions.get(uuid_of(entry)))
                .max()
                .map_or(0, |at| at + 1);
            // What the chain holds, then what was written after it.
            let ordered: Vec<&Entry> = line
                .iter()
                .copied()
                .chain(all[after..].iter().copied())
                .collect();
            match find_message(&ordered, message) {
                Some(at) => positions.get(uuid_of(ordered[at])).copied(),
                None => find_message(&all, message),
            }
            .ok_or_else(not_found)?
        };
        entries.truncate(end + 1);
        Ok(self.prune(entries))
    }

    /// The lines of the copy (`JH`) and its session id.
    fn lines(
        &self,
        mut source: Source,
        options: &ForkOptions,
        title: impl FnOnce() -> Option<String>,
    ) -> Result<(Vec<Value>, String), ForkError> {
        let no_messages = || ForkError::NoMessages(self.session.to_owned());
        let mut entries = std::mem::take(&mut source.entries);
        entries.retain(|entry| !truthy(entry.get("isSidechain")));
        if entries.is_empty() {
            return Err(no_messages());
        }
        if let Some(message) = options
            .up_to_message_id
            .as_deref()
            .filter(|m| !m.is_empty())
        {
            entries = self.cut(entries, message)?;
        }
        let new_ids: HashMap<String, String> = entries
            .iter()
            .map(|entry| (uuid_of(entry).to_owned(), self.ids.uuid()))
            .collect();
        let by_uuid: HashMap<&str, &Entry> = entries.iter().map(|e| (uuid_of(e), e)).collect();
        let written: Vec<&Entry> = entries
            .iter()
            .filter(|entry| text(entry, "type") != Some("progress"))
            .collect();
        if written.is_empty() {
            return Err(no_messages());
        }
        // Only what is written, for references inside the entries.
        let written_ids: HashMap<&str, &str> = written
            .iter()
            .filter_map(|e| Some((uuid_of(e), new_ids.get(uuid_of(e))?.as_str())))
            .collect();
        let session = self.ids.uuid();

        let mut out = Vec::new();
        let trailer = |kind: &str| {
            let mut line = Map::new();
            line.insert("type".into(), kind.into());
            line.insert("sessionId".into(), session.as_str().into());
            line
        };
        if source.history_suppressed {
            let mut line = trailer("history-suppression");
            line.insert("cause".into(), "fork_inherit".into());
            line.insert("ts".into(), self.now.as_str().into());
            out.push(Value::Object(line));
        }
        for (at, entry) in written.iter().enumerate() {
            let mut parent = None;
            let mut up = parent_of(entry);
            let mut passed = HashSet::new();
            while let Some(above) = up.and_then(|up| by_uuid.get(up)) {
                // A cycle of progress entries ends at the first one again.
                if text(above, "type") != Some("progress") || !passed.insert(uuid_of(above)) {
                    parent = new_ids.get(uuid_of(above));
                    break;
                }
                up = parent_of(above);
            }
            let mut copy = (*entry).clone();
            if text(entry, "type") == Some("system")
                && text(entry, "subtype") == Some("model_refusal_fallback")
            {
                copy.insert("neutralizedByFork".into(), true.into());
            }
            remap(entry, &mut copy, &new_ids, &written_ids);
            let new_id = |uuid: &str| {
                new_ids
                    .get(uuid)
                    .map_or(Value::Null, |id| id.as_str().into())
            };
            copy.insert("uuid".into(), new_id(uuid_of(entry)));
            copy.insert(
                "parentUuid".into(),
                parent.map_or(Value::Null, |id| id.as_str().into()),
            );
            if let Some(logical) = entry.get("logicalParentUuid").filter(|v| !v.is_null()) {
                copy.insert(
                    "logicalParentUuid".into(),
                    logical.as_str().map_or(Value::Null, new_id),
                );
            }
            copy.insert("sessionId".into(), session.as_str().into());
            if at + 1 == written.len() {
                copy.insert("timestamp".into(), self.now.as_str().into());
            }
            without_origin_fields(&mut copy);
            let mut from = Map::new();
            from.insert("sessionId".into(), self.session.into());
            from.insert("messageUuid".into(), uuid_of(entry).into());
            copy.insert("forkedFrom".into(), Value::Object(from));
            out.push(Value::Object(copy));
        }
        if !source.content_replacements.is_empty() {
            let mut line = trailer("content-replacement");
            line.insert(
                "replacements".into(),
                Value::Array(source.content_replacements),
            );
            line.insert("uuid".into(), self.ids.uuid().into());
            line.insert("timestamp".into(), self.now.as_str().into());
            out.push(Value::Object(line));
        }
        let kept = [
            ("atis-latch", "atis", source.atis_latch.map(Value::from)),
            ("tools-used", "tools", source.tools_used.map(Value::Array)),
            (
                "relocated",
                "relocatedCwd",
                source.relocated_cwd.map(Value::from),
            ),
        ];
        for (kind, key, value) in kept {
            if let Some(value) = value {
                let mut line = trailer(kind);
                line.insert(key.into(), value);
                out.push(Value::Object(line));
            }
        }
        let given = options.title.as_deref().map(js::trim);
        let title = match given.filter(|title| !title.is_empty()) {
            Some(title) => title.to_owned(),
            None => {
                let source = title().filter(|title| !title.is_empty());
                format!("{} (fork)", source.as_deref().unwrap_or("Forked session"))
            }
        };
        let mut line = trailer("custom-title");
        line.insert("customTitle".into(), title.into());
        line.insert("uuid".into(), self.ids.uuid().into());
        line.insert("timestamp".into(), self.now.as_str().into());
        out.push(Value::Object(line));
        Ok((out, session))
    }

    fn write(
        &self,
        found: &Found,
        bytes: &[u8],
        options: &ForkOptions,
    ) -> Result<String, ForkError> {
        let source = Source::read(bytes, self.session);
        let (lines, session) = self.lines(source, options, || {
            title::of(bytes, sidecar_title(&found.folder, self.session))
        })?;
        let mut text = String::new();
        for line in &lines {
            text.push_str(&talia_json::stringify(line));
            text.push('\n');
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(found.folder.join(format!("{session}.jsonl")))?
            .write_all(text.as_bytes())?;
        Ok(session)
    }
}

/// Moves the references inside an entry to the new ids (`gIe`, `pF`, `uF`).
fn remap(
    entry: &Entry,
    copy: &mut Entry,
    new_ids: &HashMap<String, String>,
    written_ids: &HashMap<&str, &str>,
) {
    let kind = text(entry, "type");
    let attachment = entry.get("attachment").and_then(Value::as_object);
    if kind == Some("attachment")
        && let Some(attachment) = attachment
        && text(attachment, "type") == Some("deferred_tools_record")
        && let Some(Value::Array(announced)) = attachment.get("nameOnlyAnnouncements")
    {
        let mapped = announced
            .iter()
            .filter_map(|uuid| new_ids.get(uuid.as_str()?))
            .map(|id| Value::from(id.as_str()))
            .collect();
        let mut attachment = attachment.clone();
        attachment.insert("nameOnlyAnnouncements".into(), Value::Array(mapped));
        copy.insert("attachment".into(), Value::Object(attachment));
    }
    if kind == Some("system")
        && let Some(Value::Object(metadata)) = entry.get("compactMetadata")
        && ["preservedMessages", "preservedSegment", "runningTurnSends"]
            .iter()
            .any(|key| metadata.contains_key(*key))
    {
        let new = |value: &mut Value| {
            if let Some(id) = value.as_str().and_then(|uuid| written_ids.get(uuid)) {
                *value = Value::from(*id);
            }
        };
        let remapped = |value: &Value, keys: &[&str]| {
            let mut value = value.clone();
            if let Value::Object(map) = &mut value {
                for key in keys {
                    match map.get_mut(*key) {
                        Some(Value::Array(list)) => list.iter_mut().for_each(new),
                        Some(one) => new(one),
                        None => {}
                    }
                }
            }
            value
        };
        let mut rest = metadata.clone();
        rest.shift_remove("runningTurnSends");
        let messages = rest.shift_remove("preservedMessages");
        let segment = rest.shift_remove("preservedSegment");
        if let Some(messages) = messages {
            rest.insert(
                "preservedMessages".into(),
                remapped(&messages, &["anchorUuid", "uuids", "allUuids"]),
            );
        }
        if let Some(segment) = segment {
            rest.insert(
                "preservedSegment".into(),
                remapped(&segment, &["headUuid", "anchorUuid", "tailUuid"]),
            );
        }
        copy.insert("compactMetadata".into(), Value::Object(rest));
    }
    if let Some(attachment) = attachment
        && let Some(id) = source_uuid(entry).and_then(|source| new_ids.get(source))
    {
        let mut attachment = attachment.clone();
        attachment.insert("source_uuid".into(), id.as_str().into());
        copy.insert("attachment".into(), Value::Object(attachment));
    }
}

/// `Tl` and `oH`: the title kept beside the session.
fn sidecar_title(folder: &Path, session: &str) -> Option<String> {
    let file = folder.join(session).join("custom-title.json");
    let bytes = std::fs::read(file).ok()?;
    let value = talia_json::parse(&String::from_utf8_lossy(&bytes)).ok()?;
    let title = value.get("customTitle")?.as_str()?;
    let categories = CodePointMapData::<GeneralCategory>::new();
    // Runs of control and format characters and line separators become a
    // space.
    let mut spaced = String::new();
    let mut in_run = false;
    for ch in js::trim(title).chars() {
        let hidden = matches!(
            categories.get(ch),
            GeneralCategory::Control | GeneralCategory::Format
        ) || matches!(ch, '\u{2028}' | '\u{2029}');
        if !hidden {
            spaced.push(ch);
        } else if !in_run {
            spaced.push(' ');
        }
        in_run = hidden;
    }
    let cut: String = spaced
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    Some(js::trim(&cut).to_owned()).filter(|title| !title.is_empty())
}

/// The title of the source session, from the ends of its file.
mod title {
    use serde_json::Value;
    use talia_prims::js;

    use super::{Entry, WINDOW, lines, text};

    /// What follows the prompt in a message a plugin submitted (`tTe`).
    const PLUGIN_NOTE: &str = "\n\nThis is how Claude Code surfaces a prompt a plugin submits \
        between turns — it starts this turn in the user's place. Address the message above.";

    /// The customTitle, else the sidecar's, else the aiTitle, else the first
    /// prompt as the CLI shows it.
    pub(super) fn of(bytes: &[u8], sidecar: Option<String>) -> Option<String> {
        let window = usize::try_from(WINDOW).unwrap_or(usize::MAX);
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(window)]);
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(window)..]);
        last_field(&tail, "customTitle")
            .or(sidecar)
            .or_else(|| last_field(&head, "customTitle"))
            .filter(|title| !title.is_empty())
            .or_else(|| last_field(&tail, "aiTitle").filter(|title| !title.is_empty()))
            .or_else(|| last_field(&head, "aiTitle").filter(|title| !title.is_empty()))
            .or_else(|| first_prompt(&head))
    }

    /// `kM`.
    fn unescape(body: &str) -> String {
        if !body.contains('\\') {
            return body.to_owned();
        }
        match talia_json::parse(&format!("\"{body}\"")) {
            Ok(Value::String(text)) => text,
            _ => body.to_owned(),
        }
    }

    /// `Qt`: the value of the last `"key":"…"` in the text, read without
    /// parsing lines.
    fn last_field(haystack: &str, key: &str) -> Option<String> {
        let mut best: Option<(usize, String)> = None;
        for pattern in [format!("\"{key}\":\""), format!("\"{key}\": \"")] {
            let mut from = 0;
            while let Some(at) = haystack[from..].find(&pattern).map(|at| from + at) {
                let start = at + pattern.len();
                let mut escaped = false;
                let end = haystack[start..].bytes().position(|byte| {
                    let closes = byte == b'"' && !escaped;
                    escaped = byte == b'\\' && !escaped;
                    closes
                });
                let Some(end) = end.map(|end| start + end) else {
                    break;
                };
                if best.as_ref().is_none_or(|(other, _)| at > *other) {
                    best = Some((at, unescape(&haystack[start..end])));
                }
                from = end + 1;
            }
        }
        best.map(|(_, value)| value)
    }

    /// `Fm`: the first line that shows as a prompt, else the first command.
    fn first_prompt(head: &str) -> Option<String> {
        let mut command = None;
        for line in head.split('\n') {
            let has = |key: &str, value: &str| {
                line.contains(&format!("\"{key}\":{value}"))
                    || line.contains(&format!("\"{key}\": {value}"))
            };
            if !has("type", "\"user\"")
                || line.contains("\"tool_result\"")
                || has("isMeta", "true")
                || has("isCompactSummary", "true")
            {
                continue;
            }
            for entry in lines(line.as_bytes()) {
                if let Some(prompt) = shown(&entry, &mut command) {
                    return Some(prompt).filter(|p| !p.is_empty());
                }
            }
        }
        command
    }

    /// The content of a plugin's prompt, shortened (`sTe`).
    fn plugin_prompt(content: &str, prompt: Option<&Value>) -> Option<String> {
        let prompt = prompt?.get("text")?.as_str().filter(|p| !p.is_empty())?;
        let first = &content[..content.find('\n').map_or(0, |at| at + 1)];
        let label = first
            .strip_prefix("The ")?
            .strip_suffix(" plugin sent a message:\n")?;
        (content == format!("{first}{prompt}{PLUGIN_NOTE}"))
            .then(|| format!("Prompt from the {label} plugin: {prompt}"))
    }

    /// `Yi`: what an entry shows as the first prompt.
    fn shown(entry: &Entry, command: &mut Option<String>) -> Option<String> {
        let flag = |key: &str| entry.get(key) == Some(&Value::Bool(true));
        if text(entry, "type") != Some("user") || flag("isMeta") || flag("isCompactSummary") {
            return None;
        }
        let content = entry.get("message")?.get("content")?;
        let plugin = content
            .as_str()
            .and_then(|content| plugin_prompt(content, entry.get("pluginPrompt")));
        let replaced = plugin.is_some();
        let mut texts = Vec::new();
        match (plugin, content) {
            (Some(plugin), _) => texts.push(plugin),
            (None, Value::String(content)) => texts.push(content.clone()),
            (None, Value::Array(blocks)) => {
                for block in blocks {
                    let kind = block.get("type").and_then(Value::as_str);
                    if kind == Some("tool_result") {
                        return None;
                    }
                    if kind == Some("text")
                        && let Some(text) = block.get("text").and_then(Value::as_str)
                    {
                        texts.push(text.to_owned());
                    }
                }
            }
            _ => {}
        }
        for raw in texts {
            let line = expand_pasted(&raw).replace('\n', " ");
            let line = js::trim(&line);
            if line.is_empty() {
                continue;
            }
            if !replaced && let Some(name) = command_name(line) {
                command.get_or_insert_with(|| name.to_owned());
                continue;
            }
            if !replaced && let Some(input) = between(line, "<bash-input>", "</bash-input>") {
                return Some(format!("! {}", js::trim(input)));
            }
            if is_markup(line) {
                continue;
            }
            return Some(cut(line));
        }
        None
    }

    fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
        let rest = &text[text.find(open)? + open.len()..];
        Some(&rest[..rest.find(close)?])
    }

    /// `/<command-name>(.*?)<\/command-name>/`: `.` stops at a line end.
    fn command_name(text: &str) -> Option<&str> {
        text.match_indices("<command-name>").find_map(|(at, open)| {
            let rest = &text[at + open.len()..];
            let name = &rest[..rest.find("</command-name>")?];
            (!name.contains(['\r', '\u{2028}', '\u{2029}'])).then_some(name)
        })
    }

    /// `aTe`: an opening tag, or an interrupt's marker.
    fn is_markup(text: &str) -> bool {
        if text
            .strip_prefix("[Request interrupted by user")
            .is_some_and(|rest| rest.contains(']'))
        {
            return true;
        }
        let Some(tag) = js::trim_start(text).strip_prefix('<') else {
            return false;
        };
        let name = tag
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(tag.len());
        tag.starts_with(|c: char| c.is_ascii_lowercase())
            && tag[name..]
                .chars()
                .next()
                .is_some_and(|c| c == '>' || js::is_js_whitespace(c))
    }

    /// At most 200 UTF-16 units and an ellipsis (`ws`).
    fn cut(line: &str) -> String {
        if js::utf16_len(line) <= 200 {
            return line.to_owned();
        }
        let mut units = 0;
        let kept: String = line
            .chars()
            .take_while(|ch| {
                units += ch.len_utf16();
                units <= 200
            })
            .collect();
        format!("{}…", js::trim(&kept))
    }

    /// `tC` and `UL`: each pasted-content block is replaced by its body.
    fn expand_pasted(text: &str) -> String {
        const OPEN: &str = "<pasted_content id=\"";
        let bytes = text.as_bytes();
        let mut out = String::new();
        // What has been copied, and where to look next.
        let mut done = 0;
        let mut from = 0;
        while let Some(at) = text[from..].find(OPEN).map(|at| from + at) {
            let id_start = at + OPEN.len();
            let id = text.get(id_start..id_start + 4).filter(|id| {
                id.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
            let Some(id) = id.filter(|_| text[id_start + 4..].starts_with("\">\n")) else {
                from = id_start;
                continue;
            };
            let body_start = id_start + 7;
            let close = format!("\n</pasted_content id=\"{id}\">");
            // The newline before the closing tag may be the opening one's.
            let Some(end) = text[body_start - 1..]
                .find(&close)
                .map(|end| body_start - 1 + end + 1)
            else {
                break;
            };
            let mut start = at;
            for _ in 0..2 {
                if start > done && bytes[start - 1] == b'\n' {
                    start -= 1;
                }
            }
            out.push_str(&text[done..start]);
            out.push_str(text.get(body_start..end - 1).unwrap_or(""));
            done = end + close.len() - 1;
            for _ in 0..2 {
                if bytes.get(done) == Some(&b'\n') {
                    done += 1;
                }
            }
            from = done;
        }
        out.push_str(&text[done..]);
        out
    }
}
