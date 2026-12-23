//! A thread as rows: what a turn did is folded away once the turn is over, as in upstream's
//! `MessagesTimeline.logic.ts`.

use std::collections::HashSet;
use std::sync::Arc;

use crate::changes;
use crate::requests::Reply;
use crate::thread::{Item, Kind, Older, RunStatus, RunTimes, ThreadView, Tool};
use crate::time::{Millis, duration};
use crate::turns::compact;
use crate::work::{self, Sign};

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// Older turns can be loaded, are under way, or failed to load.
    Older(Older),
    Item(Arc<Item>),
    /// The last thing said in a turn that is over: it has a row to copy it, and its time.
    Answer(Arc<Item>),
    /// Several steps taken one after the other, told in one line.
    Group {
        key: String,
        words: String,
        sign: Sign,
        open: bool,
        /// The last of them went wrong.
        failed: bool,
    },
    /// The same while the turn runs: the latest step stands for all of them.
    Live {
        key: String,
        item: Arc<Item>,
        open: bool,
    },
    /// One step of an opened group.
    Member(Arc<Item>),
    /// The work of a turn that is over.
    Fold {
        key: String,
        label: String,
        open: bool,
        /// The lines the turn added and removed.
        diff: Option<(u64, u64)>,
    },
    /// A turn runs; since when, and since when it has waited for the user.
    Working {
        since: Option<Millis>,
        paused: Option<Millis>,
        /// What it works at is compacting the context.
        compacting: bool,
    },
}

