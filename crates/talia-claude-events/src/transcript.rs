//! What Claude writes of its agents into transcript files, and what of it shows
//! in their threads (`workflowAgentTranscript.ts`, `workflowAgentAnswers.ts`
//! and `projectSubagentTranscriptLine`).

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::Value;
use talia_claude_cli::Message;
use talia_model::*;
use talia_prims::js;

use crate::api::TranscriptCursor;
use crate::frames::{self, str_of};
use crate::items::Status;
use crate::output::{Output, non_execution_kind, tool_results};
use crate::present::{mcp_presentation, tool_use_meta};
use crate::session::ClaudeEvents;
use crate::subagents::{Change, Said};
use crate::tools::{ToolCall, tool_uses};
use crate::turn::TurnState;

/// How long Claude may take to write the last lines of an agent that ended.
pub(crate) const FLUSH_MS: i64 = 500;

/// How often the transcripts of running agents are read.
pub(crate) const POLL_MS: i64 = 1_000;

/// How many times a subagent's transcript is looked for before giving up.
const LOCATE_ATTEMPTS: u32 = 10;

/// The transcripts of subagents that are read while they run.
#[derive(Default)]
pub(crate) struct Follows {
    /// By task: until the first reply says the effort.
    efforts: IndexMap<String, Effort>,
    /// By task: `context: fork` skills, whose report only the file has.
    forks: IndexMap<String, Fork>,
}

/// Where a subagent's transcript is, and how far it was read.
struct Place {
    native_thread_id: String,
    cwd: Option<String>,
    folder: Option<String>,
    cursor: TranscriptCursor,
}

struct Effort {
    place: Place,
    run: Option<RunId>,
    metadata: Metadata,
    attempts: u32,
    due: i64,
}

struct Fork {
    place: Place,
    /// The lines that showed, which the stream must not show again.
    shown: HashSet<String>,
    turn_ended: bool,
    due: i64,
}

impl Follows {
    pub fn due(&self) -> Option<i64> {
        let efforts = self.efforts.values().map(|it| it.due);
        efforts.chain(self.forks.values().map(|it| it.due)).min()
    }

    pub fn shows(&self, task: &str, uuid: &str) -> bool {
        self.forks
            .get(task)
            .is_some_and(|fork| fork.shown.contains(uuid))
    }

    /// The fork reported: its lines come from the stream alone again.
    pub fn end_fork(&mut self, task: &str) {
        self.forks.shift_remove(task);
    }
}

impl Place {
    fn new(turn: &TurnState) -> Self {
        Self {
            native_thread_id: turn.native_thread_id.clone(),
            cwd: turn.input().runtime_policy.cwd.clone(),
            folder: None,
            cursor: TranscriptCursor::default(),
        }
    }
}

/// The lines that are a message of the conversation; the harness's own notes
/// and lines without an id, which could not be shown twice alike, are not.
fn lines(contents: &str) -> impl Iterator<Item = Value> {
    contents.split('\n').filter_map(|line| {
        let entry: Value = serde_json::from_str(line).ok()?;
        let kind = str_of(&entry, "type")?;
        let named = str_of(&entry, "uuid").is_some_and(|uuid| !js::trim(uuid).is_empty());
        let meta = entry.get("isMeta") == Some(&Value::Bool(true));
        (matches!(kind, "assistant" | "user") && named && !meta).then_some(entry)
    })
}

fn content(line: &Value) -> Option<&Value> {
    line.get("message")?.get("content")
}

/// `isClaudeTranscriptConversationLine`.
fn is_conversation(line: &Value) -> bool {
    str_of(line, "uuid").is_some()
        && matches!(
            (str_of(line, "type"), content(line)),
            (Some("assistant"), Some(Value::Array(_)))
                | (Some("user"), Some(Value::Array(_) | Value::String(_)))
        )
}

/// `isClaudeTranscriptTurnEnd`: the agent has nothing more to do.
pub(crate) fn ends_turn(line: &Value) -> bool {
    let reason = line.get("message").and_then(|it| str_of(it, "stop_reason"));
    str_of(line, "type") == Some("assistant") && reason.is_some_and(|reason| reason != "tool_use")
}

/// The closing reply so far: the text of the last message, unless other work
/// follows it (`claudeTranscriptReply`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Reply {
    message: Option<String>,
    pub text: String,
}

