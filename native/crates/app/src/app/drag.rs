//! A row of the list dragged to another place, as the web app has it: among the active threads,
//! among the pinned ones, and from one block to the other, which pins or unpins it. A line shows
//! where it goes. The list is shown that way at once, and goes back with a message if a server
//! refuses. What is written, and to which server, is worked out in `shell::order`.
//!
//! A row also goes to the settled ones, and comes back from them or from the snoozed ones. There,
//! and in a list with group headings, where a row goes into and out of a group and a heading takes
//! its group along within its block, the web app's rule is kept as it is: what it is let go over,
//! and from which side it came, says where it lands (`thread_groups::drag`).

use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use rune::{Color, Tx};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::across::Placed;
use talia_native_client::shell::order::{Held, Spot, Step, Told, drop_at};
use talia_native_client::shell::{self, Section, ThreadRow};
use talia_native_client::thread_groups::drag::Marker;
use talia_native_client::thread_groups::{self, Part, drag as groups};
use talia_native_parts::list::LetGo;

use super::one_list::Listed;
use super::tidy::working_shelf;
use super::{App, Main, PaneId, Screen, list_motion, short_list};
use crate::sidebar::{PITCH, ThreadDrag};
use crate::thread_groups_view;

/// The row of the list the pointer is over, and how far below its top.
#[derive(Clone, Copy)]
pub(crate) struct Over<'a> {
    pub server: &'a str,
    pub thread: &'a str,
    /// A group's heading instead of a row.
    pub heading: Option<(Part, &'a str)>,
    /// Or a place with no thread of its own: the settled ones, or an empty block.
    pub marker: Option<Marker>,
    /// It is over the empty space below the list, of which this is the last row.
    pub below: bool,
    pub y: f32,
}

/// How far the pointer goes before a press is a drag (`SIDEBAR_DRAG_DISTANCE`).
pub(crate) const DISTANCE: f32 = 6.0;

/// An entry of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum At {
    /// By its name (`thread_groups::drag::row_name`).
    Row(String),
    Heading(Part, String),
    Marker(Marker),
}

/// Where the dragged row would go, as the list draws it: a line at one edge of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub at: At,
    pub after: bool,
    /// What the drop does besides moving it.
    pub verb: Option<&'static str>,
}

/// The row under the pointer's drag, and the drop the servers have not caught up with. No other
/// is made until they have.
pub(crate) struct State {
    moving: Option<Moving>,
    /// Something of the list is on the pointer, whether or not the list takes it.
    carried: bool,
    /// The same, where it is the list's to put somewhere, and where it is.
    lifted: Option<Lifted>,
    held: Option<(u64, Ahead)>,
    /// What the servers are being told. It goes on also once the list needs holding no longer.
    telling: Option<Telling>,
    drops: u64,
    /// A step's answer reaches only its own server's screen, and the next step may be another's.
    answers: (Sender<Answered>, Receiver<Answered>),
}

/// A drop the list is shown by until the servers have it.
enum Ahead {
    List(Box<Held>),
    Headings(groups::Pending),
}

/// The drop a step was of, and whether the server took it.
type Answered = (u64, bool);

impl Default for State {
    fn default() -> Self {
        Self {
            moving: None,
            carried: false,
            lifted: None,
            held: None,
            telling: None,
            drops: 0,
            answers: channel(),
        }
    }
}

impl State {
    /// The drop the list is shown by. Another has another number.
    pub(super) fn held_drop(&self) -> Option<u64> {
        self.held.as_ref().map(|(drop, _)| *drop)
    }

    /// Puts the rows as the held drop leaves them. Without a Working section what runs is among
    /// the active ones.
    pub(super) fn arrange(&self, listed: &mut [(Arc<str>, Arc<ThreadRow>)], shelved: bool) {
        match &self.held {
            Some((_, Ahead::List(held))) => {
                let last = if shelved {
                    Section::Active
                } else {
                    Section::Working
                };
                let active = listed.partition_point(|(_, row)| row.section <= last);
                held.apply(&mut listed[..active]);
            }
            // The list with headings is put in order after this.
            Some((_, Ahead::Headings(pending))) => pending.apply(listed),
            None => {}
        }
    }
}

/// What was taken out of the list, and where it is.
struct Lifted {
    what: ThreadDrag,
    /// How far from its corner it is held.
    grab: [f32; 2],
    /// Where its corner is within its row of the list.
    inner: [f32; 2],
    /// Where its corner is in the window, while it is over the list.
    seen: Option<[f32; 2]>,
    ground: Color,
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
    /// A group's heading is dragged instead of a row.
    heading: Option<(Part, String)>,
    line: Option<Line>,
}

