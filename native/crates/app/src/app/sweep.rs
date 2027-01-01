//! Settle, Un-settle and Wake for several threads: press the button of a row and pull over the
//! others (`startActionSweep`). The rows from that one to the one the pointer is at are marked with
//! what is done, those of the same section and no others; going back lets them out again. Letting go
//! does it to the marked ones. Escape gives it up, and beside the list nothing is marked, so that
//! letting go there does nothing.
//!
//! A marked thread gets what a press of its own button does, and only one that has that button is
//! marked. What the server refuses alone it refuses here too: to settle a thread that is running.

use std::collections::HashMap;
use std::sync::Arc;

use talia_native_client::shell::inbox::Kind;
use talia_native_client::shell::short_drag::Verb;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::threads::actions::RowAction;
use talia_native_client::tidy::Pick;

use super::short_list::{self, Line};
use super::{App, Main, tidy};

/// What a person sees as one section of the list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Within {
    Cards { section: Section, pinned: bool },
    Short(Kind),
}

/// A pull that goes on.
pub(crate) struct Sweep {
    action: RowAction,
    /// The key of the row whose button was pressed, and that row.
    key: String,
    from: Pick,
    within: Within,
    /// Those that letting go now does it to.
    marked: Vec<Pick>,
}

/// The one of the three that the button of this row does.
pub(crate) fn action_of(row: &ThreadRow) -> Option<RowAction> {
    match row.section {
        Section::Snoozed => Some(RowAction::Wake),
        Section::Settled => Some(RowAction::Unsettle),
        _ => (!row.settled).then_some(RowAction::Settle),
    }
}

/// The rows from one to the other, whichever stands above, that can be marked
/// (`resolveSidebarSweepKeys`).
fn between<T>(rows: &[T], from: usize, to: usize, can: impl Fn(&T) -> bool) -> Vec<&T> {
    let (first, last) = (from.min(to), from.max(to));
    let rows = rows.get(first..=last).unwrap_or_default();
    rows.iter().filter(|row| can(row)).collect()
}

/// A row of the list where it stands in the window.
struct Stands {
    key: String,
    pick: Pick,
    within: Within,
    action: Option<RowAction>,
    top: f32,
}

impl App {
    /// The rows of threads that are drawn, from the top.
    fn standing(&self, main: &Main) -> Vec<Stands> {
        let of = |server: &Arc<str>, row: &ThreadRow, within| {
            let screen = self.server_screen(server)?;
            // Nothing can be done yet to one that is being started.
            if screen.starting_row(&row.id).is_some() {
                return None;
            }
            // One that is on its way out has no button.
            let action = action_of(row).filter(|_| !screen.is_deleting(&row.id));
            let pick = Pick {
                server: Arc::clone(server),
                thread: row.id.clone(),
            };
            Some((pick, within, action))
        };
        let mut known = HashMap::new();
        if short_list::on(main) {
            let short = self.short_list(main);
            for line in short.lines.iter() {
                if let Line::Thread { at, kind, .. } = line
                    && let Some(it) = short.threads.get(*at)
                {
                    let row = of(&it.server, &it.row, Within::Short(*kind));
                    known.insert(it.key.clone(), row);
                }
            }
        } else {
            for it in self.drawn_rows(main) {
                let within = Within::Cards {
                    section: it.row.section,
                    pinned: it.pinned,
                };
                let row = of(&it.server, &it.row, within);
                known.insert(it.key.clone(), row);
            }
        }
        { self.rows.laid().into_iter() }
            .filter_map(|laid| {
                let (pick, within, action) = known.remove(&*laid.of)??;
                Some(Stands {
                    key: laid.of.to_string(),
                    pick,
                    within,
                    action,
                    top: laid.top,
                })
            })
            .collect()
    }

