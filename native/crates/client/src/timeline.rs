//! A thread as rows: what a turn did is folded away once the turn is over, as in upstream's
//! `MessagesTimeline.logic.ts`.

mod times;
pub mod turn_fold;

pub use times::{Phase, Report, Stamp, Stamps, Superseded};

use std::collections::HashSet;
use std::sync::Arc;

use crate::changes;
use crate::preferences::Device;
use crate::requests::Reply;
use crate::thread::agent::{Agent, State};
use crate::thread::{Item, Kind, Older, RunStatus, RunTimes, Status, ThreadView, Tool};
use crate::time::{Millis, duration};
use crate::turns::compact;
use crate::work::{self, Sign};

/// How the work of the turns is folded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folds {
    /// One line for what follows each message of the user, as upstream.
    Segments,
    /// One line for each turn that is over; a running one as with [`Folds::Segments`]
    /// (`oneFoldPerTurn`).
    Turns,
    /// One line for each turn, a running one too (`turnWorkFoldEnabled`).
    TurnsAndRunning,
}

impl Folds {
    #[must_use]
    pub fn of(device: &Device) -> Self {
        if device.on("turnWorkFoldEnabled") {
            Self::TurnsAndRunning
        } else if device.on("oneFoldPerTurn") {
            Self::Turns
        } else {
            Self::Segments
        }
    }

    /// The way of a thread beside the open one, which has no line that a running turn's work
    /// stands under.
    #[must_use]
    pub fn beside(device: &Device) -> Self {
        match Self::of(device) {
            Self::TurnsAndRunning => Self::Turns,
            folds => folds,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// Older turns can be loaded, are under way, or failed to load.
    Older(Older),
    Item(Arc<Item>),
    /// The last thing said in a turn that is over: it has a row to copy it, and its time.
    Answer(Arc<Item>),
    /// What stands under [`Row::Answer`] where more of its turn follows the words: under the last of
    /// that, and always in sight ([`meta_last`]).
    Meta {
        key: String,
        item: Arc<Item>,
    },
    /// Several steps taken one after the other, told in one line.
    Group {
        key: String,
        words: String,
        sign: Sign,
        open: bool,
        /// The last of them went wrong.
        failed: bool,
        /// When the first of them began.
        at: Option<Millis>,
    },
    /// A thread the turn made, shown again under its answer.
    Card {
        key: String,
        item: Arc<Item>,
    },
    /// The same while the turn runs: the latest step stands for all of them.
    Live {
        key: String,
        item: Arc<Item>,
        /// The latest thought among them, which has a line of its own over the step.
        thought: Option<Arc<Item>>,
        open: bool,
    },
    /// One step of an opened group.
    Member(Arc<Item>),
    /// The pictures a run of steps looked at, under its line, opened or not (`viewedImagesRows`).
    Viewed {
        key: String,
        pictures: Vec<Looked>,
    },
    /// The work of a turn that is over.
    Fold {
        key: String,
        label: String,
        open: bool,
        /// The lines the turn added and removed.
        diff: Option<(u64, u64)>,
        /// How it ended, where each turn's work is folded as one ([`turn_fold`]).
        turn: Option<Box<turn_fold::TurnEnd>>,
    },
    /// The subagents of a turn beyond the first few: how many, and whether they are all shown.
    More {
        key: String,
        count: usize,
        open: bool,
    },
    /// A turn runs; since when, and since when it has waited for the user.
    Working {
        /// The latest line of the answer as it forms, when "Zen" hides the work.
        preview: Option<String>,
        since: Option<Millis>,
        paused: Option<Millis>,
        /// What it works at is compacting the context.
        compacting: bool,
        /// What the turn warns of; they stand on this line while it runs.
        warnings: Vec<Warning>,
        /// Its work stands under this line ([`turn_fold`]).
        history: Option<turn_fold::History>,
    },
    /// A turn runs and nothing at its end says so.
    Thinking {
        /// It waits for the subagents at its end.
        on_subagents: bool,
    },
}

/// One picture of [`Row::Viewed`].
#[derive(Clone, Debug, PartialEq)]
pub struct Looked {
    /// The step that looked at it first.
    pub item: String,
    pub path: String,
    /// Only steps under way opened it, so its file may not be there yet.
    pub pending: bool,
}

/// One warning of the running turn (`WorkingWindowWarning`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub id: String,
    pub title: Option<String>,
    pub words: String,
    /// How often the turn said it.
    pub count: u32,
}

/// Takes the running turn's warnings out of the rows (`isWorkingWindowWarning`): what only
/// informs and what one can answer stays where it was said.
fn take_warnings(rows: &mut Vec<Row>, run: &str) -> Vec<Warning> {
    let mut warnings = Vec::new();
    rows.retain(|row| {
        let Row::Item(item) = row else { return true };
        let Kind::Notice {
            words,
            info: false,
            sign_in: false,
            count,
            title,
            ..
        } = &item.kind
        else {
            return true;
        };
        if item.run.as_deref() != Some(run) {
            return true;
        }
        warnings.push(Warning {
            id: item.id.clone(),
            title: title.clone(),
            words: words.clone(),
            count: *count,
        });
        false
    });
    warnings
}

impl Row {
    /// The same for the same row in every list.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Older(_) => "older",
            Self::Item(item) | Self::Answer(item) | Self::Member(item) => &item.id,
            Self::Fold { key, .. }
            | Self::Card { key, .. }
            | Self::Meta { key, .. }
            | Self::Group { key, .. }
            | Self::Live { key, .. }
            | Self::More { key, .. }
            | Self::Viewed { key, .. } => key,
            Self::Working { .. } => "working",
            Self::Thinking { .. } => "thinking",
        }
    }
}

/// Since when a running turn waits for the user: for an approval, or for an answer it cannot go on
/// without. A question that also takes its answer later only counts while the server says the thread
/// waits (`asks`).
fn paused_since(thread: &ThreadView, asks: bool) -> Option<Millis> {
    let waits = |item: &Arc<Item>| match &item.kind {
        Kind::Approval(approval) if approval.waiting.pending => approval.waiting.since,
        Kind::Question(asked) if asked.waiting.pending => {
            let later = asked.waiting.reply == Reply::Message;
            (!later || asks).then_some(asked.waiting.since).flatten()
        }
        _ => None,
    };
    thread.items.iter().filter_map(waits).min()
}

/// Whether the running turn `run` compacts the context: it says so, or it was asked for and has
/// not said how it went.
fn compacting(thread: &ThreadView, run: &str) -> bool {
    let of_run = |item: &&Arc<Item>| item.run.as_deref() == Some(run);
    let mut asked = false;
    for item in thread.items.iter().filter(of_run) {
        match &item.kind {
            Kind::Compaction { running, .. } => return *running,
            Kind::User {
                text, attachments, ..
            } => asked = compact::is_command(text, !attachments.is_empty()),
            _ => {}
        }
    }
    asked
}

/// Whether nothing at the end of the running turn `run` shows that it goes on: no reply that is
/// being written, no step under way, and no step that went well last (`hasActivityRow`).
fn is_silent(rows: &[Row], run: &str) -> bool {
    let of_run = |row: &Row| match row {
        Row::Item(item) if item.run.as_deref() == Some(run) => Some(Arc::clone(item)),
        _ => None,
    };
    let mut items = rows.iter().rev().filter_map(of_run).filter(|item| {
        // A thought of which nothing is known has no line.
        !matches!(&item.kind, Kind::Reasoning { text, streaming, .. }
            if text.trim().is_empty() && !streaming)
    });
    let under_way = |item: &Item| match item.kind {
        Kind::Reasoning { streaming, .. } => streaming || item.status == Status::Running,
        Kind::Tool(_) => item.status == Status::Running,
        _ => false,
    };
    let Some(last) = items.next() else {
        return true;
    };
    let goes_on = match &last.kind {
        Kind::Assistant { streaming, .. } => *streaming,
        Kind::Tool(tool) if tool.declined => false,
        _ => is_step(&last) && last.status == Status::Done && !work::failed(&last),
    };
    !goes_on && !under_way(&last) && !items.any(|item| under_way(&item))
}

/// Whether subagents at work are the last thing of the turn `run`, but for the replies with which
/// it began to wait for them (`runningSubagentsAtRunTail`). Work that is hidden counts too.
fn waits_on_subagents(thread: &ThreadView, run: &str) -> bool {
    let items = without_delegation_rows(thread.items.to_vec());
    { items.iter().rev() }
        .take_while(|item| {
            item.run.as_deref() == Some(run)
                && match item.kind {
                    Kind::Assistant { streaming, .. } => !streaming,
                    Kind::Agent(_) => true,
                    _ => false,
                }
        })
        .any(|item| matches!(&item.kind, Kind::Agent(agent) if agent.state.is_live()))
}

/// Whether the run was only asked to compact the context, and has (`compactionOnlyRunFinished`).
fn has_only_compacted(thread: &ThreadView, run: &str) -> bool {
    let mut items = { thread.items.iter() }.filter(|item| item.run.as_deref() == Some(run));
    let compacted =
        |item: &Arc<Item>| matches!(item.kind, Kind::Compaction { running, .. } if !running);
    items.clone().any(compacted)
        && items.all(|item| match &item.kind {
            Kind::Compaction { .. } => true,
            Kind::User {
                text, attachments, ..
            } => compact::is_command(text, !attachments.is_empty()),
            _ => false,
        })
}

/// `open` holds the keys of the folds the user has opened; `asks` is whether the server lists the
/// thread as waiting for an answer.
#[must_use]
#[expect(clippy::implicit_hasher, reason = "the app has one set")]
pub fn rows(thread: &ThreadView, open: &HashSet<String>, asks: bool) -> Vec<Row> {
    rows_with(thread, open, asks, &HashSet::new())
}

/// [`rows`], where `asking` holds the threads of the subagents that wait for the user: their rows
/// stay in sight.
#[must_use]
#[expect(clippy::implicit_hasher, reason = "the app has one set")]
pub fn rows_with(
    thread: &ThreadView,
    open: &HashSet<String>,
    asks: bool,
    asking: &HashSet<String>,
) -> Vec<Row> {
    rows_shown(thread, open, asks, asking, Calls::All)
}

/// "Tool calls in chat" (`toolCallVisibility`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Calls {
    #[default]
    All,
    HideSuccessful,
    HideAll,
    /// Only the final answers.
    Zen,
}

impl Calls {
    #[must_use]
    pub fn of_id(id: &str) -> Self {
        match id {
            "hideSuccessful" => Self::HideSuccessful,
            "hideAll" => Self::HideAll,
            "zen" => Self::Zen,
            _ => Self::All,
        }
    }
}

