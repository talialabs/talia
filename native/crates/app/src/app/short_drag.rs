//! A row or a group's heading of the short thread list, dragged to another place. The list makes
//! room where it would go, and the row on the pointer says what letting go does. Where a drag goes
//! and what the servers are told is worked out in `talia_native_client::shell::short_drag`; which
//! entry it is over goes by the `refurnish` fork's `Sidebar.drag.ts`, on the places the entries
//! have while nothing is dragged.

use std::ops::Range;
use std::sync::Arc;

use talia_native_client::shell::Section as Shelf;
use talia_native_client::shell::across::Placed;
use talia_native_client::shell::inbox::Kind;
use talia_native_client::shell::order::Step;
use talia_native_client::shell::short_drag::{
    At, Dropped, Item, Marker, Section, Target, Verb, World, verb,
};
use talia_native_client::thread_groups::Part;
use talia_native_client::thread_groups::drag::{Pending, row_name};

use super::App;
use super::Main;
use super::short_list::{Line, Short, is_slim, on};
use crate::short_list::{BETWEEN, ROW, SLIM, SLOT, height, line_key};
use crate::sidebar::ThreadDrag;

/// What is dragged, and over which entry.
pub(super) struct Moving {
    server: Arc<str>,
    thread: String,
    heading: Option<(Part, String)>,
    /// Where the pointer was last, and whether it went on into the pinned ones or out of them.
    pointer: Option<f32>,
    in_pinned: Option<bool>,
    over: Option<At>,
}

/// Where the pointer is: in the list down from its top, or in what rests at its lower edge.
#[derive(Clone, Copy)]
pub(crate) enum Place {
    List(f32),
    Shelves(f32),
}

/// The lines of the list that are on the pointer: they keep their room and are not seen.
#[derive(Clone)]
pub(crate) struct Lifted {
    pub lines: Range<usize>,
    /// The room of a row that is another height where it goes.
    pub height: Option<f32>,
    /// Off the list: the row stays where it is, faint.
    pub away: bool,
    /// Whether the settled ones are where it goes; none for a heading, which never does.
    pub settles: Option<bool>,
}

/// How the row on the pointer is drawn.
#[derive(Clone, Copy, Default)]
pub(crate) struct Carried {
    pub verb: Option<Verb>,
    /// It goes into a pinned group and stands in as its rows do.
    pub inset: bool,
}

/// An entry of the list with its place there while nothing is dragged.
struct Entry {
    item: Item,
    top: f32,
    height: f32,
}

impl Entry {
    fn middle(&self) -> f32 {
        self.top + self.height / 2.0
    }

    fn at(&self) -> At {
        match &self.item {
            Item::Marker(marker) => At::Marker(*marker),
            Item::Thread { name, .. } | Item::Group { name, .. } => At::Name(name.clone()),
        }
    }

    fn is(&self, marker: Marker) -> bool {
        self.item == Item::Marker(marker)
    }

    fn is_shelf(&self) -> bool {
        self.is(Marker::SnoozedHeader) || self.is(Marker::SettledHeader)
    }

    /// A row that is closed away with its group has no place.
    fn is_drawn(&self) -> bool {
        !matches!(self.item, Item::Thread { hidden: true, .. })
    }
}

fn heading_name(part: Part, group: &str) -> String {
    format!("heading {part:?} {group}")
}

/// The entries as they are found, from the top.
struct Entries<'a> {
    short: &'a Short,
    all: Vec<Entry>,
    top: f32,
    divided: bool,
    groups: bool,
    idle: bool,
}

