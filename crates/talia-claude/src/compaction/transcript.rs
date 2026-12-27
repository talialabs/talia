//! Reads Claude Code's undocumented session transcript for a compaction in the
//! background (`claudePreparedCompaction.ts`). Anything this does not
//! recognise makes the callers give up, so a change of the format falls back to
//! a blocking `/compact` instead of losing turns.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use talia_prims::js;

/// The SDK writes this title when it creates the fork, before an import can
/// claim it.
pub const TITLE: &str = "T3 Code (background compaction)";

/// What Claude Code queues in a copy, while the original session is open, for
/// each background task that it finds in the history.
const COPY_NOTE: &str = "<note>This conversation is a copy.";

fn is_copy_note(content: &str) -> bool {
    content.starts_with("<task-notification>")
        && content.contains(COPY_NOTE)
        && !content.contains("<status>")
}

/// One line of a transcript.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub json: Value,
    /// Its tool output was left out, so it cannot be copied.
    pub dropped: bool,
}

impl Entry {
    pub fn new(json: Value) -> Self {
        Self {
            json,
            dropped: false,
        }
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.json.get(key).and_then(Value::as_str)
    }

    fn kind(&self) -> Option<&str> {
        self.text("type")
    }

    pub fn uuid(&self) -> Option<&str> {
        self.text("uuid")
    }

    fn flag(&self, key: &str) -> bool {
        self.json.get(key) == Some(&Value::Bool(true))
    }

    fn message(&self, key: &str) -> Option<&Value> {
        self.json.get("message")?.get(key)
    }

    fn content(&self) -> Option<&Value> {
        self.message("content")
    }

    fn forked_from(&self, key: &str) -> Option<&str> {
        self.json.get("forkedFrom")?.get(key)?.as_str()
    }

    fn is_forked(&self) -> bool {
        self.json
            .get("forkedFrom")
            .is_some_and(|from| !from.is_null())
    }

    fn is_copied_or_sidechain(&self) -> bool {
        self.is_forked() || self.flag("isSidechain")
    }

    fn is_queued_command(&self) -> bool {
        let attachment = self.json.get("attachment");
        attachment.and_then(|it| it.get("type")?.as_str()) == Some("queued_command")
    }

    fn is_enqueue(&self) -> bool {
        self.kind() == Some("queue-operation") && self.text("operation") == Some("enqueue")
    }

    fn is_chain(&self) -> bool {
        self.uuid().is_some()
            && matches!(
                self.kind(),
                Some("user" | "assistant" | "attachment" | "system")
            )
            && !self.flag("isSidechain")
    }

    fn is_boundary(&self) -> bool {
        self.kind() == Some("system") && self.text("subtype") == Some("compact_boundary")
    }

    fn is_compaction(&self) -> bool {
        self.is_boundary() || self.flag("isCompactSummary")
    }

    /// Claude's own report on an inherited background task, written into the
    /// copy on resume.
    fn is_task_notification(&self) -> bool {
        // Newer versions name the harness as the source of the row instead.
        let by_claude = match self.json.get("promptSource") {
            Some(source) => source == "system",
            None => self.text("rowSource") == Some("harness") && self.flag("isMeta"),
        };
        by_claude
            && self.kind() == Some("user")
            && self
                .json
                .get("origin")
                .and_then(|origin| origin.get("kind")?.as_str())
                == Some("task-notification")
            && self.flag("queueTranscriptOnly")
            && self
                .content()
                .and_then(Value::as_str)
                .is_some_and(|content| content.starts_with("<task-notification>"))
    }

    /// Such a report that only says that the task is the original's.
    fn is_own_copy_note(&self) -> bool {
        self.is_task_notification()
            && self
                .content()
                .and_then(Value::as_str)
                .is_some_and(is_copy_note)
    }

    /// A tool result, or an assistant message that ended without calling a
    /// tool.
    fn is_completed(&self) -> bool {
        if self.kind() == Some("user") {
            let blocks = self.content().and_then(Value::as_array);
            return blocks.is_some_and(|blocks| blocks.iter().any(is_tool_result));
        }
        let stop = self.message("stop_reason").and_then(Value::as_str);
        self.kind() == Some("assistant") && stop.is_some_and(|stop| stop != "tool_use")
    }

