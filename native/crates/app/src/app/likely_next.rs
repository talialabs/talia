//! What a person will probably open next on another machine is brought up to date before they do: the
//! copy that this computer keeps of a thread (`client/src/offline.rs`), so that a press shows the
//! newest messages at once and not the old ones first, or none.
//!
//! It is asked for once and let go, as if the pointer had rested on its row
//! ([`load_ahead`](super::load_ahead)): no stream stays, as T3 Code does not want it
//! (`Sidebar.logic.ts`). One thread at a time, a few of each machine, after nobody has touched the app
//! for a moment, and only over a line that is neither metered nor slow. Never from this computer's own
//! server, which answers before anybody notices. Nothing wakes the app for it at rest: it looks when a
//! list has news.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Instant;

use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{Section, ShellView, ThreadRow, ThreadState};
use talia_native_client::thread::ThreadView;
use talia_native_client::time::Millis;

use super::{App, Main};

/// Nobody has pressed, typed, scrolled or moved the pointer for so long.
const REST: Millis = 2_000;
/// Of each machine.
const MOST: usize = 5;
/// A line over which one takes longer is slow: it is ended, and that machine is left alone.
const PATIENCE: Millis = 4_000;
const LEFT_ALONE: Millis = 10 * 60_000;
/// How many of a machine in an hour. A server sends the last ten turns of a thread at most.
const AN_HOUR: usize = 40;
const HOUR: Millis = 60 * 60_000;

/// A server and its thread.
pub(super) type Row = (Arc<str>, String);

/// How a thread was when it was brought: another one is news.
type State = (Millis, bool);

fn state_of(row: &ThreadRow) -> State {
    (row.at, asks(row))
}

fn asks(row: &ThreadRow) -> bool {
    matches!(
        row.state,
        ThreadState::NeedsApproval | ThreadState::NeedsInput
    )
}

#[derive(Default)]
pub(crate) struct LikelyNext {
    machines: HashMap<Arc<str>, Machine>,
    /// The one that is under way, and until when it is waited for.
    now: Option<(Row, State, Millis)>,
    /// The last input, and when it was seen.
    input: Option<Instant>,
    touched: Millis,
}

#[derive(Default)]
struct Machine {
    /// The list that was looked at last, with nothing left to bring.
    looked: Weak<ShellView>,
    had: HashMap<String, State>,
    asked: Vec<Millis>,
    not_before: Millis,
}

/// Of one machine, those that are most likely opened next, the likeliest first.
fn likeliest<'a>(shell: &'a ShellView, shown: &HashSet<&str>) -> Vec<&'a ThreadRow> {
    let mut rows: Vec<(u8, &ThreadRow)> = { shell.threads.iter() }
        // One that works is another again a moment later.
        .filter(|row| row.listed && row.section == Section::Active && !shown.contains(&*row.id))
        .filter_map(|row| {
            let rank = match row.state {
                ThreadState::NeedsApproval | ThreadState::NeedsInput => 0,
                ThreadState::Completed | ThreadState::Failed | ThreadState::Woke => 1,
                ThreadState::Working | ThreadState::Starting => return None,
                ThreadState::Idle if row.pinned => 2,
                ThreadState::Idle => 3,
            };
            Some((rank, &**row))
        })
        .collect();
    rows.sort_by_key(|(rank, row)| (*rank, std::cmp::Reverse(row.at)));
    rows.into_iter().map(|(_, row)| row).take(MOST).collect()
}

fn is_there(thread: &ThreadView) -> bool {
    thread.loaded && !thread.behind && !thread.copied
}

impl LikelyNext {
    /// The thread that is wanted now, if it is this server's.
    pub(super) fn of(&self, server: &str) -> Option<&String> {
        let ((of, thread), ..) = self.now.as_ref()?;
        (**of == *server).then_some(thread)
    }

    pub(super) fn is_under_way(&self) -> bool {
        self.now.is_some()
    }

    fn begin(&mut self, row: Row, state: State, now: Millis) {
        let machine = self.machines.entry(Arc::clone(&row.0)).or_default();
        machine.asked.push(now);
        self.now = Some((row, state, now + PATIENCE));
    }
}

impl App {
    /// Ends what is there or takes too long, and begins the next. Returns when to look again.
    pub(super) fn tick_likely(&mut self, now: Millis, busy: bool) -> Option<Millis> {
        if !self.brings_likely {
            return None;
        }
        let input = rune::last_input();
        if input != self.likely.input {
            self.likely.input = input;
            self.likely.touched = now;
        }
        let mut likely = std::mem::take(&mut self.likely);
        let due = self.look_for_likely(&mut likely, now, busy);
        self.likely = likely;
        due
    }

    fn look_for_likely(&self, likely: &mut LikelyNext, now: Millis, busy: bool) -> Option<Millis> {
        let main = self.main()?;
        let screens: Vec<(&str, &Main)> = self.every_screen(main).collect();
        if let Some(((server, thread), state, until)) = &likely.now {
            let screen = screens.iter().find(|(id, _)| **id == **server);
            let there = screen
                .and_then(|(_, screen)| screen.view.beside.get(thread))
                .is_some_and(|one| is_there(&one.thread));
            // What the person wants goes first, and may be this very thread.
            if !there && !busy && *until > now && screen.is_some() {
                return Some(*until);
            }
            let machine = likely.machines.entry(Arc::clone(server)).or_default();
            if there {
                machine.had.insert(thread.clone(), *state);
            } else if *until <= now {
                machine.not_before = now + LEFT_ALONE;
            }
            likely.now = None;
        }
        // It is looked again with the next news or input, both of which come here.
        let costs = self
            .network
            .is_some_and(|it| !it.online || it.expensive || it.constrained);
        if busy || self.unseen || costs {
            return None;
        }
        for (server, screen) in screens {
            let shell = &screen.view.shell;
            let connected = matches!(screen.view.connection, Connection::Connected { .. });
            if !connected || !shell.loaded || shell.copied || self.is_this_computer(server) {
                continue;
            }
            let server: Arc<str> = server.into();
            let machine = likely.machines.entry(Arc::clone(&server)).or_default();
            if machine.looked.as_ptr() == Arc::as_ptr(shell) || machine.not_before > now {
                continue;
            }
            let beside = screen.view.beside.values().map(|one| &one.thread);
            let shown: Vec<_> = screen.view.thread.iter().chain(beside).collect();
            // Those are followed: what is kept of them is new when they are left.
            let whole: HashSet<&str> = { shown.iter().filter(|one| is_there(one)) }
                .map(|one| &*one.id)
                .collect();
            let shown: HashSet<&str> = shown.iter().map(|one| &*one.id).collect();
            for row in shell.threads.iter().filter(|row| whole.contains(&*row.id)) {
                machine.had.insert(row.id.clone(), state_of(row));
            }
            let next = { likeliest(shell, &shown).into_iter() }
                .find(|row| machine.had.get(&row.id) != Some(&state_of(row)));
            let Some(row) = next else {
                machine.looked = Arc::downgrade(shell);
                machine.had.retain(|id, _| shell.thread(id).is_some());
                continue;
            };
            let rested = likely.touched + REST;
            if rested > now {
                return Some(rested);
            }
            machine.asked.retain(|at| at + HOUR > now);
            if machine.asked.len() >= AN_HOUR {
                machine.not_before = machine.asked[0] + HOUR;
                continue;
            }
            let state = state_of(row);
            likely.begin((server, row.id.clone()), state, now);
            return Some(now + PATIENCE);
        }
        None
    }
}
