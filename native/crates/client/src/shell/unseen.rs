//! What a server says of its list without a word of it being drawn.
//!
//! An agent that works sends a message of its thread at each of its steps, and most say nothing but
//! that. To draw the window anew for them cost most of what the app used while nobody touched it.

use std::sync::Arc;

use super::{ShellView, ThreadRow, ThreadState};

impl ThreadRow {
    /// A run goes on and is all there is to say of it.
    fn only_works(&self) -> bool {
        // One that waits for the user may have its place by when it was written.
        matches!(self.state, ThreadState::Working | ThreadState::Starting) && self.asking.is_none()
    }

    /// This row with what `other` has of that which no list shows of a thread at work: when the
    /// server wrote it last, what a waiting change is judged by, and the agent's last words, which
    /// only the panel of a thread above it shows.
    fn with_unseen_of(&self, other: &Self) -> Self {
        let mut row = self.clone();
        row.marks.updated.clone_from(&other.marks.updated);
        row.facts.wrote_like(&other.facts);
        row.seen = Arc::clone(&other.seen);
        row.said.clone_from(&other.said);
        row
    }
}

impl ShellView {
    /// Whether whatever draws this list draws the same as for `before`. `open` are the threads
    /// that are shown: of what is under them all is seen.
    #[must_use]
    pub fn draws_as(&self, before: &Self, open: &[String]) -> bool {
        // Named one by one, so that a new field has to be thought of here.
        let Self {
            projects,
            threads,
            loaded,
            sequence: _,
            copied,
            removals,
            approving,
            questioning,
            tasks,
            lists,
            settled,
        } = self;
        *loaded == before.loaded
            && *copied == before.copied
            && *removals == before.removals
            && *lists == before.lists
            && same(approving, &before.approving)
            && same(questioning, &before.questioning)
            && same(tasks, &before.tasks)
            && same(settled, &before.settled)
            && all_same(projects, &before.projects, same)
            && all_same(threads, &before.threads, |now, was| {
                Arc::ptr_eq(now, was)
                    || (now.only_works() && was.only_works() && !self.is_under(now, open))
                        && was.with_unseen_of(now) == **now
                    || now == was
            })
    }

    fn is_under(&self, row: &ThreadRow, open: &[String]) -> bool {
        let mut parent = row.kin.parent.as_ref();
        // No family is as deep; a circle would never end.
        for _ in 0..32 {
            let Some(id) = parent else {
                return false;
            };
            if open.contains(id) {
                return true;
            }
            parent = self.thread(id).and_then(|row| row.kin.parent.as_ref());
        }
        true
    }
}

fn same<T: PartialEq>(now: &Arc<T>, before: &Arc<T>) -> bool {
    Arc::ptr_eq(now, before) || now == before
}

fn all_same<T>(now: &[T], before: &[T], same: impl Fn(&T, &T) -> bool) -> bool {
    now.len() == before.len()
        && now
            .iter()
            .zip(before)
            .all(|(now, before)| same(now, before))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Millis;

    const NOW: Millis = 1_800_000_000_000;

    fn list(change: impl Fn(&mut ThreadRow)) -> ShellView {
        let row = |id: &str, state| ThreadRow::sample(id, id, "P", state, NOW);
        let mut work = row("work", ThreadState::Working);
        change(&mut work);
        ShellView {
            threads: vec![
                Arc::new(row("rests", ThreadState::Completed)),
                Arc::new(work),
            ],
            ..ShellView::default()
        }
    }

    /// Something that a step of the agent changes.
    fn step(row: &mut ThreadRow) {
        row.marks.updated = "2026-12-24T12:00:00.000Z".to_owned();
        row.seen = Arc::from("another");
        row.said = Some(Arc::from("I look at the stairs."));
    }

    #[test]
    fn a_step_of_an_agent_is_not_drawn() {
        let mut next = list(step);
        next.sequence = Some(7);
        assert!(next.draws_as(&list(|_| ()), &["rests".to_owned()]));
    }

    #[test]
    fn a_snooze_that_is_over_makes_no_difference_once_both_have_it_ended() {
        let told = |step: fn(&mut ThreadRow)| {
            let mut told = list(step);
            let slept = ThreadRow::sample("slept", "Slept", "P", ThreadState::Completed, NOW);
            told.threads.push(Arc::new(slept.snoozed(NOW - 1)));
            told
        };
        let mut drawn = told(|_| ());
        drawn.wake(NOW);
        let mut next = told(step);
        assert!(!next.draws_as(&drawn, &[]));
        next.wake(NOW);
        assert!(next.draws_as(&drawn, &[]));
    }

    #[test]
    fn what_a_row_shows_is_drawn() {
        let changes: [fn(&mut ThreadRow); 6] = [
            |row| row.title = "Other".to_owned(),
            |row| row.at += 1,
            |row| row.state = ThreadState::NeedsApproval,
            |row| row.pinned = true,
            |row| row.glance.subagents = 2,
            |row| row.branch = None,
        ];
        for (at, change) in changes.into_iter().enumerate() {
            let next = list(|row| {
                step(row);
                change(row);
            });
            assert!(!next.draws_as(&list(|_| ()), &[]), "change {at}");
        }
    }

    #[test]
    fn the_words_of_a_subagent_are_drawn_beside_its_open_thread() {
        let under = |row: &mut ThreadRow| row.kin.parent = Some("rests".to_owned());
        let next = list(|row| {
            under(row);
            step(row);
        });
        assert!(!next.draws_as(&list(under), &["rests".to_owned()]));
        assert!(next.draws_as(&list(under), &["another".to_owned()]));
    }

    #[test]
    fn another_order_and_another_thread_are_drawn() {
        let before = list(|_| ());
        let mut next = before.clone();
        next.threads.reverse();
        assert!(!next.draws_as(&before, &[]));
        next.threads.pop();
        assert!(!next.draws_as(&before, &[]));
    }
}
