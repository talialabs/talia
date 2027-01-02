//! A row of the list dragged to another place, as the web app has it: among the active threads,
//! among the pinned ones, and from one block to the other, which pins or unpins it. The list is
//! drawn as letting go would leave it: the others make room where the row goes ([`Goal`]). Once it
//! is let go the list stays that way, and goes back with a message if a server refuses. What is
//! written, and to which server, is worked out in `shell::order`.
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
use talia_native_client::shell::short_drag::Verb;
use talia_native_client::shell::{self, Section, ShellView, ThreadRow};
use talia_native_client::thread_groups::drag::{Item, Marker};
use talia_native_client::thread_groups::{self, Part, drag as groups};
use talia_native_parts::list::LetGo;

use super::one_list::Listed;
use super::tidy::working_shelf;
use super::{App, Main, PaneId, Screen, list_motion, short_drag, short_list};
use crate::sidebar::ThreadDrag;
use crate::thread_groups_view;

/// How far the pointer goes before a press is a drag (`SIDEBAR_DRAG_DISTANCE`).
pub(crate) const DISTANCE: f32 = 6.0;

/// An entry of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum At {
    Row(Arc<str>, String),
    Heading(Part, String),
}

impl At {
    fn name(&self) -> String {
        match self {
            Self::Row(server, thread) => groups::row_name(server, thread),
            Self::Heading(part, group) => groups::heading_name(*part == Part::Pinned, group),
        }
    }
}

/// Where what is dragged would go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Goal {
    /// Between two of the others, which are next to each other without it: among the pinned, or
    /// among the active.
    Between {
        above: Option<At>,
        below: Option<At>,
        pinned: bool,
    },
    /// A place with no thread of its own: the settled ones, or an empty block.
    Marker(Marker),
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
    /// What was let go while a press that gives a row another place had no answer yet.
    waiting: Option<Waiting>,
    /// A file or folder of a tree is on the pointer: the message fields show that they take it.
    pub(crate) path: bool,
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

/// A drop that no server was told of yet: it is planned once the servers say where the rows are,
/// and the list is shown by it until then.
struct Waiting {
    what: Late,
    server: Arc<str>,
    thread: String,
    /// Where the list had the row when it was let go.
    stood: Option<(Section, bool)>,
    shown: (u64, Ahead),
    /// What the servers said when that was worked out.
    of: Vec<Arc<ShellView>>,
}

/// What is dropped late, and where.
enum Late {
    Cards(Moving),
    Short(short_drag::Moving),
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
            waiting: None,
            path: false,
            telling: None,
            drops: 0,
            answers: channel(),
        }
    }
}

impl State {
    /// The drop the list is shown by. Another has another number.
    pub(super) fn shown_drop(&self) -> Option<u64> {
        self.shown().map(|(drop, _)| *drop)
    }

    /// The drop that was made, or the one that letting go now would make.
    fn shown(&self) -> Option<&(u64, Ahead)> {
        let moving = || self.moving.as_ref()?.ahead.as_ref();
        let waiting = || self.waiting.as_ref().map(|it| &it.shown);
        self.held.as_ref().or_else(waiting).or_else(moving)
    }

    /// Something is dragged, and the list is drawn with it where it would go.
    pub(super) fn is_ahead(&self) -> bool {
        self.moving.as_ref().is_some_and(|it| it.ahead.is_some())
    }