    /// The ids of its `tool_use` blocks, or those its `tool_result` blocks
    /// answer.
    fn block_ids(&self, kind: Block) -> impl Iterator<Item = &str> {
        let (name, id) = match kind {
            Block::Use => ("tool_use", "id"),
            Block::Result => ("tool_result", "tool_use_id"),
        };
        let blocks = self.content().and_then(Value::as_array);
        blocks.into_iter().flatten().filter_map(move |block| {
            (block.get("type")?.as_str()? == name).then(|| block.get(id)?.as_str())?
        })
    }

    fn message_id(&self) -> Option<&str> {
        if self.kind() != Some("assistant") {
            return None;
        }
        self.message("id")?.as_str()
    }
}

#[derive(Clone, Copy)]
enum Block {
    Use,
    Result,
}

fn is_tool_result(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("tool_result")
}

fn is_compact_command(content: &str) -> bool {
    content.starts_with("<command-name>/compact</command-name>")
}

/// Tool output, mostly screenshots stored twice per result, is nearly all of a
/// long session's bytes and nothing here reads it. Only entries that can be
/// copied into a fork are kept whole.
fn drop_tool_output(entry: &mut Entry) {
    let chain = matches!(
        entry.kind(),
        Some("user" | "assistant" | "attachment" | "system")
    );
    let mut dropped = false;
    if let Some(fields) = entry.json.as_object_mut() {
        dropped = fields.shift_remove("toolUseResult").is_some();
        if !chain {
            dropped = fields.shift_remove("data").is_some() || dropped;
        }
    }
    let blocks = entry
        .json
        .get_mut("message")
        .and_then(|message| message.get_mut("content")?.as_array_mut());
    for block in blocks.into_iter().flatten() {
        if is_tool_result(block)
            && let Some(fields) = block.as_object_mut()
        {
            dropped = fields.shift_remove("content").is_some() || dropped;
        }
    }
    entry.dropped |= dropped;
}

#[derive(Clone, Debug, Default)]
pub struct ReadOptions {
    /// Only a running writer can still complete an unfinished final line.
    pub live: bool,
    /// Keeps entries after the first one with this id whole, so they can be
    /// copied.
    pub keep_after: Option<String>,
    /// Hashes the bytes, to tell later whether the file changed.
    pub digest: bool,
}

/// What [`Reader::end`] made of a transcript.
#[derive(Debug, Default)]
pub struct Transcript {
    /// `None` when a line is not a JSON object.
    pub entries: Option<Vec<Entry>>,
    /// Whether any line can name a background task that a copy has to lose.
    pub background_tasks: bool,
    pub ends_with_newline: bool,
    pub digest: Option<String>,
}

/// Splits bytes on `\n` as `String.split("\n")` does, one chunk at a time.
#[derive(Default)]
pub struct Lines {
    pending: Vec<u8>,
}

impl Lines {
    pub fn push(&mut self, chunk: &[u8], mut line: impl FnMut(&[u8])) {
        let mut pieces = chunk.split(|byte| *byte == b'\n');
        let mut piece = pieces.next().unwrap_or_default();
        for next in pieces {
            if self.pending.is_empty() {
                line(piece);
            } else {
                self.pending.extend_from_slice(piece);
                line(&self.pending);
                self.pending.clear();
            }
            piece = next;
        }
        self.pending.extend_from_slice(piece);
    }

