//! When the times on the rows of the thread list read differently.
//!
//! Each change builds the window anew, so the rows change together: those that count seconds at
//! each whole second, all others at each tenth second, and those that nobody sees not at all.

use talia_native_client::glance;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::thread::ThreadView;
use talia_native_client::thread::agent::Alone;
use talia_native_client::threads::snooze::wake_label_changes_in;
use talia_native_client::time::{Millis, age_changes_in, working_changes_in};
use talia_native_client::timeline::Row;

use super::right::Surface;
use super::{App, Main, Server, folders, tidy};
use crate::title_light;

const SECOND: Millis = 1_000;
const TOGETHER: Millis = 10 * SECOND;

/// The first whole `step` that is not before `at`.
fn whole(at: Millis, step: Millis) -> Millis {
    at + (-at).rem_euclid(step)
}

/// When a row is drawn anew for the time alone, in a window drawn at `now`.
fn changes_at(row: &ThreadRow, seen: bool, now: Millis) -> Option<Millis> {
    let light = title_light::ends_at(row).filter(|end| seen && *end > now);
    light.into_iter().chain(says_at(row, seen, now)).min()
}

/// When what it says of its time is.
fn says_at(row: &ThreadRow, seen: bool, now: Millis) -> Option<Millis> {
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
        let screens = || std::iter::once(front).chain(self.machines.parked_screens());
        let mut shelves = Shelves::of(front);
        // What a task asks on one server takes the thread that gave it, on another, off its shelf.
        shelves.all |= screens().any(|main| main.view.shell.tasks_ask());
        screens()
            .filter_map(|main| {
                let open = main.of_all_panes(|main| main.thread_id().map(str::to_owned));
                let open: Vec<String> = open.into_iter().flatten().collect();
                let groups = main.draws_groups();
                let shell = main.listed_shell();
                { shell.threads.iter() }
                    .filter_map(|row| {
                        // A closed shelf shows the open thread's own row, and its page says when it
                        // wakes.
                        let seen = shelves.show(row, groups) || open.contains(&row.id);
                        changes_at(row, seen, self.now)
                    })
                    .min()
            })
            .min()
    }
}

/// Which rows the window has in sight.
struct Shelves {
    /// Also those of closed shelves.
    all: bool,
    open: [(Section, bool); 3],
}

impl Shelves {
    fn of(front: &Main) -> Self {
        let short = front.lists_short();
        // What runs is in the list where there is no Working section.
        let unshelved = !short && !tidy::working_shelf(front);
        Self {
            // Whatever else lists threads lists those of closed shelves too.
            all: front.page().is_some()
                || front.palette().is_some()
                || front.settings_page().is_some()
                || !front.thread_query().is_empty()
                || folders::on(front) && !short,
            open: [
                (
                    Section::Working,
                    unshelved || front.shelf_open_here(Section::Working),
                ),
                (Section::Snoozed, front.shelf_open_here(Section::Snoozed)),
                (Section::Settled, front.shelf_open_here(Section::Settled)),
            ],
        }
    }

    /// Whether the row is in sight. `groups`: its server has thread groups on.
    fn show(&self, row: &ThreadRow, groups: bool) -> bool {
        self.all
            || match row.section {
                Section::Active => true,
                Section::Unlisted => false,
                // One in a group stays with it while it works (`thread_groups::in_place`).
                Section::Working if groups && row.group.is_some() => true,
                section => self.open.contains(&(section, true)),
            }
    }
}

impl Main {
    /// Whether a thread in a tab or beside a workflow says how long it has been working.
    #[must_use]
    pub fn counts_beside(&self) -> bool {
        let counts = |rows: &[Row]| {
            { rows.iter() }.any(|row| {
                matches!(
                    row,
                    Row::Working {
                        since: Some(_),
                        paused: None,
                        ..
                    }
                )
            })
        };
        // The bar of a subagent of the agent's own program counts how long that works.
        let alone = |view: Option<&ThreadView>| {
            view.is_some_and(|view| {
                view.alone.as_ref().is_some_and(Alone::is_live) && {
                    self.view.shell.thread(&view.id)
                }
                .is_some_and(|row| row.runs_under.is_some())
            })
        };
        let of_pane = |main: &Self| match main.surface() {
            Some(Surface::Linked {
                machine, thread, ..
            }) => {
                let read = main.linked(machine, thread);
                read.is_some_and(|read| counts(read.rows(main.pane()))) || alone(main.thread())
            }
            _ => alone(main.thread()),
        };
        self.shown_beside().any(|thread| {
            self.side_chat(&thread)
                .is_some_and(|chat| counts(&chat.rows) || alone(chat.view()))
        }) || self.of_all_panes(of_pane).contains(&true)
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
    fn a_thread_at_work_in_a_group_is_in_sight_under_a_closed_shelf() {
        let shelves = Shelves {
            all: false,
            open: [Section::Working, Section::Snoozed, Section::Settled].map(|one| (one, false)),
        };
        let mut works = row(ThreadState::Working, 0);
        works.section = Section::Working;
        assert!(!shelves.show(&works, true));
        works.group = Some(Default::default());
        assert!(shelves.show(&works, true));
        assert!(!shelves.show(&works, false), "its server has groups off");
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
    fn the_light_over_a_title_that_never_comes_goes_out_in_time() {
        // Its age reads differently in an hour.
        let mut asked = row(ThreadState::Completed, 3_600 * SECOND);
        asked.retitling = true;
        asked.retitling_since = Some(NOW - 179 * SECOND);
        assert!(title_light::runs(&asked, NOW));
        assert_eq!(changes_at(&asked, true, NOW), Some(NOW + SECOND));
        assert!(!title_light::runs(&asked, NOW + SECOND));
        assert!(changes_at(&asked, true, NOW + SECOND) > Some(NOW + 60 * SECOND));
        assert!(changes_at(&asked, false, NOW).is_none());
        // Of an answered one nothing is left.
        asked.retitling = false;
        assert!(changes_at(&asked, true, NOW) > Some(NOW + SECOND));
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
