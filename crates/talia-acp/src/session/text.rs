//! The streams of text of a turn: what the agent says, what it thinks, and
//! what it says the user said.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::json;
use talia_model::*;
use talia_prims::js::{trim, utf16_len};

use super::emit::Emit;
use super::turn::Turn;
use crate::js::regex;

/// Later text of a segment is held back this long.
const FLUSH: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    User,
    Reasoning,
    Assistant,
}

/// The order in which streams are closed.
const KINDS: [Kind; 3] = [Kind::User, Kind::Reasoning, Kind::Assistant];

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Reasoning => "reasoning",
            Self::Assistant => "assistant",
        }
    }
}

/// `ActiveTextSegment`
#[derive(Debug, Clone)]
pub(crate) struct Segment {
    pub native: String,
    started: Timestamp,
    source: Option<String>,
    pub text: String,
    emitted: bool,
    /// When the text held back is due.
    due: Option<Timestamp>,
    final_answer: bool,
}

#[derive(Debug, Default)]
struct Stream {
    current: Option<Segment>,
    next: usize,
    closed: HashMap<String, Segment>,
}

#[derive(Debug, Default)]
pub(crate) struct Texts {
    streams: [Stream; 3],
    /// Replies since the last tool call.
    closing: Vec<Segment>,
}

regex!(
    INTERIM,
    r"(?i)^(?:now )?(?:let me|i(?:['’]ll| will| am|['’]m) (?:now |going to )?(?:check|read|look|inspect|run|search|edit|update|fix|test|verify|start|open|create|write|build|investigate|fetch|pull|push|commit|wait|watch|review|compare|trace|find|grep|scan|query|continue|proceed|try|clean|kill|stop)|i(?:['’]m| am) (?:now |still |currently )?(?:checking|reading|looking|inspecting|running|searching|editing|updating|fixing|testing|verifying|starting|opening|creating|writing|building|investigating|fetching|pulling|pushing|committing|waiting|watching|reviewing|comparing|tracing|finding|grepping|scanning|querying|continuing|proceeding|trying|cleaning|killing|stopping))(?-u:\b)"
);
regex!(
    ANSWER,
    r"(?i)^(?:now )?let me\s+(?:just |briefly )?(?:take a (?:moment|second) to )?(?:know|be (?:clear|honest|direct|upfront|explicit)|summari[sz]e|explain|clarify|recap|answer|restate|reiterate)(?-u:\b)"
);

/// `looksLikeInterimNarration`
fn is_interim(text: &str) -> bool {
    INTERIM.is_match(text) && !ANSWER.is_match(text)
}

regex!(FENCE_OPEN, r"^ {0,3}(`{3,}|~{3,})(.*)$");
regex!(FENCE_CLOSE, r"^ {0,3}(`{3,}|~{3,})[ \t]*$");

/// Whether text ends inside a code fence or a code span
/// (`acpUnnamedTextEndsInsideCode`).
fn ends_inside_code(text: &str) -> bool {
    let mut fence: Option<(u8, usize)> = None;
    let mut ticks = 0;
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some((mark, length)) = fence {
            if let Some(found) = FENCE_CLOSE.captures(line)
                && found[1].as_bytes()[0] == mark
                && found[1].len() >= length
            {
                fence = None;
                ticks = 0;
            }
            continue;
        }
        if let Some(found) = FENCE_OPEN.captures(line) {
            let mark = found[1].as_bytes()[0];
            if mark == b'~' || !found[2].contains('`') {
                fence = Some((mark, found[1].len()));
                ticks = 0;
                continue;
            }
        }
        if trim(line).is_empty() {
            ticks = 0;
            continue;
        }
        let bytes = line.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            if ticks == 0 && bytes[at] == b'\\' {
                at += 2;
            } else if bytes[at] == b'`' {
                let run = bytes[at..].iter().take_while(|byte| **byte == b'`').count();
                if ticks == 0 {
                    ticks = run;
                } else if ticks == run {
                    ticks = 0;
                }
                at += run;
            } else {
                at += 1;
            }
        }
    }
    fence.is_some() || ticks > 0
}

