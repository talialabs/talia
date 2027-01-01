//! What the running turn of a thread is doing at this moment, for the pill over the message field
//! (refurnish's `ThreadNow.tsx`), and what a turn changed.

use std::collections::BTreeSet;

use crate::background::command_text;
use crate::changes;
use crate::shell::ThreadRow;
use crate::thread::{Item, Kind, RunStatus, RunTimes, Status, ThreadView, Tool, ToolKind};
use crate::time::Millis;
use crate::turns::compact;
use crate::work;

/// A step is named in place of "Working" once it has gone on for this long: one that is over at once
/// would only flash.
pub const STEP_NAMED_AFTER: Millis = 1_500;

/// One thing that goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// The item it is; empty for what has none.
    pub item: String,
    pub words: String,
    pub since: Option<Millis>,
}

impl Step {
    /// Whether it has gone on for long enough to be named.
    #[must_use]
    pub fn lasts(&self, now: Millis) -> bool {
        self.since
            .is_some_and(|since| now >= since + STEP_NAMED_AFTER)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Doing {
    /// What it is at beside its commands.
    pub step: Option<Step>,
    /// The commands it runs, as they read.
    pub commands: Vec<Step>,
}

/// The files a turn changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// The one file, where it is one.
    pub only: Option<String>,
    pub count: usize,
    pub added: u64,
    pub removed: u64,
}

/// The turn that runs now.
#[must_use]
pub fn running(thread: &ThreadView) -> Option<&RunTimes> {
    let mut runs = thread.runs.iter().rev();
    runs.find(|run| run.status == RunStatus::Running)
}

/// Whether the turn that runs now was asked for to compact the context, and nothing else
/// (`promoteSkipsCompaction`).
#[must_use]
pub fn compacts(thread: &ThreadView) -> bool {
    let Some(run) = running(thread) else {
        return false;
    };
    let mut items = thread.items.iter();
    items.any(|item| {
        item.run.as_deref() == Some(run.id.as_str())
            && matches!(&item.kind, Kind::User { text, attachments, .. }
                if compact::is_command(text, !attachments.is_empty()))
    })
}

/// Whether the conversation has a turn that the list has not heard of: the two are two streams, and
/// either can be ahead. Where the list is, it has told of the turn's end.
#[must_use]
pub fn is_unlisted(thread: &ThreadView, row: &ThreadRow) -> bool {
    let place = |id: &str| thread.runs.iter().position(|run| run.id == id);
    let Some(run) = running(thread) else {
        return false;
    };
    match row.facts.run().0 {
        Some(latest) => place(latest).is_some_and(|latest| Some(latest) < place(&run.id)),
        None => true,
    }
}

/// What the end of a turn still waits for, so that it can be shown in one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Awaited {
    /// The conversation and the list are two streams: one of them has the end, the other not yet.
    /// Or an error says that it is over, and neither has it.
    Rest,
    /// The turn of a message that waited in the queue, which begins now.
    Next,
}

/// What is not told yet of the end of the turn that ran in `was`, the conversation and its row in
/// the list as they are shown now. `None` where nothing ended, and where all of it is there.
#[must_use]
pub fn awaited(
    was: (&ThreadView, &ThreadRow),
    (thread, row): (&ThreadView, &ThreadRow),
) -> Option<Awaited> {
    let ran = running(was.0)?;
    // What is shown is not in step itself, as with a server that names no turn in its list.
    if !was.1.facts.runs(&ran.id) || thread.id != was.0.id || thread.behind {
        return None;
    }
    let next = running(thread);
    let listed = row.facts.runs(&ran.id);
    if next.is_some_and(|run| run.id == ran.id) {
        let last = thread.items.iter().rfind(|item| item.run.is_some());
        let says_so = |item: &Item| matches!(&item.kind, Kind::Error(error) if error.failed);
        let failed = last.is_some_and(|item| {
            // One that is on the screen was waited for: the turn goes on after it.
            let shown = { was.0.items.iter() }.any(|one| one.id == item.id && says_so(one));
            item.run.as_deref() == Some(&*ran.id) && says_so(item) && !shown
        });
        return (!listed || failed).then_some(Awaited::Rest);
    }
    let done =
        { thread.runs.iter() }.any(|run| run.id == ran.id && run.status == RunStatus::Completed);
    match next {
        Some(next) => (!row.facts.runs(&next.id)).then_some(Awaited::Rest),
        // After a turn that was stopped or failed the queue waits for the user.
        None if done && thread.queued.iter().any(|one| !one.held) => Some(Awaited::Next),
        None => listed.then_some(Awaited::Rest),
    }
}