impl Entries<'_> {
    fn push(&mut self, item: Item, height: f32) {
        self.all.push(Entry {
            item,
            top: self.top,
            height: (height - BETWEEN).max(0.0),
        });
        self.top += height;
    }

    /// Everything pinned is above.
    fn divide(&mut self) {
        if !self.divided {
            self.divided = true;
            self.push(Item::Marker(Marker::PinnedDivider), 0.0);
        }
    }

    /// Everything idle is above.
    fn end_idle(&mut self) {
        self.divide();
        if !self.idle {
            self.idle = true;
            self.push(Item::Marker(Marker::ActivePlaceholder), 0.0);
        }
    }

    fn name(&self, at: usize) -> String {
        { self.short.threads.get(at) }
            .map(|it| row_name(&it.server, &it.row.id))
            .unwrap_or_default()
    }

    fn heading(&mut self, kind: Kind, height: f32) {
        let marker = match kind {
            Kind::Pinned => Marker::PinnedHeader,
            Kind::NeedsYou => Marker::NeedsHeader,
            Kind::Idle => Marker::IdleHeader,
            Kind::Drafts => Marker::Drafts,
            Kind::Working => Marker::WorkingHeader,
            Kind::Snoozed => Marker::SnoozedHeader,
            Kind::Settled => Marker::SettledHeader,
            Kind::Group | Kind::Folders => return,
        };
        match kind {
            Kind::Pinned => {}
            Kind::NeedsYou | Kind::Idle => self.divide(),
            _ => self.end_idle(),
        }
        self.push(Item::Marker(marker), height);
        match kind {
            Kind::Idle => self.end_idle(),
            Kind::Settled => self.push(Item::Marker(Marker::SettledPlaceholder), 0.0),
            _ => {}
        }
    }

    fn start_groups(&mut self, room: f32) {
        self.divide();
        if !self.groups {
            self.groups = true;
            self.push(Item::Marker(Marker::GroupsHeader), room);
        }
    }
}

fn section(kind: Kind) -> Section {
    match kind {
        Kind::Pinned => Section::Pinned,
        Kind::Working => Section::Working,
        Kind::Snoozed => Section::Snoozed,
        Kind::Settled => Section::Settled,
        _ => Section::Active,
    }
}

fn entries(short: &Short) -> Vec<Entry> {
    let mut found = Entries {
        short,
        all: Vec::new(),
        top: 0.0,
        divided: false,
        groups: false,
        idle: false,
    };
    let pinned = matches!(
        short.lines.first(),
        Some(Line::Section {
            kind: Kind::Pinned,
            ..
        })
    );
    if !pinned {
        found.push(Item::Marker(Marker::PinnedHeader), 0.0);
    }
    let mut lines = short.lines.iter().peekable();
    while let Some(line) = lines.next() {
        let room = height(short, line);
        match line {
            Line::Section { kind, .. } => found.heading(*kind, room),
            Line::Room => found.start_groups(room),
            Line::Group { head, alone } => {
                if *alone {
                    found.start_groups(0.0);
                }
                let section = match head.part {
                    Part::Pinned => Section::Pinned,
                    Part::Active => Section::Active,
                    Part::Snoozed => Section::Snoozed,
                    Part::Settled => Section::Settled,
                };
                let group = head.group.id.clone();
                let name = heading_name(head.part, &group);
                let item = Item::Group {
                    name,
                    section,
                    group: group.clone(),
                };
                found.push(item, room);
                for &at in &head.rows {
                    let line = lines.next_if(
                        |line| matches!(line, Line::Thread { at: shown, .. } if *shown == at),
                    );
                    let item = Item::Thread {
                        name: found.name(at),
                        section,
                        group: Some(group.clone()),
                        hidden: line.is_none(),
                    };
                    found.push(item, line.map_or(0.0, |line| height(short, line)));
                }
            }
            Line::Thread { at, kind, .. } => {
                let item = Item::Thread {
                    name: found.name(*at),
                    section: section(*kind),
                    group: None,
                    hidden: false,
                };
                found.push(item, room);
            }
            // A part of the drafts, which are one entry.
            Line::Draft(_) => {
                found.top += room;
                if let Some(last) = found.all.last_mut() {
                    last.height += room;
                }
            }
            Line::More(_) | Line::Slot(..) => found.top += room,
        }
    }
    found.end_idle();
    found.all
}

