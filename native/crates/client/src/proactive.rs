//! "Open subagents, pull requests, and changes panels proactively" (`useProactivePanels.ts`):
//! when a panel of a thread opens without being asked for.
//!
//! What the person opened, closed or went to since a turn began wins; and what was once offered
//! is not offered again, so that a closed tab stays closed.

use std::collections::{HashMap, HashSet};

use crate::changes::Turn;

/// The switch of the page, off unless it is set.
pub const KEY: &str = "proactivePanelsEnabled";

/// Changes of a turn that are worth showing: this many files, or this many lines.
const FILES: u64 = 3;
const LINES: u64 = 50;

/// A thread as it is when it is looked at.
#[derive(Clone, Debug, Default)]
pub struct Seen<'a> {
    pub thread: &'a str,
    /// The run of the turn that is under way.
    pub running: Option<&'a str>,
    /// The latest run, where it came to its end well.
    pub completed: Option<&'a str>,
    pub turns: &'a [Turn],
    /// The thread's subagents, and whether one of them is at work.
    pub subagents: Vec<&'a str>,
    pub subagents_active: bool,
    /// The pull requests linked to it, as `host/repository#number`, in order.
    pub pulls: Vec<String>,
    /// What is open beside the thread and which of it is shown: a change of it is the person's.
    pub beside: String,
    /// The changes or a pull request are on the screen, which a turn's changes leave there.
    pub reading: bool,
}

/// What opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Subagents,
    /// The list of the thread's pull requests.
    Pulls,
    /// The only one of them.
    Pull,
    /// The changes.
    Diff,
}

/// What was offered in a thread, kept while the app runs.
#[derive(Debug, Default)]
struct Offered {
    pulls: Option<String>,
    subagents: HashSet<String>,
    diff: Option<String>,
}

/// What a pane saw of its thread the last time.
#[derive(Debug)]
pub struct Watch {
    thread: String,
    /// None: the thread has not been looked at with its turn over or under way.
    running: Option<Option<String>>,
    pulls: Option<String>,
    subagents: Option<String>,
    /// The latest turn that was seen to run.
    turn: Option<String>,
    /// What was beside the thread when that turn began, or when the thread came up.
    beside: String,
}

/// What was offered, over all threads.
#[derive(Debug, Default)]
pub struct Offers(HashMap<String, Offered>);

impl Offers {
    /// What to open now, and the pane's memory of the thread. `has` says whether the thread has
    /// a tab of it already. Call it only for a thread that is loaded.
    pub fn look(
        &mut self,
        watch: &mut Option<Watch>,
        seen: &Seen,
        has: impl Fn(Open) -> bool,
    ) -> Option<Open> {
        if { watch.as_ref() }.is_none_or(|watch| watch.thread != seen.thread) {
            *watch = Some(Watch {
                thread: seen.thread.to_owned(),
                running: None,
                pulls: None,
                subagents: None,
                turn: None,
                beside: seen.beside.clone(),
            });
        }
        let watch = watch.as_mut()?;
        if let Some(run) = seen.running
            && watch.turn.as_deref() != Some(run)
        {
            watch.turn = Some(run.to_owned());
            watch.beside.clone_from(&seen.beside);
        }
        let untouched = watch.beside == seen.beside;
        let offered = self.0.entry(seen.thread.to_owned()).or_default();

        let pulls = (!seen.pulls.is_empty()).then(|| seen.pulls.join(" "));
        let mut ids = seen.subagents.clone();
        ids.sort_unstable();
        let subagents = (!ids.is_empty()).then(|| ids.join(" "));
        let new_pulls = pulls.is_some() && pulls != watch.pulls;
        let new_subagents = subagents.is_some() && subagents != watch.subagents;
        // While a subagent works, the link waits for it.
        let link_waits = new_pulls && seen.subagents_active;
        if !link_waits {
            watch.pulls.clone_from(&pulls);
        }
        watch.subagents = subagents;

        let mut open = None;
        if new_subagents
            && (seen.subagents_active || pulls.is_none())
            && ids.iter().any(|id| !offered.subagents.contains(*id))
        {
            offered
                .subagents
                .extend(ids.iter().map(|&id| id.to_owned()));
            open = (untouched && !has(Open::Subagents)).then_some(Open::Subagents);
        }
        if open.is_none() && new_pulls && !link_waits && offered.pulls != pulls {
            offered.pulls.clone_from(&pulls);
            let which = if seen.pulls.len() > 1 {
                Open::Pulls
            } else {
                Open::Pull
            };
            open = (untouched && !has(which)).then_some(which);
        }

        // A turn that has just ended, or the latest one of a thread that has just come up.
        let ended = seen.completed.filter(|run| {
            seen.running.is_none()
                && watch
                    .running
                    .as_ref()
                    .is_none_or(|before| before.as_deref() == Some(*run))
        });
        let quiet = !seen.subagents_active && pulls.is_none();
        let turn = ended.filter(|_| quiet).map(|run| {
            let turn = seen.turns.iter().find(|turn| turn.run == run);
            (run, turn.filter(|turn| turn.ready))
        });
        // Its changes may come after its end; a subagent may still work.
        let waits = turn.is_some_and(|(_, turn)| turn.is_none())
            || link_waits
            || ended.is_some() && seen.subagents_active && pulls.is_none();
        if !waits {
            watch.running = Some(seen.running.map(str::to_owned));
        }
        if let Some((run, Some(turn))) = turn {
            let totals = turn.totals;
            let large = totals.count >= FILES || totals.additions + totals.deletions >= LINES;
            if large && offered.diff.as_deref() != Some(run) {
                offered.diff = Some(run.to_owned());
                if untouched && !seen.reading {
                    open = Some(Open::Diff);
                }
            }
        }
        open
    }

