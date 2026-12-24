//! When the times on the rows of the thread list read differently.
//!
//! Each change builds the window anew, so the rows change together: those that count seconds at
//! each whole second, all others at each tenth second, and those that nobody sees not at all.

use talia_native_client::glance;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::threads::snooze::wake_label_changes_in;
use talia_native_client::time::{Millis, age_changes_in, working_changes_in};

use super::{App, Main, Server, folders, tidy};

const SECOND: Millis = 1_000;
const TOGETHER: Millis = 10 * SECOND;

/// The first whole `step` that is not before `at`.
fn whole(at: Millis, step: Millis) -> Millis {
    at + (-at).rem_euclid(step)
}

/// When what a row says of its time is drawn anew, for a window drawn at `now`.
fn changes_at(row: &ThreadRow, seen: bool, now: Millis) -> Option<Millis> {
    if let Some(snooze) = &row.snooze {
        // It wakes to the moment, also under a closed heading.
        let wakes = snooze.until.max(now + 1);
        return Some(if seen {
            now + wake_label_changes_in(snooze.until, now)
        } else {
            wakes
        });
    }
    if !seen {
        return None;
    }
    let Some(since) = glance::shown(row, None).since else {
        return Some(whole(now + age_changes_in(row.at, now), TOGETHER));
    };
    let left = working_changes_in(now - since);
    let step = if now - since < 60 * SECOND {
        SECOND
    } else {
        TOGETHER
    };
    Some(whole(now + left, step))
}

impl App {
    /// The soonest change of a time on a row, of all servers: one list has the threads of all.
    pub(super) fn labels_change_at(&self, front: &Main) -> Option<Millis> {
        if matches!(front.server, Server::Scripted(_)) {
            return None;
        }
        // Whatever else lists threads lists those of closed shelves too.
        let everywhere = front.page().is_some()
            || front.palette().is_some()
            || front.settings_page().is_some()
            || !front.thread_query().is_empty();
        let shelved = tidy::working_shelf(front) || front.lists_short();
        let foldered = folders::on(front) && !front.lists_short();
        let open = [Section::Working, Section::Snoozed, Section::Settled]
            .map(|section| (section, front.shelf_open_here(section)));
        let seen = |main: &Main, row: &ThreadRow| {
            let shown = match row.section {
                Section::Active => true,
                Section::Unlisted => false,
                Section::Working if !shelved => true,
                section => foldered || open.contains(&(section, true)),
            };
            // A closed shelf shows the open thread's own row.
            shown || everywhere || main.thread_id() == Some(row.id.as_str())
        };
        { std::iter::once(front).chain(self.machines.parked_screens()) }
            .flat_map(|main| main.view.shell.threads.iter().map(move |row| (main, row)))
            .filter_map(|(main, row)| changes_at(row, seen(main, row), self.now))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use talia_native_client::shell::ThreadState;

    /// A quarter past a whole second.
    const NOW: Millis = 1_800_000_000_250;

    fn row(state: ThreadState, before: Millis) -> ThreadRow {
        ThreadRow::sample("a", "A", "P", state, NOW - before)
    }

    /// How often the window is built for these rows in the next minute.
    fn builds(rows: &[ThreadRow], seen: bool) -> usize {
        let mut now = NOW;
        let next = |now| {
            { rows.iter() }
                .filter_map(|row| changes_at(row, seen, now))
                .min()
        };
        let times = std::iter::from_fn(|| {
            now = next(now)?;
            (now <= NOW + 60 * SECOND).then_some(())
        });
        times.count()
    }

    #[test]
    fn many_ages_change_together() {
        let ages: Vec<_> = (0..200)
            .map(|at| row(ThreadState::Completed, 90 * SECOND + at * 313))
            .collect();
        assert_eq!(builds(&ages, true), 6);
        let work: Vec<_> = (0..200)
            .map(|at| row(ThreadState::Working, 90 * SECOND + at * 313))
            .collect();
        assert_eq!(builds(&work, true), 6);
    }

    #[test]
    fn many_that_count_seconds_change_once_a_second() {
        let young: Vec<_> = (0..20)
            .map(|at| row(ThreadState::Working, at * 37))
            .collect();
        assert_eq!(builds(&young, true), 60);
    }

    #[test]
    fn what_nobody_sees_builds_nothing_but_wakes_in_time() {
        let young = [row(ThreadState::Working, 0), row(ThreadState::Completed, 0)];
        assert_eq!(builds(&young, false), 0);
        let until = NOW + 25 * SECOND + 7;
        let snoozed = row(ThreadState::Completed, 0).snoozed(until);
        assert_eq!(changes_at(&snoozed, false, NOW), Some(until));
    }

    #[test]
    fn a_time_is_never_drawn_before_it_changes_nor_ten_seconds_late() {
        for before in (0..200 * SECOND).step_by(777) {
            for state in [ThreadState::Working, ThreadState::Completed] {
                let row = row(state, before);
                let left = if state == ThreadState::Working {
                    working_changes_in(before)
                } else {
                    age_changes_in(row.at, NOW)
                };
                let late = changes_at(&row, true, NOW).unwrap() - NOW - left;
                assert!((0..TOGETHER).contains(&late), "{before}: {late}");
            }
        }
    }
}