fn name_of(entry: &Entry) -> Option<&str> {
    match &entry.item {
        Item::Marker(_) => None,
        Item::Thread { name, .. } | Item::Group { name, .. } => Some(name),
    }
}

/// The entry a dragged heading is over: its leading edge says how far it went past the middles of
/// the others (`groupDragOver`).
fn heading_over(all: &[Entry], from: usize, top: f32, valid: impl Fn(&At) -> bool) -> At {
    let home = &all[from];
    let group = home.item.group();
    let members = { all[from + 1..].iter() }
        .take_while(|it| matches!(it.item, Item::Thread { .. }) && it.item.group() == group)
        .count();
    let end = from + 1 + members;
    let bottom = { all[from..end].iter() }
        .filter(|it| it.is_drawn())
        .map(|it| it.top + it.height)
        .fold(home.top, f32::max);
    let up = top < home.top;
    let edge = if up { top } else { top + bottom - home.top };
    let mut others: Vec<&Entry> = if up {
        all[..from].iter().rev().collect()
    } else {
        all[end..].iter().collect()
    };
    others.retain(|it| it.is_drawn());
    let crossed = { others.into_iter() }
        .take_while(|it| !it.is_shelf())
        .take_while(|it| {
            if up {
                it.middle() >= edge
            } else {
                it.middle() <= edge
            }
        })
        .map(Entry::at);
    { crossed.filter(valid) }
        .last()
        .unwrap_or_else(|| home.at())
}

/// The entry a dragged row is over (`createSidebarCollisionDetection`). `y` is the middle of the
/// row, `pointer` the pointer, both down from the top of the list.
fn row_over(
    all: &[Entry],
    from: usize,
    moving: &mut Moving,
    (y, pointer): (f32, f32),
    in_list: bool,
    valid: impl Fn(&At) -> bool,
) -> At {
    let home = &all[from];
    let source = match home.item {
        Item::Thread { section, .. } | Item::Group { section, .. } => section,
        Item::Marker(_) => return home.at(),
    };
    let nearest = |range: Range<usize>| {
        let mut best: Option<(f32, usize)> = None;
        for at in range {
            let it = &all[at];
            // The app fills Working itself: its heading takes no drop from the room above it.
            if !it.is_drawn() || it.is(Marker::WorkingHeader) {
                continue;
            }
            let next = all.get(at + 1);
            let slot = it.is(Marker::ActivePlaceholder)
                && next.is_none_or(|next| matches!(next.item, Item::Marker(_)));
            let height = if slot { SLOT } else { it.height };
            let away = (it.top + height / 2.0 - y).abs();
            if best.is_some_and(|(least, _)| away > least) {
                break;
            }
            best = Some((away, at));
        }
        best.map(|(_, at)| at)
    };
    let divider = { all.iter() }
        .position(|it| it.is(Marker::PinnedDivider))
        .unwrap_or(0);
    let shelf = all.iter().position(Entry::is_shelf);
    // A group takes any row over its own. Where Pinned ends with one, what is below it is the place
    // of a single pin.
    let after_group = divider
        .checked_sub(1)
        .is_some_and(|last| all[last].item.group().is_some());
    let slot = { all.iter() }
        .find(|it| after_group && (it.is(Marker::NeedsHeader) || it.is(Marker::GroupsHeader)))
        .map(|it| it.top + it.height);
    let was = moving.pointer.replace(pointer).unwrap_or(home.middle());
    let line = all[divider].top;
    let from_pinned = source == Section::Pinned;
    let mut pinned = moving.in_pinned.unwrap_or(from_pinned);
    if pointer < was && pointer <= slot.unwrap_or(line) {
        pinned = true;
    } else if pointer > was && pointer >= slot.unwrap_or(line).max(line) {
        pinned = false;
    }
    moving.in_pinned = Some(pinned);
    let first = divider + usize::from(!from_pinned);
    let found = if pinned {
        nearest(0..first)
    } else if in_list || shelf.is_none() {
        let parked = matches!(source, Section::Settled | Section::Snoozed);
        let end = shelf.map_or(all.len(), |at| at + usize::from(parked));
        nearest(first..end)
    } else {
        let away = |at: &usize| (all[*at].middle() - y).abs();
        { (0..all.len()).filter(|at| all[*at].is_drawn()) }
            .min_by(|a, b| away(a).total_cmp(&away(b)))
    };
    let Some(found) = found.filter(|at| *at != from) else {
        return home.at();
    };
    let at = all[found].at();
    if valid(&at) { at } else { home.at() }
}