    /// The piece after the last newline, empty when the input ends with one.
    pub fn end(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

/// Parses a transcript fed in chunks without holding its text.
pub struct Reader {
    options: ReadOptions,
    lines: Lines,
    state: Parsing,
    hash: Option<Sha256>,
    ends_with_newline: bool,
}

#[derive(Default)]
struct Parsing {
    entries: Vec<Entry>,
    failed: bool,
    keep: bool,
    background_tasks: bool,
    started: bool,
}

impl Parsing {
    fn parse(&mut self, bytes: &[u8], last: bool, options: &ReadOptions) {
        // Decoded as one string would be: only the file's own first byte order
        // mark is dropped.
        let bytes = match std::mem::replace(&mut self.started, true) {
            false => bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes),
            true => bytes,
        };
        let line = String::from_utf8_lossy(bytes);
        self.background_tasks |= mentions_task(&line);
        if self.failed || js::trim(&line).is_empty() {
            return;
        }
        let json = match talia_json::parse(&line) {
            Ok(json @ (Value::Object(_) | Value::Array(_))) => json,
            Ok(_) => {
                self.failed = true;
                return;
            }
            Err(_) => {
                self.failed = !(options.live && last);
                return;
            }
        };
        let mut entry = Entry::new(json);
        if !self.keep {
            drop_tool_output(&mut entry);
        }
        if options.keep_after.is_some() && entry.uuid() == options.keep_after.as_deref() {
            self.keep = true;
        }
        self.entries.push(entry);
    }
}

impl Reader {
    pub fn new(options: ReadOptions) -> Self {
        let hash = options.digest.then(Sha256::new);
        Self {
            options,
            lines: Lines::default(),
            state: Parsing::default(),
            hash,
            ends_with_newline: false,
        }
    }

    pub fn push(&mut self, chunk: &[u8]) {
        let Some(last) = chunk.last() else {
            return;
        };
        if let Some(hash) = &mut self.hash {
            hash.update(chunk);
        }
        self.ends_with_newline = *last == b'\n';
        let (state, options) = (&mut self.state, &self.options);
        self.lines
            .push(chunk, |line| state.parse(line, false, options));
    }