/// The items that `calls` leaves in the conversation (`filterRowEntries`). Approvals, questions and
/// errors always stay.
fn shown_items(thread: &ThreadView, calls: Calls, asking: &HashSet<String>) -> Vec<Arc<Item>> {
    let hidden_tool = |item: &Item| match &item.kind {
        Kind::Tool(tool) => match calls {
            Calls::HideAll => true,
            Calls::HideSuccessful => {
                item.status == Status::Done && !tool.declined && !work::failed(item)
            }
            Calls::All | Calls::Zen => false,
        },
        _ => false,
    };
    if calls != Calls::Zen {
        return { thread.items.iter() }
            .filter(|item| !hidden_tool(item))
            .cloned()
            .collect();
    }
    let answers = final_answers(thread);
    { thread.items.iter() }
        .filter(|item| match &item.kind {
            Kind::User { .. }
            | Kind::Error(_)
            | Kind::Stopped(_)
            | Kind::Fork { .. }
            | Kind::Compaction { .. }
            | Kind::Wake(_)
            | Kind::Page(_)
            | Kind::HomeWidget
            | Kind::SentMessage(_)
            | Kind::App(_)
            | Kind::Plan { .. }
            | Kind::Question(_)
            | Kind::Secret(_)
            | Kind::McpSignIn(_)
            | Kind::Handoff(_)
            | Kind::ContextHandoff(_)
            | Kind::Link(_) => true,
            Kind::Approval(approval) => approval.waiting.pending,
            Kind::Notice { sign_in, .. } => *sign_in,
            Kind::Unshown => item.status == Status::Running,
            Kind::Agent(agent) => shown_state(agent, asking) == State::Waiting,
            Kind::Assistant { .. } => answers.contains(item.id.as_str()),
            Kind::Reasoning { .. } | Kind::Tool(_) | Kind::Todo(_) | Kind::Created { .. } => false,
        })
        .cloned()
        .collect()
}

/// Without the call that delegated a task where the card of that child stands in the same turn
/// (`withoutSubagentDelegationRows`). It is not counted in a line of steps either.
pub(crate) fn without_delegation_rows(mut items: Vec<Arc<Item>>) -> Vec<Arc<Item>> {
    let children: HashSet<(String, String)> = items
        .iter()
        .filter_map(|item| match &item.kind {
            Kind::Agent(agent) if agent.app_owned => Some((item.run.clone()?, agent.id.clone())),
            _ => None,
        })
        .collect();
    if children.is_empty() {
        return items;
    }
    items.retain(|item| {
        let task = match &item.kind {
            Kind::Tool(tool) => tool.own.as_ref().and_then(|call| call.task()),
            _ => None,
        };
        let child = item.run.clone().zip(task.map(str::to_owned));
        !child.is_some_and(|child| children.contains(&child))
    });
    items
}

fn is_empty_reply(item: &Item) -> bool {
    matches!(&item.kind, Kind::Assistant { text, streaming: false } if text.trim().is_empty())
}

/// An empty reply says nothing once its turn has a real one (`withoutSupersededBlankReplies`).
fn without_empty_replies(items: &mut Vec<Arc<Item>>) {
    if !items.iter().any(|item| is_empty_reply(item)) {
        return;
    }
    let answered: HashSet<String> = { items.iter() }
        .filter(|item| matches!(item.kind, Kind::Assistant { .. }) && !is_empty_reply(item))
        .filter_map(|item| item.run.clone())
        .collect();
    items.retain(|item| {
        !is_empty_reply(item) || !{ item.run.as_ref() }.is_some_and(|run| answered.contains(run))
    });
}

/// The last reply of each turn that no longer runs, and the first reply to a message sent into a
/// running turn when the turn said more after it (`deriveInFlightSteerAnswerIds`).
fn final_answers(thread: &ThreadView) -> HashSet<&str> {
    let at_work = |run: Option<&str>| {
        let status = thread.runs.iter().rfind(|times| Some(&*times.id) == run);
        status.is_some_and(|times| matches!(times.status, RunStatus::Running | RunStatus::Held))
    };
    let mut shown = HashSet::new();
    let mut seen: HashSet<(Option<&str>, usize)> = HashSet::new();
    let mut messages = 0;
    for item in thread.items.iter().rev() {
        match &item.kind {
            Kind::User { .. } => messages += 1,
            Kind::Assistant { .. } => {
                let run = item.run.as_deref();
                let turn = (run, if run.is_some() { 0 } else { messages });
                if seen.insert(turn) && !at_work(run) {
                    shown.insert(item.id.as_str());
                }
            }
            _ => {}
        }
    }
    let mut awaiting = false;
    let mut candidate = None;
    let mut runs: HashSet<&str> = HashSet::new();
    for item in thread.items.iter() {
        if matches!(item.kind, Kind::Reasoning { .. }) {
            continue;
        }
        let reply = matches!(item.kind, Kind::Assistant { .. }).then_some(item.id.as_str());
        if reply.is_some()
            && let Some(one) = candidate
        {
            shown.insert(one);
        }
        candidate = None;
        let run = item.run.as_deref();
        match &item.kind {
            // Sent into a turn that had begun.
            Kind::User { .. } => awaiting = run.is_some_and(|run| runs.contains(run)),
            _ => {
                if awaiting && reply.is_some() {
                    candidate = reply;
                    awaiting = false;
                }
                runs.extend(run);
            }
        }
    }
    shown
}

/// The beginning of the newest reply or thought of `run`, since the last message of the user.
fn preview_line(thread: &ThreadView, run: &str) -> Option<String> {
    let since = thread
        .items
        .iter()
        .rposition(|item| matches!(item.kind, Kind::User { .. }))
        .map_or(0, |at| at + 1);
    let mut said = thread.items[since..].iter().rev().filter_map(|item| {
        let words = match &item.kind {
            Kind::Assistant { text, .. } | Kind::Reasoning { text, .. }
                if item.run.as_deref() == Some(run) =>
            {
                text
            }
            _ => return None,
        };
        let line = words.lines().find(|line| !line.trim().is_empty())?;
        let line = line.trim().trim_start_matches(['#', '>', '-', ' ']);
        let line: String = line.chars().filter(|c| !matches!(c, '*' | '`')).collect();
        (!line.is_empty()).then(|| line.chars().take(120).collect())
    });
    said.next()
}

/// [`rows_with`] with "Tool calls in chat".
#[must_use]
#[expect(clippy::implicit_hasher, reason = "the app has one set")]
pub fn rows_shown(
    thread: &ThreadView,
    open: &HashSet<String>,
    asks: bool,
    asking: &HashSet<String>,
    calls: Calls,
) -> Vec<Row> {
    rows_folded(thread, open, asks, asking, calls, Folds::Segments)
}

/// [`rows_shown`], with the work folded as `folds` says.
#[must_use]
#[expect(clippy::implicit_hasher, reason = "the app has one set")]
pub fn rows_folded(
    thread: &ThreadView,
    open: &HashSet<String>,
    asks: bool,
    asking: &HashSet<String>,
    calls: Calls,
    folds: Folds,
) -> Vec<Row> {
    let elsewhere = turn_fold::elsewhere(thread);
    let mut shown = without_delegation_rows(shown_items(thread, calls, asking));
    turn_fold::stand(&mut shown, &elsewhere);
    if folds == Folds::Turns {
        without_empty_replies(&mut shown);
    }
    let mut rows = Vec::with_capacity(shown.len() + 2);
    if thread.older != Older::None {
        rows.push(Row::Older(thread.older));
    }
    let latest = thread
        .runs
        .iter()
        .rfind(|run| run.status != RunStatus::Held);
    let turns = times::Turns::of(thread, &elsewhere);
    // A steer not read yet has begun no reply: it waits below the work (`pendingSteerPredicate`).
    let unsettled = latest.filter(|run| run.status == RunStatus::Running);
    let (unread, shown): (Vec<_>, Vec<_>) = shown.into_iter().partition(|item| {
        matches!(item.kind, Kind::User { steer: Some(_), .. })
            && item.status == Status::Running
            && unsettled.is_some_and(|run| item.run.as_deref() == Some(&*run.id))
    });
    // A segment is what follows one message of the user within one turn.
    let mut items = &shown[..];
    if folds != Folds::Segments {
        let (over, rest) = match folds {
            Folds::Turns => shown.split_at(not_over(thread, latest, &shown)),
            _ => (&shown[..], &[][..]),
        };
        turn_fold::rows(&mut rows, thread, over, open, asking, calls, folds);
        items = rest;
    }
    while let Some(first) = items.first() {
        if let Kind::User { retried, .. } = &first.kind {
            // What a retry sends again is above already, under the failed run.
            if !retried {
                rows.push(Row::Item(Arc::clone(first)));
            }
            items = &items[1..];
            continue;
        }
        // Where a fork was made stands between what is inherited and what is its own, and where
        // another agent took over before the message it took over for.
        if matches!(first.kind, Kind::Fork { .. } | Kind::ContextHandoff(_)) {
            rows.push(Row::Item(Arc::clone(first)));
            items = &items[1..];
            continue;
        }
        let apart = |item: &Item| matches!(item.kind, Kind::User { .. } | Kind::ContextHandoff(_));
        let end = { items.iter() }.position(|item| item.run != first.run || apart(item));
        let (segment, rest) = items.split_at(end.unwrap_or(items.len()));
        items = rest;
        let run = first.run.as_ref();
        let run = run.and_then(|id| thread.runs.iter().rfind(|run| run.id == *id));
        // The next segment of the same turn, if a word in between began it.
        let before = &shown[..shown.len() - rest.len() - segment.len()];
        let continued = first.run.is_some() && { before.iter().rev() }
            .any(|item| item.run == first.run && !apart(item));
        // The turn's lines stand at its first fold.
        let diff = run.filter(|_| !continued).and_then(|run| {
            changes::lines(&thread.turns, &run.id).or_else(|| edited(thread, &run.id))
        });
        // The run's own times are the latest turn's; an older one goes by what is in it.
        let took = if continued {
            let steer = before.iter().rev();
            let steer = { steer }.find(|item| matches!(item.kind, Kind::User { .. }));
            steer.and_then(|steer| turns.after(steer, segment))
        } else {
            let own = run.filter(|run| latest.is_some_and(|latest| latest.id == run.id));
            own.and_then(|run| Some(run.completed? - run.started?))
                .or_else(|| turns.whole(first.run.as_deref()?))
        };
        let stopped = run.is_some_and(|run| {
            // Its server may have gone away instead.
            turn_fold::stopped_by_user(&thread.items, Some(&run.id))
        });
        segment_rows(
            &mut rows,
            segment,
            (run, stopped),
            latest,
            continued,
            // "Zen" has nothing to fold.
            (open, asking, calls == Calls::Zen),
            (diff, took),
        );
    }
    // One that does not hold back a message has a line of its own while it runs, and nothing says
    // that a turn works which has only compacted (`workingRowSuppressed`).
    let ahead = |run: &str| {
        let of_run = |item: &&Arc<Item>| item.run.as_deref() == Some(run);
        let (mut typed, mut said, mut ahead) = (false, false, false);
        for item in thread.items.iter().filter(of_run) {
            typed |= is_compact_command(item);
            if let Kind::Compaction { ahead: own, .. } = item.kind {
                (said, ahead) = (true, ahead || own);
            }
        }
        ahead || (typed && !said) || has_only_compacted(thread, run)
    };
    let worked = latest.filter(|run| run.status == RunStatus::Running && !ahead(&run.id));
    // Work of the running turn that stands under its line, apart from the rows until the end.
    let mut under = Vec::new();
    let mut thinking = None;
    if let Some(run) = worked {
        let warnings = take_warnings(&mut rows, &run.id);
        // It heads the turn: under the message that began it, above the work, as in the web app.
        let of_turn = |row: &Row| match row {
            Row::Item(item) | Row::Answer(item) => item.run.as_ref() == Some(&run.id),
            _ => false,
        };
        let at = rows.iter().position(of_turn).map(|first| {
            let began =
                matches!(&rows[first], Row::Item(item) if matches!(item.kind, Kind::User { .. }));
            first + usize::from(began)
        });
        let window = (folds == Folds::TurnsAndRunning && calls != Calls::Zen)
            .then(|| turn_fold::window(&mut rows, thread, &run.id, (open, asking), &elsewhere));
        let at = window.as_ref().map(|window| window.at).or(at);
        let paused = paused_since(thread, asks);
        let compacting = compacting(thread, &run.id);
        let preview = (calls == Calls::Zen)
            .then(|| preview_line(thread, &run.id))
            .flatten();
        // "Zen" says on the line itself what is being thought.
        let silent = preview.is_none() && { window.as_ref() }
            .map_or_else(|| is_silent(&rows, &run.id), |own| own.thinking);
        let moves = paused.is_none() && !compacting && !run.ended;
        if silent && moves && !has_only_compacted(thread, &run.id) {
            thinking = Some(Row::Thinking {
                on_subagents: waits_on_subagents(thread, &run.id),
            });
        }
        let history = window.map(|window| {
            under = window.rows;
            under.extend(thinking.take());
            let trouble = turn_fold::waits(thread, asks).or(window.history.trouble);
            turn_fold::History {
                trouble,
                ..window.history
            }
        });
        rows.insert(
            at.unwrap_or(rows.len()),
            Row::Working {
                history,
                preview,
                since: run.started,
                paused,
                compacting,
                warnings,
            },
        );
    }
    // The working line speaks for a compaction until it is over.
    rows.retain(|row| {
        let running = |item: &Item| {
            matches!(
                item.kind,
                Kind::Compaction {
                    running: true,
                    ahead: false,
                    ..
                }
            )
        };
        !matches!(row, Row::Item(item) if running(item))
    });
    compaction_rows(&mut rows, thread);
    mark_answers(&mut rows, thread);
    if folds != Folds::TurnsAndRunning {
        limit_agents(&mut rows, open, asking);
    }
    let mut rows = gather(rows, thread, open);
    if let Some(at) = rows
        .iter()
        .position(|row| matches!(row, Row::Working { .. }))
    {
        rows.splice(at + 1..at + 1, under);
    }
    rows.extend(thinking);
    rows.extend(unread.into_iter().map(Row::Item));
    rows
}

