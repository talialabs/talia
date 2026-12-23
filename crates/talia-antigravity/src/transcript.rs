//! What a subagent said and did, from the record `agy` keeps of it
//! (`readAntigravitySubagentTranscript` and `transcriptToSubagentEntries` of
//! `AntigravityChildWork.ts`).

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use talia_acp::flavor::{
    EntryContent, SiblingLaunch, SubagentTranscript, TranscriptEntry, TranscriptQuery,
};
use talia_acp::js::{Object, head, tail};
use talia_acp::model::{CallStatus, ToolCall};
use talia_acp::regex;
use talia_model::Timestamp;
use talia_prims::collate::locale_compare_numeric;
use talia_prims::js::{trim, utf16_len};

use crate::at_work::launch_call;
use crate::records::{
    MAX_STEP_BYTES, Records, Step, TRANSCRIPT_BYTES, is_native_id, managed, read_from, step,
};
use crate::session_files::proto_fields;
use crate::subagents::{BATCH_TITLE, Launch, describe, launches};
use crate::{bounds, records};

const STEP_PLANNER_RESPONSE: u64 = 20;
const STEP_METADATA: u64 = 5;
const METADATA_TOOL_CALL: u64 = 4;
const PLANNER_TOOL_CALLS: u64 = 7;
const STEP_INVOKE_SUBAGENT: u64 = 143;
const INVOKE_SPECS: u64 = 9;
const INVOKE_RESULTS: u64 = 10;
const INVOKE_SUBAGENT_STEP_TYPE: i64 = 127;
const MAX_INVOKE_ROWS: u64 = 200;
const MAX_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CHILDREN: usize = 16;
pub(crate) const BATCH_TRANSCRIPT_BYTES: u64 = 512 * 1024;
const STEP_TEXT_CAP: usize = 4_000;
const REASONING_TEXT_CAP: usize = 16_000;
const ASSISTANT_TEXT_CAP: usize = 32_000;
const TOOL_OUTPUT_CAP: usize = 8_000;
const CUT_PROBE_LENGTH: usize = 64;
/// A byte cut can split a character, so the probes stay clear of the edge.
const CUT_EDGE_SLACK: usize = 4;

const READ_TOOLS: [&str; 5] = [
    "read_file",
    "view_file",
    "view_file_outline",
    "view_code_item",
    "list_dir",
];
const EDIT_TOOLS: [&str; 5] = [
    "edit_file",
    "write_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
];
const EXECUTE_TOOLS: [&str; 3] = ["run_command", "bash", "shell"];
const FILE_SEARCH_TOOLS: [&str; 4] = ["grep_search", "find_by_name", "glob", "ripgrep"];
const WEB_SEARCH_TOOLS: [&str; 2] = ["search_web", "web_search"];
const WEB_FETCH_TOOLS: [&str; 2] = ["read_url_content", "fetch_url"];
const NOT_A_TOOL_RESULT: [&str; 5] = [
    "PLANNER_RESPONSE",
    "SYSTEM_MESSAGE",
    "USER_INPUT",
    "CHECKPOINT",
    "ERROR_MESSAGE",
];

regex!(TRUNCATION_MARKER, r"<truncated [0-9]+ bytes>");
regex!(PLANNER_STEP, r"^(.+):([0-9]+)$");
regex!(SWARM_ROLE, r"^Swarm Worker \((.+)\)$");

pub(crate) struct Child {
    pub(crate) conversation: String,
    /// Where `agy` says the transcript is, where it says so.
    log: Option<String>,
}

/// A call that started subagents, as the parent's own record has it.
pub(crate) struct Invoke {
    call: Option<String>,
    pub(crate) launches: Vec<Launch>,
    pub(crate) children: Vec<Child>,
}

/// What the children of a subagent call have said. Nothing where the records
/// cannot show which they are.
#[must_use]
pub fn subagent_transcript(profile: &Path, query: &TranscriptQuery) -> SubagentTranscript {
    let found = is_native_id(&query.session)
        .then(|| Records::open(profile))
        .flatten()
        .and_then(|records| records.read(query));
    found.unwrap_or_default()
}

