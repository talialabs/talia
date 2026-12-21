//! Which snapshots of a growing answer are stored (`assistantStreaming.ts`).
//!
//! An agent sends the whole text again with every few words. In `turn` mode
//! only the finished text is stored. In `paragraph` mode a snapshot is stored
//! up to the last finished block of Markdown, at most every 400 ms; what is held
//! back is stored whole once the text has not grown for 800 ms.

use talia_contracts::{
    OrchestrationV2ExecutionNodeKind as NodeKind, OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ConversationMessageRole as Role, ResponseStreamingMode,
};
use talia_model::TurnItem;
use talia_provider::AdapterEvent;

const THROTTLE_MS: i64 = 400;
const IDLE_FLUSH_MS: i64 = 800;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Fence {
    marker: u8,
    length: usize,
    indent: usize,
    /// A fence opened on a list item's line ends with the item, at a line
    /// indented less than this.
    min_indent: usize,
}

/// How far a text has been read. All positions are bytes.
#[derive(Clone, Debug, Default)]
struct Scan {
    text: String,
    /// Start of the unfinished line; the lines before it have been read.
    line_start: usize,
    open_fence: Option<Fence>,
    boundary: Option<usize>,
    title_awaits_content: bool,
}

fn is_blank(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

/// Skips spaces and tabs from `at`, counting columns with tab stops of 4.
fn skip_indent(line: &[u8], mut at: usize, mut column: usize) -> (usize, usize) {
    while let Some(byte) = line.get(at) {
        match byte {
            b' ' => column += 1,
            b'\t' => column += 4 - column % 4,
            _ => break,
        }
        at += 1;
    }
    (at, column)
}

/// The length of a list marker (`-`, `*`, `+`, `1.`, `23)`) at the start.
fn list_marker(line: &[u8]) -> Option<usize> {
    if matches!(line.first()?, b'-' | b'*' | b'+') {
        return Some(1);
    }
    let digits = line.iter().take_while(|b| b.is_ascii_digit()).count();
    (matches!(digits, 1..=9) && matches!(line.get(digits), Some(b'.' | b')'))).then_some(digits + 1)
}

/// The marker followed by a space, after any indent.
fn list_item_start(line: &[u8]) -> Option<usize> {
    let (at, _) = skip_indent(line, 0, 0);
    let end = at + list_marker(&line[at..])?;
    line.get(end).copied().filter(|b| is_blank(*b))?;
    Some(end + 1)
}

/// Three or more backticks or tildes at the start: the character and how many.
/// "```npm test``` runs" is inline code: an info string has no backtick.
fn fence_marker(line: &[u8]) -> Option<(u8, usize)> {
    let marker = *line.first().filter(|b| matches!(b, b'`' | b'~'))?;
    let length = line.iter().take_while(|b| **b == marker).count();
    (length >= 3 && (marker == b'~' || !line[length..].contains(&b'`'))).then_some((marker, length))
}

/// A fence opened after list markers (`- ~~~`, "1. - ```").
fn list_item_fence(line: &[u8]) -> Option<Fence> {
    let (mut at, mut column) = skip_indent(line, 0, 0);
    let mut matched = false;
    while let Some(length) = list_marker(&line[at..]) {
        let after = column + length;
        (at, column) = skip_indent(line, at + length, after);
        if column == after || column - after > 4 {
            return None;
        }
        matched = true;
    }
    if !matched {
        return None;
    }
    let (marker, length) = fence_marker(&line[at..])?;
    Some(Fence {
        marker,
        length,
        indent: column,
        min_indent: column,
    })
}

fn is_heading(line: &[u8]) -> bool {
    let marks = line.iter().take_while(|b| **b == b'#').count();
    matches!(marks, 1..=6) && line.get(marks).is_none_or(|b| is_blank(*b))
}

/// A heading, or a line that is all bold.
fn is_section_title(line: &[u8]) -> bool {
    let spaces = line.iter().take_while(|b| **b == b' ').count();
    if spaces > 3 {
        return false;
    }
    let line = &line[spaces..];
    if is_heading(line) {
        return true;
    }
    let line = line.strip_suffix(b":").unwrap_or(line);
    let Some(inner) = line.strip_prefix(b"**").and_then(|l| l.strip_suffix(b"**")) else {
        return false;
    };
    // `(?:[^*]|\*(?!\*))+` before the closing `**`: no two stars in a row, and
    // the last character is no star either.
    !inner.is_empty() && !inner.ends_with(b"*") && !inner.windows(2).any(|pair| pair == b"**")
}

fn next_newline(text: &[u8], from: usize) -> Option<usize> {
    text[from..]
        .iter()
        .position(|b| matches!(b, b'\n' | b'\r'))
        .map(|at| at + from)
}

impl Scan {
    /// Reads the finished lines of `text`, going on where the last scan ended
    /// if the text only grew.
    fn advance(&self, text: &str) -> Self {
        if text == self.text {
            return self.clone();
        }
        let resumed = text.starts_with(&self.text);
        let mut scan = if resumed {
            self.clone()
        } else {
            Self::default()
        };
        let mut search_from = scan.text.len();
        text.clone_into(&mut scan.text);
        let bytes = text.as_bytes();
        // The two halves of a line end came in different snapshots.
        if search_from > 0
            && bytes[search_from - 1] == b'\r'
            && bytes.get(search_from) == Some(&b'\n')
        {
            search_from += 1;
            if scan.boundary == Some(scan.line_start) {
                scan.boundary = Some(search_from);
            }
            scan.line_start = search_from;
        }
        while let Some(mut newline) = next_newline(bytes, search_from) {
            let mut end = newline;
            while end > scan.line_start && matches!(bytes[end - 1], b' ' | b'\t' | b'\r') {
                end -= 1;
            }
            if bytes[newline] == b'\r' && bytes.get(newline + 1) == Some(&b'\n') {
                newline += 1;
            }
            scan.read_line(&bytes[scan.line_start..end], newline + 1);
            scan.line_start = newline + 1;
            search_from = scan.line_start;
        }
        scan
    }

    fn read_line(&mut self, line: &[u8], next: usize) {
        let first = self.line_start == 0;
        let (at, indent) = skip_indent(line, 0, 0);
        if self
            .open_fence
            .as_ref()
            .is_some_and(|fence| !line.is_empty() && indent < fence.min_indent)
        {
            self.open_fence = None;
        }
        if self.open_fence.is_none()
            && !first
            && !self.title_awaits_content
            && list_item_start(line).is_some()
        {
            self.boundary = Some(self.line_start);
        }
        if let Some((marker, length)) = fence_marker(&line[at..]) {
            match &self.open_fence {
                None => {
                    self.open_fence = Some(Fence {
                        marker,
                        length,
                        indent,
                        min_indent: 0,
                    });
                    self.title_awaits_content = false;
                }
                Some(open) => {
                    if marker == open.marker
                        && length >= open.length
                        && indent <= open.indent + 3
                        && line.len() == at + length
                    {
                        self.open_fence = None;
                        self.boundary = Some(next);
                    }
                }
            }
        } else if self.open_fence.is_some() {
        } else if let Some(fence) = list_item_fence(line) {
            self.open_fence = Some(fence);
            self.title_awaits_content = false;
        } else if at == line.len() && !first {
            if !self.title_awaits_content {
                self.boundary = Some(next);
            }
        } else {
            if !first && !self.title_awaits_content && is_heading(line) {
                self.boundary = Some(self.line_start);
            }
            self.title_awaits_content = is_section_title(line);
        }
    }

    /// The part that can be shown. The unfinished line may still change, so a
    /// list item that starts on it is looked at each time.
    fn ready(&self) -> usize {
        if self.open_fence.is_none() && self.line_start > 0 && !self.title_awaits_content {
            let line = &self.text.as_bytes()[self.line_start..];
            let started = list_item_start(line).is_some_and(|content| {
                line[content..]
                    .iter()
                    .any(|b| !is_blank(*b) && *b != b'\r')
            });
            if started {
                return self.line_start;
            }
        }
        self.boundary.unwrap_or(0)
    }
}

struct Track {
    key: String,
    /// What has been delivered.
    text: String,
    at: Option<i64>,
    /// The latest snapshot, if some of its text has not been delivered.
    held: Option<AdapterEvent>,
    due_at: i64,
    scan: Scan,
}

pub(crate) enum Filtered {
    /// Store the event as it came.
    Whole,
    /// Store this instead: the same with less text.
    Part(AdapterEvent),
    Held,
}

pub(crate) struct Streaming {
    mode: ResponseStreamingMode,
    /// In the order the texts began.
    tracks: Vec<Track>,
}

struct Streamed<'a> {
    key: String,
    text: &'a str,
    streaming: bool,
    reasoning: bool,
}