pub(crate) fn reply(before: Option<Reply>, line: &Value) -> Option<Reply> {
    if !is_conversation(line) {
        return before;
    }
    let text = content(line).map(frames::text_of).unwrap_or_default();
    if str_of(line, "type") != Some("assistant") || text.is_empty() {
        return None;
    }
    let message = line.get("message").and_then(|it| str_of(it, "id"));
    // Claude writes the blocks of one message as separate lines.
    let text = match &before {
        Some(before) if message.is_some() && before.message.as_deref() == message => {
            format!("{}\n{text}", before.text)
        }
        _ => text,
    };
    Some(Reply {
        message: message.map(str::to_owned),
        text,
    })
}

/// What an agent's replies say of how it runs (`WorkflowAgentMetadata`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Metadata {
    message: Option<String>,
    pub effort: Option<String>,
    pub speed: Option<String>,
}

fn trimmed(value: Option<&Value>) -> Option<String> {
    let text = js::trim(value?.as_str()?);
    (!text.is_empty()).then(|| text.to_owned())
}

pub(crate) fn metadata(known: &mut Metadata, line: &Value) {
    if str_of(line, "type") != Some("assistant")
        || line.get("isMeta") == Some(&Value::Bool(true))
        || line.get("isApiErrorMessage") == Some(&Value::Bool(true))
    {
        return;
    }
    let message = line.get("message");
    let id = trimmed(message.and_then(|it| it.get("id")));
    let effort = trimmed(line.get("effort"));
    let speed = trimmed(message.and_then(|it| it.get("usage")?.get("speed")));
    // A later block of the same reply adds to it; another reply starts over.
    if id.is_none() || id != known.message {
        *known = Metadata::default();
    }
    known.message = id.or_else(|| known.message.take());
    known.effort = effort.or_else(|| known.effort.take());
    known.speed = speed.or_else(|| known.speed.take());
}

/// The thread of an agent, as lines of its transcript are added to it.
pub(crate) struct Target<'a> {
    pub thread: &'a ThreadId,
    pub root: &'a NodeId,
    /// The ordinal of the thread's last item.
    pub ordinal: &'a mut u64,
    /// The calls that still wait for a result.
    pub calls: &'a mut IndexMap<String, ToolCall>,
    /// When the user asked to stop the agent.
    pub stopped_at: Option<Timestamp>,
}

impl Target<'_> {
    fn next(&mut self) -> u64 {
        *self.ordinal += 1;
        *self.ordinal
    }
}

/// The model that last answered in the conversation of a subagent's
/// transcript, as Claude's SDK reads it: from the last message back along
/// each line's parent (`getSubagentMessages`, `subagentModel`). The outer
/// `None` is a file without any message.
fn last_model(contents: &str) -> Option<Option<String>> {
    let lines: Vec<Value> = contents
        .split('\n')
        .filter_map(|line| serde_json::from_str(line).ok())
        .filter(|entry| {
            matches!(
                str_of(entry, "type"),
                Some("user" | "assistant" | "attachment")
            ) && str_of(entry, "uuid").is_some()
        })
        .collect();
    let named: HashMap<&str, &Value> = lines
        .iter()
        .filter_map(|line| Some((str_of(line, "uuid")?, line)))
        .collect();
    let mut at = lines
        .iter()
        .rfind(|line| matches!(str_of(line, "type"), Some("user" | "assistant")));
    at?;
    let mut seen = HashSet::new();
    while let Some(line) = at {
        if !str_of(line, "uuid").is_some_and(|uuid| seen.insert(uuid)) {
            break;
        }
        let model = line.get("message").and_then(|it| trimmed(it.get("model")));
        if str_of(line, "type") == Some("assistant") && model.is_some() {
            return Some(model);
        }
        at = str_of(line, "parentUuid").and_then(|parent| named.get(parent).copied());
    }
    Some(None)
}

impl ClaudeEvents {
    /// The folder and the whole text of a subagent's transcript.
    fn whole_transcript(&self, turn: &TurnState, task: &str) -> Option<(Place, String)> {
        let mut place = Place::new(turn);
        let cwd = place.cwd.clone();
        let lookup = &self.config.lookup;
        let folder = lookup.subagent_transcripts(cwd.as_deref(), &place.native_thread_id, task)?;
        let mut contents = String::new();
        loop {
            let read = lookup.agent_transcript(cwd.as_deref(), &folder, task, place.cursor)?;
            let advanced = read.cursor.offset != place.cursor.offset;
            place.cursor = read.cursor;
            contents.push_str(&read.contents);
            if !read.truncated || !advanced {
                break;
            }
        }
        place.folder = Some(folder);
        Some((place, contents))
    }

