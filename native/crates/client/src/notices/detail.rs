//! What a screen reader is told of the open thread's turn beyond its status
//! (`turnDetailAnnouncement.ts`): the agent's messages and, with "Everything", its steps; and when
//! each is written (`ThreadActivityAnnouncer`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::spoken::{self, Activity, Memory, Turn};
use crate::navigate;
use crate::thread::{Item, Kind, Status, ToolKind};
use crate::time::Millis;
use crate::{titles, work};

/// How much is read out (`screenReaderAnnouncements`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    Status,
    Messages,
    Everything,
}

impl Level {
    #[must_use]
    pub fn of(value: &str) -> Self {
        match value {
            "messages" => Self::Messages,
            "everything" => Self::Everything,
            _ => Self::Status,
        }
    }
}

/// An answer of the agent in the latest turn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub id: String,
    /// Markdown.
    pub text: String,
    /// The agent stopped writing it and went on working. A turn's closing reply never is.
    pub finished: bool,
    /// It arrived after the item last seen, unlike history loaded above it.
    pub fresh: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detail {
    /// The step the agent is on; none when its newest output is not a step.
    pub activity: Option<String>,
    /// The agent's messages in the latest turn, the oldest first.
    pub messages: Vec<Message>,
    /// The thread's newest item.
    pub tail: Option<String>,
}

/// The longest step and message that are read, in code points.
const ACTIVITY_MAX: usize = 120;
const MESSAGE_MAX: usize = 2_000;
/// The heading of every message of the agent.
const AUTHOR: &str = "talia";

/// Up to `max` code points of `text` without parting what is drawn as one sign (roughly: marks,
/// joiners and variation signs stay with what they follow); none when it fits.
fn cut(text: &str, max: usize) -> Option<&str> {
    if text.encode_utf16().count() <= max {
        return None;
    }
    let (mut end, _) = text.char_indices().nth(max)?;
    let joined = |letter: char| {
        matches!(letter,
            '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}')
    };
    while end > 0 {
        let next = text[end..].chars().next();
        let before = text[..end].chars().next_back();
        if next.is_some_and(joined) || before == Some('\u{200d}') {
            end -= before.map_or(end, char::len_utf8);
        } else {
            break;
        }
    }
    Some(&text[..end])
}

/// A step's row as it is read, on one line.
fn step_label(item: &Item, root: Option<&str>) -> Option<String> {
    let label = match &item.kind {
        // What it thinks is never read out.
        Kind::Reasoning { .. } => return Some("Thinking".to_owned()),
        Kind::Tool(tool) => {
            let over = matches!(item.status, Status::Failed | Status::Cancelled);
            if over || tool.declined || work::failed(item) {
                return None;
            }
            let (heading, subject) = titles::heading(tool, item.status);
            match tool.kind {
                ToolKind::Command if tool.description.is_empty() && !subject.is_empty() => {
                    let verb = if item.status == Status::Running {
                        "Running"
                    } else {
                        "Ran"
                    };
                    format!("{verb} {subject}")
                }
                ToolKind::Command => heading.into_owned(),
                _ => work::line(item, root),
            }
        }
        Kind::Agent(agent) => agent.title.clone(),
        _ => return None,
    };
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    if label.is_empty() {
        return None;
    }
    Some(match cut(&label, ACTIVITY_MAX) {
        Some(cut) => format!("{}…", cut.trim_end()),
        None => label,
    })
}