fn streamed(event: &AdapterEvent) -> Option<Streamed<'_>> {
    Some(match event {
        AdapterEvent::MessageUpdated(message) if message.role == Role::Assistant => Streamed {
            key: format!("message:{}", message.id),
            text: &message.text,
            streaming: message.streaming,
            reasoning: false,
        },
        AdapterEvent::TurnItemUpdated { item, .. } => match &**item {
            TurnItem::AssistantMessage(item) => Streamed {
                key: format!("item:{}", item.id),
                text: &item.text,
                streaming: item.streaming,
                reasoning: false,
            },
            TurnItem::Reasoning(item) => Streamed {
                key: format!("item:{}", item.id),
                text: &item.text,
                streaming: item.streaming,
                reasoning: true,
            },
            _ => return None,
        },
        _ => return None,
    })
}

fn cut(event: &AdapterEvent, length: usize) -> AdapterEvent {
    let mut event = event.clone();
    match &mut event {
        AdapterEvent::MessageUpdated(message) => message.text.truncate(length),
        AdapterEvent::TurnItemUpdated { item, .. } => match &mut **item {
            TurnItem::AssistantMessage(item) => item.text.truncate(length),
            TurnItem::Reasoning(item) => item.text.truncate(length),
            _ => {}
        },
        _ => {}
    }
    event
}