    /// The panel that was opened by itself is not the person's doing.
    pub fn opened(watch: &mut Option<Watch>, beside: String) {
        if let Some(watch) = watch {
            watch.beside = beside;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::Totals;

    fn turn(run: &str, count: u64, lines: u64) -> Turn {
        Turn {
            run: run.to_owned(),
            ordinal: 1,
            ready: true,
            totals: Totals {
                count,
                additions: lines,
                deletions: 0,
            },
            completed: None,
            files: Vec::new(),
            cut: false,
        }
    }

    fn seen<'a>(
        running: Option<&'a str>,
        completed: Option<&'a str>,
        turns: &'a [Turn],
    ) -> Seen<'a> {
        Seen {
            thread: "a",
            running,
            completed,
            turns,
            ..Seen::default()
        }
    }

    #[test]
    fn a_turn_of_three_files_or_fifty_lines_opens_its_changes_when_it_ends() {
        for (count, lines, open) in [
            (3, 0, Some(Open::Diff)),
            (1, 50, Some(Open::Diff)),
            (2, 49, None),
        ] {
            let (mut offers, mut watch) = (Offers::default(), None);
            let turns = [turn("r", count, lines)];
            let running = seen(Some("r"), None, &[]);
            assert_eq!(offers.look(&mut watch, &running, |_| false), None);
            // The checkpoint comes after the end.
            let early = seen(None, Some("r"), &[]);
            assert_eq!(offers.look(&mut watch, &early, |_| false), None);
            let ended = seen(None, Some("r"), &turns);
            assert_eq!(offers.look(&mut watch, &ended, |_| false), open);
            // Once only.
            assert_eq!(offers.look(&mut watch, &ended, |_| false), None);
        }
    }

    #[test]
    fn what_the_person_did_beside_the_thread_since_the_turn_began_wins() {
        let (mut offers, mut watch) = (Offers::default(), None);
        let turns = [turn("r", 5, 5)];
        let mut running = seen(Some("r"), None, &[]);
        running.beside = "files".to_owned();
        assert_eq!(offers.look(&mut watch, &running, |_| false), None);
        let ended = seen(None, Some("r"), &turns);
        assert_eq!(offers.look(&mut watch, &ended, |_| false), None);
    }

    #[test]
    fn links_and_subagents_open_their_panels_once() {
        let (mut offers, mut watch) = (Offers::default(), None);
        let mut thread = seen(None, None, &[]);
        thread.pulls = vec!["h/o/r#1".to_owned()];
        assert_eq!(
            offers.look(&mut watch, &thread, |_| false),
            Some(Open::Pull)
        );
        assert_eq!(offers.look(&mut watch, &thread, |_| false), None);
        thread.pulls.push("h/o/r#2".to_owned());
        assert_eq!(
            offers.look(&mut watch, &thread, |_| false),
            Some(Open::Pulls)
        );
        thread.subagents = vec!["s1"];
        thread.subagents_active = true;
        assert_eq!(
            offers.look(&mut watch, &thread, |_| false),
            Some(Open::Subagents)
        );
        // Another thread and back: nothing again.
        let other = Seen {
            thread: "b",
            ..Seen::default()
        };
        assert_eq!(offers.look(&mut watch, &other, |_| false), None);
        assert_eq!(offers.look(&mut watch, &thread, |_| false), None);
    }
}