    pub fn end(mut self) -> Transcript {
        let line = self.lines.end();
        self.state.parse(&line, true, &self.options);
        Transcript {
            entries: (!self.state.failed).then_some(self.state.entries),
            background_tasks: self.state.background_tasks,
            ends_with_newline: self.ends_with_newline,
            digest: self.hash.map(|hash| hex(&hash.finalize())),
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether the transcript is a copy that only `/compact` was run on. A fork can
/// also be opened from Claude itself: never append to or delete someone else's
/// work. `interrupted_cut` is the cut of a copy that is being cleaned up.
pub fn is_unused_copy(entries: Option<&[Entry]>, interrupted_cut: Option<&str>) -> bool {
    let Some(entries) = entries else {
        return false;
    };
    let title = entries
        .iter()
        .rfind(|entry| entry.kind() == Some("custom-title"));
    if title.and_then(|title| title.text("customTitle")) != Some(TITLE) {
        return false;
    }
    // Only cleanup may accept Claude's queued task notification: a failed copy
    // is still nobody else's work, but applying one would fold the copy's view
    // of the task in. Each notification enqueue must be Claude's own, written
    // back as a system entry in this copy. The note that a task belongs to the
    // original says nothing about the task, so it is accepted for both.
    let mut notifications: HashMap<&str, i64> = HashMap::new();
    if interrupted_cut.is_some() {
        for entry in entries {
            if entry.is_copied_or_sidechain() || !entry.is_task_notification() {
                continue;
            }
            if let Some(content) = entry.content().and_then(Value::as_str) {
                *notifications.entry(content).or_default() += 1;
            }
        }
    }
    let title_session = title.and_then(|title| title.text("sessionId"));
    entries.iter().enumerate().all(|(index, entry)| {
        if entry.is_copied_or_sidechain() {
            return true;
        }
        if entry.is_queued_command() {
            return false;
        }
        if entry.kind() == Some("assistant") {
            return is_synthetic_stop(entries, index, interrupted_cut);
        }
        if entry.is_enqueue() {
            return match entry.json.get("content") {
                Some(Value::String(content)) if content == "/compact" => true,
                // The CLI can be closed before it writes the note's entry.
                Some(Value::String(content)) if is_copy_note(content) => true,
                // A prompt.submit plugin can strip content from every enqueue,
                // including ordinary prompts. Only infer /compact for a single
                // enqueue followed by the copy's own command.
                None => is_own_stripped_command(entries, index, title_session),
                Some(Value::String(content)) => {
                    let unclaimed = notifications.entry(content.as_str()).or_default();
                    *unclaimed -= 1;
                    *unclaimed >= 0
                }
                Some(_) => false,
            };
        }
        if is_accepted_notification(entry, interrupted_cut) {
            return true;
        }
        if entry.kind() != Some("user") || entry.flag("isCompactSummary") {
            return true;
        }
        entry.content().and_then(Value::as_str).is_some_and(|text| {
            is_compact_command(text)
                || text.starts_with("<local-command-caveat>")
                || text.starts_with("<local-command-stdout>")
        })
    })
}

fn is_accepted_notification(entry: &Entry, interrupted_cut: Option<&str>) -> bool {
    entry.is_own_copy_note() || interrupted_cut.is_some() && entry.is_task_notification()
}

fn is_own_stripped_command(entries: &[Entry], index: usize, title_session: Option<&str>) -> bool {
    let Some(session) = entries[index].text("sessionId") else {
        return false;
    };
    let other_enqueue = entries
        .iter()
        .enumerate()
        .any(|(at, row)| at != index && row.is_enqueue() && !row.is_copied_or_sidechain());
    title_session == Some(session)
        && !other_enqueue
        && entries[index + 1..].iter().any(|row| {
            row.kind() == Some("user")
                && row.text("sessionId") == Some(session)
                && !row.is_copied_or_sidechain()
                && !row.flag("isCompactSummary")
                && row.text("rowSource") == Some("local")
                && row
                    .content()
                    .and_then(Value::as_str)
                    .is_some_and(is_compact_command)
        })
}

/// Resuming a fork at a tool result can insert a synthetic assistant stop
/// immediately before `/compact`. Any actual assistant work is refused, even on
/// a fork with our title.
fn is_synthetic_stop(entries: &[Entry], index: usize, interrupted_cut: Option<&str>) -> bool {
    let entry = &entries[index];
    let blocks = entry.content().and_then(Value::as_array);
    let says_nothing = blocks.is_some_and(|blocks| {
        let text = |key: &str| blocks[0].get(key).and_then(Value::as_str);
        blocks.len() == 1
            && text("type") == Some("text")
            && text("text") == Some("No response requested.")
    });
    let message = |key: &str| entry.message(key).and_then(Value::as_str);
    let Some(uuid) = entry.uuid() else {
        return false;
    };
    if message("model") != Some("<synthetic>")
        || message("stop_reason") != Some("stop_sequence")
        || !says_nothing
    {
        return false;
    }
    // Claude's notes on inherited tasks can come between the stop and /compact.
    let mut before = uuid;
    for row in entries[index + 1..].iter().filter(|row| row.is_chain()) {
        if row.is_boundary() {
            return row.text("logicalParentUuid") == Some(before);
        }
        match row.uuid() {
            Some(note) if is_accepted_notification(row, interrupted_cut) => before = note,
            _ => break,
        }
    }
    // A cancelled or failed /compact has no boundary. Only cleanup may accept
    // that case, and only when the stop directly continues the original copied
    // cut. The entries after the stop are judged on their own.
    let copied: Vec<&Entry> = entries[..index]
        .iter()
        .filter(|row| row.is_chain())
        .collect();
    let (Some(cut), Some(wanted)) = (copied.last(), interrupted_cut) else {
        return false;
    };
    copied.iter().all(|row| row.is_forked())
        && cut.forked_from("messageUuid") == Some(wanted)
        && entry.text("parentUuid") == cut.uuid()
}

fn mentions_task(line: &str) -> bool {
    line.contains("\"backgroundTaskId\"") || line.contains("\"task_status\"")
}

/// On resume Claude queues a notification for inherited background tasks. Its
/// result can arrive before `/compact`'s boundary, and only the parent session
/// owns those tasks. After a compaction of the source, an attachment about the
/// shells that still ran names them too: without its `shell`, which older
/// versions did not write, Claude does not take the shell for its own. This
/// rewrites one line of an unused copy; `None` leaves it as it is.
pub fn detach_task(
    line: &str,
    source_session: &str,
) -> Result<Option<String>, talia_json::SyntaxError> {
    if !mentions_task(line) {
        return Ok(None);
    }
    let mut entry = Entry::new(talia_json::parse(line)?);
    if entry.forked_from("sessionId") != Some(source_session) {
        return Ok(None);
    }
    if entry.kind() == Some("attachment") {
        let attachment = entry
            .json
            .get_mut("attachment")
            .and_then(Value::as_object_mut)
            .filter(|it| it.get("type").and_then(Value::as_str) == Some("task_status"));
        let shell = attachment.and_then(|it| it.shift_remove("shell"));
        return Ok(shell.map(|_| talia_json::stringify(&entry.json)));
    }
    if entry.kind() != Some("user") {
        return Ok(None);
    }
    let result = entry
        .json
        .get_mut("toolUseResult")
        .and_then(Value::as_object_mut);
    let Some(result) = result else {
        return Ok(None);
    };
    if !matches!(result.get("backgroundTaskId"), Some(Value::String(_))) {
        return Ok(None);
    }
    result.shift_remove("backgroundTaskId");
    Ok(Some(talia_json::stringify(&entry.json)))
}

/// The active branch from its first entry to the newest one, following
/// `parentUuid`.
fn active_chain(entries: &[Entry]) -> Option<Vec<usize>> {
    // Other entries with an id, such as progress, can sit between two chain
    // entries; the walk passes through them without keeping them, as Claude's
    // own fork does.
    let mut by_uuid = HashMap::new();
    let mut head = None;
    for (index, entry) in entries.iter().enumerate() {
        let Some(uuid) = entry.uuid().filter(|_| !entry.flag("isSidechain")) else {
            continue;
        };
        by_uuid.insert(uuid, index);
        if entry.is_chain() {
            head = Some(index);
        }
    }
    let mut chain = Vec::new();
    let mut steps = 0;
    let mut next = head;
    while let Some(index) = next {
        let entry = &entries[index];
        if entry.is_chain() {
            chain.push(index);
        }
        steps += 1;
        if steps > by_uuid.len() {
            return None;
        }
        next = match entry.json.get("parentUuid") {
            Some(Value::Null) => None,
            Some(Value::String(parent)) => Some(*by_uuid.get(parent.as_str())?),
            _ => return None,
        };
    }
    chain.reverse();
    Some(chain)
}

fn position_of(entries: &[Entry], uuid: &str) -> Option<usize> {
    entries.iter().position(|entry| entry.uuid() == Some(uuid))
}

fn compacted_after(entries: &[Entry], uuid: &str) -> bool {
    position_of(entries, uuid)
        .is_none_or(|index| entries[index + 1..].iter().any(Entry::is_compaction))
}

/// The newest completed entry on the session's active branch, the point to copy
/// it at.
pub fn cut_point(entries: Option<&[Entry]>) -> Option<String> {
    let entries = entries?;
    let chain = active_chain(entries)?;
    // Every tool call up to the cut must have its result by then, or the tail
    // would carry a result whose call the summary replaced. A result on a
    // sibling branch counts: the fork keeps it. A chain message's parallel
    // calls sit on sibling entries; a rewound branch's calls do not count.
    let chain_messages: HashSet<&str> = chain
        .iter()
        .filter_map(|index| entries[*index].message_id())
        .collect();
    let mut calls_of: HashMap<&str, HashSet<&str>> = HashMap::new();
    for entry in entries {
        let Some(message) = entry.message_id().filter(|_| !entry.flag("isSidechain")) else {
            continue;
        };
        let calls = calls_of.entry(message).or_default();
        calls.extend(entry.block_ids(Block::Use));
    }
    let parallel: HashSet<&str> = calls_of
        .values()
        .filter(|calls| calls.len() > 1)
        .flatten()
        .copied()
        .collect();
    let mut answered = HashSet::new();
    let mut open = HashSet::new();
    let mut read = 0;
    let mut cut = None;
    for &index in &chain {
        while read <= index {
            let seen = &entries[read];
            read += 1;
            if seen.flag("isSidechain") {
                continue;
            }
            answered.extend(seen.block_ids(Block::Result));
            if seen
                .message_id()
                .is_some_and(|id| chain_messages.contains(id))
            {
                open.extend(seen.block_ids(Block::Use));
            }
        }
        let entry = &entries[index];
        open.extend(entry.block_ids(Block::Use));
        open.retain(|id| !answered.contains(id));
        // Only the first parallel call's result continues the chain, so a
        // result of a parallel call can be left behind by the next entry; the
        // next assistant entry is the cut instead.
        let parallel_result = entry
            .block_ids(Block::Result)
            .any(|id| parallel.contains(id));
        if open.is_empty() && entry.is_completed() && !parallel_result {
            cut = Some(entry);
        }
    }
    let cut = cut?.uuid()?;
    (!compacted_after(entries, cut)).then(|| cut.to_owned())
}

#[derive(Default)]
struct Group {
    calls: Vec<usize>,
    direct: Vec<usize>,
    linked: Vec<usize>,
}

/// The chain after the cut plus parallel calls on sibling branches, placed as
/// the SDK loader does: after the message's last chain entry, calls then results
/// by timestamp; a result linked only by tool id joins only while its call is
/// unanswered. `None` for a branch that cannot be placed (a rewind).
fn tail_with_parallel_calls(
    entries: &[Entry],
    chain: &[usize],
    cut_index: usize,
    cut: &str,
) -> Option<Vec<usize>> {
    let tail = &chain[cut_index + 1..];
    let on_chain: HashSet<&str> = chain
        .iter()
        .filter_map(|index| entries[*index].uuid())
        .collect();
    let mut seen = HashSet::new();
    let after_cut = position_of(entries, cut).map_or(0, |index| index + 1);
    let off_chain: Vec<usize> = (after_cut..entries.len())
        .filter(|&index| {
            let entry = &entries[index];
            let uuid = entry.uuid();
            entry.is_chain()
                && uuid.is_some_and(|uuid| !on_chain.contains(uuid) && seen.insert(uuid))
        })
        .collect();
    if off_chain.is_empty() {
        return Some(tail.to_vec());
    }
    let mut anchors = HashMap::new();
    for &index in tail {
        if let Some(id) = entries[index].message_id() {
            anchors.insert(id, index);
        }
    }
    let mut group_of = HashMap::new();
    let mut call_owners = HashMap::new();
    for &index in tail.iter().chain(&off_chain) {
        let entry = &entries[index];
        let (Some(id), Some(uuid)) = (entry.message_id(), entry.uuid()) else {
            continue;
        };
        group_of.insert(uuid, id);
        for call in entry.block_ids(Block::Use) {
            call_owners.insert(call, id);
        }
    }
    let mut answered: HashSet<&str> = chain
        .iter()
        .flat_map(|index| entries[*index].block_ids(Block::Result))
        .collect();
    let mut placed: HashMap<usize, Group> = HashMap::new();
    for &index in &off_chain {
        let entry = &entries[index];
        if entry.is_queued_command() {
            return None;
        }
        if entry.kind() == Some("assistant") {
            let anchor = *anchors.get(entry.message_id()?)?;
            placed.entry(anchor).or_default().calls.push(index);
            continue;
        }
        let results: Vec<&str> = entry.block_ids(Block::Result).collect();
        if results.is_empty() {
            continue;
        }
        let parent_group = entry
            .text("parentUuid")
            .and_then(|parent| group_of.get(parent).copied());
        let owners: HashSet<Option<&str>> = results
            .iter()
            .map(|id| call_owners.get(id).copied())
            .collect();
        let owner = (owners.len() == 1).then(|| owners.into_iter().next().flatten());
        let anchor = *anchors.get(parent_group.or(owner.flatten())?)?;
        let group = placed.entry(anchor).or_default();
        match parent_group {
            Some(_) => group.direct.push(index),
            None => group.linked.push(index),
        }
    }
    let by_time = |index: &usize| timestamp(&entries[*index]);
    // Results at one timestamp keep the order of their calls, as the loader
    // collects them.
    let mut first_at: HashMap<Option<&str>, usize> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        first_at.entry(entry.uuid()).or_insert(index);
    }
    // A missing parent is what an entry without an id is filed under; a null one
    // is found nowhere.
    let by_call = |index: &usize| {
        let parent = match entries[*index].json.get("parentUuid") {
            None => first_at.get(&None),
            Some(Value::String(parent)) => first_at.get(&Some(parent.as_str())),
            Some(_) => None,
        };
        parent.copied().unwrap_or(0)
    };
    let mut placed_tail = Vec::new();
    for &index in tail {
        placed_tail.push(index);
        let Some(mut group) = placed.remove(&index) else {
            continue;
        };
        for &result in &group.direct {
            answered.extend(entries[result].block_ids(Block::Result));
        }
        group.linked.retain(|&result| {
            let ids: Vec<&str> = entries[result].block_ids(Block::Result).collect();
            if ids.iter().all(|id| answered.contains(id)) {
                return false;
            }
            answered.extend(ids);
            true
        });
        group.calls.sort_by_key(by_time);
        group.direct.sort_by_key(by_call);
        let mut results = group.direct;
        results.extend(group.linked);
        results.sort_by_key(by_time);
        placed_tail.extend(group.calls);
        placed_tail.extend(results);
    }
    Some(placed_tail)
}

fn timestamp(entry: &Entry) -> String {
    match entry.json.get("timestamp") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => talia_json::stringify(other),
    }
}

/// The source's work after the cut, to append to the compacted copy.
#[derive(Debug)]
pub struct Tail<'a> {
    entries: Vec<&'a Entry>,
    copy_head: &'a str,
    source_session: &'a str,
    copy_session: &'a str,
    /// Whether Claude resumes the copy at a `last-prompt`.
    has_last_prompt: bool,
    /// The entries of the copy and of the tail that Claude loads, when the copy
    /// says which of them it kept.
    pub retained: Option<Vec<&'a Entry>>,
}

impl Tail<'_> {
    /// How many ids [`Self::lines`] takes.
    pub fn size(&self) -> usize {
        self.entries.len()
    }

