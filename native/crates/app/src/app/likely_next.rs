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
//!
//! For a window that is not seen only those are brought that wait for the person ([`waits_for_you`]):
//! what ended meanwhile is then there also if the computer is taken away from the network before the app
//! is looked at again (`idleThreadPages.ts`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use rune::Tx;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{Section, ShellView, ThreadRow, ThreadState};
use talia_native_client::thread::ThreadView;
use talia_native_client::time::Millis;

use super::{App, Main};

/// Nobody has pressed, typed, scrolled or moved the pointer for so long.
const REST: Millis = 2_000;
/// Of each machine.
const MOST: usize = 5;
/// The same of those that wait for the person: many can end while nobody looks
/// (`MAX_IDLE_PAGES_PER_UPDATE`).
const MOST_WAITING: usize = 8;
/// A line over which one takes longer is slow: it is ended, and that machine is left alone.
const PATIENCE: Millis = 4_000;
const LEFT_ALONE: Millis = 10 * 60_000;
const HOUR: Millis = 60 * 60_000;
/// How many of a machine in an hour: also what brings nothing is work for its server.
const AN_HOUR: usize = 40;
/// How many bytes over the line in an hour, of each machine. What the pointer loaded ahead counts
/// too.
const BYTES_AN_HOUR: u64 = 10_000_000;
/// A thread of which more comes is let go. What its server has sent by then still arrives, and is
/// counted.
const BYTES_A_THREAD: u64 = 1_000_000;
/// The bytes are summed up over so long.
const SPAN: Millis = 60_000;

/// A server and its thread.
pub(super) type Row = (Arc<str>, String);

/// How a thread was when it was asked for: another one is news.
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

/// It asks something, or is over and was not looked at since.
fn waits_for_you(row: &ThreadRow) -> bool {
    asks(row)
        || matches!(
            row.state,
            ThreadState::Completed | ThreadState::Failed | ThreadState::Woke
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
    /// The window was not seen when it was looked last.
    hidden: bool,
    /// Somebody pressed something since it was looked last.
    pressed: bool,
    /// How many messages were sent, to every server ([`Main::sent`]).
    sent: u64,
}

#[derive(Default)]
struct Machine {
    /// The list that was looked at last, with nothing left to bring.
    looked: Weak<ShellView>,
    /// How each was when it was brought, or when that was tried in vain.
    tried: HashMap<String, State>,
    /// Those that took too long for a hidden window. They come after the others and not only with news,
    /// which one that is over rarely has.
    slow: HashSet<String>,
    asked: Vec<Millis>,
    not_before: Millis,
    /// What its client had counted when it was looked last (`Brought::all`).
    counted: u64,
    /// What came in each span, by its beginning.
    came: Vec<(Millis, u64)>,
}

impl Machine {
    fn count(&mut self, all: u64, now: Millis) {
        // Another client begins at nothing.
        let more = all.checked_sub(self.counted).unwrap_or(all);
        self.counted = all;
        if more == 0 {
            return;
        }
        match self.came.last_mut() {
            Some((since, bytes)) if *since + SPAN > now => *bytes += more,
            _ => self.came.push((now, more)),
        }
    }

    /// Notes that one is asked for now, unless there were too many in the last hour or too much
    /// came. Then it is left alone until the first of them is an hour ago.
    fn may_ask(&mut self, now: Millis) -> bool {
        self.asked.retain(|at| at + HOUR > now);
        self.came.retain(|(since, _)| since + SPAN + HOUR > now);
        let came: u64 = self.came.iter().map(|(_, bytes)| bytes).sum();
        if self.asked.len() >= AN_HOUR {
            self.not_before = self.asked[0] + HOUR;
            return false;
        }
        if came + BYTES_A_THREAD > BYTES_AN_HOUR {
            self.not_before = self.came[0].0 + SPAN + HOUR;
            return false;
        }
        self.asked.push(now);
        true
    }
}

/// How it is with the one under way.
enum Course {
    GoesOn,
    /// All of it is there, or it is not to be had. It is asked for again when it has news.
    Over,
    /// The same, and the line is slow.
    Slow,
    /// Something else goes first, which says nothing of the thread or its machine.
    GivesWay,
}

/// Of one machine, those that are most likely opened next, the likeliest first, without those on the
/// screen. `hidden`: only those that wait for the person.
fn likeliest<'a>(
    shell: &'a ShellView,
    on_screen: &HashSet<&str>,
    hidden: bool,
) -> Vec<&'a ThreadRow> {
    let mut rows: Vec<(u8, &ThreadRow)> = { shell.threads.iter() }
        // One that works is another again a moment later.
        .filter(|row| row.listed && row.section == Section::Active && !on_screen.contains(&*row.id))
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
    { rows.into_iter().map(|(_, row)| row).enumerate() }
        .take_while(|(place, row)| {
            *place < MOST && !hidden || *place < MOST_WAITING && waits_for_you(row)
        })
        .map(|(_, row)| row)
        .collect()
}

/// The server has said that nothing of it is missing.
pub(super) fn is_there(thread: &ThreadView) -> bool {
    thread.loaded && !thread.behind && !thread.copied
}

pub(super) fn is_connected(screen: &Main) -> bool {
    matches!(screen.view.connection, Connection::Connected { .. })
}