enum Plan {
    Thread(Dropped),
    Pinned(Vec<String>),
}

impl App {
    fn short_moving(&self) -> Option<&Moving> {
        self.short.moving.as_ref()
    }

    pub(crate) fn drags_in_short(&self) -> bool {
        self.short_moving().is_some()
    }

    /// Something of the short list is dragged. What the app places itself goes only to a message.
    pub(super) fn lift_in_short(&mut self, row: &ThreadDrag) {
        let Some(main) = self.main() else { return };
        let may = match &row.heading {
            Some((part, _)) => self.can_drag() && matches!(part, Part::Pinned | Part::Active),
            None => {
                let short = self.short_list(main);
                let sorts = short.lines.iter().any(|line| match line {
                    Line::Thread { at, kind, .. } => {
                        !matches!(kind, Kind::NeedsYou | Kind::Working | Kind::Folders) && {
                            short.threads.get(*at)
                        }
                        .is_some_and(|it| *it.server == *row.server && it.row.id == row.thread)
                    }
                    _ => false,
                });
                sorts && self.may_move(&row.server, &row.thread)
            }
        };
        if may {
            let mut moving = Moving {
                server: Arc::clone(&row.server),
                thread: row.thread.clone(),
                heading: row.heading.clone(),
                ..Moving::default()
            };
            moving.over = Some(At::Name(moving.name()));
            self.short.moving = Some(moving);
        }
    }

    pub(super) fn end_short_drag(&mut self) {
        self.short.moving = None;
    }

    /// The list a drag goes by: with a heading for the settled ones also where there are none.
    fn short_for_drag(&self, main: &Main) -> Short {
        let mut short = self.short_list(main);
        let settled = short.lines.iter().any(|line| {
            matches!(
                line,
                Line::Section {
                    kind: Kind::Settled,
                    ..
                }
            )
        });
        if !settled && self.drags_in_short() {
            let mut lines = short.lines.to_vec();
            lines.push(Line::Section {
                kind: Kind::Settled,
                count: 0,
                open: main.low_open_in_short(Shelf::Settled),
                fixed: false,
            });
            short.lines = lines.into();
        }
        short
    }