impl Streaming {
    pub fn new(mode: ResponseStreamingMode) -> Self {
        Self {
            mode,
            tracks: Vec::new(),
        }
    }

    pub fn filter(&mut self, event: &AdapterEvent, now: i64) -> Filtered {
        if let AdapterEvent::NodeUpdated(node) = event
            && node.kind == NodeKind::AssistantMessage
            && node.status == NodeStatus::Running
        {
            return Filtered::Held;
        }
        let Some(message) = streamed(event) else {
            return Filtered::Whole;
        };
        if !message.streaming {
            self.tracks.retain(|track| track.key != message.key);
            return Filtered::Whole;
        }
        if self.mode == ResponseStreamingMode::Turn {
            return Filtered::Held;
        }
        let known = self.tracks.iter().position(|t| t.key == message.key);
        let index = known.unwrap_or_else(|| {
            self.tracks.push(Track {
                key: message.key,
                text: String::new(),
                at: None,
                held: None,
                due_at: 0,
                scan: Scan::default(),
            });
            self.tracks.len() - 1
        });
        let track = &mut self.tracks[index];
        if track.at.is_none_or(|at| now - at >= THROTTLE_MS) {
            track.scan = track.scan.advance(message.text);
            let ready = track.scan.ready();
            // An idle delivery may already show more; never take text back. A
            // rewritten text is no continuation and replaces it.
            if !track.text.starts_with(&message.text[..ready]) {
                track.text = message.text[..ready].to_owned();
                track.at = Some(now);
                track.held = (ready != message.text.len()).then(|| event.clone());
                track.due_at = now + IDLE_FLUSH_MS;
                return Filtered::Part(cut(event, ready));
            }
        }
        // Reasoning may never pause: its first deadline stays.
        if !(message.reasoning && track.held.is_some()) {
            track.due_at = now + IDLE_FLUSH_MS;
        }
        track.held = (message.text != track.text).then(|| event.clone());
        Filtered::Held
    }

    /// When held text is due, if any is held.
    pub fn next_flush_at(&self) -> Option<i64> {
        let held = self.tracks.iter().filter(|track| track.held.is_some());
        held.map(|track| track.due_at).min()
    }

    /// The held snapshots due by `now`. They count as delivered.
    pub fn take_flushes(&mut self, now: i64) -> Vec<AdapterEvent> {
        let due = self.tracks.iter_mut().filter(|track| track.due_at <= now);
        due.filter_map(|track| {
            let event = track.held.take()?;
            if let Some(message) = streamed(&event) {
                message.text.clone_into(&mut track.text);
            }
            track.at = Some(now);
            track.due_at = now;
            Some(event)
        })
        .collect()
    }
}