impl Records {
    fn read(&self, query: &TranscriptQuery) -> Option<SubagentTranscript> {
        let invoke = self.invoke(query)?;
        let count = invoke.children.len().max(1) as u64;
        let cap = TRANSCRIPT_BYTES.min(BATCH_TRANSCRIPT_BYTES / count);
        let several = invoke.children.len() > 1;
        let mut per_child = Vec::new();
        let mut models = HashSet::new();
        for (index, child) in invoke.children.iter().enumerate() {
            let Some((contents, truncated)) = self.tail_of(child, cap) else {
                continue;
            };
            if contents.is_empty() {
                continue;
            }
            let launch = invoke.launches.get(index);
            let id = &child.conversation;
            let label = several.then(|| {
                let role = launch.map(|launch| launch.role.as_str());
                role.filter(|role| !role.is_empty()).unwrap_or(id)
            });
            // A lone child's ids are prefixed too, so that they hold when
            // another appears.
            let prefix = format!("{id}:");
            let mut entries = self.entries(
                &contents,
                &Options {
                    prompt: launch.map_or(&query.prompt, |launch| &launch.prompt),
                    prefix: &prefix,
                    label,
                    finalize: query.finalize,
                    truncated,
                },
            );
            for entry in &mut entries {
                entry.child = Some(id.clone());
            }
            models.extend(latest_model(&contents));
            per_child.push(entries);
        }
        // One record stands for the whole batch, so it names a model only
        // when its children agree.
        let model = models.iter().next().filter(|_| models.len() == 1).cloned();
        let entries = if several {
            // One with no time keeps the time of the one before it.
            let mut keyed: Vec<(i64, TranscriptEntry)> = Vec::new();
            for entries in per_child {
                let mut last = 0;
                for entry in entries {
                    last = entry.created_at.map_or(last, Timestamp::epoch_millis);
                    keyed.push((last, entry));
                }
            }
            keyed.sort_by_key(|(millis, _)| *millis);
            keyed.into_iter().map(|(_, entry)| entry).collect()
        } else {
            per_child.into_iter().flatten().collect()
        };
        Some(SubagentTranscript {
            entries,
            model,
            model_selection: None,
        })
    }

    /// The end of a child's transcript, and whether there is more before it
    /// (`readChildTranscriptRaw`).
    pub(crate) fn tail_of(&self, child: &Child, cap: u64) -> Option<(String, bool)> {
        let path = self.transcript(&child.conversation)?;
        if let Some(log) = &child.log {
            let url = url::Url::parse(log).ok()?;
            if url.scheme() != "file" || url.path().to_ascii_lowercase().contains("%2f") {
                return None;
            }
            if fs::canonicalize(url.to_file_path().ok()?).ok()? != path {
                return None;
            }
        }
        let mut file = records::open(&path).ok()?;
        let info = file.metadata().ok()?;
        if !info.is_file() {
            return None;
        }
        let tail_start = info.len().saturating_sub(cap);
        // One byte more tells whether what is kept starts on a line.
        let start = tail_start.saturating_sub(1);
        let bytes = read_from(&mut file, start, info.len()).ok()?;
        let mut line = 0;
        if tail_start > 0 {
            match bytes.iter().position(|byte| *byte == b'\n') {
                Some(newline) => line = newline + 1,
                None => return Some((String::new(), true)),
            }
        }
        let contents = String::from_utf8_lossy(&bytes[line..]).into_owned();
        Some((contents, tail_start > 0))
    }

    pub(crate) fn invoke(&self, query: &TranscriptQuery) -> Option<Invoke> {
        if let Some(invoke) = self.detached_invoke(&query.session, &query.task) {
            return Some(invoke);
        }
        if let Some(child) = query.child_session.as_deref()
            && is_native_id(child)
        {
            return Some(Invoke {
                call: Some(query.task.clone()),
                launches: vec![Launch {
                    role: query.title.clone().unwrap_or_default(),
                    prompt: query.prompt.clone(),
                }],
                children: vec![Child {
                    conversation: child.to_owned(),
                    log: None,
                }],
            });
        }
        let name = format!("{}.db", query.session);
        let parts = ["antigravity-acp", "conversations", &name];
        let (path, _) = managed(self.root(), &parts, true)?;
        let database = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        find_invoke(&database, query).ok()?
    }