/// `held`: nothing is to be brought now.
fn course(screen: &Main, thread: &str, until: Millis, now: Millis, held: bool) -> Course {
    let view = &screen.view;
    let one = view.beside.get(thread).map(|one| &one.thread);
    let mut brought = view.brought.threads.iter();
    let bytes = { brought.find(|(id, _)| id == thread) }.map_or(0, |(_, bytes)| *bytes);
    if one.is_some_and(|one| is_there(one) || one.problem.is_some()) || bytes > BYTES_A_THREAD {
        return Course::Over;
    }
    // One that was opened meanwhile is followed for itself.
    let is_open = view.thread.as_ref().is_some_and(|one| one.id == thread);
    if held || is_open || !is_connected(screen) || view.shell.thread(thread).is_none() {
        return Course::GivesWay;
    }
    if until <= now {
        Course::Slow
    } else {
        Course::GoesOn
    }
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
}

impl App {
    /// A press or a key: what it asks for goes before what may be wanted later. Ended here, because
    /// the app does not look again after a key that nothing takes.
    pub(crate) fn hand_line_over(&mut self, tx: &mut Tx) {
        self.likely.pressed = true;
        if self.likely.is_under_way() {
            self.follow_ahead(self.time(), tx);
        }
    }

    /// Ends what is there or takes too long, and begins the next. Returns how long until it looks
    /// again.
    pub(super) fn tick_likely(&mut self, busy: bool) -> Option<Duration> {
        if !self.brings_likely {
            return None;
        }
        let now = (self.steady)();
        let input = rune::last_input();
        if input != self.likely.input {
            self.likely.input = input;
            self.likely.touched = now;
        }
        let mut likely = std::mem::take(&mut self.likely);
        let due = self.look_for_likely(&mut likely, now, busy);
        self.likely = likely;
        due.map(|due| Duration::from_millis(u64::try_from(due - now).unwrap_or_default()))
    }

    fn look_for_likely(&self, likely: &mut LikelyNext, now: Millis, busy: bool) -> Option<Millis> {
        let Some(main) = self.main() else {
            likely.now = None;
            return None;
        };
        let screens: Vec<(&str, &Main)> = self.every_screen(main).collect();
        for (server, screen) in &screens {
            let machine = likely.machines.entry((*server).into()).or_default();
            machine.count(screen.view.brought.all, now);
        }
        let sent: u64 = screens.iter().map(|(_, screen)| screen.sent).sum();
        let sends = std::mem::replace(&mut likely.sent, sent) != sent;
        let gives_way = std::mem::take(&mut likely.pressed) || sends;
        if gives_way {
            likely.touched = now;
        }
        let costs = self
            .network
            .is_some_and(|it| !it.online || it.expensive || it.constrained);
        let held = busy || costs;
        let hidden = self.is_hidden();
        if std::mem::replace(&mut likely.hidden, hidden) && !hidden {
            // The others have their turn now.
            for machine in likely.machines.values_mut() {
                machine.looked = Weak::new();
            }
        }
        if let Some(((server, thread), state, until)) = &likely.now {
            let screen = screens.iter().find(|(id, _)| **id == **server);
            let course = screen.map_or(Course::GivesWay, |(_, screen)| {
                let row = screen.view.shell.thread(thread);
                let unseen = hidden && row.is_none_or(|row| !waits_for_you(row));
                course(screen, thread, *until, now, held || gives_way || unseen)
            });
            let machine = likely.machines.entry(Arc::clone(server)).or_default();
            match course {
                Course::GoesOn => return Some(*until),
                Course::GivesWay => {}
                Course::Over => {
                    machine.tried.insert(thread.clone(), *state);
                }
                Course::Slow => {
                    if hidden {
                        machine.slow.insert(thread.clone());
                    } else {
                        machine.tried.insert(thread.clone(), *state);
                    }
                    machine.not_before = now + LEFT_ALONE;
                }
            }
            likely.now = None;
        }
        // It is looked again with the next news or input, both of which come here.
        if held {
            return None;
        }
        for (server, screen) in screens {
            let shell = &screen.view.shell;
            let is_ready = is_connected(screen) && shell.loaded && !shell.copied;
            if !is_ready || self.is_this_computer(server) {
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
                machine.tried.insert(row.id.clone(), state_of(row));
            }
            // One that was brought is still beside them for a moment. It keeps its place, or one more
            // than the most would move up.
            let on_screen = screen.threads_on_screen().map(|one| &*one.id).collect();
            let left: Vec<&ThreadRow> = { likeliest(shell, &on_screen, hidden).into_iter() }
                .filter(|row| !shown.contains(&*row.id))
                .filter(|row| machine.tried.get(&row.id) != Some(&state_of(row)))
                .collect();
            let quick = left.iter().find(|row| !machine.slow.contains(&row.id));
            let Some(row) = quick.or(left.first()).copied() else {
                machine.looked = Arc::downgrade(shell);
                machine.slow.clear();
                machine.tried.retain(|id, _| shell.thread(id).is_some());
                continue;
            };
            let rested = likely.touched + REST;
            if rested > now {
                return Some(rested);
            }
            if !machine.may_ask(now) {
                continue;
            }
            if machine.slow.contains(&row.id) {
                // Each of them has had its turn.
                machine.slow.clear();
            }
            let (state, until) = (state_of(row), now + PATIENCE);
            likely.now = Some(((server, row.id.clone()), state, until));
            return Some(until);
        }
        None
    }
}