    /// The button of this row was pressed and the pointer went on.
    pub(crate) fn begin_sweep(&mut self, server: &str, thread: &str, action: RowAction) {
        let from = Pick::new(server, thread);
        let Some(main) = self.main() else { return };
        let rows = self.standing(main);
        let Some(row) = rows.into_iter().find(|row| row.pick == from) else {
            return;
        };
        self.carry(true);
        self.sweep = Some(Sweep {
            action,
            key: row.key,
            marked: vec![from.clone()],
            from,
            within: row.within,
        });
    }

    /// The pointer is there. Whether other rows are marked now.
    pub(crate) fn sweep_to(&mut self, point: [f32; 2]) -> bool {
        let (Some(sweep), Some(main)) = (&self.sweep, self.main()) else {
            return false;
        };
        let marked = if self.beside_list(point[0]) {
            Vec::new()
        } else {
            let rows = self.standing(main);
            let [_, top, _, height] = self.rows.window();
            let y = point[1].min(top + height - 1.0).max(top);
            // The last row that begins above it (`sidebarThreadKeyAtY`).
            let below = rows.iter().take_while(|row| row.top <= y).count();
            let to = below.saturating_sub(1);
            let from = rows.iter().position(|row| row.pick == sweep.from);
            let can = |row: &Stands| row.within == sweep.within && row.action == Some(sweep.action);
            from.map_or_else(Vec::new, |from| {
                let marked = between(&rows, from, to, can).into_iter();
                marked.map(|row| row.pick.clone()).collect()
            })
        };
        let changed = marked != sweep.marked;
        if let Some(sweep) = &mut self.sweep {
            sweep.marked = marked;
        }
        changed
    }

    /// Left or right of the list. Above and below it the first and the last row in sight count.
    fn beside_list(&self, x: f32) -> bool {
        let [left, _, wide, _] = self.rows.window();
        x < left || x > left + wide
    }

    /// Nothing is done.
    pub(crate) fn give_up_sweep(&mut self) {
        if self.sweep.take().is_some() {
            self.carry(false);
        }
    }

    /// It was let go there: what is marked is done.
    pub(crate) fn end_sweep(&mut self, point: [f32; 2]) {
        let beside = self.beside_list(point[0]);
        let Some(sweep) = self.sweep.take() else {
            return;
        };
        self.carry(false);
        let Some(main) = self.main().filter(|_| !beside) else {
            return;
        };
        // What a server said since may have taken one of them elsewhere.
        let rows = self.standing(main);
        let still = |pick: &Pick| {
            rows.iter().any(|row| {
                row.pick == *pick && row.within == sweep.within && row.action == Some(sweep.action)
            })
        };
        let mut picks = sweep.marked;
        picks.retain(still);
        tidy::swept(self, &picks, sweep.action);
    }

    /// Rows are being pulled over: none lights up under the pointer or shows its buttons.
    pub(crate) fn is_sweeping(&self) -> bool {
        self.sweep.is_some()
    }

    /// Whether the pointer passes over this line of the list as if it were not there. The row that
    /// was pressed holds the pointer.
    pub(crate) fn passes_over(&self, key: &str) -> bool {
        self.sweep.as_ref().is_some_and(|sweep| sweep.key != key)
    }

    /// What letting go does to this thread, while it is marked.
    pub(crate) fn swept(&self, server: &str, thread: &str) -> Option<Verb> {
        let sweep = self.sweep.as_ref()?;
        let mut marked = sweep.marked.iter();
        marked.find(|pick| *pick.server == *server && pick.thread == thread)?;
        match sweep.action {
            RowAction::Settle => Some(Verb::Settle),
            RowAction::Unsettle => Some(Verb::Unsettle),
            RowAction::Wake => Some(Verb::Wake),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::between;

    #[test]
    fn what_is_marked_is_the_same_upwards_and_downwards() {
        let rows = [1, 2, 3, 4, 5, 6];
        let even = |row: &i32| row % 2 == 0;
        assert_eq!(between(&rows, 1, 4, even), [&2, &4]);
        assert_eq!(between(&rows, 4, 1, even), [&2, &4]);
        assert_eq!(between(&rows, 3, 3, even), [&4]);
        assert!(between(&rows, 2, 9, even).is_empty());
    }
}