struct Aim {
    line: Line,
    held: Ahead,
    steps: Vec<Step>,
}

impl Main {
    /// Whether its rows can be dragged: the server is there to be told.
    #[must_use]
    pub(crate) fn can_arrange(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. }) && !self.view.shell.copied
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
    /// The rows of the list and its shelves, as they stand there. Without a Working section what
    /// runs is one of the active.
    fn arranged(&self, main: &Main) -> Vec<Listed> {
        let mut all = self.one_list(main).to_vec();
        all.retain(|it| it.row.section != Section::Unlisted);
        if working_shelf(main) {
            return all;
        }
        let (mut rows, rest): (Vec<Listed>, Vec<Listed>) = { all.into_iter() }
            .partition(|it| matches!(it.row.section, Section::Active | Section::Working));
        // Among headings they stand in their order already.
        if rows.iter().all(|it| it.group.is_none()) {
            rows = shell::without_shelf(rows);
        }
        for it in &mut rows {
            it.row = shell::unshelved(&it.row);
        }
        rows.extend(rest);
        rows
    }

    /// Every row of every server, each in the section it is listed in.
    pub(super) fn every_row<'a>(&'a self, main: &'a Main) -> Vec<Rows<'a>> {
        let shelved = working_shelf(main);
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

    /// A row or a heading of the list is picked up, or let go. While one is on the pointer no
    /// hover card stays up or opens (the web app's `disabled={isDragging}`).
    pub(super) fn carry(&mut self, carried: bool) {
        if carried {
            self.close_thread_card();
        }
        self.dragging.carried = carried;
    }

    pub(crate) fn is_dragging_row(&self) -> bool {
        self.dragging.carried
    }

    /// Whether a drag can begin.
    pub(crate) fn can_drag(&self) -> bool {
        self.dragging.held.is_none() && self.dragging.telling.is_none()
    }

    /// Whether a thread is the row being dragged, and the line its row draws.
    pub(crate) fn dragged(&self, server: &str, thread: &str) -> (bool, Option<Line>) {
        let Some(moving) = &self.dragging.moving else {
            return (false, None);
        };
        let lifted =
            moving.heading.is_none() && *moving.server == *server && moving.thread == thread;
        let here = At::Row(groups::row_name(server, thread));
        let line = moving.line.as_ref().filter(|line| line.at == here);
        (lifted, line.cloned())
    }

    /// The line a place with no thread of its own draws.
    pub(crate) fn dragged_to(&self, marker: Marker) -> Option<Line> {
        let line = self.dragging.moving.as_ref()?.line.as_ref();
        line.filter(|line| line.at == At::Marker(marker)).cloned()
    }

    /// The places the list adds while a row is dragged: where it is pinned when none is, where it
    /// joins the active ones when there are none, and the settled ones when there are none.
    pub(crate) fn drop_places(&self, main: &Main) -> Vec<Marker> {
        let moving = { self.dragging.moving.as_ref() }.filter(|it| it.heading.is_none());
        let Some(moving) = moving else {
            return Vec::new();
        };
        let all = self.arranged(main);
        let others = || {
            { all.iter() }.filter(|it| *it.server != *moving.server || it.row.id != moving.thread)
        };
        let none = |keep: &dyn Fn(&Listed) -> bool| !all.iter().any(keep);
        let mut places = Vec::new();
        if none(&|it| it.row.section == Section::Active && it.pinned) {
            places.push(Marker::PinnedHeader);
        }
        if none(&|it| it.row.section == Section::Active && !it.pinned) {
            places.push(Marker::ActivePlaceholder);
        }
        if none(&|it| it.row.section == Section::Settled) && others().count() < all.len() {
            places.push(Marker::SettledHeader);
        }
        places
    }

    /// The same for a group's heading.
    pub(crate) fn dragged_heading(&self, part: Part, group: &str) -> (bool, Option<Line>) {
        let Some(moving) = &self.dragging.moving else {
            return (false, None);
        };
        let lifted = (moving.heading.as_ref()).is_some_and(|it| it.0 == part && it.1 == group);
        let here = At::Heading(part, group.to_owned());
        let line = moving.line.as_ref().filter(|line| line.at == here);
        (lifted, line.cloned())
    }

    /// Whether the row of this thread can be taken to another place now.
    pub(super) fn may_move(&self, server: &str, thread: &str) -> bool {
        self.can_drag()
            && self.server_screen(server).is_some_and(|main| {
                main.can_arrange() && main.renaming().is_none_or(|it| it.thread != thread)
            })
    }

    /// A row is being dragged. One that can be arranged is fainter in the list meanwhile; any
    /// row can be let go over a message field.
    pub(crate) fn lift_row(&mut self, row: &ThreadDrag, dark: bool, tx: &mut Tx) {
        self.carry(true);
        // In the list by folders a row goes to a message field or onto another folder, and
        // nothing is put in order by hand (`isContextDrag`).
        if self.lists_folders() {
            return;
        }
        if self.main().is_some_and(short_list::on) {
            self.lift_in_short(row);
            if self.drags_in_short() {
                self.note_lifted(row, dark, tx);
            }
            return;
        }
        let may = match &row.heading {
            Some(_) => self.can_drag(),
            None => self.may_move(&row.server, &row.thread),
        };
        if may {
            self.dragging.moving = Some(Moving {
                server: Arc::clone(&row.server),
                thread: row.thread.clone(),
                heading: row.heading.clone(),
                line: None,
            });
            self.note_lifted(row, dark, tx);
        }
    }

    /// Where in its row of the list lies what is on the pointer now: a card has some room above it.
    fn note_lifted(&mut self, row: &ThreadDrag, dark: bool, tx: &mut Tx) {
        let Some(drag) = tx.active_app_drag() else {
            return;
        };
        self.dragging.lifted = Some(Lifted {
            what: row.clone(),
            grab: drag.grab_offset(),
            inner: [0.0; 2],
            seen: None,
            ground: self.look(dark).raised,
        });
        let source = drag.source_path().to_owned();
        tx.read_elements(move |app: &mut App, shown, _| {
            let what = app.dragging.lifted.as_ref().map(|it| &it.what);
            let first = what.and_then(|what| app.keys_of(what).into_iter().next());
            let row = first.and_then(|key| app.rows.seen_at(&key));
            let source = shown.iter().find(|one| one.path == source);
            if let (Some(row), Some(source), Some(lifted)) = (row, source, &mut app.dragging.lifted)
            {
                lifted.inner = [source.rect[0] - row[0], source.rect[1] - row[1]];
            }
        });
    }

    /// What is on the pointer is somewhere over the list, or has left it. Letting go is no leaving:
    /// the drag is over then, and it was let go where it was last.
    pub(crate) fn carry_over(&mut self, over: bool, tx: &Tx) {
        let (Some(lifted), Some(drag)) = (&mut self.dragging.lifted, tx.active_app_drag()) else {
            return;
        };
        let at = drag.pointer().filter(|_| over);
        lifted.seen = at.map(|at| [at[0] - lifted.grab[0], at[1] - lifted.grab[1]]);
    }

    /// How far below its upper edge the row is held that is on the pointer. It is asked for also
    /// when that has just been let go.
    pub(super) fn grabbed(&self) -> f32 {
        self.dragging.lifted.as_ref().map_or(0.0, |it| it.grab[1])
    }

    /// The rows of the list that belong to what is dragged, itself first, by their keys there now.
    fn keys_of(&self, what: &ThreadDrag) -> Vec<String> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        if short_list::on(main) {
            return self.keys_in_short(main, what);
        }
        let all = self.arranged(main);
        let Some((part, group)) = &what.heading else {
            let row =
                { all.iter() }.find(|it| *it.server == *what.server && it.row.id == what.thread);
            return row.map(|it| it.key.clone()).into_iter().collect();
        };
        let under = all.iter().filter(|it| {
            it.group.as_deref() == Some(group.as_str())
                && it.row.section == Section::Active
                && it.pinned == (*part == Part::Pinned)
        });
        std::iter::once(thread_groups_view::key(*part, group))
            .chain(under.map(|it| it.key.clone()))
            .collect()
    }

    /// What was let go over the list glides from there to where it stands now, as in the web app:
    /// to its new place, or back.
    fn glide_home(&mut self) {
        let Some(lifted) = self.dragging.lifted.take() else {
            return;
        };
        let Some(seen) = lifted.seen.filter(|_| list_motion::may_glide(self)) else {
            return;
        };
        self.rows.let_go(LetGo {
            rows: self.keys_of(&lifted.what),
            at: seen,
            inner: lifted.inner,
            ground: lifted.ground,
        });
    }

    /// The lifted row is over another one, or over none: the line shows where it would go.
    pub(crate) fn aim_row(&mut self, over: Option<Over<'_>>) {
        let Some(moving) = &self.dragging.moving else {
            return;
        };
        let aim = over.and_then(|over| self.aim(moving, over));
        let line = aim.map(|aim| aim.line);
        if let Some(moving) = &mut self.dragging.moving {
            moving.line = line;
        }
    }

    /// The lifted row was let go over one of the list.
    pub(crate) fn drop_row(&mut self, over: Over<'_>) {
        let Some(moving) = self.dragging.moving.take() else {
            return;
        };
        if !self.can_drag() {
            return;
        }
        if let Some(aim) = self.aim(&moving, over) {
            self.hold(aim.held, aim.steps);
        }
    }

    /// Shows the list by a drop, and tells the servers.
    fn hold(&mut self, held: Ahead, steps: Vec<Step>) {
        // Where the user goes from an open thread that is settled is taken from the list as it was
        // before the drop.
        let settled = { steps.first() }
            .filter(|step| step.told == Told::Settle && step.server == self.shown_server())
            .map(|step| step.thread.clone());
        let settled = settled.filter(|thread| {
            { self.main() }.is_some_and(|main| main.thread_id() == Some(thread.as_str()))
        });
        let after = { settled.as_ref().zip(self.main()) }
            .map(|(thread, main)| self.listed_after(main, thread));
        self.dragging.drops += 1;
        self.dragging.held = Some((self.dragging.drops, held));
        self.tell(self.dragging.drops, steps.into());
        if let Some(after) = after {
            self.go_on_to(after);
        }
    }

    /// The same for a drop in the short list.
    pub(super) fn hold_drop(&mut self, pending: groups::Pending, steps: Vec<Step>) {
        self.hold(Ahead::Headings(pending), steps);
    }

    /// The drop the servers have not caught up with, by what it tells of each thread.
    pub(super) fn pending_drop(&self) -> Option<&groups::Pending> {
        match &self.dragging.held {
            Some((_, Ahead::Headings(pending))) => Some(pending),
            _ => None,
        }
    }

    /// The drag ended, wherever it was let go.
    pub(crate) fn end_drag(&mut self) {
        self.carry(false);
        self.dragging.moving = None;
        self.end_short_drag();
        self.glide_home();
        self.each_on_window(|app| {
            if let Some(main) = app.main_mut() {
                main.give_up_drag();
            }
            false
        });
    }

    /// A row was let go over the message field of a pane.
    pub(crate) fn drop_on_message(&mut self, row: &ThreadDrag, into: PaneId) {
        if row.heading.is_some() {
            return;
        }
        if *row.server == *self.shown_server() {
            if let Some(main) = self.main_mut() {
                main.drop_thread(into, &row.thread);
            }
            return;
        }
        let there = self.server_screen(&row.server);
        let title = there.and_then(|there| there.view.shell.thread(&row.thread));
        let Some(title) = title.map(|thread| thread.title.clone()) else {
            return;
        };
        if let Some(main) = self.main_mut() {
            main.drop_foreign(into, &row.server, &row.thread, &title);
        }
    }

    /// What letting go here would do. None outside the list, and where it would change nothing.
    fn aim(&self, moving: &Moving, over: Over<'_>) -> Option<Aim> {
        let Screen::Main(main) = &self.screen else {
            return None;
        };
        let mut rows = self.arranged(main);
        let active = |server: &str, thread: &str| {
            rows.iter().any(|it| {
                *it.server == *server && it.row.id == thread && it.row.section == Section::Active
            })
        };
        // Among the active and the pinned alone, the half of a row says which side of it.
        let plain = moving.heading.is_none()
            && over.heading.is_none()
            && over.marker.is_none()
            && active(&moving.server, &moving.thread)
            && active(over.server, over.thread)
            && rows.iter().all(|it| it.group.is_none());
        if !plain {
            return self.aim_among_headings(main, &rows, moving, over);
        }
        rows.retain(|it| it.row.section == Section::Active);
        let (server, thread) = (&*moving.server, moving.thread.as_str());
        let at = rows
            .iter()
            .position(|it| *it.server == *server && it.row.id == thread)?;
        let row = rows
            .iter()
            .position(|it| *it.server == *over.server && it.row.id == over.thread)?;
        let after = over.below || over.y > PITCH / 2.0;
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
        let line = Line {
            at: At::Row(groups::row_name(over.server, over.thread)),
            after,
            verb,
        };
        let held = Ahead::List(Box::new(held));
        Some(Aim { line, held, steps })
    }

    /// [`Self::aim`] in a list with group headings.
    fn aim_among_headings(
        &self,
        main: &Main,
        rows: &[Listed],
        moving: &Moving,
        over: Over<'_>,
    ) -> Option<Aim> {
        let shown: Vec<groups::Shown<'_>> = { rows.iter() }
            .map(|it| groups::Shown {
                placed: Placed {
                    server: &it.server,
                    row: &it.row,
                },
                group: it.group.as_deref(),
                pinned: it.pinned,
            })
            .collect();
        let every = self.every_row(main);
        let every = borrowed(&every);
        let current = self.shown_server();
        let part_of = |section: groups::Section| {
            if section == groups::Section::Pinned {
                Part::Pinned
            } else {
                Part::Active
            }
        };
        let world = groups::world(
            &shown,
            &every,
            |section, group| thread_groups::closed(part_of(section), group, self.toggled_groups()),
            |it| *it.server == *current && main.thread_id() == Some(it.row.id.as_str()),
            |server| {
                self.server_screen(server)
                    .is_some_and(|screen| screen.draws_groups())
            },
            |server| self.server_screen(server).is_some_and(Main::can_arrange),
            working_shelf(main),
        );
        let name = |server: &str, thread: &str, heading: Option<(Part, &str)>| match heading {
            Some((part, group)) => groups::heading_name(part == Part::Pinned, group),
            None => groups::row_name(server, thread),
        };
        let of = moving.heading.as_ref();
        let of = of.map(|(part, group)| (*part, group.as_str()));
        let dragged = name(&moving.server, &moving.thread, of);
        let target = match over.marker {
            Some(marker) => groups::marker_name(marker),
            None => name(over.server, over.thread, over.heading),
        };
        let place = |id: &str| world.items.iter().position(|item| item.id() == id);
        let (from, onto) = (place(&dragged)?, place(&target)?);
        let after = over.below || onto > from;
        // What comes up from a shelf lands above what it is let go over. Below the list that is
        // what follows the last row.
        let target = if over.below && onto < from {
            let mut rest = world.items[onto..].iter();
            let next = rest.find(|item| !matches!(item, groups::Item::Thread { .. }))?;
            next.id().to_owned()
        } else {
            target
        };
        let drop = groups::drop(&world, &dragged, &target, self.now)?;
        // From a shelf a thread keeps its group, and would go there instead of below the last row.
        let shelved = matches!(
            drop.source,
            groups::Section::Snoozed | groups::Section::Settled
        );
        if over.below && shelved && world.rows.get(&dragged)?.group != drop.group {
            return None;
        }
        let steps = groups::steps(&drop, &every);
        if steps.is_empty() {
            return None;
        }
        // Whatever of the settled ones it is let go over, it is their heading that says so.
        let settles = drop.section == groups::Section::Settled;
        let at = match (over.marker, over.heading) {
            _ if settles => At::Marker(Marker::SettledHeader),
            (Some(marker), _) => At::Marker(marker),
            (None, Some((part, group))) => At::Heading(part, group.to_owned()),
            (None, None) => match &world.items[onto] {
                // Of a closed group the heading alone is drawn.
                groups::Item::Thread {
                    section,
                    group: Some(group),
                    hidden: true,
                    ..
                } => At::Heading(part_of(*section), group.clone()),
                _ => At::Row(groups::row_name(over.server, over.thread)),
            },
        };
        let verb = match (drop.source, drop.section) {
            (from, to) if from == to => None,
            (_, groups::Section::Pinned) => Some("Pin"),
            (_, groups::Section::Settled) => Some("Settle"),
            (groups::Section::Pinned, _) => Some("Unpin"),
            (groups::Section::Settled, _) => Some("Un-settle"),
            _ => Some("Wake"),
        };
        let line = Line {
            at,
            after: after || settles,
            verb,
        };
        let held = Ahead::Headings(groups::Pending::new(&steps, drop.order, &every, self.now));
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
        main.send_drop_step(&step, move |_, taken| {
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
            let every = borrowed(&every);
            let landed = match held {
                Ahead::List(held) => held.over(&every),
                Ahead::Headings(pending) => pending.over(&every),
            };
            if landed {
                self.dragging.held = None;
                changed = true;
            }
        }
        changed
    }
}