    /// The model a subagent's transcript names.
    pub(crate) fn transcript_model(&self, turn: &TurnState, task: &str) -> Option<String> {
        let (_, contents) = self.whole_transcript(turn, task)?;
        last_model(&contents)?.filter(|model| model != "<synthetic>")
    }

    /// The call a subagent's files say started it
    /// (`subagentLaunchToolUseId`).
    pub(crate) fn launch_call(&self, turn: &TurnState, task: &str) -> Option<String> {
        let (place, contents) = self.whole_transcript(turn, task)?;
        last_model(&contents)?;
        let cwd = place.cwd.as_deref();
        self.config
            .lookup
            .agent_launch_call(cwd, place.folder.as_deref()?, task)
    }

    fn locate(&self, place: &mut Place, task: &str) -> bool {
        if place.folder.is_none()
            && let Some(cwd) = &place.cwd
        {
            let found =
                self.config
                    .lookup
                    .subagent_transcripts(Some(cwd), &place.native_thread_id, task);
            place.folder = found;
        }
        place.folder.is_some()
    }

    /// `readSubagentTranscriptMetadata`: reads on to the first reply or to the
    /// end of what is written. `false` if the file cannot be read.
    fn read_metadata(&mut self, place: &mut Place, task: &str, known: &mut Metadata) -> bool {
        let Some(folder) = place.folder.clone() else {
            return false;
        };
        let lookup = std::sync::Arc::clone(&self.config.lookup);
        while known.message.is_none() {
            let cwd = place.cwd.as_deref();
            let Some(read) = lookup.agent_transcript(cwd, &folder, task, place.cursor) else {
                return false;
            };
            let advanced = read.cursor.offset != place.cursor.offset;
            place.cursor = read.cursor;
            for line in lines(&read.contents) {
                metadata(known, &line);
            }
            if !read.truncated || !advanced {
                break;
            }
        }
        true
    }

    /// The effort a subagent's transcript says it ran with.
    pub(crate) fn transcript_effort(&mut self, turn: &TurnState, task: &str) -> Option<String> {
        let mut place = Place::new(turn);
        let mut known = Metadata::default();
        (self.locate(&mut place, task) && self.read_metadata(&mut place, task, &mut known))
            .then_some(known.effort)
            .flatten()
    }

    /// `followSubagentTranscriptEffort`: Claude writes the effort with the
    /// first reply, so that a running subagent shows it before it ends.
    pub(crate) fn follow_effort(&mut self, turn: &mut TurnState, task: &str) {
        if !self.subagents.lacks_effort(task) || self.subagents.follows.efforts.contains_key(task) {
            return;
        }
        let follow = Effort {
            place: Place::new(turn),
            run: self.subagents.run_of(task).flatten(),
            metadata: Metadata::default(),
            attempts: 0,
            due: 0,
        };
        self.look_for_effort(turn, task, follow);
    }

    fn look_for_effort(&mut self, turn: &mut TurnState, task: &str, mut follow: Effort) {
        let running =
            self.subagents.is_running(task) && self.subagents.run_of(task).flatten() == follow.run;
        if !running {
            return;
        }
        follow.attempts += 1;
        let located = self.locate(&mut follow.place, task);
        if !located && follow.attempts >= LOCATE_ATTEMPTS {
            return;
        }
        if located && !self.read_metadata(&mut follow.place, task, &mut follow.metadata) {
            return;
        }
        if follow.metadata.message.is_none() {
            follow.due = self.now.epoch_millis() + POLL_MS;
            self.subagents
                .follows
                .efforts
                .insert(task.to_owned(), follow);
            return;
        }
        if let Some(effort) = follow.metadata.effort {
            let change = Change {
                effort: Some(effort),
                only_if_running_in: Some(follow.run),
                ..Change::new(task, Status::Running)
            };
            self.update_subagent(turn, change);
        }
    }