/// A message that only asks to compact: its turn is the compaction (`isCompactionCommandMessage`).
fn is_compact_command(item: &Item) -> bool {
    item.run.is_some()
        && matches!(&item.kind, Kind::User { text, attachments, .. }
            if compact::is_command(text, !attachments.is_empty()))
}

/// In place of such a message stands the line of the compaction: the server's own, or one that is
/// made of what the turn does.
fn compaction_rows(rows: &mut Vec<Row>, thread: &ThreadView) {
    let said: HashSet<&str> = (thread.items.iter())
        .filter(|item| matches!(item.kind, Kind::Compaction { .. }))
        .filter_map(|item| item.run.as_deref())
        .collect();
    rows.retain_mut(|row| {
        let Row::Item(item) = row else { return true };
        let Some(run) = item.run.as_deref().filter(|_| is_compact_command(item)) else {
            return true;
        };
        if said.contains(run) {
            return false;
        }
        let times = thread.runs.iter().rfind(|times| times.id == run);
        let status = times.map_or(RunStatus::Completed, |times| times.status);
        let mut line = Item::clone(item);
        line.status = compact::asked_status(status);
        line.kind = Kind::Compaction {
            words: compact::asked_words(status, "Compacting context").to_owned(),
            failure: None,
            running: line.status == Status::Running,
            ahead: line.status == Status::Running,
        };
        *row = Row::Item(Arc::new(line));
        true
    });
}

/// Whether a turn has ended so that its work may be folded, in every way but "Fold each turn's
/// work". One in which a stop was asked for stays open until there is a newer one, however it ended;
/// what else went wrong is said in words that stay in sight.
fn is_over(run: &RunTimes, latest: Option<&RunTimes>) -> bool {
    let is_latest = latest.is_some_and(|latest| latest.id == run.id);
    match run.status {
        RunStatus::Completed | RunStatus::Interrupted | RunStatus::Failed => {
            !(run.stop_asked && is_latest)
        }
        _ => false,
    }
}

/// Where in `shown` the first turn begins that is not over, or waits for the one before it.
fn not_over(thread: &ThreadView, latest: Option<&RunTimes>, shown: &[Arc<Item>]) -> usize {
    let latest_at = { thread.runs.iter() }.rposition(|run| run.status != RunStatus::Held);
    let open: HashSet<&str> = { thread.runs.iter().enumerate() }
        .filter(|(at, run)| {
            // One that was cancelled before it started waits for nothing.
            let gone =
                run.status == RunStatus::Held && latest_at.is_some_and(|latest| *at < latest);
            !gone && !is_over(run, latest)
        })
        .map(|(_, run)| run.id.as_str())
        .collect();
    { shown.iter() }
        .position(|item| { item.run.as_deref() }.is_some_and(|run| open.contains(run)))
        .unwrap_or(shown.len())
}

/// A step that can share a line with its neighbours. What failed as a whole, what waits for the
/// user and what reads as a message of its own stand alone.
fn is_step(item: &Item) -> bool {
    match &item.kind {
        Kind::Tool(_) | Kind::Reasoning { .. } => true,
        Kind::Approval(approval) => !approval.waiting.pending,
        _ => false,
    }
}

/// Puts steps that follow each other under one line (`deriveMessagesTimelineRows`).
fn gather(rows: Vec<Row>, thread: &ThreadView, open: &HashSet<String>) -> Vec<Row> {
    let at_work = |run: Option<&str>| {
        let status = thread.runs.iter().rfind(|times| Some(&*times.id) == run);
        status.is_some_and(|times| times.status == RunStatus::Running)
    };
    let mut gathered = Vec::with_capacity(rows.len());
    let mut steps: Vec<Arc<Item>> = Vec::new();
    // The turn whose last words were met.
    let mut answered: Option<String> = None;
    for row in rows {
        match row {
            // A thought of which nothing is known has no line.
            Row::Item(item)
                if matches!(&item.kind, Kind::Reasoning { text, streaming, .. }
                    if text.trim().is_empty() && !streaming) => {}
            Row::Item(item) if is_step(&item) => {
                // What went wrong or goes on after the last words is seen without opening anything
                // (`deriveStandaloneTrailingWorkEntryIds`).
                let alone = answered.is_some()
                    && answered == item.run
                    && (item.status == Status::Running || work::failed(&item));
                if alone || steps.first().is_some_and(|first| first.run != item.run) {
                    push_steps(&mut gathered, &thread.stamps, &mut steps, false, open);
                }
                steps.push(item);
                if alone {
                    push_steps(&mut gathered, &thread.stamps, &mut steps, false, open);
                }
            }
            row => {
                push_steps(&mut gathered, &thread.stamps, &mut steps, false, open);
                if let Row::Answer(item) = &row {
                    answered.clone_from(&item.run);
                }
                gathered.push(row);
            }
        }
    }
    // What a running turn does last is shown by its latest step, also when that went wrong.
    let live = { steps.last() }.is_some_and(|last| at_work(last.run.as_deref()));
    push_steps(&mut gathered, &thread.stamps, &mut steps, live, open);
    gathered
}

/// Ends a run of steps. A line holds what is of one attempt (`nextEntry.attempt?.id`), and of a
/// call that came with a page of older rows none is known, while most providers' thoughts always
/// tell theirs: there each stands apart, in the order they came.
fn push_steps(
    rows: &mut Vec<Row>,
    stamps: &Stamps,
    steps: &mut Vec<Arc<Item>>,
    live: bool,
    open: &HashSet<String>,
) {
    let made_in = |item: &Item| stamps.get(item.id.as_str()).and_then(|stamp| stamp.made_in);
    while let Some(first) = steps.first() {
        let first = made_in(first);
        let next = steps.iter().position(|item| made_in(item) != first);
        let mut alike: Vec<_> = steps.drain(..next.unwrap_or(steps.len())).collect();
        push_line(rows, &mut alike, live && steps.is_empty(), open);
    }
}

fn push_line(rows: &mut Vec<Row>, steps: &mut Vec<Arc<Item>>, live: bool, open: &HashSet<String>) {
    let (Some(first), Some(last)) = (steps.first(), steps.last()) else {
        return;
    };
    let viewed = viewed_under(steps);
    // What a turn does right now has its line also when it is the first step (`work-live`).
    if steps.len() == 1 && !live {
        rows.extend(steps.drain(..).map(Row::Item));
        rows.extend(viewed);
        return;
    }
    let key = format!("group:{}", first.id);
    let is_open = open.contains(&key);
    rows.push(if live {
        let running = |item: &&Arc<Item>| match item.kind {
            Kind::Reasoning { streaming, .. } => streaming || item.status == Status::Running,
            _ => item.status == Status::Running,
        };
        let thought = |item: &&Arc<Item>| {
            matches!(&item.kind, Kind::Reasoning { text, .. } if !text.trim().is_empty())
        };
        Row::Live {
            key,
            item: Arc::clone(steps.iter().rfind(running).unwrap_or(last)),
            thought: steps.iter().rfind(thought).cloned(),
            open: is_open,
        }
    } else {
        Row::Group {
            key,
            words: work::summary(steps),
            sign: work::group_sign(steps),
            open: is_open,
            failed: work::failed(last),
            at: first.started.or(first.completed),
        }
    });
    if is_open {
        rows.extend(steps.drain(..).map(Row::Member));
    }
    steps.clear();
    rows.extend(viewed);
}