/// `root` is the directory of the project, from which paths are told.
#[must_use]
pub fn doing(thread: &ThreadView, run: &RunTimes, root: Option<&str>) -> Doing {
    let of_run = |item: &&Item| item.run.as_deref() == Some(&*run.id);
    let items = || { thread.items.iter() }.map(AsRef::as_ref).filter(of_run);
    let under_way = |item: &&Item| item.status == Status::Running;
    let is_command = |item: &Item| {
        matches!(&item.kind, Kind::Tool(tool)
            if tool.kind == ToolKind::Command && tool.own.is_none() && !tool.subject.is_empty())
    };
    let step = |item: &Item, words: String| Step {
        item: item.id.clone(),
        words,
        since: item.started,
    };
    let commands: Vec<Step> = items()
        .filter(under_way)
        .filter(|item| is_command(item))
        .filter_map(|item| match &item.kind {
            Kind::Tool(tool) => Some(step(item, command_text(&tool.subject))),
            _ => None,
        })
        .collect();
    let now = items().rev().find_map(|item| {
        let words = match &item.kind {
            Kind::Compaction { running: true, .. } => "Compacting context".to_owned(),
            Kind::Assistant {
                streaming: true, ..
            } => "Writing".to_owned(),
            Kind::Reasoning {
                streaming: true, ..
            } => "Thinking".to_owned(),
            Kind::Reasoning { .. } if item.status == Status::Running => "Thinking".to_owned(),
            Kind::Tool(_) if item.status == Status::Running && !is_command(item) => {
                work::line(item, root)
            }
            _ => return None,
        };
        (!words.trim().is_empty()).then(|| step(item, words))
    });
    // Between two steps it thinks, since the one before was over.
    let between = || {
        let over = items().filter_map(|item| item.completed.or(item.started));
        Step {
            item: String::new(),
            words: "Thinking".to_owned(),
            since: over.chain(run.started).max(),
        }
    };
    let waits = items().any(|item| match &item.kind {
        Kind::Agent(agent) => agent.state.is_live(),
        _ => false,
    });
    Doing {
        step: now.or_else(|| (commands.is_empty() && !waits && !run.ended).then(between)),
        commands,
    }
}

/// What the turn `run` changed: as its checkpoint says once there is one, before that as its edits
/// say.
#[must_use]
pub fn changed(thread: &ThreadView, run: &str) -> Option<Changed> {
    let turn: Option<&changes::Turn> = { thread.turns.iter() }.rfind(|turn| turn.run == run);
    if let Some(turn) = turn {
        let totals = turn.totals;
        return (totals.count > 0).then(|| Changed {
            only: match turn.files.as_slice() {
                [only] if totals.count == 1 => Some(only.clone()),
                _ => None,
            },
            count: usize::try_from(totals.count).unwrap_or(usize::MAX),
            added: totals.additions,
            removed: totals.deletions,
        });
    }
    let mut files = BTreeSet::new();
    let (mut added, mut removed) = (0, 0);
    let edits = { thread.items.iter() }.filter(|item| item.run.as_deref() == Some(run));
    for item in edits {
        let Kind::Tool(tool) = &item.kind else {
            continue;
        };
        if tool.kind != ToolKind::Edit || item.status != Status::Done || tool.declined {
            continue;
        }
        files.extend(paths(tool));
        if let Some((more, less)) = tool.lines {
            added += u64::try_from(more).unwrap_or(0);
            removed += u64::try_from(less).unwrap_or(0);
        }
    }
    let count = files.len();
    (count > 0).then(|| Changed {
        only: files.first().filter(|_| count == 1).cloned(),
        count,
        added,
        removed,
    })
}

fn paths(tool: &Tool) -> Vec<String> {
    let changes = { tool.changes.iter() }.map(|change| change.path.clone());
    let changes: Vec<String> = changes.filter(|path| !path.is_empty()).collect();
    match changes.is_empty() {
        true => { [&tool.subject].into_iter() }
            .filter(|path| !path.is_empty())
            .cloned()
            .collect(),
        false => changes,
    }
}
