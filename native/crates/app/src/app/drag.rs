//! A row of the list dragged to another place, as the web app has it: among the active threads,
//! among the pinned ones, and from one block to the other, which pins or unpins it. A line shows
//! where it goes. The list is shown that way at once, and goes back with a message if a server
//! refuses. What is written, and to which server, is worked out in `shell::order`.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use rune::{Drag, Phase};
use talia_native_client::Call;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::across::Placed;
use talia_native_client::shell::order::{Held, Spot, Step, drop_at};
use talia_native_client::shell::{self, Section, ThreadRow};

use super::notices::Notice;
use super::one_list::Listed;
use super::{App, Main, Screen};
use crate::sidebar::{CARD_TOP, PITCH};

/// How far the pointer goes before a press is a drag (`SIDEBAR_DRAG_DISTANCE`).
pub(crate) const DISTANCE: f32 = 6.0;

/// Where the dragged row would go, as the list draws it: a line at one edge of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub row: usize,
    pub after: bool,
    /// What the drop does besides moving it.
    pub verb: Option<&'static str>,
}

/// The row under the pointer's drag, and the drop the servers have not caught up with. No other
/// is made until they have.
pub(crate) struct State {
    moving: Option<Moving>,
    held: Option<(u64, Held)>,
    /// What the servers are being told. It goes on also once the list needs holding no longer.
    telling: Option<Telling>,
    drops: u64,
    /// A step's answer reaches only its own server's screen, and the next step may be another's.
    answers: (Sender<Answered>, Receiver<Answered>),
}

/// The drop a step was of, and whether the server took it.
type Answered = (u64, bool);

impl Default for State {
    fn default() -> Self {
        Self {
            moving: None,
            held: None,
            telling: None,
            drops: 0,
            answers: channel(),
        }
    }
}

impl State {
    /// Puts the pinned and active rows, which head the list, as the held drop leaves them.
    /// Without a Working section what runs is among them.
    pub(super) fn arrange(&self, listed: &mut [(Arc<str>, Arc<ThreadRow>)], shelved: bool) {
        if let Some((_, held)) = &self.held {
            let last = if shelved {
                Section::Active
            } else {
                Section::Working
            };
            let active = listed.partition_point(|(_, row)| row.section <= last);
            held.apply(&mut listed[..active]);
        }
    }
}

struct Telling {
    drop: u64,
    /// The server that has a step to answer.
    server: String,
    rest: VecDeque<Step>,
}

struct Moving {
    server: Arc<str>,
    thread: String,
    line: Option<Line>,
}

struct Aim {
    line: Line,
    held: Held,
    steps: Vec<Step>,
}

impl Main {
    /// Whether its rows can be dragged: the server is there to be told.
    #[must_use]
    pub(crate) fn can_arrange(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. }) && !self.view.shell.copied
    }
}

impl Main {
    /// The threads that run have a section of their own under the list.
    #[must_use]
    pub(crate) fn has_working_shelf(&self) -> bool {
        self.device().on("sidebarWorkingShelfEnabled")
    }
}

/// A server and its rows.
type Rows<'a> = (&'a str, Cow<'a, [Arc<ThreadRow>]>);

fn borrowed<'a>(every: &'a [Rows<'_>]) -> Vec<(&'a str, &'a [Arc<ThreadRow>])> {
    { every.iter() }
        .map(|(server, rows)| (*server, &**rows))
        .collect()
}

impl App {
    /// The rows the user arranges, as they stand in the list.
    fn arranged(&self, main: &Main) -> Vec<Listed> {
        let all = self.one_list(main).into_iter();
        if main.has_working_shelf() {
            return all.filter(|it| it.row.section == Section::Active).collect();
        }
        let both = all.filter(|it| matches!(it.row.section, Section::Active | Section::Working));
        let mut rows = shell::without_shelf(both.collect());
        for it in &mut rows {
            it.row = shell::unshelved(&it.row);
        }
        rows
    }

    /// Every row of every server, each in the section it is listed in.
    fn every_row<'a>(&'a self, main: &'a Main) -> Vec<Rows<'a>> {
        let shelved = main.has_working_shelf();
        self.every_screen(main)
            .map(|(server, screen)| {
                let rows = &screen.view.shell.threads;
                let rows = if shelved {
                    Cow::Borrowed(&rows[..])
                } else {
                    Cow::Owned(rows.iter().map(shell::unshelved).collect())
                };
                (server, rows)
            })
            .collect()
    }

    /// Whether a drag can begin.
    pub(crate) fn can_drag(&self) -> bool {
        self.dragging.held.is_none() && self.dragging.telling.is_none()
    }

    /// Whether a thread is the row being dragged, and the line the row at `row` draws.
    pub(crate) fn dragged(&self, server: &str, thread: &str, row: usize) -> (bool, Option<Line>) {
        let Some(moving) = &self.dragging.moving else {
            return (false, None);
        };
        let lifted = *moving.server == *server && moving.thread == thread;
        (lifted, moving.line.filter(|line| line.row == row))
    }