impl Row {
    /// The same for the same row in every list.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Older(_) => "older",
            Self::Item(item) | Self::Answer(item) | Self::Member(item) => &item.id,
            Self::Fold { key, .. } | Self::Group { key, .. } | Self::Live { key, .. } => key,
            Self::Working { .. } => "working",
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

/// `open` holds the keys of the folds the user has opened; `asks` is whether the server lists the
/// thread as waiting for an answer.
#[must_use]
#[expect(clippy::implicit_hasher, reason = "the app has one set")]
pub fn rows(thread: &ThreadView, open: &HashSet<String>, asks: bool) -> Vec<Row> {
    let mut rows = Vec::with_capacity(thread.items.len() + 2);
    if thread.older != Older::None {
        rows.push(Row::Older(thread.older));
    }
    let latest = thread
        .runs
        .iter()
        .rfind(|run| run.status != RunStatus::Held);
    // A segment is what follows one message of the user within one turn.
    let mut items = &thread.items[..];
    while let Some(first) = items.first() {
        if let Kind::User { retried, .. } = &first.kind {
            // What a retry sends again is above already, under the failed run.
            if !retried {
                rows.push(Row::Item(Arc::clone(first)));
            }
            items = &items[1..];
            continue;
        }
        // Where a fork was made stands between what is inherited and what is its own.
        if matches!(first.kind, Kind::Fork { .. }) {
            rows.push(Row::Item(Arc::clone(first)));
            items = &items[1..];
            continue;
        }
        let end = items
            .iter()
            .position(|item| item.run != first.run || matches!(item.kind, Kind::User { .. }));
        let (segment, rest) = items.split_at(end.unwrap_or(items.len()));
        items = rest;
        let run = first.run.as_ref();
        let run = run.and_then(|id| thread.runs.iter().rfind(|run| run.id == *id));
        // The next segment of the same turn, if a word in between began it.
        let goes_on = |item: &Item| item.run == first.run && first.run.is_some();
        let continued = rows.iter().rev().any(|row| match row {
            Row::Item(item) | Row::Answer(item) => {
                goes_on(item) && !matches!(item.kind, Kind::User { .. })
            }
            _ => false,
        });
        // The turn's lines stand at its first fold.
        let diff = run.filter(|_| !continued).and_then(|run| {
            changes::lines(&thread.turns, &run.id).or_else(|| edited(thread, &run.id))
        });
        segment_rows(&mut rows, segment, run, latest, continued, open, diff);
    }
    if let Some(run) = latest.filter(|run| run.status == RunStatus::Running) {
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
        rows.insert(
            at.unwrap_or(rows.len()),
            Row::Working {
                since: run.started,
                paused: paused_since(thread, asks),
                compacting: compacting(thread, &run.id),
            },
        );
    }
    // The working line speaks for a compaction until it is over.
    rows.retain(|row| {
        let running = |item: &Item| matches!(item.kind, Kind::Compaction { running: true, .. });
        !matches!(row, Row::Item(item) if running(item))
    });
    mark_answers(&mut rows, thread);
    gather(rows, thread, open)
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
    for row in rows {
        match row {
            // A thought of which nothing is known has no line.
            Row::Item(item)
                if matches!(&item.kind, Kind::Reasoning { text, streaming }
                    if text.trim().is_empty() && !streaming) => {}
            Row::Item(item) if is_step(&item) => {
                if steps.first().is_some_and(|first| first.run != item.run) {
                    push_steps(&mut gathered, &mut steps, false, open);
                }
                steps.push(item);
            }
            row => {
                push_steps(&mut gathered, &mut steps, false, open);
                gathered.push(row);
            }
        }
    }
    // What a running turn does last is shown by its latest step, unless that went wrong.
    let live = steps
        .last()
        .is_some_and(|last| at_work(last.run.as_deref()) && !work::failed(last));
    push_steps(&mut gathered, &mut steps, live, open);
    gathered
}

fn push_steps(rows: &mut Vec<Row>, steps: &mut Vec<Arc<Item>>, live: bool, open: &HashSet<String>) {
    let (Some(first), Some(last)) = (steps.first(), steps.last()) else {
        return;
    };
    if steps.len() == 1 {
        rows.extend(steps.drain(..).map(Row::Item));
        return;
    }
    let key = format!("group:{}", first.id);
    let is_open = open.contains(&key);
    rows.push(if live {
        Row::Live {
            key,
            item: Arc::clone(last),
            open: is_open,
        }
    } else {
        Row::Group {
            key,
            words: work::summary(steps),
            sign: work::group_sign(steps),
            open: is_open,
            failed: work::failed(last),
        }
    });
    if is_open {
        rows.extend(steps.drain(..).map(Row::Member));
    }
    steps.clear();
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

fn segment_rows(
    rows: &mut Vec<Row>,
    segment: &[Arc<Item>],
    run: Option<&RunTimes>,
    latest: Option<&RunTimes>,
    continued: bool,
    open: &HashSet<String>,
    diff: Option<(u64, u64)>,
) {
    let all = |rows: &mut Vec<Row>| rows.extend(segment.iter().cloned().map(Row::Item));
    let is_latest = run.is_some() && run.map(|run| &run.id) == latest.map(|run| &run.id);
    let is_over = run.is_none_or(|run| match run.status {
        RunStatus::Completed => true,
        // A stopped turn stays open until there is a newer one.
        RunStatus::Interrupted | RunStatus::Failed => !is_latest,
        _ => false,
    });
    let streams = segment.iter().any(|item| {
        matches!(
            item.kind,
            Kind::Assistant {
                streaming: true,
                ..
            }
        )
    });
    if !is_over || streams {
        return all(rows);
    }
    // The last thing said is the answer. What failed stays in sight.
    let answer = segment
        .iter()
        .rposition(|item| matches!(item.kind, Kind::Assistant { .. }));
    let hides = |index: usize| {
        let waits = match &segment[index].kind {
            Kind::Approval(approval) => approval.waiting.pending,
            Kind::Question(asked) => asked.waiting.pending,
            _ => false,
        };
        let stays = matches!(
            segment[index].kind,
            Kind::Error(_) | Kind::Plan { .. } | Kind::Compaction { .. }
        );
        let work = !waits && !stays;
        work && answer.is_none_or(|answer| index < answer)
    };
    if !(0..segment.len()).any(hides) {
        return all(rows);
    }
    let key = format!("fold:{}", segment[0].id);
    let is_open = open.contains(&key);
    let label = fold_label(segment, run, continued);
    rows.push(Row::Fold {
        key,
        label,
        open: is_open,
        diff,
    });
    for (index, item) in segment.iter().enumerate() {
        if is_open || !hides(index) {
            rows.push(Row::Item(Arc::clone(item)));
        }
    }
}

fn fold_label(segment: &[Arc<Item>], run: Option<&RunTimes>, continued: bool) -> String {
    let from_items = || {
        let start = segment.iter().filter_map(|item| item.started).min()?;
        let end = segment.iter().filter_map(|item| item.completed).max()?;
        Some(end - start)
    };
    let from_run = |run: &RunTimes| Some(run.completed? - run.started?);
    let took = match run {
        Some(run) if !continued => from_run(run).or_else(from_items),
        _ => from_items(),
    };
    let stopped = run.is_some_and(|run| run.status == RunStatus::Interrupted);
    let (verb, alone) = match (stopped, continued) {
        (true, _) => ("You stopped after", "You stopped this response"),
        (_, true) => ("Continued for", "Continued"),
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
    use crate::requests::{Approval, Waiting};
    use crate::thread::{Status, ToolKind};

    fn item(id: &str, run: &str, kind: Kind) -> Arc<Item> {
        Arc::new(Item {
            id: id.into(),
            run: Some(run.into()),
            status: Status::Done,
            started: Some(1_000),
            completed: Some(3_000),
            kind,
            message: None,
        })
    }

    fn user(id: &str, run: &str) -> Arc<Item> {
        let kind = Kind::User {
            text: id.into(),
            attachments: Vec::new(),
            context: serde_json::Value::Null,
            retried: false,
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
        });
        item(id, run, kind)
    }

    fn thread(items: Vec<Arc<Item>>, runs: &[(&str, RunStatus)]) -> ThreadView {
        ThreadView {
            context: None,
            turns: Arc::default(),
            origins: Arc::default(),
            id: "t".into(),
            items: items.into(),
            runs: runs
                .iter()
                .map(|(id, status)| RunTimes {
                    id: (*id).into(),
                    status: *status,
                    started: Some(0),
                    completed: (*status != RunStatus::Running).then_some(1_600),
                })
                .collect(),
            older: Older::None,
            loaded: true,
            problem: None,
            queued: std::sync::Arc::default(),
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
            ["ask", "Worked for 1.6s", "answer", "next", "only an answer"]
        );
        let open = shown(&thread, &["fold:first words"]);
        assert_eq!(
            open[1..5],
            ["Worked for 1.6s", "first words", "tool", "answer"]
        );

        // A turn that still runs shows everything it does, under how long it has been at it.
        thread = self::thread(thread.items[..4].to_vec(), &[("a", RunStatus::Running)]);
        assert_eq!(
            shown(&thread, &[]),
            ["ask", "working", "first words", "tool", "answer"]
        );
    }

    #[test]
    fn a_stopped_turn_folds_when_the_next_one_starts() {
        let items = vec![user("ask", "a"), tool("tool", "a")];
        let stopped = ("a", RunStatus::Interrupted);
        let alone = thread(items.clone(), &[stopped]);
        assert_eq!(shown(&alone, &[]), ["ask", "tool"]);
        let next = thread(items, &[stopped, ("b", RunStatus::Running)]);
        assert_eq!(
            shown(&next, &[]),
            ["ask", "You stopped after 1.6s", "working"]
        );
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
        let thread = thread(items, &[("a", RunStatus::Completed)]);
        assert_eq!(
            shown(&thread, &[]),
            [
                "ask",
                "Worked for 1.6s",
                "so far",
                "also",
                "Continued for 2s",
                "answer"
            ]
        );
    }

    fn approval(id: &str, run: &str, pending: bool, since: Millis) -> Arc<Item> {
        let kind = Kind::Approval(Approval {
            request: id.into(),
            what: "command".into(),
            prompt: "rm -r data".into(),
            reason: String::new(),
            app: String::new(),
            options: None,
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
    fn a_compaction_shows_as_work_until_it_is_over_and_then_as_a_line() {
        let asked = |id: &str, run: &str| {
            let kind = Kind::User {
                text: "/compact".into(),
                attachments: Vec::new(),
                context: serde_json::Value::Null,
                retried: false,
            };
            item(id, run, kind)
        };
        let compaction = |running: bool| {
            let kind = Kind::Compaction {
                words: "Context compacted".into(),
                failure: None,
                running,
            };
            item("done", "a", kind)
        };
        let shown = |items: Vec<Arc<Item>>, status| {
            let rows = rows(&thread(items, &[("a", status)]), &HashSet::new(), false);
            let compacting = rows.iter().find_map(|row| match row {
                Row::Working { compacting, .. } => Some(*compacting),
                _ => None,
            });
            (rows.iter().any(|row| row.key() == "done"), compacting)
        };
        let running = RunStatus::Running;
        // Asked for, under way, and over while the turn still ends.
        let asked = asked("ask", "a");
        assert_eq!(shown(vec![asked.clone()], running), (false, Some(true)));
        let under_way = vec![asked.clone(), compaction(true)];
        assert_eq!(shown(under_way, running), (false, Some(true)));
        let ended = vec![asked, compaction(false)];
        assert_eq!(shown(ended.clone(), running), (true, Some(false)));
        // Its line stays in sight when the turn's work is folded away.
        assert_eq!(shown(ended, RunStatus::Completed), (true, None));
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
                since: Some(0),
                paused: Some(300),
                compacting: false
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
}