/// `workEntriesViewedImages`: the distinct pictures a run of steps opened, in viewing order. What
/// failed does not count, and one that only a step under way has opened is not asked for yet.
fn viewed_under(steps: &[Arc<Item>]) -> Option<Row> {
    let mut pictures: Vec<Looked> = Vec::new();
    for item in steps {
        let Kind::Tool(tool) = &item.kind else {
            continue;
        };
        let Some(path) = &tool.viewed else {
            continue;
        };
        if tool.declined || work::failed(item) {
            continue;
        }
        let pending = item.status == Status::Running;
        match pictures.iter_mut().find(|picture| picture.path == *path) {
            Some(picture) if picture.pending && !pending => {
                picture.item.clone_from(&item.id);
                picture.pending = false;
            }
            Some(_) => {}
            None => pictures.push(Looked {
                item: item.id.clone(),
                path: path.clone(),
                pending,
            }),
        }
    }
    let key = format!("viewed:{}", steps.first()?.id);
    (!pictures.is_empty()).then_some(Row::Viewed { key, pictures })
}

/// How many subagents of a turn are listed before the rest is asked for (`INLINE_AGENT_LIMIT`).
const AGENTS_SHOWN: usize = 3;

/// A subagent whose thread asks counts as one that waits.
fn shown_state(agent: &Agent, asking: &HashSet<String>) -> State {
    let thread = agent.thread.as_ref();
    if thread.is_some_and(|thread| asking.contains(thread)) {
        State::Waiting
    } else {
        agent.state
    }
}

/// Keeps a turn with many subagents short. Those that failed or wait are always there; of the
/// others the working ones come first.
fn limit_agents(rows: &mut Vec<Row>, open: &HashSet<String>, asking: &HashSet<String>) {
    let mut turns: Vec<Option<String>> = Vec::new();
    for row in rows.iter() {
        if let Row::Item(item) = row
            && matches!(item.kind, Kind::Agent(_))
            && !turns.contains(&item.run)
        {
            turns.push(item.run.clone());
        }
    }
    for run in turns {
        let of_turn = |row: &Row| match row {
            Row::Item(item) if item.run == run => match &item.kind {
                Kind::Agent(agent) => Some((item.id.clone(), shown_state(agent, asking))),
                _ => None,
            },
            _ => None,
        };
        let mut counted: Vec<(String, State)> = { rows.iter() }
            .filter_map(of_turn)
            .filter(|(_, state)| !matches!(state, State::Failed | State::Waiting))
            .collect();
        let Some(count) = counted
            .len()
            .checked_sub(AGENTS_SHOWN)
            .filter(|over| *over > 0)
        else {
            continue;
        };
        counted.sort_by_key(|(_, state)| !state.is_live());
        let key = format!("agents:{}", run.as_deref().unwrap_or_default());
        let is_open = open.contains(&key);
        if !is_open {
            let beyond: HashSet<&str> = { counted[AGENTS_SHOWN..].iter() }
                .map(|(id, _)| id.as_str())
                .collect();
            rows.retain(|row| !matches!(row, Row::Item(item) if beyond.contains(&*item.id)));
        }
        if let Some(last) = rows.iter().rposition(|row| of_turn(row).is_some()) {
            let more = Row::More {
                key,
                count,
                open: is_open,
            };
            rows.insert(last + 1, more);
        }
    }
}

/// The subagents of a turn that is over which stay in sight beside its fold: a batch of one
/// provider turn that is small and still has one at work (`liveSubagentCardEntryIds`), and any
/// that failed or waits.
fn agents_in_sight<'a>(segment: &'a [Arc<Item>], asking: &HashSet<String>) -> HashSet<&'a str> {
    let agent = |item: &Arc<Item>| match &item.kind {
        Kind::Agent(agent) => Some((agent.turn.clone(), shown_state(agent, asking))),
        _ => None,
    };
    let mut seen = HashSet::new();
    for batch in segment.chunk_by(|one, next| match (agent(one), agent(next)) {
        (Some((one, _)), Some((next, _))) => one == next,
        _ => false,
    }) {
        let states = batch.iter().filter_map(agent).map(|(_, state)| state);
        let live = batch.len() <= AGENTS_SHOWN && states.clone().any(State::is_live);
        for item in batch {
            if let Some((_, state)) = agent(item)
                && (live || matches!(state, State::Failed | State::Waiting))
            {
                seen.insert(item.id.as_str());
            }
        }
    }
    seen
}

/// What the provider says its edits of a run changed, for a turn without a checkpoint.
fn edited(thread: &ThreadView, run: &str) -> Option<(u64, u64)> {
    let mut total = (0, 0);
    let items = thread.items.iter();
    for item in items.filter(|item| item.run.as_deref() == Some(run)) {
        if let Kind::Tool(Tool {
            lines: Some((added, removed)),
            ..
        }) = item.kind
        {
            total.0 += u64::try_from(added).unwrap_or(0);
            total.1 += u64::try_from(removed).unwrap_or(0);
        }
    }
    (total != (0, 0)).then_some(total)
}

/// The last thing the agent said in each turn, once the turn no longer runs
/// (`deriveTerminalAssistantMessageIds`).
fn mark_answers(rows: &mut [Row], thread: &ThreadView) {
    let at_work = |run: &str| {
        let status = thread.runs.iter().rfind(|times| times.id == run);
        status.is_some_and(|times| matches!(times.status, RunStatus::Running | RunStatus::Held))
    };
    // What is met first from the end is the last of its turn. Without a turn, the next message of
    // the user ends one.
    let mut seen: HashSet<(Option<&str>, usize)> = HashSet::new();
    let mut messages = 0;
    for row in rows.iter_mut().rev() {
        let Row::Item(item) = row else { continue };
        match &item.kind {
            Kind::User { .. } => messages += 1,
            Kind::Assistant { streaming, .. } => {
                let run = item.run.as_deref();
                let turn = thread
                    .runs
                    .iter()
                    .find(|times| Some(times.id.as_str()) == run);
                let turn = turn.map(|times| times.id.as_str());
                let last = seen.insert((turn, if turn.is_some() { 0 } else { messages }));
                if last && !streaming && !run.is_some_and(at_work) {
                    *row = Row::Answer(Arc::clone(item));
                }
            }
            _ => {}
        }
    }
}

/// Moves the buttons and the time of an answer under what followed its words in the turn: "Run
/// interrupted", an error, steps, the threads it made (`attachTrailingToolGroupsToAssistant`).
pub fn meta_last(rows: &mut Vec<Row>, thread: &ThreadView) {
    for at in (0..rows.len()).rev() {
        let Row::Answer(answer) = &rows[at] else {
            continue;
        };
        if answer.run.is_none() {
            continue;
        }
        let of_run = |item: &Item| item.run == answer.run;
        // A line of several is named by the first of them.
        let named = |key: &str| {
            let first = key.split_once(':').map_or(key, |(_, first)| first);
            thread
                .items
                .iter()
                .any(|item| item.id == first && of_run(item))
        };
        let follows = |row: &Row| match row {
            Row::Item(item) => {
                of_run(item)
                    && match &item.kind {
                        Kind::Stopped(_) | Kind::Notice { .. } => true,
                        Kind::Error(error) => error.failed,
                        _ => is_step(item),
                    }
            }
            Row::Member(item) | Row::Card { item, .. } => of_run(item),
            Row::Group { key, .. } | Row::Viewed { key, .. } => named(key),
            _ => false,
        };
        let message = |row: &Row| {
            matches!(row, Row::Item(item) | Row::Answer(item)
                if matches!(item.kind, Kind::User { .. } | Kind::Assistant { .. }))
        };
        let after = &rows[at + 1..];
        let end = after.iter().position(message).unwrap_or(after.len());
        let Some(last) = after[..end].iter().rposition(follows) else {
            continue;
        };
        let item = Arc::clone(answer);
        rows[at] = Row::Item(Arc::clone(&item));
        let key = format!("assistant-meta:{}", item.id);
        rows.insert(at + last + 2, Row::Meta { key, item });
    }
}

fn segment_rows(
    rows: &mut Vec<Row>,
    segment: &[Arc<Item>],
    (run, stopped): (Option<&RunTimes>, bool),
    latest: Option<&RunTimes>,
    continued: bool,
    (open, asking, unfolded): (&HashSet<String>, &HashSet<String>, bool),
    (diff, took): (Option<(u64, u64)>, Option<Millis>),
) {
    let all = |rows: &mut Vec<Row>| rows.extend(segment.iter().cloned().map(Row::Item));
    let is_over = run.is_none_or(|run| is_over(run, latest));
    let streams = segment.iter().any(|item| {
        matches!(
            item.kind,
            Kind::Assistant {
                streaming: true,
                ..
            }
        )
    });
    if !is_over || streams || unfolded {
        return all(rows);
    }
    // The last thing said is the answer. What failed stays in sight.
    let answer = segment
        .iter()
        .rposition(|item| matches!(item.kind, Kind::Assistant { .. }));
    let in_sight = agents_in_sight(segment, asking);
    // Under the answer stands a card for each thread the turn made.
    let cards = |rows: &mut Vec<Row>| {
        let made = segment
            .iter()
            .filter(|item| answer.is_some() && is_created(item));
        rows.extend(made.map(card));
    };
    // What was made after the answer has only its card.
    let after =
        |index: usize| is_created(&segment[index]) && answer.is_some_and(|answer| index > answer);
    let hides = |index: usize| {
        let waits = match &segment[index].kind {
            Kind::Approval(approval) => approval.waiting.pending,
            Kind::Question(asked) => asked.waiting.pending,
            Kind::Unshown => segment[index].status == Status::Running,
            _ => false,
        };
        // What started the turn is its first line, folded or not. A card stays in sight, waiting
        // or answered.
        let stays = matches!(
            segment[index].kind,
            Kind::Error(_)
                | Kind::Plan { .. }
                | Kind::Compaction { .. }
                | Kind::Wake(_)
                | Kind::Page(_)
                | Kind::HomeWidget
                | Kind::SentMessage(_)
                | Kind::App(_)
                | Kind::Secret(_)
                | Kind::McpSignIn(_)
                | Kind::Handoff(_)
                | Kind::Link(_)
                | Kind::Notice { .. }
        );
        // The line says that the user stopped it, and only that.
        let stays =
            stays || matches!(&segment[index].kind, Kind::Stopped(why) if !turn_fold::by_user(why));
        let work = !waits && !stays;
        let kept = in_sight.contains(segment[index].id.as_str());
        work && !kept && answer.is_none_or(|answer| index < answer)
    };
    if !(0..segment.len()).any(hides) {
        let flat = segment
            .iter()
            .enumerate()
            .filter(|(index, _)| !after(*index));
        rows.extend(flat.map(|(_, item)| Row::Item(Arc::clone(item))));
        return cards(rows);
    }
    let key = format!("fold:{}", segment[0].id);
    let is_open = open.contains(&key);
    let label = fold_label(took, stopped, continued);
    let woke = usize::from(matches!(segment[0].kind, Kind::Wake(_)));
    rows.extend(segment[..woke].iter().cloned().map(Row::Item));
    rows.push(Row::Fold {
        key,
        label,
        open: is_open,
        diff,
        turn: None,
    });
    for (index, item) in segment.iter().enumerate().skip(woke) {
        if !after(index) && (is_open || !hides(index)) {
            rows.push(Row::Item(Arc::clone(item)));
        }
    }
    cards(rows);
}