    /// What letting go over an entry does; none where that is nothing.
    fn short_plan(
        &self,
        main: &Main,
        short: &Short,
        items: &[Item],
        moving: &Moving,
        over: &At,
    ) -> Option<Plan> {
        let every = self.every_row(main);
        let every: Vec<_> = every
            .iter()
            .map(|(server, rows)| (*server, &**rows))
            .collect();
        let placed = |at: usize| {
            short.threads.get(at).map(|it| Placed {
                server: &it.server,
                row: &it.row,
            })
        };
        let pinned: Vec<Placed<'_>> = { short.lines.iter() }
            .filter_map(|line| match line {
                Line::Thread {
                    at,
                    kind: Kind::Pinned,
                    inset: false,
                } => placed(*at),
                _ => None,
            })
            .collect();
        let kept = self.short_kept();
        let world = World {
            items,
            pinned_open: !kept.is_closed(Kind::Pinned),
            idle_open: !kept.is_closed(Kind::Idle),
            pinned: &pinned,
            every: &every,
            writable: |server: &str| self.server_screen(server).is_some_and(Main::can_arrange),
            grouping: |server: &str| {
                self.server_screen(server)
                    .is_some_and(|one| one.draws_groups())
            },
        };
        if let Some((part, group)) = &moving.heading {
            let held = self.short_pinned_groups(short);
            let name = heading_name(*part, group);
            let (_, next) = world.drop_group(&held, &name, over)?;
            return Some(Plan::Pinned(next));
        }
        let moved = { short.threads.iter() }
            .find(|it| it.server == moving.server && it.row.id == moving.thread)?;
        let moved = Placed {
            server: &moved.server,
            row: &moved.row,
        };
        // As its rows have it: the heading may be drawn with another sign.
        let group_of = |id: &str| {
            { short.threads.iter() }
                .filter_map(|it| it.row.group.as_deref())
                .find(|member| member.group.id == id)
                .map(|member| member.group.clone())
        };
        let name = row_name(moved.server, &moved.row.id);
        world
            .drop_thread(moved, &name, over, group_of)
            .map(Plan::Thread)
    }

    /// The pinned groups as they are kept, or, before that, as they are listed.
    pub(super) fn short_pinned_groups(&self, short: &Short) -> Vec<String> {
        if let Some(kept) = &self.short_kept().pinned_groups {
            return kept.clone();
        }
        short.pinned_groups()
    }

    /// The dragged row or heading is somewhere in the list, or nowhere in it.
    pub(crate) fn aim_in_short(&mut self, place: Option<Place>) {
        let Some(mut moving) = self.short.moving.take() else {
            return;
        };
        moving.over = place.and_then(|place| self.short_over(&mut moving, place));
        self.short.moving = Some(moving);
    }

    fn short_over(&self, moving: &mut Moving, place: Place) -> Option<At> {
        let main = self.main()?;
        let short = self.short_for_drag(main);
        let all = entries(&short);
        let items: Vec<Item> = all.iter().map(|it| it.item.clone()).collect();
        let name = moving.name();
        let from = all.iter().position(|it| name_of(it) == Some(&name))?;
        let grab = self.grabbed();
        let list: f32 = { short.lines[..short.low].iter() }
            .map(|line| height(&short, line))
            .sum();
        let (pointer, in_list) = match place {
            Place::List(y) => (y, true),
            Place::Shelves(y) => (list + y, false),
        };
        // What is lifted stops under the word "Pinned".
        let least = { all.first() }.map_or(0.0, |it| it.top + it.height);
        let top = (pointer - grab).max(least);
        let plan = Moving {
            server: Arc::clone(&moving.server),
            thread: moving.thread.clone(),
            heading: moving.heading.clone(),
            ..Moving::default()
        };
        let valid = |over: &At| self.short_plan(main, &short, &items, &plan, over).is_some();
        Some(if moving.heading.is_some() {
            heading_over(&all, from, top, valid)
        } else {
            let middle = top + all[from].height / 2.0;
            row_over(&all, from, moving, (middle, pointer), in_list, valid)
        })
    }

    /// What is dragged was let go in the list.
    pub(crate) fn drop_in_short(&mut self, place: Place) {
        self.aim_in_short(Some(place));
        let Some(moving) = self.short.moving.take() else {
            return;
        };
        if !self.can_drag() {
            return;
        }
        match self.plan_in_short(&moving) {
            Some(Plan::Pinned(next)) => self.keep_short(|kept| kept.pinned_groups = Some(next)),
            Some(Plan::Thread(dropped)) => {
                let Some(pending) = self.pending_in_short(&dropped) else {
                    return;
                };
                if self.places_on_their_way() {
                    let (server, thread) = (Arc::clone(&moving.server), moving.thread.clone());
                    self.wait_to_drop_short(moving, server, thread, pending);
                } else {
                    self.hold_drop(pending, dropped.steps);
                }
            }
            None => {}
        }
    }