    /// `followForkedSkillTranscript`: a `context: fork` skill's report is only
    /// in its transcript, the stream never sends it.
    pub(crate) fn follow_fork(&mut self, turn: &TurnState, task: &str) {
        let follow = Fork {
            place: Place::new(turn),
            shown: HashSet::new(),
            turn_ended: false,
            due: self.now.epoch_millis() + POLL_MS,
        };
        self.subagents.follows.forks.insert(task.to_owned(), follow);
    }

    /// Shows what a forked skill's transcript gained.
    pub(crate) fn read_fork(&mut self, task: &str) {
        if !self.subagents.is_running(task) {
            return;
        }
        let Some(mut fork) = self.subagents.follows.forks.shift_remove(task) else {
            return;
        };
        if self.locate(&mut fork.place, task)
            && let Some(folder) = fork.place.folder.clone()
        {
            let Fork {
                place,
                shown,
                turn_ended,
                ..
            } = &mut fork;
            self.read_transcript(&folder, task, &mut place.cursor, |events, line| {
                let Some(line) = line else { return };
                let Some(uuid) = str_of(&line, "uuid").map(js::trim) else {
                    return;
                };
                if !shown.contains(uuid) {
                    events.fork_line(task, &line);
                    shown.insert(uuid.to_owned());
                    *turn_ended = ends_turn(&line);
                }
            });
        }
        fork.due = self.now.epoch_millis() + POLL_MS;
        self.subagents.follows.forks.insert(task.to_owned(), fork);
    }

    fn fork_line(&mut self, task: &str, line: &Value) {
        let Some((thread, root, mut ordinal)) = self.subagents.thread_end(task) else {
            return;
        };
        let mut calls = std::mem::take(&mut self.subagent_calls);
        let mut target = Target {
            thread: &thread,
            root: &root,
            ordinal: &mut ordinal,
            calls: &mut calls,
            stopped_at: None,
        };
        let replied = self.project_line(&mut target, line);
        self.subagent_calls = calls;
        self.subagents.set_thread_end(task, ordinal);
        if replied {
            let message = line.get("message");
            let id = message.and_then(|it| str_of(it, "id")).map(str::to_owned);
            let text = content(line).map(frames::text_of).unwrap_or_default();
            self.subagents.replied(task, id, &text);
        }
    }

    /// The follows that are due; `active` is the turn that runs.
    pub(crate) fn run_follow_timers(&mut self, active: &mut Option<Box<TurnState>>) {
        let now = self.now.epoch_millis();
        let forks = self.subagents.follows.forks.iter();
        let due: Vec<_> = forks
            .filter(|(_, fork)| fork.due <= now)
            .map(|(task, _)| task.clone())
            .collect();
        for task in due {
            self.read_fork(&task);
            if !self.subagents.is_running(&task) {
                self.subagents.follows.forks.shift_remove(&task);
            }
        }
        let efforts = self.subagents.follows.efforts.iter();
        let due: Vec<_> = efforts
            .filter(|(_, effort)| effort.due <= now)
            .map(|(task, _)| task.clone())
            .collect();
        for task in due {
            let Some(follow) = self.subagents.follows.efforts.shift_remove(&task) else {
                continue;
            };
            let native = &follow.place.native_thread_id;
            if let Some(turn) = active
                .as_mut()
                .filter(|turn| turn.native_thread_id == *native)
            {
                self.look_for_effort(turn, &task, follow);
            } else if let Some(mut turn) = self.take_ended(native) {
                self.look_for_effort(&mut turn, &task, follow);
                self.keep_ended(turn);
            }
        }
    }

    /// Reads what the file holds after `cursor`. `each` gets every line, and
    /// `None` where a replaced or shortened file is read again from the start.
    /// `None` if nothing could be read, else whether the end was reached.
    pub(crate) fn read_transcript(
        &mut self,
        folder: &str,
        agent: &str,
        cursor: &mut TranscriptCursor,
        mut each: impl FnMut(&mut Self, Option<Value>),
    ) -> Option<bool> {
        let lookup = std::sync::Arc::clone(&self.config.lookup);
        let cwd = self.config.session.cwd.to_string();
        let mut read_any = false;
        // Reads are capped, and a settled reply can lie beyond the cap.
        while let Some(read) = lookup.agent_transcript(Some(&cwd), folder, agent, *cursor) {
            read_any = true;
            if read.start < cursor.offset {
                each(self, None);
            }
            // A line longer than the cap cannot be passed; stop, do not spin.
            let advanced = read.cursor.offset != cursor.offset;
            *cursor = read.cursor;
            for line in lines(&read.contents) {
                each(self, Some(line));
            }
            if !read.truncated || !advanced {
                return Some(true);
            }
        }
        read_any.then_some(false)
    }