impl Turn {
    fn write_segment(
        &mut self,
        emit: &mut Emit<'_>,
        kind: Kind,
        segment: &mut Segment,
        completed: bool,
    ) {
        // The node carries no text, so it changes only at the start and the end.
        let emits_node = completed || !segment.emitted;
        segment.emitted = true;
        segment.due = None;
        let ordinal = self.ordinal(&segment.native);
        let node = emit.names.node(&segment.native);
        let native = emit.names.native(&segment.native, "weak");
        let status = if completed { "completed" } else { "running" };
        let completed_at = completed.then_some(emit.now);
        if kind != Kind::User && emits_node {
            let node_kind = if kind == Kind::Assistant {
                "assistant_message"
            } else {
                "reasoning"
            };
            emit.node(json!({
                "id": node,
                "threadId": self.input.thread_id,
                "runId": self.input.run_id,
                "parentNodeId": self.input.root_node_id,
                "rootNodeId": self.input.root_node_id,
                "kind": node_kind,
                "status": status,
                "countsForRun": false,
                "providerThreadId": self.input.provider_thread.id,
                "providerTurnId": self.id,
                "nativeItemRef": native,
                "runtimeRequestId": null,
                "checkpointScopeId": null,
                "startedAt": segment.started,
                "completedAt": completed_at,
            }));
        }
        let mut item = json!({
            "id": emit.names.item(&segment.native),
            "threadId": self.input.thread_id,
            "runId": self.input.run_id,
            "nodeId": if kind == Kind::User { &self.input.root_node_id } else { &node },
            "providerThreadId": self.input.provider_thread.id,
            "providerTurnId": self.id,
            "nativeItemRef": native,
            "parentItemId": null,
            "ordinal": ordinal,
            "status": status,
            "title": null,
            "startedAt": segment.started,
            "completedAt": completed_at,
            "updatedAt": emit.now,
            "text": segment.text,
        });
        if kind == Kind::Reasoning {
            item["type"] = json!("reasoning");
            item["streaming"] = json!(!completed);
            emit.item(item);
            return;
        }
        let user = kind == Kind::User;
        let message = emit.names.message(&segment.native);
        let written = emit.message(json!({
            "createdBy": if user { "user" } else { "agent" },
            "creationSource": "provider",
            "id": message,
            "threadId": self.input.thread_id,
            "runId": self.input.run_id,
            "nodeId": item["nodeId"],
            "role": kind.name(),
            "text": segment.text,
            "attachments": [],
            "streaming": !completed,
            "createdAt": segment.started,
            "updatedAt": emit.now,
        }));
        item["messageId"] = json!(message);
        if user {
            item["createdBy"] = json!("user");
            item["creationSource"] = json!("provider");
            item["type"] = json!("user_message");
            item["inputIntent"] = json!("turn_start");
            item["attachments"] = json!([]);
        } else {
            item["type"] = json!("assistant_message");
            item["streaming"] = json!(!completed);
            if segment.final_answer {
                item["phase"] = json!("final_answer");
            }
        }
        emit.item(item);
        if completed {
            self.messages.extend(written);
        }
    }

    fn close_text(&mut self, emit: &mut Emit<'_>, kind: Kind) {
        let Some(mut segment) = self.texts.streams[kind as usize].current.take() else {
            return;
        };
        self.write_segment(emit, kind, &mut segment, true);
        if let Some(source) = &segment.source {
            let closed = &mut self.texts.streams[kind as usize].closed;
            closed.insert(source.clone(), segment.clone());
        }
        if kind == Kind::Assistant {
            self.texts
                .closing
                .retain(|closed| closed.native != segment.native);
            self.texts.closing.push(segment);
        }
    }

    pub fn close_texts(&mut self, emit: &mut Emit<'_>) {
        for kind in KINDS {
            self.close_text(emit, kind);
        }
    }

    fn open_segment(&mut self, now: Timestamp, kind: Kind, source: Option<&str>) -> Segment {
        let stream = &mut self.texts.streams[kind as usize];
        if let Some(closed) = source.and_then(|source| stream.closed.get(source)) {
            return Segment {
                emitted: false,
                due: None,
                ..closed.clone()
            };
        }
        let name = kind.name();
        let native = match source {
            Some(source) => format!("{}:{name}:message:{source}", self.native),
            None => format!("{}:{name}:{}", self.native, stream.next),
        };
        stream.next += 1;
        Segment {
            native,
            started: now,
            source: source.map(str::to_owned),
            text: String::new(),
            emitted: false,
            due: None,
            final_answer: false,
        }
    }

    /// Adds text to a stream. The first text of a segment goes out at once,
    /// the rest at most every [`FLUSH`].
    pub fn append_text(
        &mut self,
        emit: &mut Emit<'_>,
        kind: Kind,
        text: &str,
        message_id: Option<&str>,
    ) {
        if text.is_empty() {
            return;
        }
        for other in KINDS {
            if other != kind {
                self.close_text(emit, other);
            }
        }
        let current = self.texts.streams[kind as usize].current.as_ref();
        let known = current.and_then(|segment| segment.source.as_deref());
        if known.is_some() && message_id.is_some() && known != message_id {
            self.close_text(emit, kind);
        }
        let mut segment = match self.texts.streams[kind as usize].current.take() {
            Some(segment) => segment,
            None => self.open_segment(emit.now, kind, message_id),
        };
        if segment.source.is_none() {
            // The first piece can lack the id; what was shown keeps its own.
            segment.source = message_id.map(str::to_owned);
        }
        segment.text.push_str(text);
        self.publish(emit, kind, segment);
    }