    fn plan_in_short(&self, moving: &Moving) -> Option<Plan> {
        let main = self.main()?;
        let short = self.short_for_drag(main);
        let items: Vec<Item> = { entries(&short).into_iter() }.map(|it| it.item).collect();
        self.short_plan(main, &short, &items, moving, moving.over.as_ref()?)
    }

    fn pending_in_short(&self, dropped: &Dropped) -> Option<Pending> {
        let every = self.every_row(self.main()?);
        let every: Vec<_> = every
            .iter()
            .map(|(server, rows)| (*server, &**rows))
            .collect();
        Some(Pending::new(&dropped.steps, Vec::new(), &every, self.now))
    }

    /// What a drop that waited tells the servers now.
    pub(super) fn late_in_short(&self, moving: &Moving) -> Option<(Pending, Vec<Step>)> {
        match self.plan_in_short(moving)? {
            Plan::Thread(dropped) => Some((self.pending_in_short(&dropped)?, dropped.steps)),
            Plan::Pinned(_) => None,
        }
    }

    /// The keys of the lines that belong to what is dragged, its own first. A heading may be let
    /// go among the pinned groups or out of them.
    pub(super) fn keys_in_short(&self, main: &Main, what: &ThreadDrag) -> Vec<String> {
        let short = self.short_list(main);
        let in_part = |heading: Option<(Part, String)>| {
            let of = Moving {
                server: Arc::clone(&what.server),
                thread: what.thread.clone(),
                heading,
                ..Moving::default()
            };
            of.lines(&short)
        };
        let lines = match &what.heading {
            None => in_part(None),
            Some((part, group)) => { [*part, Part::Pinned, Part::Active].into_iter() }
                .find_map(|part| in_part(Some((part, group.clone())))),
        };
        { lines.unwrap_or_default() }
            .map(|at| line_key(&short, at))
            .collect()
    }

    fn short_target(&self, short: &Short, moving: &Moving) -> Option<Target> {
        let items: Vec<Item> = { entries(short).into_iter() }.map(|it| it.item).collect();
        let over = moving.over.as_ref()?;
        talia_native_client::shell::short_drag::target(&items, &moving.name(), over)
    }

    /// The list as it is drawn: with room where the dragged row or heading would go.
    pub(crate) fn short_drawn(&self, main: &Main) -> Short {
        let Some(moving) = self.short_moving().filter(|_| on(main)) else {
            return self.short_list(main);
        };
        let short = self.short_for_drag(main);
        let Some(target) = self.short_target(&short, moving) else {
            let mut short = short;
            if let Some(lines) = moving.lines(&short) {
                short.lifted = Some(Lifted {
                    lines,
                    height: None,
                    away: true,
                    settles: moving.heading.is_none().then_some(false),
                });
            }
            return short;
        };
        let idle_open = !self.short_kept().is_closed(Kind::Idle);
        moved(short, moving, &target, idle_open)
    }

    /// How the dragged row is drawn on the pointer.
    pub(crate) fn carried_in_short(&self) -> Carried {
        let found = self.short_moving().and_then(|moving| {
            let short = self.short_for_drag(self.main()?);
            let target = self.short_target(&short, moving)?;
            let at = moving.lines(&short)?.start;
            let Line::Thread { at, kind, .. } = &short.lines[at] else {
                return None;
            };
            let pinned = short.threads.get(*at)?.row.pinned;
            Some(Carried {
                verb: verb(section(*kind), pinned, &target),
                inset: target.group.is_some() && target.section == Section::Pinned,
            })
        });
        found.unwrap_or_default()
    }
}

impl Default for Moving {
    fn default() -> Self {
        Self {
            server: "".into(),
            thread: String::new(),
            heading: None,
            pointer: None,
            in_pinned: None,
            over: None,
        }
    }
}