    /// `agy` 1.5 keeps its children under `subagents/`, and each child's inbox
    /// has the call that launched it (`findDetachedInvokeRecord`).
    fn detached_invoke(&self, root: &str, task: &str) -> Option<Invoke> {
        let ids = self.child_ids(root)?;
        let mut matches: Vec<(bool, Invoke)> = Vec::new();
        for id in ids {
            // One inbox that cannot be read could claim the call too.
            let inbox = self.inbox(&id).ok()?;
            let found = inbox.iter().find_map(|message| {
                let call = launch_call(message, root).filter(|call| call.id == task)?;
                Some((message, call))
            });
            let Some((message, call)) = found else {
                continue;
            };
            let record = self.child(root, &id)?;
            let swarm = call.name == "swarm";
            let arguments = call.arguments.as_deref();
            let arguments: Option<Value> = arguments.and_then(|json| talia_json::parse(json).ok());
            let asked = arguments.as_ref().and_then(launches).unwrap_or_default();
            let label = record.role.as_deref().and_then(swarm_role_label);
            let launch = match &label {
                Some(label) if swarm => Some(
                    asked
                        .iter()
                        .find(|launch| launch.role.starts_with(label.as_str()))
                        .cloned()
                        .unwrap_or_else(|| Launch {
                            role: label.clone(),
                            prompt: message
                                .content
                                .clone()
                                .or_else(|| asked.first().map(|launch| launch.prompt.clone()))
                                .unwrap_or_default(),
                        }),
                ),
                _ => asked.first().cloned(),
            };
            let launch = launch.unwrap_or_else(|| Launch {
                role: label.or(record.role).unwrap_or_default(),
                prompt: message.content.clone().unwrap_or_default(),
            });
            let invoke = Invoke {
                call: Some(task.to_owned()),
                launches: vec![launch],
                children: vec![Child {
                    conversation: id.clone(),
                    log: None,
                }],
            };
            matches.push((swarm, invoke));
        }
        if matches.len() == 1 {
            return matches.pop().map(|(_, invoke)| invoke);
        }
        if matches.len() < 2 || !matches.iter().all(|(swarm, _)| *swarm) {
            return None;
        }
        matches.sort_by(|(_, left), (_, right)| {
            let role = |invoke: &Invoke| {
                let first = invoke.launches.first();
                first.map(|launch| launch.role.clone()).unwrap_or_default()
            };
            locale_compare_numeric(&role(left), &role(right))
        });
        let mut all = Invoke {
            call: Some(task.to_owned()),
            launches: Vec::new(),
            children: Vec::new(),
        };
        for (_, invoke) in matches {
            all.launches.extend(invoke.launches);
            all.children.extend(invoke.children);
        }
        Some(all)
    }
}

fn swarm_role_label(role: &str) -> Option<String> {
    let found = SWARM_ROLE.captures(trim(role))?;
    Some(format!("@{}", trim(&found[1])))
}

// The steps of a conversation's database are protobuf messages. `None` is a
// payload this cannot read, which never counts as proof.

fn all_of(bytes: &[u8], field: u64) -> Option<Vec<&[u8]>> {
    let fields = proto_fields(bytes)?.into_iter();
    Some(
        fields
            .filter(|(number, _)| *number == field)
            .map(|(_, value)| value)
            .collect(),
    )
}

fn one_of(bytes: Option<&[u8]>, field: u64) -> Option<Option<&[u8]>> {
    match bytes {
        None => Some(None),
        Some(bytes) => Some(all_of(bytes, field)?.first().copied()),
    }
}

/// A text that may be left out; `None` when it is not UTF-8.
fn text_of(bytes: Option<&[u8]>, field: u64) -> Option<Option<String>> {
    match one_of(bytes, field)? {
        None => Some(None),
        Some(value) => Some(Some(std::str::from_utf8(value).ok()?.to_owned())),
    }
}