    /// Puts a whole message in the place of what its id has said (`replaceText`).
    pub fn replace_text(&mut self, emit: &mut Emit<'_>, kind: Kind, text: &str, message_id: &str) {
        for other in KINDS {
            if other != kind {
                self.close_text(emit, other);
            }
        }
        let current = self.texts.streams[kind as usize].current.as_ref();
        if current.and_then(|segment| segment.source.as_deref()) != Some(message_id) {
            self.close_text(emit, kind);
        }
        let mut segment = match self.texts.streams[kind as usize].current.take() {
            Some(segment) => segment,
            None => self.open_segment(emit.now, kind, Some(message_id)),
        };
        text.clone_into(&mut segment.text);
        self.publish(emit, kind, segment);
    }

    fn publish(&mut self, emit: &mut Emit<'_>, kind: Kind, mut segment: Segment) {
        if !segment.emitted {
            self.write_segment(emit, kind, &mut segment, false);
        } else if segment.due.is_none() {
            segment.due = Some(later(emit.now, FLUSH));
        }
        self.texts.streams[kind as usize].current = Some(segment);
    }

    /// Sends text that has been held back long enough.
    pub fn flush_texts(&mut self, emit: &mut Emit<'_>) {
        self.flush_subagent_words(emit);
        for kind in KINDS {
            let current = &mut self.texts.streams[kind as usize].current;
            let due = |segment: &mut Segment| segment.due.is_some_and(|due| due <= emit.now);
            if let Some(mut segment) = current.take_if(due) {
                self.write_segment(emit, kind, &mut segment, false);
                self.texts.streams[kind as usize].current = Some(segment);
            }
        }
    }

    pub fn text_due(&self) -> Option<Timestamp> {
        let segments = self
            .texts
            .streams
            .iter()
            .filter_map(|stream| stream.current.as_ref());
        let own = segments.filter_map(|segment| segment.due).min();
        [own, self.subagent_words_due()].into_iter().flatten().min()
    }

    fn mark_final(&mut self, emit: &mut Emit<'_>, native: &str) {
        let at = self
            .texts
            .closing
            .iter()
            .position(|segment| segment.native == native);
        let Some(at) = at.filter(|at| !self.texts.closing[*at].final_answer) else {
            return;
        };
        let mut segment = self.texts.closing[at].clone();
        segment.final_answer = true;
        self.write_segment(emit, Kind::Assistant, &mut segment, true);
        self.texts.closing[at] = segment;
    }

    /// A reply the agent goes on after without a tool call is an answer too,
    /// unless it only says what comes next (`markClosingAssistantSegments`).
    pub fn mark_closing_replies(&mut self, emit: &mut Emit<'_>) {
        let closing = &self.texts.closing;
        let Some((last, earlier)) = closing.split_last() else {
            return;
        };
        let last = utf16_len(trim(&last.text));
        let answers: Vec<String> = earlier
            .iter()
            .filter(|segment| {
                let text = trim(&segment.text);
                let length = utf16_len(text);
                let interim = length < 180 && last > length * 2 && is_interim(text);
                length > 0 && !interim
            })
            .map(|segment| segment.native.clone())
            .collect();
        for native in answers {
            self.mark_final(emit, &native);
        }
    }

    /// A new tool call ends what was being said, unless that would cut a code
    /// block in two (`closeTextStreamsForNewTool`).
    pub fn close_texts_for_tool(&mut self, emit: &mut Emit<'_>) {
        for kind in [Kind::Assistant, Kind::Reasoning] {
            let current = self.texts.streams[kind as usize].current.as_ref();
            let closes = current.is_some_and(|segment| {
                segment.source.is_some() || !ends_inside_code(&segment.text)
            });
            if closes {
                self.close_text(emit, kind);
            }
        }
        self.close_text(emit, Kind::User);
        self.texts.closing.clear();
    }

    /// The reply the agent gives or gave last (`lastAssistantReply`), if it says
    /// anything.
    pub fn last_reply(&self) -> Option<String> {
        let current = self.texts.streams[Kind::Assistant as usize]
            .current
            .as_ref();
        let segment = current.or(self.texts.closing.last())?;
        (!trim(&segment.text).is_empty()).then(|| segment.native.clone())
    }

    pub fn last_reply_is_final(&self) -> bool {
        let current = self.texts.streams[Kind::Assistant as usize]
            .current
            .as_ref();
        current
            .or(self.texts.closing.last())
            .is_some_and(|segment| segment.final_answer)
    }

    /// Ends the reply before a steer; it is an answer of its own
    /// (`finalizePreSteerReply`).
    pub fn finish_reply(&mut self, emit: &mut Emit<'_>, native: &str) {
        if let Some(current) = &mut self.texts.streams[Kind::Assistant as usize].current
            && current.native == native
        {
            current.final_answer = true;
        }
        self.close_texts(emit);
        self.mark_final(emit, native);
    }
}

pub(crate) fn later(now: Timestamp, by: Duration) -> Timestamp {
    let by = i64::try_from(by.as_millis()).unwrap_or(i64::MAX);
    Timestamp::from_epoch_millis(now.epoch_millis().saturating_add(by)).unwrap_or(now)
}