fn is_created(item: &Item) -> bool {
    matches!(item.kind, Kind::Created { .. })
}

/// The card of a thread that a turn made.
fn card(item: &Arc<Item>) -> Row {
    Row::Card {
        key: format!("card:{}", item.id),
        item: Arc::clone(item),
    }
}

fn fold_label(took: Option<Millis>, stopped: bool, continued: bool) -> String {
    // What follows a word in between only continues, also in a stopped turn.
    let (verb, alone) = match (stopped, continued) {
        (_, true) => ("Continued for", "Continued"),
        (true, _) => ("You stopped after", "You stopped this response"),
        _ => ("Worked for", "Worked"),
    };
    took.map_or_else(
        || alone.to_owned(),
        |took| format!("{verb} {}", duration(took)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Author, Failure};
    use crate::pictures::written_mark;
    use crate::requests::{Approval, Waiting};
    use crate::store::Store;
    use crate::thread::{Status, ToolKind};

    fn item(id: &str, run: &str, kind: Kind) -> Arc<Item> {
        Arc::new(Item {
            id: id.into(),
            run: Some(run.into()),
            status: Status::Done,
            ending: None,
            started: Some(1_000),
            completed: Some(3_000),
            kind,
            message: None,
        })
    }

    fn user(id: &str, run: &str) -> Arc<Item> {
        let kind = Kind::User {
            steer: None,
            text: id.into(),
            attachments: Vec::new(),
            context: serde_json::Value::Null,
            retried: false,
            author: Author::You,
            fresh: false,
            script: None,
            switch: None,
        };
        item(id, run, kind)
    }

    fn answer(id: &str, run: &str) -> Arc<Item> {
        let kind = Kind::Assistant {
            text: id.into(),
            streaming: false,
        };
        item(id, run, kind)
    }

    fn tool(id: &str, run: &str) -> Arc<Item> {
        let kind = Kind::Tool(Tool {
            kind: ToolKind::Command,
            title: "Ran command".into(),
            subject: "ls".into(),
            output: String::new(),
            lines: None,
            exit_code: Some(0),
            args: Vec::new(),
            omitted: false,
            description: String::new(),
            declined: false,
            pictures: 0,
            viewed: None,
            changes: Vec::new(),
            found: Vec::new(),
            own: None,
            other: None,
        });
        item(id, run, kind)
    }

    fn thread(items: Vec<Arc<Item>>, runs: &[(&str, RunStatus)]) -> ThreadView {
        ThreadView {
            context: None,
            workflows: Arc::default(),
            subagents: Arc::default(),
            turns: Arc::default(),
            work: Arc::default(),
            origins: Arc::default(),
            stop: None,
            continuation: None,
            tasks: None,
            task_line: None,
            resume: Default::default(),
            stamps: Default::default(),
            sizes: Default::default(),
            alone: None,
            shared: None,
            id: "t".into(),
            items: items.into(),
            runs: runs
                .iter()
                .map(|(id, status)| RunTimes {
                    id: (*id).into(),
                    status: *status,
                    started: Some(0),
                    completed: (*status != RunStatus::Running).then_some(1_600),
                    stop_asked: false,
                    limited: false,
                    retry_preparation: false,
                    ended: false,
                })
                .collect(),
            older: Older::None,
            older_why: None,
            loaded: true,
            behind: false,
            copied: false,
            problem: None,
            put_away: false,
            queued: std::sync::Arc::default(),
            rewind: Default::default(),
        }
    }

    fn shown(thread: &ThreadView, open: &[&str]) -> Vec<String> {
        let open = open.iter().map(|key| (*key).to_owned()).collect();
        rows(thread, &open, false)
            .iter()
            .map(|row| match row {
                Row::Fold { label, .. } => label.clone(),
                row => row.key().to_owned(),
            })
            .collect()
    }

    #[test]
    fn the_pictures_a_group_looked_at_stand_under_its_line() {
        let looked = |id: &str, path: &str, status: Status| {
            let mut item = Item::clone(&tool(id, "r"));
            item.status = status;
            if let Kind::Tool(tool) = &mut item.kind {
                tool.viewed = Some(path.into());
            }
            Arc::new(item)
        };
        let view = thread(
            vec![
                looked("one", "a.png", Status::Running),
                looked("two", "a.png", Status::Done),
                looked("three", "failed.png", Status::Failed),
                looked("four", "b.png", Status::Running),
            ],
            &[("r", RunStatus::Completed)],
        );
        let picture = |item: &str, path: &str, pending| Looked {
            item: item.into(),
            path: path.into(),
            pending,
        };
        let pictures = vec![
            picture("two", "a.png", false),
            picture("four", "b.png", true),
        ];
        let mut steps = view.items.to_vec();
        let mut lines = Vec::new();
        push_line(&mut lines, &mut steps, false, &HashSet::new());
        let keys: Vec<&str> = lines.iter().map(Row::key).collect();
        assert_eq!(keys, ["group:one", "viewed:one"]);
        assert!(matches!(&lines[1], Row::Viewed { pictures: seen, .. } if *seen == pictures));
        // Under the steps of an opened group, and under a single step's own row.
        let mut steps = view.items.to_vec();
        let mut lines = Vec::new();
        let open = HashSet::from(["group:one".to_owned()]);
        push_line(&mut lines, &mut steps, false, &open);
        assert_eq!(lines.len(), 6);
        assert_eq!(lines.last().map(Row::key), Some("viewed:one"));
        let mut steps = vec![looked("two", "a.png", Status::Done)];
        let mut lines = Vec::new();
        push_line(&mut lines, &mut steps, false, &HashSet::new());
        let keys: Vec<&str> = lines.iter().map(Row::key).collect();
        assert_eq!(keys, ["two", "viewed:two"]);
    }

    /// The cases of upstream's `deriveWorkspaceMutationId` tests.
    #[test]
    fn what_the_agent_may_have_written_is_told_apart() {
        let step = |id: &str, kind: ToolKind, status: Status| {
            let mut item = Item::clone(&tool(id, "r"));
            item.status = status;
            if let Kind::Tool(tool) = &mut item.kind {
                tool.kind = kind;
            }
            Arc::new(item)
        };
        let mark = |items: Vec<Arc<Item>>| written_mark(&thread(items, &[]));
        let done = Status::Done;
        assert_eq!(mark(vec![step("look", ToolKind::Search, done)]), None);
        assert_eq!(
            mark(vec![
                step("edit", ToolKind::Edit, done),
                answer("reply", "r"),
                step("command", ToolKind::Command, Status::Running),
            ]),
            Some((Some("edit".into()), None, 0))
        );
        assert_eq!(
            mark(vec![
                step("edit", ToolKind::Edit, done),
                step("mcp", ToolKind::Other, done),
            ]),
            Some((Some("mcp".into()), None, 0))
        );
        // An earlier background tool that finishes after a later one changes it.
        let of = |status| {
            mark(vec![
                step("background", ToolKind::Command, status),
                step("check", ToolKind::Command, done),
            ])
        };
        assert_eq!(of(Status::Running), Some((Some("check".into()), None, 1)));
        assert_ne!(of(Status::Running), of(done));
    }

    #[test]
    fn a_server_that_needs_a_sign_in_stays_when_its_turn_folds() {
        let notice = |id: &str, sign_in: bool| {
            let mut item = Item::clone(&tool(id, "a"));
            item.kind = Kind::Notice {
                words: id.to_owned(),
                info: false,
                count: 1,
                title: None,
                sign_in,
                asks: None,
            };
            Arc::new(item)
        };
        let items = vec![
            user("ask", "a"),
            notice("needs a sign-in", true),
            tool("one", "a"),
            notice("told", false),
            tool("two", "a"),
            answer("answer", "a"),
        ];
        let view = thread(items, &[("a", RunStatus::Completed)]);
        let none = HashSet::new();
        for folds in [Folds::Segments, Folds::Turns, Folds::TurnsAndRunning] {
            let rows = rows_folded(&view, &none, false, &none, Calls::All, folds);
            let has = |key: &str| rows.iter().any(|row| row.key() == key);
            assert!(has("needs a sign-in") && has("answer"), "{folds:?}");
            assert!(!has("one") && !has("two"), "{folds:?}");
        }
    }

    #[test]
    fn a_message_sent_again_is_shown_once() {
        let mut again = Item::clone(&user("again", "b"));
        let Kind::User { retried, .. } = &mut again.kind else {
            panic!("a message");
        };
        *retried = true;
        let items = vec![
            user("ask", "a"),
            answer("first", "a"),
            Arc::new(again),
            answer("second", "b"),
        ];
        let runs = [("a", RunStatus::Failed), ("b", RunStatus::Completed)];
        assert_eq!(
            shown(&thread(items, &runs), &[]),
            ["ask", "first", "second"]
        );
    }

    #[test]
    fn steps_in_a_row_share_a_line_that_opens() {
        let items = vec![
            user("ask", "a"),
            tool("one", "a"),
            tool("two", "a"),
            answer("said", "a"),
            tool("three", "a"),
        ];
        let done = thread(items.clone(), &[("a", RunStatus::Completed)]);
        let fold = "fold:one";
        assert_eq!(
            shown(&done, &[fold]),
            ["ask", "Worked for 1.6s", "group:one", "said", "three"]
        );
        assert_eq!(
            shown(&done, &[fold, "group:one"]),
            [
                "ask",
                "Worked for 1.6s",
                "group:one",
                "one",
                "two",
                "said",
                "three"
            ]
        );
        // While it runs, what it does last stands for the steps before it.
        let mut items = items;
        items.push(tool("four", "a"));
        let running = thread(items, &[("a", RunStatus::Running)]);
        let rows = rows(&running, &HashSet::new(), false);
        assert!(matches!(rows.last(), Some(Row::Live { item, .. }) if item.id == "four"));
    }

    #[test]
    fn a_finished_turn_folds_all_but_its_answer() {
        let items = vec![
            user("ask", "a"),
            answer("first words", "a"),
            tool("tool", "a"),
            answer("answer", "a"),
            user("next", "b"),
            answer("only an answer", "b"),
        ];
        let mut thread = thread(
            items,
            &[("a", RunStatus::Completed), ("b", RunStatus::Completed)],
        );
        assert_eq!(
            shown(&thread, &[]),
            ["ask", "Worked for 2s", "answer", "next", "only an answer"]
        );
        let open = shown(&thread, &["fold:first words"]);
        assert_eq!(
            open[1..5],
            ["Worked for 2s", "first words", "tool", "answer"]
        );

        // A turn that still runs shows everything it does, under how long it has been at it.
        thread = self::thread(thread.items[..4].to_vec(), &[("a", RunStatus::Running)]);
        assert_eq!(
            shown(&thread, &[]),
            [
                "ask",
                "working",
                "first words",
                "tool",
                "answer",
                "thinking"
            ]
        );
    }

    #[test]
    fn a_stopped_turn_folds_when_the_next_one_starts() {
        let items = vec![user("ask", "a"), tool("tool", "a")];
        let stopped = ("a", RunStatus::Interrupted);
        // Nothing says that it was the user who stopped it.
        let cut = thread(items.clone(), &[stopped]);
        let rows = shown(&cut, &[]);
        assert!(rows[1].starts_with("Worked for"), "{rows:?}");
        assert_eq!(rows.len(), 2);
        let words = Kind::Stopped("Stopped by user".into());
        let items = [items, vec![item("stop", "a", words)]].concat();
        let mut alone = thread(items.clone(), &[stopped]);
        alone.runs = alone.runs.iter().cloned().map(asked_to_stop).collect();
        assert_eq!(shown(&alone, &[]), ["ask", "tool", "stop"]);
        let next = thread(items, &[stopped, ("b", RunStatus::Running)]);
        let rows = shown(&next, &[]);
        assert!(rows[1].starts_with("You stopped after"), "{rows:?}");
        assert_eq!(rows[2..], ["working", "thinking"]);
    }

    /// As a stopped subagent leaves the turn of its parent, which completes.
    #[test]
    fn a_turn_with_a_stop_in_it_folds_as_a_stopped_one_does() {
        let items = vec![user("ask", "a"), tool("tool", "a")];
        let done = ("a", RunStatus::Completed);
        let mut alone = thread(items.clone(), &[done]);
        alone.runs = alone.runs.iter().cloned().map(asked_to_stop).collect();
        assert_eq!(shown(&alone, &[]), ["ask", "tool"]);
        let mut next = thread(items, &[done, ("b", RunStatus::Running)]);
        let runs = next.runs.iter().cloned();
        next.runs = runs
            .map(|run| {
                if run.id == "a" {
                    asked_to_stop(run)
                } else {
                    run
                }
            })
            .collect();
        assert_eq!(
            shown(&next, &[]),
            ["ask", "Worked for 2s", "working", "thinking"]
        );
    }

    fn asked_to_stop(run: RunTimes) -> RunTimes {
        RunTimes {
            stop_asked: true,
            limited: false,
            ..run
        }
    }

    #[test]
    fn work_after_a_word_in_between_folds_by_itself() {
        let items = vec![
            user("ask", "a"),
            tool("tool", "a"),
            answer("so far", "a"),
            user("also", "a"),
            tool("more", "a"),
            answer("answer", "a"),
        ];
        let done = ("a", RunStatus::Completed);
        let whole = thread(items.clone(), &[done]);
        assert_eq!(
            shown(&whole, &[]),
            [
                "ask",
                "Worked for 1.6s",
                "so far",
                "also",
                "Continued for 2s",
                "answer"
            ]
        );
        // Only the turn's first line says that it was stopped.
        let mut items = items;
        items.push(item("stop", "a", Kind::Stopped("Stopped by user".into())));
        let stopped = thread(items, &[done, ("b", RunStatus::Running)]);
        let rows = shown(&stopped, &[]);
        assert!(rows[1].starts_with("You stopped after"), "{rows:?}");
        assert!(rows[4].starts_with("Continued for"), "{rows:?}");
    }

    fn by_turn(thread: &ThreadView, open: &[&str]) -> Vec<String> {
        let open = open.iter().map(|key| (*key).to_owned()).collect();
        rows_folded(
            thread,
            &open,
            false,
            &HashSet::new(),
            Calls::All,
            Folds::Turns,
        )
        .iter()
        .map(|row| match row {
            Row::Fold { label, .. } => label.clone(),
            row => row.key().to_owned(),
        })
        .collect()
    }

    #[test]
    fn a_finished_turn_has_one_line_however_often_it_was_steered() {
        let items = vec![
            user("ask", "a"),
            tool("tool", "a"),
            answer("so far", "a"),
            user("also", "a"),
            tool("more", "a"),
            answer("better", "a"),
            user("and", "a"),
            tool("last", "a"),
            answer("answer", "a"),
        ];
        let mut thread = thread(items, &[("a", RunStatus::Completed)]);
        assert_eq!(
            by_turn(&thread, &[]),
            ["ask", "also", "and", "Worked for 1.6s", "answer"]
        );
        // Opened, all of the turn stands under its line as it came.
        assert_eq!(
            by_turn(&thread, &["turn-fold:a"]),
            [
                "ask",
                "Worked for 1.6s",
                "tool",
                "so far",
                "also",
                "more",
                "better",
                "and",
                "last",
                "answer"
            ]
        );
        // One in which something was stopped, though it went on, is like any other.
        let mut runs: Vec<RunTimes> = thread.runs.iter().cloned().map(asked_to_stop).collect();
        let mut newer = runs[0].clone();
        (newer.id, newer.status) = ("b".into(), RunStatus::Running);
        runs.push(newer);
        thread.runs = runs.into();
        assert_eq!(by_turn(&thread, &[])[3], "Worked for 2s");
    }

    /// Another agent took over with the second message, whose turn was stopped.
    #[test]
    fn a_handoff_before_a_message_is_not_of_its_turn() {
        let end = || crate::context_handoff::End {
            instance: "codex".into(),
            model: None,
        };
        let line = crate::context_handoff::Line {
            from: vec![end()],
            to: end(),
        };
        let mut handoff = Item::clone(&item("handoff", "b", Kind::ContextHandoff(Box::new(line))));
        // Made long before the message was.
        (handoff.started, handoff.completed) = (Some(-300_000), Some(-300_000));
        let stopped = Kind::Stopped("Stopped by user".into());
        let mut stop = Item::clone(&item("stop", "b", stopped));
        stop.started = stop.completed;
        let items = vec![
            user("ask", "a"),
            tool("tool", "a"),
            answer("answer", "a"),
            Arc::new(handoff),
            user("again", "b"),
            tool("more", "b"),
            Arc::new(stop),
            user("on", "c"),
            answer("done", "c"),
        ];
        let runs = [
            ("a", RunStatus::Completed),
            ("b", RunStatus::Interrupted),
            ("c", RunStatus::Completed),
        ];
        let thread = thread(items, &runs);
        let expected = [
            "ask",
            "Worked for 2s",
            "answer",
            "handoff",
            "again",
            "You stopped after 2s",
            "on",
            "done",
        ];
        assert_eq!(by_turn(&thread, &[]), expected);
        assert_eq!(shown(&thread, &[]), expected);
    }

    #[test]
    fn a_step_a_later_turn_took_over_folds_where_it_stands() {
        let items = vec![
            user("ask", "a"),
            tool("early", "b"),
            answer("answer", "a"),
            user("again", "b"),
            answer("done", "b"),
        ];
        let runs = [("a", RunStatus::Completed), ("b", RunStatus::Completed)];
        let mut thread = thread(items, &runs);
        // The server says that the second message was not sent into a turn.
        let at = times::stamp(&thread.stamps, &thread.items[3]);
        thread.stamps = Arc::new(Stamps::from([("again".into(), at)]));
        let expected = ["ask", "Worked for 2s", "answer", "again", "done"];
        assert_eq!(by_turn(&thread, &[]), expected);
        assert_eq!(shown(&thread, &[]), expected);
    }

    #[test]
    fn one_line_for_a_turn_leaves_in_sight_what_waits_or_went_wrong() {
        let items = vec![
            user("ask", "a"),
            tool("tool", "a"),
            approval("waits", "a", true, 100),
            agent("broke", State::Failed),
            agent("one", State::Running),
            agent("two", State::Completed),
            answer("so far", "a"),
            user("also", "a"),
            tool("more", "a"),
            answer("answer", "a"),
            user("next", "b"),
            answer("only an answer", "b"),
        ];
        let done = RunStatus::Completed;
        let thread = thread(items, &[("a", done), ("b", done)]);
        let rows = by_turn(&thread, &[]);
        for key in ["waits", "broke", "one", "also", "answer"] {
            assert!(rows.iter().any(|row| row == key), "no {key} in {rows:?}");
        }
        assert!(
            !(rows.iter()).any(|row| ["tool", "so far", "more"].contains(&&**row)),
            "{rows:?}"
        );
        // What was only an answer has nothing to open, and no line.
        assert_eq!(rows[rows.len() - 2..], ["next", "only an answer"]);
    }

    /// Today's rule holds in both ways: what was cut off stays in sight until a newer turn begins.
    #[test]
    fn the_last_turn_keeps_its_steps_in_sight_when_it_was_stopped() {
        use RunStatus::{Completed, Interrupted};
        let items = vec![
            user("before", "z"),
            tool("old", "z"),
            answer("old answer", "z"),
            user("ask", "a"),
            tool("tool", "a"),
            answer("so far", "a"),
            user("also", "a"),
            tool("cut off", "a"),
        ];
        let steps = ["ask", "tool", "so far", "also", "cut off"];
        for (status, stop_asked) in [(Interrupted, true), (Completed, true)] {
            let ended = |runs: &[(&str, RunStatus)]| {
                let mut thread = thread(items.clone(), runs);
                let runs = thread.runs.iter().cloned();
                thread.runs = runs
                    .map(|run| RunTimes {
                        stop_asked: stop_asked && run.id == "a",
                        ..run
                    })
                    .collect();
                thread
            };
            let last = ended(&[("z", Completed), ("a", status)]);
            let rows = by_turn(&last, &[]);
            // The turn before it has its line.
            assert_eq!([&*rows[0], &*rows[2]], ["before", "old answer"]);
            assert!(rows[1].starts_with("Worked for"), "{rows:?}");
            assert_eq!(rows[3..], steps, "{status:?}");
            // One that only waits for it is no newer turn.
            let waits = ended(&[("z", Completed), ("a", status), ("b", RunStatus::Held)]);
            assert_eq!(by_turn(&waits, &[])[3..], steps, "{status:?}");

            let folded = |thread: &ThreadView, folds: Folds| {
                let none = HashSet::new();
                let rows = rows_folded(thread, &none, false, &none, Calls::All, folds);
                let keys: Vec<String> = rows.iter().map(|row| row.key().to_owned()).collect();
                let line = keys.iter().filter(|key| *key == "turn-fold:a").count();
                let has = |step: &str| keys.iter().any(|key| key == step);
                (line, has("tool"), has("cut off"))
            };
            for newer in [RunStatus::Running, Completed] {
                let next = ended(&[("z", Completed), ("a", status), ("b", newer)]);
                assert_eq!(folded(&next, Folds::Turns), (1, false, false), "{status:?}");
            }
            // "Fold each turn's work" goes by its own rule, the web app's.
            assert_eq!(folded(&last, Folds::TurnsAndRunning).0, 1, "{status:?}");
        }
    }

    /// The web app folds one that failed at once, and only its error says that it failed.
    #[test]
    fn a_turn_that_failed_last_has_its_line_and_its_error() {
        let failure = Failure {
            label: "Provider error".into(),
            detail: "The connection was lost.".into(),
            failed: true,
            limit: false,
            reset_at: None,
            verify: None,
        };
        let items = vec![
            user("ask", "a"),
            tool("tool", "a"),
            item("broke", "a", Kind::Error(failure)),
        ];
        let thread = thread(items, &[("a", RunStatus::Failed)]);
        let rows = by_turn(&thread, &[]);
        assert_eq!((&*rows[0], &*rows[2]), ("ask", "broke"));
        assert!(rows[1].starts_with("Worked for"), "{rows:?}");
        assert_eq!(rows.len(), 3);
    }

    /// The buttons of an answer come under what followed its words.
    #[test]
    fn what_follows_the_last_words_stands_before_their_buttons() {
        let items = vec![
            user("ask", "a"),
            tool("tool", "a"),
            answer("answer", "a"),
            item("stop", "a", Kind::Stopped("Run interrupted".into())),
            user("next", "b"),
            answer("done", "b"),
        ];
        let runs = [("a", RunStatus::Interrupted), ("b", RunStatus::Completed)];
        let thread = thread(items, &runs);
        let none = HashSet::new();
        let mut rows = rows_folded(&thread, &none, false, &none, Calls::All, Folds::Turns);
        meta_last(&mut rows, &thread);
        let keys: Vec<&str> = rows.iter().map(Row::key).collect();
        let expected = [
            "ask",
            "turn-fold:a",
            "answer",
            "stop",
            "assistant-meta:answer",
            "next",
            "done",
        ];
        assert_eq!(keys, expected);
    }

    /// Its message stays in the thread (`run_status` calls it held too), and no turn after it is to
    /// lose its one line for that.
    #[test]
    fn a_turn_cancelled_before_it_started_does_not_end_the_folding() {
        let items = vec![
            user("never", "a"),
            user("ask", "b"),
            tool("tool", "b"),
            answer("so far", "b"),
            user("also", "b"),
            tool("more", "b"),
            answer("answer", "b"),
        ];
        let runs = [("a", RunStatus::Held), ("b", RunStatus::Completed)];
        let rows = by_turn(&thread(items, &runs), &[]);
        assert_eq!(rows[..3], ["never", "ask", "also"]);
        assert!(rows[3].starts_with("Worked for"), "{rows:?}");
        assert_eq!(rows[4..], ["answer"]);
    }

    /// What one line for each finished turn must not take: each of these had a row before.
    #[test]
    fn one_line_for_a_turn_keeps_made_threads_and_inherited_wakes() {
        let made = |id: &str| {
            let kind = Kind::Created {
                thread: "other".into(),
                title: None,
            };
            item(id, "a", kind)
        };
        let done = RunStatus::Completed;
        let items = vec![
            user("ask", "a"),
            tool("tool", "a"),
            made("one"),
            answer("answer", "a"),
            made("two"),
            user("next", "b"),
        ];
        let made = thread(items, &[("a", done), ("b", RunStatus::Running)]);
        let line = "Worked for";
        let shut = by_turn(&made, &[]);
        assert!(shut[1].starts_with(line), "{shut:?}");
        assert_eq!(shut[2..5], ["answer", "card:one", "card:two"]);
        assert!(by_turn(&made, &["turn-fold:a"]).contains(&"one".to_owned()));

        // A fork knows none of the runs it inherited.
        let wake = Kind::Wake(crate::background::Wake {
            words: "The subagent is done".into(),
            source: "subagent".into(),
            failed: false,
            summary: String::new(),
            body: String::new(),
            child: None,
            outcome: "completed".into(),
            tasks: None,
            report: None,
            pulls: Vec::new(),
        });
        let items = vec![
            user("ask", "a"),
            tool("tool", "a"),
            answer("answer", "a"),
            item("wake", "b", wake),
            tool("more", "b"),
            answer("last", "b"),
        ];
        let mut fork = thread(items, &[]);
        let stamp = times::Stamp {
            report: Some(Arc::new(times::Report {
                outcome: "completed".into(),
                of: "subagent".into(),
                tasks: Vec::new(),
                run: Some("a".into()),
                child: None,
            })),
            ..Default::default()
        };
        fork.stamps = Arc::new(times::Stamps::from([(Arc::from("wake"), stamp)]));
        let rows = by_turn(&fork, &[]);
        assert!(rows.iter().any(|row| row == "wake"), "{rows:?}");
        let lines = rows.iter().filter(|row| row.starts_with("Worked"));
        assert_eq!(lines.count(), 2, "{rows:?}");

        // A word sent in before anything was said goes above the closed line.
        let items = vec![
            user("ask", "a"),
            tool("tool", "a"),
            user("also", "a"),
            tool("more", "a"),
            answer("answer", "a"),
        ];
        let steered = thread(items, &[("a", done)]);
        assert_eq!(by_turn(&steered, &[])[..2], ["ask", "also"]);
        let open = by_turn(&steered, &["turn-fold:a"]);
        assert_eq!(open[2..], ["tool", "also", "more", "answer"]);
    }

    /// Nothing is gathered from elsewhere in the turn: only what follows each other shares a line.
    #[test]
    fn an_opened_turn_has_each_thought_where_it_was_thought() {
        let thought = |id: &str| {
            let kind = Kind::Reasoning {
                text: format!("about {id}"),
                streaming: false,
                cut: false,
            };
            item(id, "a", kind)
        };
        let items = vec![
            user("ask", "a"),
            thought("first"),
            answer("so far", "a"),
            tool("tool", "a"),
            user("also", "a"),
            thought("second"),
            answer("better", "a"),
            thought("third"),
            answer("answer", "a"),
        ];
        let thread = thread(items, &[("a", RunStatus::Completed)]);
        let rows = by_turn(&thread, &["turn-fold:a"]);
        let steps = [
            "first", "so far", "tool", "also", "second", "better", "third", "answer",
        ];
        assert_eq!(rows[2..], steps);
    }

    /// Calls of which no attempt is known stand apart from the thoughts between them; where all
    /// tell the same, they are one line.
    #[test]
    fn a_thought_of_the_attempt_ends_the_line_of_the_calls() {
        let thought = |id: &str| {
            let kind = Kind::Reasoning {
                text: format!("about {id}"),
                streaming: false,
                cut: false,
            };
            item(id, "a", kind)
        };
        let items = vec![
            user("ask", "a"),
            tool("one", "a"),
            tool("two", "a"),
            thought("first"),
            tool("alone", "a"),
            thought("second"),
            thought("third"),
            tool("last", "a"),
            answer("answer", "a"),
        ];
        let open = ["turn-fold:a"];
        let mut thread = thread(items, &[("a", RunStatus::Completed)]);
        assert_eq!(by_turn(&thread, &open)[2..], ["group:one", "answer"]);
        let stamps = ["first", "second", "third"].map(|id| {
            let stamp = times::Stamp {
                created: Some(1_000),
                updated: Some(3_000),
                end: Some(3_000),
                made_in: Some(1),
                ..Default::default()
            };
            (Arc::from(id), stamp)
        });
        thread.stamps = Arc::new(times::Stamps::from(stamps));
        assert_eq!(
            by_turn(&thread, &open)[2..],
            [
                "group:one",
                "first",
                "alone",
                "group:second",
                "last",
                "answer"
            ]
        );
    }

    #[test]
    fn the_two_switches_choose_how_work_is_folded() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let stored = |words: &str| {
            std::fs::create_dir_all(store.folder()).unwrap();
            std::fs::write(store.folder().join("preferences.json"), words).unwrap();
            Folds::of(&store.device())
        };
        assert_eq!(Folds::of(&store.device()), Folds::Turns, "no file");
        let labs = Folds::TurnsAndRunning;
        for (words, folds) in [
            (r"{}", Folds::Turns),
            (r#"{"oneFoldPerTurn": true}"#, Folds::Turns),
            (r#"{"oneFoldPerTurn": false}"#, Folds::Segments),
            (r#"{"turnWorkFoldEnabled": false}"#, Folds::Turns),
            (r#"{"turnWorkFoldEnabled": true}"#, labs),
            (
                r#"{"oneFoldPerTurn": true, "turnWorkFoldEnabled": false}"#,
                Folds::Turns,
            ),
            (
                r#"{"oneFoldPerTurn": false, "turnWorkFoldEnabled": false}"#,
                Folds::Segments,
            ),
            (
                r#"{"oneFoldPerTurn": true, "turnWorkFoldEnabled": true}"#,
                labs,
            ),
            (
                r#"{"oneFoldPerTurn": false, "turnWorkFoldEnabled": true}"#,
                labs,
            ),
        ] {
            assert_eq!(stored(words), folds, "{words}");
        }
    }

    fn approval(id: &str, run: &str, pending: bool, since: Millis) -> Arc<Item> {
        let kind = Kind::Approval(Approval {
            request: id.into(),
            what: "command".into(),
            prompt: "rm -r data".into(),
            reason: String::new(),
            app: String::new(),
            options: None,
            still_asks: None,
            files: Vec::new(),
            waiting: Waiting {
                pending,
                since: Some(since),
                ..Waiting::default()
            },
        });
        item(id, run, kind)
    }

    #[test]
    fn a_typed_compaction_is_one_line_from_the_start() {
        let asked = |id: &str, run: &str| {
            let kind = Kind::User {
                steer: None,
                text: "/compact".into(),
                attachments: Vec::new(),
                context: serde_json::Value::Null,
                retried: false,
                author: Author::You,
                fresh: false,
                script: None,
                switch: None,
            };
            item(id, run, kind)
        };
        let compaction = |running: bool| {
            let kind = Kind::Compaction {
                words: "Context compacted".into(),
                ahead: running,
                failure: None,
                running,
            };
            item("done", "a", kind)
        };
        // The lines of the conversation, and whether something says that the turn works.
        let shown = |items: Vec<Arc<Item>>, status| {
            let rows = rows(&thread(items, &[("a", status)]), &HashSet::new(), false);
            let works = { rows.iter() }.any(|row| matches!(row, Row::Working { .. }));
            let lines = rows.iter().filter_map(|row| match row {
                Row::Item(item) => match &item.kind {
                    Kind::Compaction { words, .. } => Some(words.clone()),
                    other => Some(format!("{other:?}")),
                },
                _ => None,
            });
            (lines.collect::<Vec<_>>(), works)
        };
        let said = |words: &str| (vec![words.to_owned()], false);
        let running = RunStatus::Running;
        // Asked for, under way, and over while the turn still ends.
        let asked = asked("ask", "a");
        let only = |status| shown(vec![asked.clone()], status);
        assert_eq!(only(running), said("Compacting context"));
        assert_eq!(only(RunStatus::Failed), said("Context compaction failed"));
        let under_way = vec![asked.clone(), compaction(true)];
        assert_eq!(shown(under_way, running), said("Context compacted"));
        let ended = vec![asked.clone(), compaction(false)];
        assert_eq!(shown(ended.clone(), running), said("Context compacted"));
        // Its line stays in sight when the turn's work is folded away.
        assert_eq!(
            shown(ended, RunStatus::Completed),
            said("Context compacted")
        );
    }

    #[test]
    fn a_turn_that_waits_for_the_user_is_paused_and_keeps_the_question_in_sight() {
        let items = vec![
            user("ask", "a"),
            approval("old", "a", false, 100),
            approval("new", "a", true, 300),
        ];
        let running = thread(items.clone(), &[("a", RunStatus::Running)]);
        let paused = rows(&running, &HashSet::new(), false);
        // Under the message that began the turn, above its work.
        assert_eq!(
            paused.get(1),
            Some(&Row::Working {
                preview: None,
                since: Some(0),
                paused: Some(300),
                compacting: false,
                warnings: Vec::new(),
                history: None
            })
        );
        // Even in a turn that is over, what still waits is not folded away.
        let over = thread(
            [items, vec![answer("answer", "a")]].concat(),
            &[("a", RunStatus::Completed)],
        );
        assert_eq!(
            shown(&over, &[]),
            ["ask", "Worked for 1.6s", "new", "answer"]
        );
    }

    #[test]
    fn what_is_waited_for_and_cannot_be_shown_is_not_folded_away() {
        let mut waits = Item::clone(&item("waits", "a", Kind::Unshown));
        waits.status = Status::Running;
        let items = vec![
            user("ask", "a"),
            item("over", "a", Kind::Unshown),
            Arc::new(waits),
            answer("answer", "a"),
        ];
        let over = thread(items, &[("a", RunStatus::Completed)]);
        assert_eq!(
            shown(&over, &[]),
            ["ask", "Worked for 1.6s", "waits", "answer"]
        );
    }

    #[test]
    fn the_last_answer_of_a_turn_that_is_over_can_be_copied() {
        let items = vec![
            user("ask", "a"),
            answer("first words", "a"),
            user("also", "a"),
            answer("answer", "a"),
            user("next", "b"),
            answer("so far", "b"),
        ];
        let thread = thread(
            items,
            &[("a", RunStatus::Completed), ("b", RunStatus::Running)],
        );
        let rows = rows(&thread, &HashSet::new(), false);
        let answers: Vec<&str> = rows
            .iter()
            .filter(|row| matches!(row, Row::Answer(_)))
            .map(Row::key)
            .collect();
        // Not the earlier words of the same turn, and none of the turn that still runs.
        assert_eq!(answers, ["answer"]);
    }

    fn agent(id: &str, state: State) -> Arc<Item> {
        let kind = Kind::Agent(Box::new(Agent {
            turn: Some("turn".into()),
            state,
            ..Agent::default()
        }));
        item(id, "a", kind)
    }

    #[test]
    fn a_turn_says_that_it_thinks_while_nothing_at_its_end_moves() {
        let step = |id: &str, status| {
            let mut step = Item::clone(&tool(id, "a"));
            step.status = status;
            Arc::new(step)
        };
        let writes = item(
            "writes",
            "a",
            Kind::Assistant {
                text: "so".into(),
                streaming: true,
            },
        );
        // `Some(true)`: it waits for its subagents.
        let says = |after: Vec<Arc<Item>>, ended: bool| {
            let items = [vec![user("ask", "a")], after].concat();
            let mut view = thread(items, &[("a", RunStatus::Running)]);
            let runs = view.runs.iter().cloned();
            view.runs = runs.map(|run| RunTimes { ended, ..run }).collect();
            match rows(&view, &HashSet::new(), false).last() {
                Some(Row::Thinking { on_subagents }) => Some(*on_subagents),
                _ => None,
            }
        };
        assert_eq!(says(vec![], false), Some(false));
        assert_eq!(says(vec![answer("said", "a")], false), Some(false));
        assert_eq!(says(vec![step("no", Status::Failed)], false), Some(false));
        let helped = vec![agent("one", State::Running), answer("said", "a")];
        assert_eq!(says(helped, false), Some(true));
        let helped = vec![agent("one", State::Completed)];
        assert_eq!(says(helped, false), Some(false));
        // Something moves, the user is waited for, or the provider is done.
        assert_eq!(says(vec![writes], false), None);
        assert_eq!(says(vec![step("runs", Status::Running)], false), None);
        assert_eq!(says(vec![step("ran", Status::Done)], false), None);
        let background = vec![step("runs", Status::Running), answer("said", "a")];
        assert_eq!(says(background, false), None);
        assert_eq!(says(vec![approval("may", "a", true, 300)], false), None);
        assert_eq!(says(vec![answer("said", "a")], true), None);
    }

    #[test]
    fn a_turn_with_hidden_work_after_its_subagents_does_not_wait_for_them() {
        let says = |after: Vec<Arc<Item>>, calls| {
            let items = [vec![user("ask", "a"), agent("one", State::Running)], after].concat();
            let view = thread(items, &[("a", RunStatus::Running)]);
            let rows = rows_shown(&view, &HashSet::new(), false, &HashSet::new(), calls);
            match rows.last() {
                Some(Row::Thinking { on_subagents }) => Some(*on_subagents),
                _ => None,
            }
        };
        let ran = || vec![tool("ran", "a")];
        assert_eq!(says(ran(), Calls::HideSuccessful), Some(false));
        assert_eq!(says(vec![], Calls::HideSuccessful), Some(true));
        assert_eq!(says(vec![], Calls::Zen), Some(true));
    }

    #[test]
    fn a_long_list_of_subagents_is_cut_with_the_working_ones_first() {
        let items = vec![
            user("ask", "a"),
            agent("one", State::Completed),
            agent("two", State::Running),
            agent("three", State::Completed),
            agent("four", State::Failed),
            agent("five", State::Running),
        ];
        let running = thread(items.clone(), &[("a", RunStatus::Running)]);
        assert_eq!(
            shown(&running, &[]),
            [
                "ask", "working", "one", "two", "four", "five", "agents:a", "thinking"
            ]
        );
        assert_eq!(
            shown(&running, &["agents:a"]),
            [
                "ask", "working", "one", "two", "three", "four", "five", "agents:a", "thinking"
            ]
        );
        // Once the turn is over a large batch goes under its fold, but for what failed.
        let items = [items, vec![answer("said", "a")]].concat();
        let over = thread(items, &[("a", RunStatus::Completed)]);
        assert_eq!(
            shown(&over, &[]),
            ["ask", "Worked for 1.6s", "four", "said"]
        );
    }

    #[test]
    fn a_small_batch_of_subagents_with_one_at_work_stays_beside_the_fold() {
        let with = |second: State| {
            let items = vec![
                user("ask", "a"),
                tool("tool", "a"),
                agent("one", State::Completed),
                agent("two", second),
                answer("said", "a"),
            ];
            shown(&thread(items, &[("a", RunStatus::Completed)]), &[])
        };
        assert_eq!(
            with(State::Running),
            ["ask", "Worked for 1.6s", "one", "two", "said"]
        );
        assert_eq!(with(State::Completed), ["ask", "Worked for 1.6s", "said"]);
    }

    #[test]
    fn a_subagent_whose_thread_asks_stays_in_sight() {
        let mut one = Item::clone(&agent("one", State::Completed));
        let Kind::Agent(told) = &mut one.kind else {
            panic!("a subagent");
        };
        told.thread = Some("child".into());
        let items = vec![user("ask", "a"), Arc::new(one), answer("said", "a")];
        let thread = thread(items, &[("a", RunStatus::Completed)]);
        assert_eq!(shown(&thread, &[]), ["ask", "Worked for 1.6s", "said"]);
        let asking = HashSet::from(["child".to_owned()]);
        let rows = rows_with(&thread, &HashSet::new(), false, &asking);
        assert_eq!(rows.iter().map(Row::key).nth(1), Some("one"));
    }

    #[test]
    fn tool_calls_are_left_out_as_the_setting_says() {
        let items = vec![tool("done", "r1"), tool("more", "r1")];
        let held = thread(items, &[("r1", RunStatus::Running)]);
        let shown = |calls| {
            let rows = rows_shown(&held, &HashSet::new(), false, &HashSet::new(), calls);
            (rows.iter())
                .filter(|row| !matches!(row, Row::Working { .. } | Row::Thinking { .. }))
                .count()
        };
        assert!(shown(Calls::All) > 0);
        assert_eq!(shown(Calls::HideSuccessful), 0);
        assert_eq!(shown(Calls::HideAll), 0);
        assert_eq!(shown(Calls::Zen), 0);
        assert_eq!(Calls::of_id("zen"), Calls::Zen);
        assert_eq!(Calls::of_id("anything else"), Calls::All);
    }
}