    /// The pointer drags the card of a thread.
    pub(crate) fn drag_row(&mut self, server: &Arc<str>, thread: &str, drag: &mut Drag) {
        match drag.phase {
            // Whether it has gone far enough to be a drag.
            Phase::Down => drag.data = 0.0,
            Phase::Move => {
                if drag.data == 0.0 && drag.dx.hypot(drag.dy) < DISTANCE {
                    return;
                }
                drag.data = 1.0;
                let line = self.aim(server, thread, drag).map(|aim| aim.line);
                self.dragging.moving = Some(Moving {
                    server: Arc::clone(server),
                    thread: thread.to_owned(),
                    line,
                });
            }
            Phase::Up => {
                if self.dragging.moving.take().is_none() || drag.cancelled() || !self.can_drag() {
                    return;
                }
                if let Some(aim) = self.aim(server, thread, drag) {
                    self.dragging.drops += 1;
                    self.dragging.held = Some((self.dragging.drops, aim.held));
                    self.tell(self.dragging.drops, aim.steps.into());
                }
            }
        }
    }

    /// What letting go here would do. None outside the list, and where it would change nothing.
    fn aim(&self, server: &str, thread: &str, drag: &Drag) -> Option<Aim> {
        let Screen::Main(main) = &self.screen else {
            return None;
        };
        let rows = self.arranged(main);
        let at = rows
            .iter()
            .position(|it| *it.server == *server && it.row.id == thread)?;
        #[expect(clippy::cast_precision_loss, reason = "a height in points")]
        let (top, end) = (at as f32 * PITCH + CARD_TOP, rows.len() as f32 * PITCH);
        let y = top + drag.y;
        if drag.x < 0.0 || drag.x > drag.w || y < -PITCH || y > end + PITCH {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a row of the list"
        )]
        let row = ((y / PITCH).max(0.0) as usize).min(rows.len() - 1);
        #[expect(clippy::cast_precision_loss, reason = "a height in points")]
        let after = y - row as f32 * PITCH > PITCH / 2.0;
        // The half of a row says which side of it, and the row which block.
        let pinned = rows[row].row.pinned;
        let to = rows[..row + usize::from(after)]
            .iter()
            .filter(|it| it.row.pinned == pinned)
            .filter(|it| (&it.server, &it.row.id) != (&rows[at].server, &rows[at].row.id))
            .count();
        let spot = if pinned {
            Spot::Pinned(to)
        } else {
            Spot::Active(to)
        };
        let placed: Vec<Placed<'_>> = { rows.iter() }
            .map(|it| Placed {
                server: &it.server,
                row: &it.row,
            })
            .collect();
        let block = |pinned: bool| -> Vec<Placed<'_>> {
            let of = placed.iter().filter(|it| it.row.pinned == pinned);
            of.copied().collect()
        };
        let every = self.every_row(main);
        let every = borrowed(&every);
        let steps = drop_at(
            &block(true),
            &block(false),
            every.iter().copied(),
            placed[at],
            spot,
            |server| self.server_screen(server).is_some_and(Main::can_arrange),
            self.now,
        )?;
        let held = Held::new(&placed, &every, placed[at], spot, &steps);
        let verb = (rows[at].row.pinned != pinned).then_some(if pinned { "Pin" } else { "Unpin" });
        let line = Line { row, after, verb };
        Some(Aim { line, held, steps })
    }

    /// Tells one server the first of these, and the next once that has been taken.
    fn tell(&mut self, drop: u64, mut rest: VecDeque<Step>) {
        let Some(step) = rest.pop_front() else {
            return;
        };
        let answers = self.dragging.answers.0.clone();
        let Some(main) = self.server_mut(&step.server) else {
            self.dragging.held = None;
            return;
        };
        let command = main.new_id("command");
        let failed = step.failed();
        let call = Call::command(step.command(&command));
        main.call(call, move |main, answer| {
            let taken = answer.is_ok();
            if let Err(refusal) = answer {
                main.notify(Notice::error(failed).text(refusal.text));
            }
            // Nobody listens once the window is gone.
            let _ = answers.send((drop, taken));
        });
        let server = step.server;
        self.dragging.telling = Some(Telling { drop, server, rest });
    }

    /// Goes on with a drop as its answers come, and lets go of it once the servers' lists have
    /// caught up. True when the list is to be drawn anew.
    pub(super) fn follow_drops(&mut self) -> bool {
        let mut changed = false;
        while let Ok((drop, taken)) = self.dragging.answers.1.try_recv() {
            let Some(telling) = self.dragging.telling.take_if(|it| it.drop == drop) else {
                continue;
            };
            if taken {
                self.tell(drop, telling.rest);
            } else if self.dragging.held.take_if(|it| it.0 == drop).is_some() {
                changed = true;
            }
        }
        // A server that was removed answers no more.
        let gone = { self.dragging.telling.as_ref() }
            .is_some_and(|it| self.server_screen(&it.server).is_none());
        if gone {
            self.dragging.telling = None;
        }
        let Screen::Main(main) = &self.screen else {
            return changed;
        };
        if let Some((_, held)) = &self.dragging.held {
            let every = self.every_row(main);
            if held.over(&borrowed(&every)) {
                self.dragging.held = None;
                changed = true;
            }
        }
        changed
    }
}