impl Moving {
    fn name(&self) -> String {
        match &self.heading {
            Some((part, group)) => heading_name(*part, group),
            None => row_name(&self.server, &self.thread),
        }
    }

    /// The lines it has: its own, and those of a heading's rows.
    fn lines(&self, short: &Short) -> Option<Range<usize>> {
        let own = |line: &Line| match (line, &self.heading) {
            (Line::Group { head, .. }, Some((part, group))) => {
                head.part == *part && head.group.id == *group
            }
            (Line::Thread { at, .. }, None) => { short.threads.get(*at) }
                .is_some_and(|it| it.server == self.server && it.row.id == self.thread),
            _ => false,
        };
        let start = short.lines.iter().position(own)?;
        let mut end = start + 1;
        if let Line::Group { head, .. } = &short.lines[start] {
            let of =
                |line: &Line| matches!(line, Line::Thread { at, .. } if head.rows.contains(at));
            while short.lines.get(end).is_some_and(of) {
                end += 1;
            }
        }
        Some(start..end)
    }
}

/// The lines with what is dragged at its target.
fn moved(mut short: Short, moving: &Moving, target: &Target, idle_open: bool) -> Short {
    let Some(from) = moving.lines(&short) else {
        return short;
    };
    let row = moving.heading.is_none();
    let settles = target.section == Section::Settled;
    let mut lines = short.lines.to_vec();
    let mut low = short.low;
    let source = lines[from.start].clone();
    let mut room = None;
    if !target.stays {
        let block: Vec<Line> = lines.drain(from.clone()).collect();
        if from.start < low {
            low -= block.len();
        }
        if let Line::Thread { at, kind, .. } = source {
            drop_emptied(&mut lines, &mut low, at, kind, target);
            // A row that goes into a group keeps its own height.
            if (target.group.is_none() || settles) && is_slim(kind) != settles {
                room = Some(if settles { SLIM } else { ROW } + BETWEEN);
            }
        }
        if let Some(place) = place(&short, &lines, target, &moving.name(), row) {
            if place <= low {
                low += block.len();
            }
            lines.splice(place..place, block);
        }
    }
    if row {
        slots(&short, &mut lines, &mut low, &source, target, idle_open);
    }
    let start = lines.iter().position(|line| same(&short, line, &source));
    short.lifted = Some(Lifted {
        lines: start.map_or(0..0, |start| start..start + from.len()),
        height: room,
        away: false,
        settles: row.then_some(settles),
    });
    short.lines = lines.into();
    short.low = low;
    short
}

/// Takes off the headings that have nothing left once the thread `at` has gone.
fn drop_emptied(lines: &mut Vec<Line>, low: &mut usize, at: usize, kind: Kind, target: &Target) {
    let emptied = |line: &Line| match line {
        Line::Group { head, .. } => {
            head.rows == [at]
                && (target.group.as_ref() != Some(&head.group.id)
                    || target.section != section(kind))
        }
        Line::Section {
            kind: Kind::Snoozed,
            count: 1,
            ..
        } => kind == Kind::Snoozed && target.section != Section::Snoozed,
        _ => false,
    };
    while let Some(at) = lines.iter().position(emptied) {
        lines.remove(at);
        if at < *low {
            *low -= 1;
        }
    }
}

fn heading_at(lines: &[Line], of: Kind) -> Option<usize> {
    { lines.iter() }.position(|line| matches!(line, Line::Section { kind, .. } if *kind == of))
}

/// Where Idle ends, or would stand.
fn idle_end(lines: &[Line]) -> usize {
    let below = |line: &Line| {
        matches!(
            line,
            Line::Section {
                kind: Kind::Drafts | Kind::Working | Kind::Snoozed | Kind::Settled,
                ..
            }
        )
    };
    lines.iter().position(below).unwrap_or(lines.len())
}