/// What there is to tell of the latest turn, from all its items, those that are hidden too.
/// `known_tail` is the newest item of the look before.
#[must_use]
pub fn turn_detail(items: &[Arc<Item>], root: Option<&str>, known_tail: Option<&str>) -> Detail {
    let mut messages = Vec::new();
    // The runs the agent kept working in after the item that is looked at.
    let mut continued: HashSet<Option<&str>> = HashSet::new();
    let mut activity: Option<Option<String>> = None;
    let mut fresh = true;
    let mut at = items.len();
    while at > 0 {
        let item = &items[at - 1];
        let run = item.run.as_deref();
        let starts = match &item.kind {
            Kind::Wake(_) => true,
            // A word in between is not the turn's beginning: its run was there before.
            Kind::User { .. } => run.is_none() || at < 2 || items[at - 2].run.as_deref() != run,
            _ => false,
        };
        if starts {
            break;
        }
        at -= 1;
        if known_tail == Some(item.id.as_str()) {
            fresh = false;
        }
        match &item.kind {
            Kind::Compaction { words, running, .. } => {
                if !matches!(activity, Some(Some(_))) {
                    activity = Some(running.then(|| words.clone()));
                }
            }
            Kind::Tool(_) | Kind::Reasoning { .. } | Kind::Agent(_) | Kind::Created { .. } => {
                continued.insert(run);
                if activity.is_none() {
                    activity = Some(step_label(item, root));
                }
            }
            // A request is spoken as the thread's status; once answered, the step it was for goes
            // on.
            Kind::Approval(_)
            | Kind::Question(_)
            | Kind::Secret(_)
            | Kind::McpSignIn(_)
            | Kind::Handoff(_)
            | Kind::Link(_) => {
                continued.insert(run);
            }
            Kind::Assistant { text, streaming } => {
                if activity.is_none() {
                    activity = Some(None);
                }
                messages.push(Message {
                    id: item.id.clone(),
                    text: text.clone(),
                    finished: !streaming
                        && !matches!(item.status, Status::Running | Status::Cancelled)
                        && continued.contains(&run),
                    fresh,
                });
                continued.insert(run);
            }
            Kind::Plan { .. } | Kind::Page(_) | Kind::HomeWidget | Kind::SentMessage(_) => {
                if activity.is_none() {
                    activity = Some(None);
                }
                continued.insert(run);
            }
            _ => {}
        }
    }
    // Nothing is known to be new when the item last seen is gone, or there was none.
    let tail_known = !fresh
        || known_tail.is_some_and(|tail| items[..at].iter().rev().any(|item| item.id == tail));
    if !tail_known {
        for message in &mut messages {
            message.fresh = false;
        }
    }
    messages.reverse();
    Detail {
        activity: activity.flatten(),
        messages,
        tail: items.last().map(|item| item.id.clone()),
    }
}

/// What is remembered of the turn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetailMemory {
    activity: Option<String>,
    /// Each message seen in the turn, and whether it was already finished then.
    messages: HashMap<String, bool>,
    tail: Option<String>,
}

/// What of a look is read out: the messages that are newly finished, and the step when it is
/// another one. The first look says nothing (`nextTurnDetailAnnouncement`).
#[must_use]
pub fn next_detail(
    previous: Option<&DetailMemory>,
    next: &Detail,
    level: Level,
    status: Activity,
) -> (DetailMemory, Vec<String>, Option<String>) {
    let memory = DetailMemory {
        // A step is spoken again after a pause for an approval or a question.
        activity: (status == Activity::Working)
            .then(|| next.activity.clone())
            .flatten(),
        messages: next
            .messages
            .iter()
            .map(|message| (message.id.clone(), message.finished))
            .collect(),
        tail: next.tail.clone(),
    };
    // A turn that already ended is history, however late its items arrive.
    let Some(previous) = previous.filter(|_| level != Level::Status && status != Activity::Idle)
    else {
        return (memory, Vec::new(), None);
    };
    let messages = next
        .messages
        .iter()
        .filter(|message| {
            message.finished
                && previous.messages.get(&message.id) != Some(&true)
                && (message.fresh || previous.messages.contains_key(&message.id))
        })
        .filter_map(|message| {
            let words = match cut(&message.text, MESSAGE_MAX) {
                None => navigate::plain_text(&message.text),
                Some(cut) => {
                    format!("{} More in the thread.", navigate::plain_text(cut))
                }
            };
            (!words.is_empty()).then(|| format!("{AUTHOR}: {words}"))
        })
        .collect();
    let activity = (level == Level::Everything && memory.activity != previous.activity)
        .then(|| memory.activity.clone())
        .flatten();
    (memory, messages, activity)
}