    /// Puts the rows as the shown drop leaves them. Without a Working section what runs is among
    /// the active ones.
    pub(super) fn arrange(&self, listed: &mut [(Arc<str>, Arc<ThreadRow>)], shelved: bool) {
        match self.shown() {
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

impl Lifted {
    /// The pointer that holds it is there; none while it is not over the list.
    fn hold(&mut self, at: Option<[f32; 2]>) {
        self.seen = at.map(|at| [at[0] - self.grab[0], at[1] - self.grab[1]]);
    }
}

struct Telling {
    drop: u64,
    /// The server that has a step to answer.
    server: String,
    rest: VecDeque<Step>,
}

pub(super) struct Moving {
    pub server: Arc<str>,
    pub thread: String,
    /// A group's heading is dragged instead of a row.
    pub heading: Option<(Part, String)>,
    /// Where it would go, and where else if it cannot go there; and whether that is, or was last,
    /// among the pinned.
    goals: Vec<Goal>,
    pub pinned: bool,
    /// What the servers said when that was worked out.
    of: Vec<Arc<ShellView>>,
    /// The list as letting go would leave it, and what else that does. None where it changes nothing.
    ahead: Option<(u64, Ahead)>,
    verb: Option<Verb>,
}

struct Aim {
    verb: Option<Verb>,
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

/// The entry that says the same as this goal to the web app's rule: what it is over comes to lie on
/// the side it was dragged from. None for the place it has.
fn over(items: &[Item], dragged: &str, goal: &Goal) -> Option<String> {
    let place = |id: &str| items.iter().position(|item| item.id() == id);
    let from = place(dragged)?;
    let (above, below, pinned) = match goal {
        Goal::Marker(marker) => return Some(groups::marker_name(*marker)),
        Goal::Between {
            above,
            below,
            pinned,
        } => (above.as_ref(), below.as_ref(), *pinned),
    };
    let divider = groups::marker_name(Marker::PinnedDivider);
    let line = place(&divider)?;
    let named = |at: Option<&At>| {
        let name = at?.name();
        let place = place(&name).filter(|place| (*place < line) == pinned)?;
        Some((place, name))
    };
    // Below the heading of a closed group is below the last of its threads, not among them.
    let last_in = |(at, name): (usize, String)| match above {
        Some(At::Heading(_, group)) => {
            let rest = items[at + 1..].iter();
            let hidden = rest.take_while(|item| item.hidden_in(group)).count();
            (at + hidden, items[at + hidden].id().to_owned())
        }
        _ => (at, name),
    };
    let (above, below) = (named(above).map(last_in), named(below));
    if let Some((_, name)) = above.filter(|(at, _)| *at > from) {
        return Some(name);
    }
    let last = below.is_none();
    if let Some((_, name)) = below.filter(|(at, _)| *at < from) {
        return Some(name);
    }
    // Past the line between the two parts, and past nothing else.
    if pinned != (from < line) {
        return Some(divider);
    }
    // Up from a shelf, below the last of the active: over the first heading of a shelf.
    let shelf = |item: &Item| {
        [
            Marker::WorkingHeader,
            Marker::SnoozedHeader,
            Marker::SettledHeader,
        ]
        .iter()
        .any(|marker| item.id() == groups::marker_name(*marker))
    };
    let end = { items.iter() }.position(shelf)?;
    (last && !pinned && end < from).then(|| items[end].id().to_owned())
}

/// Whether every server says the same as before.
fn same_lists(now: &[Arc<ShellView>], was: &[Arc<ShellView>]) -> bool {
    now.len() == was.len() && { now.iter().zip(was) }.all(|(now, was)| Arc::ptr_eq(now, was))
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
    fn arranged(main: &Main, all: &[Listed]) -> Vec<Listed> {
        let mut all = all.to_vec();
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

    /// Every row of every server as that has it, each in the section it is listed in. What was
    /// pressed and is not there yet says nothing of where a drop has come to.
    pub(super) fn every_row<'a>(&'a self, main: &'a Main) -> Vec<Rows<'a>> {
        let shelved = working_shelf(main);
        self.every_screen(main)
            .map(|(server, screen)| {
                let rows = &screen.server_shell().threads;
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

    /// Something of the list is on the pointer.
    #[must_use]
    pub fn is_dragging_row(&self) -> bool {
        self.dragging.carried
    }

    /// Whether a drag can begin.
    pub(crate) fn can_drag(&self) -> bool {
        self.dragging.held.is_none()
            && self.dragging.telling.is_none()
            && self.dragging.waiting.is_none()
    }

    /// A press that gives a row of any server another place has no answer yet: a drop made now is
    /// planned after it.
    pub(super) fn places_on_their_way(&self) -> bool {
        self.main().is_some_and(|main| {
            self.every_screen(main)
                .any(|(_, it)| it.places_on_their_way())
        })
    }

    /// Something of the cards is dragged that can be put somewhere there.
    pub(crate) fn drags_in_cards(&self) -> bool {
        self.dragging.moving.is_some()
    }

    /// It is a heading, with its group.
    pub(crate) fn drags_group(&self) -> bool {
        { self.dragging.moving.as_ref() }.is_some_and(|it| it.heading.is_some())
    }

    /// Whether letting go now would put what is dragged somewhere else in the cards.
    #[must_use]
    pub fn makes_room(&self) -> bool {
        self.dragging.is_ahead()
    }

    /// How a row of the list that is on the pointer is seen in its place there: not at all while
    /// the others keep room for it, and faint where it stays once it has left the list. None for
    /// the others.
    pub(crate) fn dragged(&self, it: &Listed) -> Option<f32> {
        let moving = self.dragging.moving.as_ref()?;
        let is = match &moving.heading {
            Some((part, group)) => {
                it.group.as_deref() == Some(group.as_str())
                    && it.pinned == (*part == Part::Pinned)
                    && !matches!(it.row.section, Section::Snoozed | Section::Settled)
            }
            None => *moving.server == *it.server && moving.thread == it.row.id,
        };
        is.then(|| self.seen_in_place())
    }

    /// The same for a group's heading.
    pub(crate) fn dragged_heading(&self, part: Part, group: &str) -> Option<f32> {
        let heading = self.dragging.moving.as_ref()?.heading.as_ref()?;
        (heading.0 == part && heading.1 == group).then(|| self.seen_in_place())
    }

    fn seen_in_place(&self) -> f32 {
        let lifted = self.dragging.lifted.as_ref();
        let over = lifted.is_some_and(|it| it.seen.is_some());
        if over { 0.0 } else { 0.5 }
    }

    /// The row that is dragged is taken from this shelf.
    pub(crate) fn is_from(&self, main: &Main, shelf: Section) -> bool {
        let moving = { self.dragging.moving.as_ref() }.filter(|it| it.heading.is_none());
        moving.is_some_and(|moving| {
            let mut rows = self.resting(main).into_iter();
            rows.any(|it| {
                *it.server == *moving.server
                    && it.row.id == moving.thread
                    && it.row.section == shelf
            })
        })
    }

    /// The lines of the list that are on the pointer.
    pub(crate) fn dragged_lines(&self) -> Vec<String> {
        let moving = self.dragging.moving.as_ref();
        let lifted = self.dragging.lifted.as_ref().filter(|_| moving.is_some());
        lifted.map_or_else(Vec::new, |it| self.keys_of(&it.what))
    }

    /// What letting go does besides moving it.
    #[must_use]
    pub fn drop_verb(&self) -> Option<Verb> {
        self.dragging.moving.as_ref()?.verb
    }

    /// Whether what is dragged goes to a place with no thread of its own.
    pub(crate) fn goes_to(&self, marker: Marker) -> bool {
        let moving = { self.dragging.moving.as_ref() }.filter(|it| it.ahead.is_some());
        moving.is_some_and(|it| it.goals.first() == Some(&Goal::Marker(marker)))
    }

    /// The places the list adds while a row is dragged: where it is pinned when none is, where it
    /// joins the active ones when there are none, and the settled ones when there are no others.
    pub(crate) fn drop_places(&self, main: &Main) -> Vec<Marker> {
        let moving = { self.dragging.moving.as_ref() }.filter(|it| it.heading.is_none());
        let Some(moving) = moving else {
            return Vec::new();
        };
        let all = self.resting(main);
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
        let settled = others().any(|it| it.row.section == Section::Settled);
        if !settled && others().count() < all.len() {
            places.push(Marker::SettledHeader);
        }
        places
    }

    /// Whether the row of this thread can be taken to another place now.
    pub(super) fn may_move(&self, server: &str, thread: &str) -> bool {
        self.can_drag()
            && self.server_screen(server).is_some_and(|main| {
                main.can_arrange()
                    && main.starting_row(thread).is_none()
                    && main.renaming().is_none_or(|it| it.thread != thread)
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
            let pinned = match &row.heading {
                Some((part, _)) => *part == Part::Pinned,
                None => self.main().is_some_and(|main| {
                    let all = self.one_list(main);
                    all.iter()
                        .any(|it| *it.server == *row.server && it.row.id == row.thread && it.pinned)
                }),
            };
            self.dragging.moving = Some(Moving {
                server: Arc::clone(&row.server),
                thread: row.thread.clone(),
                heading: row.heading.clone(),
                goals: Vec::new(),
                pinned,
                of: Vec::new(),
                ahead: None,
                verb: None,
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
        lifted.hold(drag.pointer().filter(|_| over));
    }

    /// What is dragged, and where the row it was taken from would stand in the window: its top, and
    /// the pointer. None while it is not over the list.
    pub(super) fn on_pointer(&self) -> Option<(&Moving, f32, f32)> {
        let moving = self.dragging.moving.as_ref()?;
        let lifted = self.dragging.lifted.as_ref()?;
        let [_, y] = lifted.seen?;
        Some((moving, y - lifted.inner[1], y + lifted.grab[1]))
    }

    /// The rows of the list and its shelves as they are drawn.
    pub(super) fn drawn_rows(&self, main: &Main) -> Vec<Listed> {
        Self::arranged(main, &self.one_list(main))
    }

    /// The same without what is dragged now.
    pub(super) fn resting(&self, main: &Main) -> Vec<Listed> {
        Self::arranged(main, &self.list_at_rest(main))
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
        let all = self.drawn_rows(main);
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

    /// What is dragged is over the list at the first of these goals: the list makes room where it
    /// would go. Where it cannot go there it goes to the next, and with none it stays.
    pub(super) fn aim_at(&mut self, goals: &[Goal]) {
        let Some(moving) = &self.dragging.moving else {
            return;
        };
        if moving.goals.first() == goals.first() {
            return;
        }
        self.aim_anew(goals.to_vec());
    }

    /// The same, whether or not it was there before.
    fn aim_anew(&mut self, goals: Vec<Goal>) {
        let Some(moving) = &self.dragging.moving else {
            return;
        };
        let of = self.said();
        let aim = self.aim(moving, &goals);
        self.dragging.drops += 1;
        let drop = self.dragging.drops;
        let Some(moving) = &mut self.dragging.moving else {
            return;
        };
        moving.pinned = match goals.first() {
            Some(Goal::Between { pinned, .. }) => *pinned,
            Some(Goal::Marker(Marker::PinnedHeader)) => true,
            Some(Goal::Marker(_)) => false,
            None => moving.pinned,
        };
        moving.goals = goals;
        moving.of = of;
        moving.verb = aim.as_ref().and_then(|aim| aim.verb);
        moving.ahead = aim.map(|aim| (drop, aim.held));
    }

    /// What every server says now.
    fn said(&self) -> Vec<Arc<ShellView>> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        { self.every_screen(main) }
            .map(|(_, screen)| Arc::clone(&screen.view.shell))
            .collect()
    }

    /// The list is drawn as letting go would leave it, also after a server said something new.
    fn follow_news(&mut self) -> bool {
        let Some(moving) = { self.dragging.moving.as_ref() }.filter(|it| !it.goals.is_empty())
        else {
            return false;
        };
        if same_lists(&self.said(), &moving.of) {
            return false;
        }
        self.aim_anew(moving.goals.clone());
        true
    }

    /// Where the list has a row, and whether it is pinned. What runs is one of the active.
    fn stands(&self, server: &str, thread: &str) -> Option<(Section, bool)> {
        let row = self.server_screen(server)?.view.shell.thread(thread)?;
        let section = match row.section {
            Section::Working => Section::Active,
            other => other,
        };
        Some((section, row.pinned))
    }

    /// Shows the list by a drop that waits for the answers of what was pressed before it.
    fn wait_to_drop(&mut self, what: Late, server: Arc<str>, thread: String, ahead: Ahead) {
        self.dragging.drops += 1;
        self.dragging.waiting = Some(Waiting {
            stood: self.stands(&server, &thread),
            shown: (self.dragging.drops, ahead),
            of: self.said(),
            what,
            server,
            thread,
        });
    }

    /// The same for a drop in the short list.
    pub(super) fn wait_to_drop_short(
        &mut self,
        moving: short_drag::Moving,
        server: Arc<str>,
        thread: String,
        pending: groups::Pending,
    ) {
        self.wait_to_drop(
            Late::Short(moving),
            server,
            thread,
            Ahead::Headings(pending),
        );
    }

    /// Tells the servers of a drop that waited, once no place is only guessed. True when the list is
    /// to be drawn anew.
    fn follow_waiting(&mut self) -> bool {
        let Some(mut waiting) = self.dragging.waiting.take() else {
            return false;
        };
        let waits = self.places_on_their_way();
        let said = self.said();
        if waits && same_lists(&said, &waiting.of) {
            self.dragging.waiting = Some(waiting);
            return false;
        }
        // Pressed since, or its own press was refused: that counts, and not where it was let go.
        if self.stands(&waiting.server, &waiting.thread) != waiting.stood {
            return true;
        }
        let plan = match &waiting.what {
            Late::Cards(moving) => {
                let aim = self.aim(moving, &moving.goals);
                aim.map(|aim| (aim.held, aim.steps))
            }
            Late::Short(moving) => {
                let late = self.late_in_short(moving);
                late.map(|(pending, steps)| (Ahead::Headings(pending), steps))
            }
        };
        // It is there already, or cannot go there any more.
        let Some((ahead, steps)) = plan else {
            return true;
        };
        if waits {
            self.dragging.drops += 1;
            waiting.shown = (self.dragging.drops, ahead);
            waiting.of = said;
            self.dragging.waiting = Some(waiting);
        } else {
            self.hold(ahead, steps);
        }
        true
    }

    /// The goals the list is shown by, where the pointer is still there.
    pub(super) fn shown_goals(&self, at: [f32; 2]) -> Option<Vec<Goal>> {
        let lifted = self.dragging.lifted.as_ref()?;
        let seen = lifted.seen?;
        let still = |axis: usize| (seen[axis] + lifted.grab[axis] - at[axis]).abs() < 0.5;
        (still(0) && still(1)).then(|| self.dragging.moving.as_ref().map(|it| it.goals.clone()))?
    }

    /// It was let go at the first of these goals.
    pub(super) fn drop_at(&mut self, goals: &[Goal]) {
        if !self.can_drag() {
            return;
        }
        let moving = self.dragging.moving.as_ref();
        let Some(aim) = moving.and_then(|moving| self.aim(moving, goals)) else {
            return;
        };
        let Some(mut moving) = self.dragging.moving.take() else {
            return;
        };
        if self.places_on_their_way() {
            moving.goals = goals.to_vec();
            let (server, thread) = (Arc::clone(&moving.server), moving.thread.clone());
            self.wait_to_drop(Late::Cards(moving), server, thread, aim.held);
        } else {
            self.hold(aim.held, aim.steps);
        }
    }

    /// The pointer let go there, which it may not have moved to before.
    pub(super) fn let_go_at(&mut self, at: [f32; 2]) {
        if let Some(lifted) = &mut self.dragging.lifted {
            lifted.hold(Some(at));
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
        let waiting = || self.dragging.waiting.as_ref().map(|it| &it.shown);
        match self.dragging.held.as_ref().or_else(waiting) {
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

    /// What letting go would do at the first of these goals that takes it. None where that changes
    /// nothing.
    fn aim(&self, moving: &Moving, goals: &[Goal]) -> Option<Aim> {
        let main = self.main()?;
        let rows = self.resting(main);
        goals.iter().find_map(|goal| match goal {
            // It is there already: the heading may have come to where the row was. The web app's
            // rule would put it above that, among the active.
            Goal::Marker(Marker::SettledHeader) if self.is_from(main, Section::Settled) => None,
            Goal::Between {
                above,
                below,
                pinned,
            } if moving.heading.is_none() && rows.iter().all(|it| it.group.is_none()) => {
                let edge = (above.as_ref(), below.as_ref());
                self.aim_among_rows(main, &rows, moving, edge, *pinned)
                    .unwrap_or_else(|| self.aim_among_headings(main, &rows, moving, goal))
            }
            _ => self.aim_among_headings(main, &rows, moving, goal),
        })
    }

    /// Among the active and the pinned alone. The outer None where the row is from a shelf.
    fn aim_among_rows(
        &self,
        main: &Main,
        rows: &[Listed],
        moving: &Moving,
        (above, below): (Option<&At>, Option<&At>),
        pinned: bool,
    ) -> Option<Option<Aim>> {
        let rows: Vec<&Listed> = { rows.iter() }
            .filter(|it| it.row.section == Section::Active)
            .collect();
        let is =
            |it: &Listed, server: &str, thread: &str| *it.server == *server && it.row.id == thread;
        let at = { rows.iter() }.position(|it| is(it, &moving.server, &moving.thread))?;
        let others = { rows.iter().enumerate() }
            .filter(|(from, it)| *from != at && it.row.pinned == pinned)
            .map(|(_, it)| it);
        let place = |of: Option<&At>| match of {
            Some(At::Row(server, thread)) => others.clone().position(|it| is(it, server, thread)),
            _ => None,
        };
        // Either may have left meanwhile. Where that above was the last of its part it is the end
        // still; below the last pinned one the active ones begin, if any were there.
        let begins = below.is_some()
            && above.is_none_or(|above| match above {
                At::Row(server, thread) => {
                    !pinned
                        && rows
                            .iter()
                            .any(|it| it.row.pinned && is(it, server, thread))
                }
                At::Heading(..) => true,
            });
        let to = { place(above).map(|above| above + 1) }
            .or_else(|| place(below))
            .unwrap_or_else(|| if begins { 0 } else { others.clone().count() });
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
        );
        Some(steps.map(|steps| {
            let held = Held::new(&placed, &every, placed[at], spot, &steps);
            let verb = if pinned { Verb::Pin } else { Verb::Unpin };
            Aim {
                verb: (rows[at].row.pinned != pinned).then_some(verb),
                held: Ahead::List(Box::new(held)),
                steps,
            }
        }))
    }

    /// The same in a list with group headings, and from and to the shelves.
    fn aim_among_headings(
        &self,
        main: &Main,
        rows: &[Listed],
        moving: &Moving,
        goal: &Goal,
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
        let dragged = match &moving.heading {
            Some((part, group)) => groups::heading_name(*part == Part::Pinned, group),
            None => groups::row_name(&moving.server, &moving.thread),
        };
        let target = over(&world.items, &dragged, goal)?;
        let drop = groups::drop(&world, &dragged, &target, self.now)?;
        // From a shelf a thread keeps its group, and would go there instead of below the last row.
        let shelved = matches!(
            drop.source,
            groups::Section::Snoozed | groups::Section::Settled
        );
        let last = matches!(goal, Goal::Between { below: None, .. });
        if last && shelved && world.rows.get(&dragged)?.group != drop.group {
            return None;
        }
        let steps = groups::steps(&drop, &every);
        if steps.is_empty() {
            return None;
        }
        let verb = match (drop.source, drop.section) {
            (from, to) if from == to => None,
            (_, groups::Section::Pinned) => Some(Verb::Pin),
            (_, groups::Section::Settled) => Some(Verb::Settle),
            (groups::Section::Pinned, _) => Some(Verb::Unpin),
            (groups::Section::Settled, _) => Some(Verb::Unsettle),
            _ => Some(Verb::Wake),
        };
        let held = Ahead::Headings(groups::Pending::new(&steps, drop.order, &every, self.now));
        Some(Aim { verb, held, steps })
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
        let mut changed = self.follow_news();
        changed |= self.follow_waiting();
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