    /// The lines to append: each entry re-chained after the copy's newest entry,
    /// with the source entry it came from, as Claude's own fork records it.
    pub fn lines(&self, mut new_uuid: impl FnMut() -> String) -> Vec<String> {
        let mut copied: HashMap<&str, String> = HashMap::new();
        let mut rendered = Vec::new();
        let mut parent = self.copy_head.to_owned();
        for entry in &self.entries {
            let source = entry.uuid().unwrap_or_default();
            let uuid = new_uuid();
            copied.insert(source, uuid.clone());
            let mut fields = match &entry.json {
                Value::Object(fields) => fields.clone(),
                _ => Map::new(),
            };
            fields.shift_remove("logicalParentUuid");
            let assistant = fields.shift_remove("sourceToolAssistantUUID");
            let assistant = assistant
                .as_ref()
                .and_then(Value::as_str)
                .and_then(|id| copied.get(id))
                .cloned();
            fields.insert("uuid".to_owned(), uuid.clone().into());
            fields.insert("parentUuid".to_owned(), parent.into());
            fields.insert("sessionId".to_owned(), self.copy_session.into());
            let mut from = Map::new();
            from.insert("sessionId".to_owned(), self.source_session.into());
            from.insert("messageUuid".to_owned(), source.into());
            fields.insert("forkedFrom".to_owned(), from.into());
            if let Some(assistant) = assistant {
                fields.insert("sourceToolAssistantUUID".to_owned(), assistant.into());
            }
            rendered.push(talia_json::stringify(&fields.into()));
            parent = uuid;
        }
        // Claude resumes at the newest last-prompt's leaf when the copy has one.
        if self.has_last_prompt && !self.entries.is_empty() {
            let mut last = Map::new();
            last.insert("type".to_owned(), "last-prompt".into());
            last.insert("leafUuid".to_owned(), parent.into());
            last.insert("sessionId".to_owned(), self.copy_session.into());
            rendered.push(talia_json::stringify(&last.into()));
        }
        rendered
    }
}