    /// `projectSubagentTranscriptLine`. Whether the line showed a reply.
    pub(crate) fn project_line(&mut self, target: &mut Target<'_>, line: &Value) -> bool {
        if !is_conversation(line) {
            return false;
        }
        let written = str_of(line, "timestamp").and_then(talia_prims::DateTimeUtc::parse);
        // What the line says happened when it was written.
        let now = self.now;
        self.now = written.map_or(now, Into::into);
        let message = Message::new(line.clone());
        for (id, name, input) in tool_uses(&message) {
            if !target.calls.contains_key(id) {
                let meta = tool_use_meta(&message.raw, id);
                let presentation = Some(mcp_presentation(Some(&name), meta));
                self.start_in(target, id, &name, input.clone(), presentation);
            }
        }
        for result in tool_results(&message) {
            let id = result.tool_use_id;
            let call = match target.calls.get(id) {
                Some(call) => call.clone(),
                None => {
                    let empty = serde_json::json!({});
                    self.start_in(target, id, result.tool_name(), empty, None)
                }
            };
            let kind = non_execution_kind(&message.raw, id);
            // A denial written before Stop, a declined approval, is not Stop's.
            let stopped = target.stopped_at.is_some_and(|at| self.now >= at)
                && message.raw.get("toolDenialKind").is_some();
            let status = match kind.as_deref() {
                Some("cancelled") => Status::Cancelled,
                Some("interrupted") => Status::Interrupted,
                _ if !result.is_error() => Status::Completed,
                _ if stopped => Status::Interrupted,
                _ => Status::Failed,
            };
            let mut output = result.output.clone();
            if call.name.starts_with("mcp__") {
                output = output.without_forged_app();
            }
            self.emit_tool_call(None, &call, &output, status, kind);
            target.calls.shift_remove(id);
        }
        let replied = str_of(line, "type") == Some("assistant") && self.say_line(target, &message);
        self.now = now;
        replied
    }

    fn start_in(
        &mut self,
        target: &mut Target<'_>,
        id: &str,
        name: &str,
        input: Value,
        presentation: Option<crate::present::Presentation>,
    ) -> ToolCall {
        let call = ToolCall {
            id: id.to_owned(),
            name: name.to_owned(),
            input,
            thread_id: target.thread.clone(),
            root_node: target.root.clone(),
            root: false,
            ordinal: target.next(),
            started_at: self.now,
            presentation,
            streamed: false,
            backgrounded: false,
        };
        target.calls.insert(call.id.clone(), call.clone());
        self.emit_tool_call(None, &call, &Output::None, Status::Running, None);
        call
    }

    /// The thinking and the text of a reply.
    fn say_line(&mut self, target: &mut Target<'_>, message: &Message) -> bool {
        let uuid = message.uuid().unwrap_or("").to_owned();
        let ordinals: Vec<(String, String)> = frames::blocks(message)
            .iter()
            .filter(|block| str_of(block, "type") == Some("thinking"))
            .filter_map(|block| str_of(block, "thinking"))
            .filter(|text| !js::trim(text).is_empty())
            .enumerate()
            .map(|(index, text)| (format!("{uuid}:thinking:{index}"), text.to_owned()))
            .collect();
        for (native_item, text) in ordinals {
            let ordinal = target.next();
            self.think(target.thread, target.root, &native_item, ordinal, text);
        }
        let text = frames::text_of(frames::content(message));
        if text.is_empty() {
            return false;
        }
        let said = Said {
            native_item: &uuid,
            prompt: false,
            sender: None,
            workflow_script: None,
            text: &text,
            ordinal: target.next(),
        };
        self.say(target.thread, target.root, said);
        true
    }

    /// The calls that never got a result.
    pub(crate) fn end_calls_of(&mut self, calls: &mut IndexMap<String, ToolCall>) {
        for (_, call) in std::mem::take(calls) {
            self.emit_tool_call(None, &call, &Output::None, Status::Interrupted, None);
        }
    }
}