/// Long enough for a screen reader to finish a short label before the next one.
const GAP: Millis = 2_000;
/// A polite region queues what it cannot say yet, so steps written while a message is still being
/// read would all be heard late. They wait this long.
const PER_LETTER: Millis = 50;
const HOLD_MAX: Millis = 15_000;

fn hold_after(text: &str) -> Millis {
    let letters = Millis::try_from(text.encode_utf16().count()).unwrap_or(HOLD_MAX);
    letters.saturating_mul(PER_LETTER).clamp(GAP, HOLD_MAX)
}

/// One announcement of several texts, each ending in a stop.
fn as_one(texts: &[String]) -> String {
    let mut all = String::new();
    for (index, text) in texts.iter().enumerate() {
        if index > 0 {
            all.push(' ');
        }
        all.push_str(text);
        let stopped = text.ends_with(['.', '!', '?', ':', '…']);
        if index + 1 < texts.len() && !stopped {
            all.push('.');
        }
    }
    all
}

/// The turn of one thread that is on the screen, and what is still to be said of it.
#[derive(Debug, Default)]
pub struct Speaker {
    memory: Option<(Level, Memory, DetailMemory)>,
    quiet_until: Millis,
    /// The step that waits for the reader.
    waiting: Option<String>,
}

impl Speaker {
    /// The newest item of the last look, for [`turn_detail`].
    #[must_use]
    pub fn tail(&self, level: Level) -> Option<&str> {
        let (of, _, detail) = self.memory.as_ref()?;
        (*of == level).then_some(detail.tail.as_deref())?
    }

    /// The thread as it is now. `behind`: its detail has not caught up with the list
    /// (`isDetailBehindShell`), so that reading it would replay what already happened.
    pub fn hear(
        &mut self,
        level: Level,
        turn: Turn,
        detail: &Detail,
        behind: bool,
        now: Millis,
    ) -> Vec<String> {
        let waiting = self.waiting.take();
        if behind {
            // The step that is dropped counts as unsaid, so it is read once the detail catches up.
            if let Some((_, _, detail)) = self.memory.as_mut().filter(|_| waiting.is_some()) {
                detail.activity = None;
            }
            return Vec::new();
        }
        let previous = self.memory.take();
        let status = turn.status;
        let (memory, said) = spoken::open(previous.as_ref().map(|one| &one.1), turn);
        // A new level starts from what the turn already holds: raising it replays nothing.
        let before = previous.as_ref().filter(|one| one.0 == level);
        let none = Detail::default();
        let detail = if level == Level::Status {
            &none
        } else {
            detail
        };
        let (detail_memory, messages, activity) =
            next_detail(before.map(|one| &one.2), detail, level, status);
        let step_left = detail_memory.activity.is_some();
        self.memory = Some((level, memory, detail_memory));
        if previous.is_none() {
            self.quiet_until = 0;
            return Vec::new();
        }
        let mut out = Vec::new();
        if messages.is_empty() {
            if let Some(said) = said {
                out.push(said.to_owned());
                self.quiet_until = self.quiet_until.max(now + GAP);
            }
        } else {
            // A status that lands with a message is read as its last sentence.
            let mut texts = messages;
            texts.extend(said.map(str::to_owned));
            let text = as_one(&texts);
            self.quiet_until = now + hold_after(&text);
            out.push(text);
        }
        // A waiting step is stale once it is over or the level no longer reads steps.
        if level == Level::Everything && step_left {
            self.waiting = activity.or(waiting);
            out.extend(self.tick(now));
        }
        out
    }

    /// When the step that waits is due.
    #[must_use]
    pub fn due(&self) -> Option<Millis> {
        self.waiting.as_ref().map(|_| self.quiet_until)
    }

    /// The step that waited, when the reader has had its time.
    pub fn tick(&mut self, now: Millis) -> Option<String> {
        if now < self.quiet_until {
            return None;
        }
        let step = self.waiting.take()?;
        self.quiet_until = now + GAP;
        Some(step)
    }
}

#[cfg(test)]
mod tests;