/// Before which line it goes; none where the settled ones are closed and show no room for it.
fn place(short: &Short, lines: &[Line], target: &Target, name: &str, row: bool) -> Option<usize> {
    if target.section == Section::Settled {
        let at = heading_at(lines, Kind::Settled)?;
        let open = matches!(lines[at], Line::Section { open: true, .. });
        return open.then_some(at + 1);
    }
    let find = |name: &String| {
        { lines.iter() }.position(|line| line_name(short, line).as_ref() == Some(name))
    };
    let own = target.rows.iter().position(|one| one == name);
    let (above, below) = target.rows.split_at(own.unwrap_or(target.rows.len()));
    let above = above.iter().rev().find_map(find);
    let below = below.iter().skip(1).find_map(find);
    let after = |at: usize| at + 1;
    let of_group = |at: usize| match &lines[at] {
        Line::Group { .. } => true,
        Line::Thread { kind, inset, .. } => *kind == Kind::Group || *inset,
        _ => false,
    };
    if row && target.group.is_some() {
        return above.map(after);
    }
    if target.section == Section::Pinned {
        let first = heading_at(lines, Kind::Pinned).map_or(0, after);
        return Some(below.or(above.map(after)).unwrap_or(first));
    }
    if row {
        let idle = above.filter(|at| !of_group(*at)).map(after);
        let first = heading_at(lines, Kind::Idle).map(after);
        return Some(below.or(idle).or(first).unwrap_or_else(|| idle_end(lines)));
    }
    let pinned_end = || {
        let pinned = |line: &Line| match line {
            Line::Section { kind, .. } | Line::Thread { kind, .. } => *kind == Kind::Pinned,
            Line::Group { head, .. } => head.part == Part::Pinned,
            _ => false,
        };
        { lines.iter() }
            .position(|line| !pinned(line))
            .unwrap_or(lines.len())
    };
    let below = below.filter(|at| of_group(*at));
    let above = above.filter(|at| of_group(*at)).map(after);
    Some(below.or(above).unwrap_or_else(pinned_end))
}

/// Puts a box where an empty section would take the row.
fn slots(
    short: &Short,
    lines: &mut Vec<Line>,
    low: &mut usize,
    source: &Line,
    target: &Target,
    idle_open: bool,
) {
    let others = |lines: &[Line], of: Kind| {
        { lines.iter() }.any(|line| match line {
            Line::Thread { kind, .. } => *kind == of && !same(short, line, source),
            Line::Group { head, .. } => of == Kind::Settled && head.part == Part::Settled,
            _ => false,
        })
    };
    let from = |of: Kind| matches!(source, Line::Thread { kind, .. } if *kind == of);
    let goes = |of: Kind, section: Section| {
        if target.stays {
            from(of)
        } else {
            target.section == section && (target.group.is_none() || of == Kind::Settled)
        }
    };
    let idle = goes(Kind::Idle, Section::Active);
    if idle_open && !idle && !others(lines, Kind::Idle) {
        let at = heading_at(lines, Kind::Idle).map_or_else(|| idle_end(lines), |at| at + 1);
        lines.insert(at, Line::Slot(Kind::Idle, false));
        *low += 1;
    }
    let settled = goes(Kind::Settled, Section::Settled);
    if let Some(at) = heading_at(lines, Kind::Settled) {
        let open = matches!(lines[at], Line::Section { open: true, .. });
        if !(settled && (open || target.stays)) && !others(lines, Kind::Settled) {
            lines.insert(at + 1, Line::Slot(Kind::Settled, settled));
        }
    }
}

fn line_name(short: &Short, line: &Line) -> Option<String> {
    match line {
        Line::Thread { at, .. } => {
            { short.threads.get(*at) }.map(|it| row_name(&it.server, &it.row.id))
        }
        Line::Group { head, .. } => Some(heading_name(head.part, &head.group.id)),
        _ => None,
    }
}

fn same(short: &Short, a: &Line, b: &Line) -> bool {
    let name = line_name(short, a);
    name.is_some() && name == line_name(short, b)
}