pub struct TailInput<'a> {
    /// Read with `keep_after` the cut, so that the tail is whole.
    pub source: Option<&'a [Entry]>,
    pub settled_cursor: Option<&'a str>,
    pub copy: &'a [Entry],
    pub source_session: &'a str,
    pub copy_session: &'a str,
    pub cut_point: &'a str,
}

/// The source's work after the cut, or `None` when the source no longer
/// continues from it (compacted, rewound) or an entry is not one this
/// understands.
pub fn tail<'a>(input: &TailInput<'a>) -> Option<Tail<'a>> {
    let source = input.source?;
    let chain = active_chain(source)?;
    let cut = input.cut_point;
    let cut_index = chain
        .iter()
        .position(|index| source[*index].uuid() == Some(cut))?;
    if compacted_after(source, cut) {
        return None;
    }
    let copy = input.copy;
    let copied_cut = copy
        .iter()
        .rposition(|entry| entry.forked_from("messageUuid") == Some(cut))?;
    let boundary = copy.iter().rposition(Entry::is_boundary)?;
    let summarised = copy[boundary + 1..]
        .iter()
        .any(|entry| entry.is_chain() && entry.flag("isCompactSummary"));
    if boundary <= copied_cut || !summarised {
        return None;
    }
    let copy_head = copy.iter().rfind(|entry| entry.is_chain())?.uuid()?;

    let tail = tail_with_parallel_calls(source, &chain, cut_index, cut)?;
    let tail: Vec<&Entry> = tail.into_iter().map(|index| &source[index]).collect();
    if tail.iter().any(|entry| entry.dropped) {
        return None;
    }
    if let Some(cursor) = input.settled_cursor {
        let is_cursor = |entry: &Entry| entry.uuid() == Some(cursor);
        if !chain.iter().any(|index| is_cursor(&source[*index]))
            && !tail.iter().any(|entry| is_cursor(entry))
        {
            return None;
        }
    }
    // Every call in the tail gets exactly one result after it and no entry
    // repeats, or the copy would not match what Claude loads. A call a Stop cut
    // off falls back too.
    let mut calls = HashSet::new();
    let mut results = HashSet::new();
    let mut uuids = HashSet::new();
    for entry in &tail {
        if !uuids.insert(entry.uuid()) {
            return None;
        }
        for id in entry.block_ids(Block::Use) {
            if !calls.insert(id) {
                return None;
            }
        }
        for id in entry.block_ids(Block::Result) {
            if !calls.contains(id) || !results.insert(id) {
                return None;
            }
        }
    }
    if results.len() != calls.len()
        || tail
            .iter()
            .any(|entry| entry.text("sessionId") != Some(input.source_session))
    {
        return None;
    }
    // Claude relinks preserved messages from before the boundary when it
    // resumes the copy. Older versions only identify a segment, so the source's
    // conservative budget stays there.
    let metadata = copy[boundary].json.get("compactMetadata");
    let preserved = metadata.and_then(|it| it.get("preservedMessages"));
    let listed = preserved.and_then(|it| {
        let all = it.get("allUuids").filter(|ids| !ids.is_null());
        all.or_else(|| it.get("uuids"))
    });
    let retained = match listed.and_then(Value::as_array) {
        Some(ids) => {
            let mut distinct: Vec<&Value> = Vec::new();
            for id in ids {
                if !distinct.contains(&id) || id.is_object() || id.is_array() {
                    distinct.push(id);
                }
            }
            let keep: HashSet<&str> = ids.iter().filter_map(Value::as_str).collect();
            let kept: Vec<&Entry> = copy
                .iter()
                .filter(|entry| entry.uuid().is_some_and(|uuid| keep.contains(uuid)))
                .collect();
            (kept.len() == distinct.len()).then(|| kept.into_iter().chain(tail.clone()).collect())
        }
        None => {
            let segment = metadata.and_then(|it| it.get("preservedSegment"));
            let partial = preserved.is_some_and(is_truthy) || segment.is_some_and(is_truthy);
            (!partial).then(|| tail.clone())
        }
    };
    Some(Tail {
        has_last_prompt: copy.iter().any(|entry| entry.kind() == Some("last-prompt")),
        entries: tail,
        copy_head,
        source_session: input.source_session,
        copy_session: input.copy_session,
        retained,
    })
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}