fn invoke_record(payload: &[u8]) -> Option<Invoke> {
    let invoke = one_of(Some(payload), STEP_INVOKE_SUBAGENT)??;
    let children = all_of(invoke, INVOKE_RESULTS)?
        .into_iter()
        .map(|result| {
            let conversation = text_of(Some(result), 1)?.unwrap_or_default();
            let log = text_of(Some(result), 2)?.unwrap_or_default();
            is_native_id(&conversation).then_some(Child {
                conversation,
                log: Some(log),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let metadata = one_of(Some(payload), STEP_METADATA)?;
    let call = text_of(one_of(metadata, METADATA_TOOL_CALL)?, 1)?;
    let launches = all_of(invoke, INVOKE_SPECS)?
        .into_iter()
        .map(|spec| {
            Some(Launch {
                role: text_of(Some(spec), 2)?.unwrap_or_default(),
                prompt: text_of(Some(spec), 3)?.unwrap_or_default(),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Invoke {
        call,
        launches,
        children,
    })
}

/// The `invoke_subagent` calls of a planner's step.
fn planner_calls(payload: &[u8]) -> Option<Vec<String>> {
    let Some(planner) = one_of(Some(payload), STEP_PLANNER_RESPONSE)? else {
        return Some(Vec::new());
    };
    let mut ids = Vec::new();
    for call in all_of(planner, PLANNER_TOOL_CALLS)? {
        let id = text_of(Some(call), 1)?;
        let name = text_of(Some(call), 2)?;
        if name.as_deref() == Some("invoke_subagent") {
            ids.extend(id);
        }
    }
    Some(ids)
}

fn blob(value: ValueRef<'_>) -> Option<&[u8]> {
    match value {
        ValueRef::Blob(bytes) => Some(bytes),
        _ => None,
    }
}

fn planner_calls_at(database: &Connection, step: i64) -> rusqlite::Result<Option<Vec<String>>> {
    let mut statement = database.prepare(
        "SELECT step_payload FROM steps WHERE idx = ? AND step_format = 0 AND length(step_payload) <= ?",
    )?;
    let mut rows = statement.query((step, MAX_STEP_BYTES as i64))?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    Ok(blob(row.get_ref(0)?).and_then(planner_calls))
}

fn complete(record: Invoke) -> Option<Invoke> {
    let whole = record.launches.len() == record.children.len();
    (whole && record.children.len() <= MAX_CHILDREN).then_some(record)
}

/// Auto-approved calls are `<session>:<plannerStep>`, and the record with that
/// planner call's id is the proof. A permission prompt has a random id, so its
/// launch text must match one record no sibling claims (`findInvokeRecord`).
fn find_invoke(database: &Connection, query: &TranscriptQuery) -> rusqlite::Result<Option<Invoke>> {
    // The planner step a task id names; -1 where it names another session's.
    let step_of = |task: &str| {
        let found = PLANNER_STEP.captures(task)?;
        let own = &found[1] == query.session.as_str();
        Some(if own {
            found[2].parse::<i64>().unwrap_or(i64::MAX)
        } else {
            -1
        })
    };
    if let Some(planner) = step_of(&query.task) {
        if planner < 0 {
            return Ok(None);
        }
        let ids = planner_calls_at(database, planner)?.unwrap_or_default();
        let [call] = ids.as_slice() else {
            return Ok(None);
        };
        // The record follows the planner step that issued the call.
        let mut statement = database.prepare(
            "SELECT length(step_payload) AS size, CASE WHEN length(step_payload) <= ? THEN step_payload END AS step_payload FROM steps WHERE step_type = ? AND step_format = 0 AND idx > ? ORDER BY idx",
        )?;
        let mut rows =
            statement.query((MAX_STEP_BYTES as i64, INVOKE_SUBAGENT_STEP_TYPE, planner))?;
        let (mut count, mut bytes) = (0, 0);
        while let Some(row) = rows.next()? {
            let size = row.get::<_, Option<i64>>(0)?.unwrap_or(0).max(0) as u64;
            count += 1;
            bytes += size;
            if count > MAX_INVOKE_ROWS || size > MAX_STEP_BYTES || bytes > MAX_SCAN_BYTES {
                return Ok(None);
            }
            let record = blob(row.get_ref(1)?).and_then(invoke_record);
            if let Some(record) = record
                && record.call.as_ref() == Some(call)
            {
                return Ok(complete(record));
            }
        }
        return Ok(None);
    }
    let totals: (i64, i64, i64, i64) = database.query_row(
        "SELECT count(*), coalesce(sum(length(step_payload)), 0), coalesce(max(length(step_payload)), 0), coalesce(sum(step_format != 0), 0) FROM steps WHERE step_type = ?",
        [INVOKE_SUBAGENT_STEP_TYPE],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let (count, bytes, largest, other) = totals;
    let same_text = |title: Option<&str>, prompt: &str| {
        title == query.title.as_deref() && prompt == query.prompt
    };
    if query
        .siblings
        .iter()
        .any(|it| same_text(it.title.as_deref(), &it.prompt))
        || count > MAX_INVOKE_ROWS as i64
        || bytes > MAX_SCAN_BYTES as i64
        || largest > MAX_STEP_BYTES as i64
        || other > 0
    {
        return Ok(None);
    }
    let cut = |text: &str| text.contains(bounds::TEXT_CUT);
    let mut claimed = HashSet::new();
    for sibling in &query.siblings {
        let SiblingLaunch {
            task,
            title,
            prompt,
        } = sibling;
        let Some(planner) = step_of(task) else {
            // A launch that is missing or cut under the same roles cannot be
            // ruled out.
            let title = title.as_deref();
            if title == Some(BATCH_TITLE)
                || title.is_some_and(cut)
                || (cut(prompt) && (title.is_none() || title == query.title.as_deref()))
            {
                return Ok(None);
            }
            continue;
        };
        if planner < 0 {
            continue;
        }
        match planner_calls_at(database, planner)? {
            Some(ids) if !ids.is_empty() => claimed.extend(ids),
            _ => return Ok(None),
        }
    }
    let mut statement =
        database.prepare("SELECT step_payload FROM steps WHERE step_type = ? ORDER BY idx")?;
    let mut rows = statement.query([INVOKE_SUBAGENT_STEP_TYPE])?;
    let mut matches = Vec::new();
    while let Some(row) = rows.next()? {
        // An unreadable record could be the same launch.
        let Some(record) = blob(row.get_ref(0)?).and_then(invoke_record) else {
            return Ok(None);
        };
        if record.call.as_ref().is_some_and(|id| claimed.contains(id)) {
            continue;
        }
        // The launch was taken from a bounded tool payload.
        let bounded: Vec<Launch> = record
            .launches
            .iter()
            .map(|launch| Launch {
                role: bounds::text(&launch.role, bounds::TEXT_LIMIT),
                prompt: bounds::text(&launch.prompt, bounds::TEXT_LIMIT),
            })
            .collect();
        let (title, prompt) = describe(&bounded);
        if same_text(Some(&title), &prompt) {
            matches.push(record);
        }
    }
    Ok(match matches.len() {
        1 => matches.pop().and_then(complete),
        _ => None,
    })
}

fn latest_model(contents: &str) -> Option<String> {
    contents.split('\n').rev().find_map(|line| {
        let step = step(line).filter(|step| step.kind == "PLANNER_RESPONSE")?;
        let model = trim(step.model.as_deref()?);
        (!model.is_empty()).then(|| model.to_owned())
    })
}

/// How one transcript is read.
pub struct Options<'a> {
    pub prompt: &'a str,
    pub prefix: &'a str,
    pub label: Option<&'a str>,
    pub finalize: bool,
    /// The contents are a tail whose earlier steps were cut off.
    pub truncated: bool,
}

/// `transcriptToSubagentEntries`. A time that names no zone is read in the
/// server's.
#[must_use]
pub fn transcript_entries(
    profile: &Path,
    contents: &str,
    options: &Options<'_>,
) -> Vec<TranscriptEntry> {
    Records::open(profile).map_or_else(Vec::new, |records| records.entries(contents, options))
}

pub(crate) fn cap(value: &str, limit: usize) -> String {
    if utf16_len(value) <= limit {
        return value.to_owned();
    }
    format!("{}…", head(value, limit))
}

impl Records {
    fn entries(&self, contents: &str, options: &Options<'_>) -> Vec<TranscriptEntry> {
        let steps: Vec<Step> = contents.split('\n').filter_map(step).collect();
        let label = options.label.map(trim).filter(|label| !label.is_empty());
        let prefix = options.prefix;
        let finalize = options.finalize;
        let mut entries = Vec::new();
        let mut head_cut = options.truncated;
        let mut index = opening_end(&steps, trim(options.prompt));
        while index < steps.len() {
            let at = index;
            index += 1;
            let step = &steps[at];
            let created_at = self.time(step);
            let mut add = |id: String, created_at, content| {
                entries.push(TranscriptEntry {
                    id,
                    child: None,
                    created_at,
                    content,
                });
            };
            if step.kind == "CHECKPOINT" {
                continue;
            }
            // Results at the head of a tail are of a step that was cut off.
            if head_cut && !NOT_A_TOOL_RESULT.contains(&step.kind.as_str()) {
                continue;
            }
            head_cut = false;
            let number = step.index as u64;
            let id = |part: &str| format!("{prefix}step:{number}:{part}");
            let content = step.content.as_deref().map(trim).unwrap_or("");
            match step.kind.as_str() {
                "SYSTEM_MESSAGE" => {
                    if let Some(said) = delivered(step.content.as_deref()) {
                        let said = EntryContent::User(cap(said, ASSISTANT_TEXT_CAP));
                        add(id("user"), created_at, said);
                    }
                }
                "USER_INPUT" => {
                    if !content.is_empty() {
                        let said = EntryContent::User(cap(content, ASSISTANT_TEXT_CAP));
                        add(id("user"), created_at, said);
                    }
                }
                "ERROR_MESSAGE" => {
                    let message = step.error.as_deref().or(step.content.as_deref());
                    let message = trim(message.unwrap_or(""));
                    if !message.is_empty() {
                        let said = EntryContent::Error(cap(message, STEP_TEXT_CAP));
                        add(id("error"), created_at, said);
                    }
                }
                "PLANNER_RESPONSE" => {
                    let thinking = step.thinking.as_deref().map(trim).unwrap_or("");
                    if !thinking.is_empty() {
                        let running = !finalize && is_running(step.status.as_deref());
                        let title = label.map_or_else(
                            || "Thinking".to_owned(),
                            |label| format!("{label} · Thinking"),
                        );
                        let thought = EntryContent::Reasoning {
                            title,
                            text: cap(thinking, REASONING_TEXT_CAP),
                            running,
                        };
                        add(id("thinking"), created_at, thought);
                    }
                    if !content.is_empty() {
                        let capped = cap(content, ASSISTANT_TEXT_CAP);
                        let said = match label {
                            Some(label) => format!("**{label}**\n\n{capped}"),
                            None => capped,
                        };
                        add(id("assistant"), created_at, EntryContent::Assistant(said));
                    }
                    let calls = step.tool_calls.as_deref().unwrap_or_default();
                    if calls.is_empty() {
                        continue;
                    }
                    // Each call has the result that follows, up to the next
                    // turn of the conversation.
                    let mut results = Vec::new();
                    let mut cursor = at + 1;
                    while cursor < steps.len() && results.len() < calls.len() {
                        let next = &steps[cursor];
                        if next.kind != "CHECKPOINT" {
                            if NOT_A_TOOL_RESULT.contains(&next.kind.as_str()) {
                                break;
                            }
                            results.push(next);
                        }
                        cursor += 1;
                    }
                    index = cursor;
                    for (position, (name, arguments)) in calls.iter().enumerate() {
                        let id = id(&format!("tool:{position}"));
                        let result = results.get(position).copied();
                        let (call, interrupted) =
                            tool_call(&id, name, arguments.as_ref(), result, finalize);
                        let at = result.and_then(|result| self.time(result)).or(created_at);
                        let call = Box::new(call);
                        add(id, at, EntryContent::Tool { call, interrupted });
                    }
                }
                _ => {
                    if step_status(step.status.as_deref()) != "ERROR" {
                        continue;
                    }
                    let message = match &step.error {
                        Some(error) => trim(error).to_owned(),
                        None => cleaned(step.content.as_deref())
                            .map(|it| trim(&it).to_owned())
                            .unwrap_or_default(),
                    };
                    if !message.is_empty() {
                        let said = EntryContent::Error(cap(&message, STEP_TEXT_CAP));
                        add(id("error"), created_at, said);
                    }
                }
            }
        }
        entries
    }

    fn time(&self, step: &Step) -> Option<Timestamp> {
        self.step_time(step).and_then(Timestamp::from_epoch_millis)
    }
}

fn step_status(status: Option<&str>) -> String {
    trim(status.unwrap_or("")).to_uppercase()
}

fn is_running(status: Option<&str>) -> bool {
    matches!(
        step_status(status).as_str(),
        "RUNNING" | "PENDING" | "IN_PROGRESS"
    )
}

/// Whether a step whose content was cut in the middle is the envelope around
/// the launch prompt: the text on both sides of the cut must be of the prompt.
pub(crate) fn is_cut_envelope(step: &Step, prompt: &str) -> bool {
    let Some(content) = step.content.as_deref() else {
        return false;
    };
    let cut = step.truncated.as_deref().unwrap_or_default();
    if !cut.iter().any(|field| field == "content") {
        return false;
    }
    let Some(marker) = TRUNCATION_MARKER.find(content) else {
        return false;
    };
    let before = talia_prims::js::trim_end(&content[..marker.start()]);
    let before = head(before, utf16_len(before).saturating_sub(CUT_EDGE_SLACK));
    let after = talia_prims::js::trim_start(&content[marker.end()..]);
    let after = tail(after, utf16_len(after).saturating_sub(CUT_EDGE_SLACK));
    let head_probe = tail(&before, CUT_PROBE_LENGTH);
    let tail_probe = head(&after, CUT_PROBE_LENGTH);
    utf16_len(&head_probe) == CUT_PROBE_LENGTH
        && utf16_len(&tail_probe) == CUT_PROBE_LENGTH
        && prompt.contains(&head_probe)
        && prompt.contains(&tail_probe)
}

/// The first step after the runtime's opening messages that end with the
/// launch prompt, which the view already shows.
fn opening_end(steps: &[Step], prompt: &str) -> usize {
    let Some(first) = steps.first().filter(|step| step.index == 0.0) else {
        return 0;
    };
    if prompt.is_empty() {
        return usize::from(first.kind == "SYSTEM_MESSAGE");
    }
    let parts: Vec<&str> = prompt
        .split("\n\n")
        .map(trim)
        .filter(|part| !part.is_empty())
        .collect();
    for (index, step) in steps.iter().enumerate() {
        if step.kind == "CHECKPOINT" {
            continue;
        }
        if step.kind != "SYSTEM_MESSAGE" {
            return 0;
        }
        let content = step.content.as_deref().unwrap_or("");
        if parts.iter().all(|part| content.contains(part)) || is_cut_envelope(step, prompt) {
            return index + 1;
        }
    }
    0
}

/// The message another agent sent, out of the envelope it came in.
fn delivered(content: Option<&str>) -> Option<&str> {
    const OPEN: &str = "<SYSTEM_MESSAGE>";
    let content = content?;
    let body = content.match_indices(OPEN).find_map(|(open, _)| {
        let after = &content[open + OPEN.len()..];
        let body = talia_prims::js::trim_start(after);
        let space = &after[..after.len() - body.len()];
        (space.contains('\n') && body.starts_with("[Message]")).then(|| {
            let end = body.find("</SYSTEM_MESSAGE>").unwrap_or(body.len());
            trim(&body[..end])
        })
    });
    let inner = body.or_else(|| {
        let plain = talia_prims::js::trim_start(content).starts_with("[Message]");
        plain.then(|| trim(content))
    })?;
    let text = trim(inner.split_once(" content=")?.1);
    (!text.is_empty()).then_some(text)
}

/// A tool's output without the `Created At:` and `Completed At:` lines.
fn cleaned(content: Option<&str>) -> Option<String> {
    let lines: Vec<&str> = content?
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let is_header = |line: &&str| {
        let rest = line
            .strip_prefix("Created At:")
            .or_else(|| line.strip_prefix("Completed At:"));
        rest.is_some_and(|rest| talia_prims::js::trim_start(rest).len() < rest.len())
    };
    let skipped = lines.iter().take_while(|line| is_header(line)).count();
    let joined = lines[skipped..].join("\n");
    let cleaned = trim(&joined);
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

fn said<'a>(record: Option<&'a Object>, keys: &[&str]) -> Option<&'a str> {
    let record = record?;
    keys.iter()
        .filter_map(|key| record.get(*key)?.as_str())
        .map(trim)
        .find(|value| !value.is_empty())
}

fn as_sent<'a>(record: Option<&'a Object>, keys: &[&str]) -> Option<&'a str> {
    let record = record?;
    keys.iter().find_map(|key| record.get(*key)?.as_str())
}

/// The runtime records each argument of a call as JSON text.
pub(crate) fn arguments(sent: Option<&Value>) -> Value {
    match sent {
        Some(Value::Object(record)) => Value::Object(
            record
                .iter()
                .map(|(key, value)| {
                    let read = value.as_str().and_then(|it| talia_json::parse(it).ok());
                    (key.clone(), read.unwrap_or_else(|| value.clone()))
                })
                .collect(),
        ),
        Some(Value::Null) | None => json!({}),
        Some(other) => other.clone(),
    }
}

fn put(object: &mut Object, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        object.insert(key.to_owned(), value);
    }
}

/// `transcriptToolCallToAcpState`; also says whether the call was cut off.
fn tool_call(
    id: &str,
    name: &str,
    sent: Option<&Value>,
    result: Option<&Step>,
    finalize: bool,
) -> (ToolCall, bool) {
    let decoded = arguments(sent);
    let input = decoded.as_object();
    let (status, interrupted) = match result {
        None if finalize => (CallStatus::Failed, true),
        None => (CallStatus::InProgress, false),
        Some(result) => match step_status(result.status.as_deref()).as_str() {
            "ERROR" | "FAILED" | "CANCELED" | "CANCELLED" => (CallStatus::Failed, false),
            "RUNNING" | "PENDING" | "IN_PROGRESS" if finalize => (CallStatus::Failed, true),
            "RUNNING" | "PENDING" | "IN_PROGRESS" => (CallStatus::InProgress, false),
            _ => (CallStatus::Completed, false),
        },
    };
    let error = result.and_then(|result| result.error.as_deref()).map(trim);
    let error = error.filter(|error| !error.is_empty());
    let content = cleaned(result.and_then(|result| result.content.as_deref()));
    let output = if status == CallStatus::Failed {
        error.map(str::to_owned).or(content)
    } else {
        content.or_else(|| error.map(str::to_owned))
    };
    let output = output.map(|it| json!(bounds::text(&it, TOOL_OUTPUT_CAP)));
    let sanitized = bounds::payload(&decoded);
    let summary = said(input, &["toolSummary"]);
    let name = trim(name);
    let lower = name.to_lowercase();
    let lower = lower.as_str();

    let mut data = Object::new();
    let mut command = None;
    let location = |path: &str| json!([{"path": path}]);
    let kind;
    let title;
    if READ_TOOLS.contains(&lower) {
        let keys = [
            "Path",
            "AbsolutePath",
            "File",
            "DirectoryPath",
            "path",
            "file_path",
            "filePath",
        ];
        let target = said(input, &keys);
        kind = "read";
        title = target.is_none().then(|| summary.unwrap_or(name).to_owned());
        put(&mut data, "rawInput", sanitized);
        put(&mut data, "rawOutput", output);
        put(&mut data, "locations", target.map(location));
    } else if EDIT_TOOLS.contains(&lower) {
        let keys = [
            "Path",
            "TargetFile",
            "AbsolutePath",
            "path",
            "file_path",
            "filePath",
        ];
        let target = said(input, &keys);
        let old = as_sent(input, &["Target", "TargetContent", "old_str", "oldText"]);
        let keys = [
            "Replacement",
            "ReplacementContent",
            "Content",
            "CodeContent",
            "new_str",
            "newText",
        ];
        let new = as_sent(input, &keys);
        let diff = target.zip(new).map(|(path, new)| {
            let mut diff = Object::new();
            diff.insert("type".to_owned(), json!("diff"));
            diff.insert("path".to_owned(), json!(path));
            let old = old.map(|old| json!(bounds::text(old, TOOL_OUTPUT_CAP)));
            put(&mut diff, "oldText", old);
            let new = json!(bounds::text(new, TOOL_OUTPUT_CAP));
            diff.insert("newText".to_owned(), new);
            json!([diff])
        });
        kind = "edit";
        title = target.is_none().then(|| summary.unwrap_or(name).to_owned());
        put(&mut data, "rawInput", sanitized);
        put(&mut data, "rawOutput", output);
        put(&mut data, "locations", target.map(location));
        put(&mut data, "content", diff);
    } else if EXECUTE_TOOLS.contains(&lower) {
        let keys = ["CommandLine", "command_line", "commandLine", "command"];
        command = said(input, &keys).map(str::to_owned);
        let keys = [
            "Cwd",
            "WorkingDirectory",
            "working_dir",
            "workingDir",
            "cwd",
        ];
        let cwd = said(input, &keys);
        kind = "execute";
        title = Some(summary.or(command.as_deref()).unwrap_or(name).to_owned());
        put(&mut data, "rawInput", sanitized);
        put(&mut data, "rawOutput", output);
        put(&mut data, "command", command.as_ref().map(|it| json!(it)));
        put(&mut data, "cwd", cwd.map(|it| json!(it)));
    } else if FILE_SEARCH_TOOLS.contains(&lower) {
        let query = said(input, &["Query", "Pattern", "query", "pattern"]);
        let keys = [
            "SearchPath",
            "SearchDirectory",
            "DirectoryPath",
            "path",
            "Path",
        ];
        let path = said(input, &keys);
        let mut raw = sanitized
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        put(&mut raw, "query", query.map(|it| json!(it)));
        put(&mut raw, "pattern", query.map(|it| json!(it)));
        put(&mut raw, "path", path.map(|it| json!(it)));
        kind = "search";
        title = summary.map(str::to_owned);
        data.insert("rawInput".to_owned(), Value::Object(raw));
        put(&mut data, "rawOutput", output);
        put(&mut data, "locations", path.map(location));
    } else if WEB_SEARCH_TOOLS.contains(&lower) {
        let query = said(input, &["query", "Query", "search_query", "q"]);
        let mut raw = sanitized
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        put(&mut raw, "query", query.map(|it| json!(it)));
        kind = "search";
        title = Some("Web search".to_owned());
        data.insert("title".to_owned(), json!("Web search"));
        data.insert("rawInput".to_owned(), Value::Object(raw));
        put(&mut data, "rawOutput", output);
    } else if WEB_FETCH_TOOLS.contains(&lower) {
        let url = said(input, &["Url", "url", "URL"]);
        kind = "fetch";
        title = Some(summary.unwrap_or(name).to_owned());
        put(&mut data, "rawInput", sanitized);
        put(&mut data, "rawOutput", output);
        put(&mut data, "locations", url.map(location));
    } else {
        kind = "other";
        title = Some(if name.starts_with("mcp_") {
            format!("Run {name}")
        } else {
            summary.unwrap_or(name).to_owned()
        });
        put(&mut data, "rawInput", sanitized);
        put(&mut data, "rawOutput", output);
    }
    let call = ToolCall {
        id: id.to_owned(),
        kind: Some(kind.to_owned()),
        title,
        status: Some(status),
        command,
        detail: None,
        data,
        changed_paths: None,
        approval_command: None,
    };
    (call, interrupted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swarm_worker_is_named_by_its_role() {
        assert_eq!(
            swarm_role_label(" Swarm Worker ( a ) "),
            Some("@a".to_owned())
        );
        assert_eq!(swarm_role_label("reviewer"), None);
    }
}
