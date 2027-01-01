//! A list whose rows come, go and change places (`Sidebar.motion.ts`): a row that leaves is gone
//! early while the others close up, one that comes is seen late, when there is room for it, and one
//! that would cross the others, or go far, fades out where it was and in where it lands.
//!
//! The rows are at their new places at once, and glide there by an offset, as in the web app:
//! what Rune knows of a list that grows moves on springs, which start later and end later.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;
use std::time::Duration;

use rune::{
    Anim, Color, Curve, El, GrowthSpec, Live, ScrollPos, Spring, StreamEdge, Transition, col, edge,
    el,
};

use crate::values::{
    CONTROL, DROP, FAR, HERE, MOST, SHIFT, UNSEEN, USUAL, WAY, coming, ease, even, leaving, out,
};

/// The rows move on this.
#[must_use]
pub fn curve() -> Curve {
    out(SHIFT)
}

/// How a column of these rows grows. The room of a row that leaves is gone at once, and Rune would
/// cut the row off with it: nobody would see it fade.
#[must_use]
pub fn growth() -> GrowthSpec {
    GrowthSpec {
        edge: StreamEdge {
            clip: false,
            ..edge::FEATHER
        },
        ..GrowthSpec::default()
    }
}

/// How a list gets from the rows it had to those it has now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moves {
    /// It is there at once.
    Lands,
    /// What would go far fades out and in, also where it stays between its neighbours: the web app's
    /// rule since its redesign.
    Near,
    /// What stays between its neighbours slides, however far, as in the web app before that. Where a
    /// group folds, all below it goes far, and would be gone for a moment.
    Far,
    /// Something of the list is on the pointer, and the others give way to it as in the web app's
    /// drag. A list that a server puts in another order meanwhile lands at once.
    GivesWay,
}

/// A row as its owner lists it.
pub struct Line<'a> {
    of: Cow<'a, str>,
    height: f32,
    reach: f32,
    block: u8,
    carried: bool,
}

impl<'a> Line<'a> {
    #[must_use]
    pub fn new(of: impl Into<Cow<'a, str>>, height: f32) -> Self {
        Self {
            of: of.into(),
            height,
            reach: height,
            block: 0,
            carried: false,
        }
    }

    /// What is far for it ([`Moves::Near`]) goes by this height, if that is more than its own: where
    /// low rows stand among tall ones, a tall one that comes above them is nothing far.
    #[must_use]
    pub fn reach(self, height: f32) -> Self {
        let reach = self.height.max(height);
        Self { reach, ..self }
    }

    /// Which part of the list it is in: a row that goes to another one fades, however near that
    /// is. All but the first (0) stand at the foot, below the room of [`Rows::room`].
    #[must_use]
    pub fn block(self, block: u8) -> Self {
        Self { block, ..self }
    }

    /// It is on the pointer, and its line is only the place that is kept for it: wherever that
    /// goes, the others make room, and it neither slides nor fades.
    #[must_use]
    pub fn carried(self, carried: bool) -> Self {
        Self { carried, ..self }
    }
}

struct Row {
    /// What its owner calls it.
    of: Rc<str>,
    /// Its key in the list: another each time it goes across the others, or Rune would slide it.
    name: Rc<str>,
    top: f32,
    height: f32,
    reach: f32,
    block: u8,
    /// From how far above or below its place it comes.
    from: f32,
    carried: bool,
}

/// Where a row stands, whether or not that is in sight.
#[derive(Clone, Debug)]
pub struct Laid {
    /// What its owner calls it.
    pub of: Rc<str>,
    pub top: f32,
    pub height: f32,
    pub block: u8,
}

/// What was let go, and until it is in its place the ground it had on the pointer.
pub struct LetGo {
    /// The rows from the one that was held.
    pub rows: Vec<String>,
    /// Where the corner of what was held stood in the window.
    pub at: [f32; 2],
    /// Where that corner is within the row.
    pub inner: [f32; 2],
    pub ground: Color,
}

impl LetGo {
    fn has(&self, of: &str) -> bool {
        self.rows.iter().any(|row| row == of)
    }
}

/// How a row that is drawn glides, and where Rune drew it last: its place in the list, and itself.
struct Glide {
    offset: Live<[f32; 2]>,
    place: Live<[f32; 4]>,
    row: Live<[f32; 4]>,
    /// How much is seen of the ground under it.
    ground: Live<f32>,
}

impl Default for Glide {
    fn default() -> Self {
        Self {
            offset: Live::new([0.0; 2]),
            place: Live::new([0.0; 4]),
            row: Live::new([0.0; 4]),
            ground: Live::new(0.0),
        }
    }
}

/// A row that stays, and was on the window when the list changed.
struct Seen {
    name: Rc<str>,
    /// Where it was seen.
    at: f32,
    /// Where it is drawn now without an offset.
    now: f32,
}

struct Order {
    rows: Vec<Row>,
    /// How often each row went across the others.
    turns: HashMap<Rc<str>, u32>,
    /// Of every row that was drawn, by its name.
    glides: HashMap<Rc<str>, Glide>,
    /// What was seen when the list changed, until it is known how far it is scrolled now.
    seen: Option<Vec<Seen>>,
    /// How far the list was to go along with that change by itself ([`Order::held`]).
    held: f32,
    /// It is sent to a row besides.
    jumps: bool,
    scrolled: f32,
    /// How far the list can be scrolled, and the room above its foot where it cannot.
    most: f32,
    room: Live<[f32; 4]>,
    /// How much of the viewport is free; less than nothing where the list is longer. Reckoned
    /// after a change, and measured again once that is drawn.
    free: f32,
    drawn: bool,
    /// Which row has the keyboard, by what its owner calls it.
    typed: Option<Rc<str>>,
    /// The viewport in the window, and where the rows begin in it.
    viewport: Live<[f32; 4]>,
    inset: [f32; 2],
    /// The rows give way to one on the pointer.
    gives_way: bool,
    /// What was let go last: it lies over the rows it comes past.
    let_go: Option<LetGo>,
    /// It is not drawn in its place yet.
    leaves: bool,
}

impl Default for Order {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            turns: HashMap::new(),
            glides: HashMap::new(),
            seen: None,
            held: 0.0,
            jumps: false,
            scrolled: 0.0,
            most: 0.0,
            room: Live::new([0.0; 4]),
            free: 0.0,
            drawn: false,
            typed: None,
            viewport: Live::new([0.0; 4]),
            inset: [0.0; 2],
            gives_way: false,
            let_go: None,
            leaves: false,
        }
    }
}

/// How tall the rows are together.
fn height(rows: &[Row]) -> f32 {
    rows.iter().map(|row| row.height).sum()
}

/// Puts the rows under each other, those of the foot below so much room.
fn stack(rows: &mut [Row], room: f32) {
    let mut top = 0.0;
    let mut room = Some(room);
    for row in rows {
        if row.block > 0 {
            top += room.take().unwrap_or(0.0);
        }
        row.top = top;
        top += row.height;
    }
}

impl Order {
    /// How far from its place a row was seen last, on its way there.
    fn remaining(&self, name: &str) -> f32 {
        self.glides.get(name).map_or(0.0, |glide| {
            let [_, row, ..] = glide.row.get();
            let [_, place, ..] = glide.place.get();
            row - place
        })
    }

    fn name(&self, of: &Rc<str>) -> Rc<str> {
        self.turns
            .get(of)
            .map_or_else(|| Rc::clone(of), |turn| format!("{of}~{turn}").into())
    }

    fn rows(&self, next: &[Line<'_>]) -> Vec<Row> {
        let mut rows: Vec<Row> = { next.iter() }
            .map(|line| {
                let of: Rc<str> = line.of.as_ref().into();
                let leaves = self.leaves && { self.let_go.iter() }.any(|it| it.has(&of));
                Row {
                    carried: line.carried || leaves,
                    name: self.name(&of),
                    of,
                    top: 0.0,
                    height: line.height,
                    reach: line.reach,
                    block: line.block,
                    from: 0.0,
                }
            })
            .collect();
        stack(&mut rows, self.free.max(0.0));
        rows
    }

    /// The rows are these from now on. Whether they move there from the ones before.
    fn change(&mut self, next: &[Line<'_>], how: Moves) -> bool {
        let mut old = std::mem::take(&mut self.rows);
        if std::mem::take(&mut self.drawn) {
            let [.., room] = self.room.get();
            self.free = if self.most > 0.0 { -self.most } else { room };
        }
        // The window may be another size than when they were put there.
        stack(&mut old, self.free.max(0.0));
        self.free += height(&old) - next.iter().map(|line| line.height).sum::<f32>();
        self.rows = self.rows(next);
        // Another name would take the keyboard from a row, and Rune slides one that keeps its name
        // over the others: with such a row the list lands at once.
        let typed = |crossing: &[Rc<str>]| {
            let typed = { self.typed.iter() }.find(|of| crossing.contains(of));
            typed.is_some_and(|of| {
                let block = |rows: &[Row]| Some(rows.iter().find(|row| row.of == *of)?.block);
                block(&old) == block(&self.rows)
            })
        };
        let crossing = (how != Moves::Lands)
            .then(|| self.crossing(&old, how))
            .flatten()
            .filter(|crossing| !typed(crossing));
        let Some(crossing) = crossing else {
            // Nothing glides on to a place that is no longer its own.
            for glide in self.glides.values() {
                glide.offset.snap([0.0; 2]);
            }
            self.seen = None;
            return false;
        };
        for of in crossing {
            *self.turns.entry(of).or_default() += 1;
        }
        self.rows = self.rows(next);
        let before: HashMap<&str, &Row> = old.iter().map(|row| (&*row.name, row)).collect();
        let stand: HashMap<&str, f32> = { self.rows.iter() }
            .map(|row| (&*row.name, row.top))
            .collect();
        let held = self.held(&old, |_| false);
        let mut above = None;
        let mut from = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            from.push(if let Some(was) = before.get(&*row.name) {
                above = Some(was.top + self.remaining(&row.name) - row.top + held);
                0.0
            } else {
                // One that left and comes back has nothing left of its way out.
                if let Some(glide) = self.glides.get(&row.name) {
                    glide.offset.snap([0.0; 2]);
                }
                // It comes with the one above it, or drops in.
                above.unwrap_or(-row.height.min(DROP))
            });
        }
        let carried: HashSet<&str> = { self.rows.iter() }
            .filter(|row| row.carried)
            .map(|row| &*row.name)
            .collect();
        for name in &carried {
            if let Some(glide) = self.glides.get(*name) {
                glide.offset.snap([0.0; 2]);
            }
        }
        let seen = { old.iter() }
            .filter(|row| !carried.contains(&*row.name))
            .filter_map(|row| {
                Some(Seen {
                    name: Rc::clone(&row.name),
                    at: row.top + self.remaining(&row.name),
                    now: *stand.get(&*row.name)?,
                })
            })
            .collect();
        self.glides
            .retain(|name, _| before.contains_key(&**name) || stand.contains_key(&**name));
        for (row, from) in self.rows.iter_mut().zip(from) {
            row.from = from;
        }
        self.seen = Some(seen);
        self.held = held;
        !self.by_hand()
    }

    /// A row is on the pointer, or was until now. It goes over the others, which Rune would slide by
    /// itself besides: all lands at once, and the rows glide by their offsets alone.
    fn by_hand(&self) -> bool {
        self.gives_way || self.leaves
    }

    /// How far a list that is scrolled down goes along with the first row the person sees, be it
    /// only its lower end: the one that Rune holds it by (`first_visible_in_viewport`).
    ///
    /// `goes`: the rows that get another name by this change, which Rune does not know again.
    fn held(&self, old: &[Row], goes: impl Fn(&Row) -> bool) -> f32 {
        // The rows begin below a margin.
        let edge = self.scrolled - self.inset[1];
        if edge <= 0.5 {
            return 0.0;
        }
        let end = edge + self.viewport.get()[3];
        let new: HashMap<&str, f32> = { self.rows.iter() }
            .filter(|row| !goes(row))
            .map(|row| (&*row.name, row.top))
            .collect();
        { old.iter() }
            .filter(|row| row.top + row.height > edge && row.top < end)
            .find_map(|row| Some(new.get(&*row.name)? - row.top))
            .unwrap_or(0.0)
    }

    /// The rows that fade out and in. `None` where nothing is to move: a list that fills, one that
    /// stays as it is, or one that changes nearly whole.
    fn crossing(&self, old: &[Row], how: Moves) -> Option<Vec<Rc<str>>> {
        let carried: HashSet<&str> = { self.rows.iter() }
            .filter(|row| row.carried)
            .map(|row| &*row.of)
            .collect();
        let names = |rows: &[Row]| -> Vec<Rc<str>> {
            let others = rows.iter().filter(|row| !carried.contains(&*row.of));
            others.map(|row| Rc::clone(&row.of)).collect()
        };
        let mut change = match change(&names(old), &names(&self.rows)) {
            Some(change) => change,
            // The others are the same, and make room elsewhere.
            None if !carried.is_empty() && !old.is_empty() => Change {
                crossing: Vec::new(),
                fading: 0,
            },
            None => return None,
        };
        let before: HashMap<&str, &Row> = old.iter().map(|row| (&*row.of, row)).collect();
        let across: HashSet<Rc<str>> = change.crossing.iter().cloned().collect();
        // What goes to another part leaves the list where it is, also when it was the first in sight.
        let goes = |row: &Row| {
            let was = before.get(&*row.of);
            across.contains(&row.of) || was.is_some_and(|was| was.block != row.block)
        };
        let held = self.held(old, goes);
        for row in &self.rows {
            if change.fading > MOST {
                return None;
            }
            let Some(was) = before.get(&*row.of).filter(|_| !row.carried) else {
                continue;
            };
            let by = was.top + self.remaining(&was.name) + held - row.top;
            let far = how == Moves::Near && by.abs() > row.reach * FAR || was.block != row.block;
            if far && !across.contains(&row.of) {
                change.crossing.push(Rc::clone(&row.of));
                change.fading += 2;
            }
        }
        let lands = how == Moves::GivesWay && !change.crossing.is_empty();
        (change.fading <= MOST && !lands).then_some(change.crossing)
    }

    /// The list is laid out, and scrolled by so much: the rows that moved start from where they
    /// were seen.
    fn scrolled(&mut self, to: f32, most: f32) {
        self.most = most;
        self.drawn = true;
        let was = std::mem::replace(&mut self.scrolled, to);
        self.settles(to);
        // The way to a row that the list is sent to is none that the rows go: they would all come
        // from so far outside, and leave the list empty until they are there.
        let sent = std::mem::take(&mut self.jumps);
        let own = if sent {
            (was + self.held).clamp(0.0, most.max(0.0))
        } else {
            to
        };
        // Nothing of what was in sight is there any more.
        let far = sent && (to - own).abs() >= self.viewport.get()[3];
        for row in self.seen.take().into_iter().flatten() {
            let Some(Glide { offset, .. }) = self.glides.get(&row.name) else {
                continue;
            };
            let by = (row.at - was) - (row.now - own);
            if far || by.abs() < 0.01 {
                offset.snap([0.0; 2]);
            } else {
                // There at once, and on its way in the same moment.
                offset.pulse([0.0, by], [0.0; 2], Duration::ZERO);
            }
        }
    }
}

impl Order {
    /// What was let go is drawn where it belongs: it starts from where it was on the pointer.
    fn settles(&mut self, scrolled: f32) {
        let Some(let_go) = { self.let_go.as_ref() }.filter(|_| self.leaves) else {
            return;
        };
        self.leaves = false;
        let first = let_go.rows.first().map(String::as_str);
        let held = self.rows.iter().find(|row| Some(&*row.of) == first);
        let Some(held) = held else { return };
        let [x, y, ..] = self.viewport.get();
        let place = [x + self.inset[0], y + self.inset[1] + held.top - scrolled];
        let by = [0, 1].map(|side| let_go.at[side] - let_go.inner[side] - place[side]);
        for row in self.rows.iter().filter(|row| let_go.has(&row.of)) {
            // One that has another name in its new place is drawn after this.
            let glide = self.glides.entry(Rc::clone(&row.name)).or_default();
            glide.offset.pulse(by, [0.0; 2], Duration::ZERO);
            // The words of two rows are not to be seen through each other.
            let there = Duration::from_secs_f32(SHIFT - GROUND_GOES);
            glide.ground.pulse(1.0, 0.0, there);
        }
    }
}

/// The last part of the way, in which the ground of what was let go goes.
const GROUND_GOES: f32 = 0.05;

/// The rows of one list, and how they get from one order to the next.
#[derive(Clone, Default)]
pub struct Rows {
    order: Rc<RefCell<Order>>,
    first: usize,
}

impl Rows {
    /// The list is drawn with these rows from its top. Whether it stands or moves: where not, it
    /// has to land at once ([`El::instant_changes`]).
    ///
    /// `how`: whether the change is one to be seen moving.
    #[must_use]
    pub fn place<'a>(&self, next: impl IntoIterator<Item = Line<'a>>, how: Moves) -> bool {
        let next: Vec<_> = next.into_iter().collect();
        let mut order = self.order.borrow_mut();
        order.gives_way = how == Moves::GivesWay;
        #[expect(clippy::float_cmp, reason = "the height it was given before")]
        let same = order.rows.len() == next.len() && { order.rows.iter().zip(&next) }.all(
            |(row, line)| {
                *row.of == *line.of && row.height == line.height && row.block == line.block
            },
        );
        if same {
            !order.by_hand()
        } else {
            order.change(&next, how)
        }
    }

    /// These rows are on the pointer no more: the next drawing has them glide from there to their
    /// place in the list.
    pub fn let_go(&self, rows: LetGo) {
        let mut order = self.order.borrow_mut();
        order.let_go = Some(rows);
        order.leaves = true;
    }

    /// The element that has so many of these rows. What was let go in it comes past the rows of
    /// the others, which stand beside it.
    #[must_use]
    pub fn within(&self, len: usize, list: El) -> El {
        let order = self.order.borrow();
        let has = order.let_go.as_ref().is_some_and(|it| {
            let rows = order.rows.iter().skip(self.first).take(len);
            rows.into_iter().any(|row| it.has(&row.of))
        });
        list.paint_order(i16::from(has))
    }

    /// Every row from the top, with its place in the window as the list was drawn last.
    #[must_use]
    pub fn laid(&self) -> Vec<Laid> {
        let order = self.order.borrow();
        let [_, y, ..] = order.viewport.get();
        let mut top = y + order.inset[1] - order.scrolled;
        // The room above the foot follows the window's height, also when no row changes.
        let mut room = Some(if order.drawn {
            order.room.get()[3]
        } else {
            order.free.max(0.0)
        });
        let mut all = Vec::with_capacity(order.rows.len());
        for row in &order.rows {
            if row.block > 0 {
                top += room.take().unwrap_or(0.0);
            }
            all.push(Laid {
                of: Rc::clone(&row.of),
                top,
                height: row.height,
                block: row.block,
            });
            top += row.height;
        }
        all
    }

    /// Where in the window the row its owner calls so was seen last.
    #[must_use]
    pub fn seen_at(&self, of: &str) -> Option<[f32; 2]> {
        let order = self.order.borrow();
        let glide = order.glides.get(&order.name(&of.into()))?;
        let [x, y, ..] = glide.row.get();
        Some([x, y])
    }

    /// The list is sent to one of its rows, which may be far away: it is there at once, and only
    /// what changed its place among the others glides.
    pub fn jumps(&self) {
        self.order.borrow_mut().jumps = true;
    }

    /// The list is not on the window: what it shows next is new.
    pub fn away(&self) {
        let mut order = self.order.borrow_mut();
        if !order.rows.is_empty() || order.leaves {
            *order = Order::default();
        }
    }

    /// The rows from this one on, which the window has in an element of their own.
    #[must_use]
    pub fn from(&self, first: usize) -> Self {
        Self {
            order: Rc::clone(&self.order),
            first,
        }
    }

    /// Of a row, for the list.
    #[must_use]
    pub fn key(&self, at: usize) -> String {
        let order = self.order.borrow();
        order
            .rows
            .get(self.first + at)
            .map_or_else(String::new, |row| row.name.to_string())
    }

    /// What its owner calls the row at this place.
    #[must_use]
    pub fn of(&self, at: usize) -> Rc<str> {
        let order = self.order.borrow();
        let row = order.rows.get(self.first + at);
        row.map_or_else(|| "".into(), |row| Rc::clone(&row.of))
    }

    /// Of the row its owner calls so, whether it is in the list now or comes into it next.
    #[must_use]
    pub fn key_of(&self, of: &str) -> String {
        self.order.borrow().name(&of.into()).to_string()
    }

    /// The one it gets if the list's next change takes it across the others.
    #[must_use]
    pub fn next_key_of(&self, of: &str) -> String {
        let turn = self.order.borrow().turns.get(of).map_or(1, |turn| turn + 1);
        format!("{of}~{turn}")
    }

    /// The viewport the list is in: it says how far it is scrolled. The rows begin so far from its
    /// corner.
    #[must_use]
    pub fn viewport(&self, viewport: El, inset: [f32; 2]) -> El {
        let rows = self.clone();
        let viewport = {
            let mut order = self.order.borrow_mut();
            order.inset = inset;
            viewport.drawn_rect_into(&order.viewport)
        };
        viewport.on_scroll_offset(move |at: ScrollPos| {
            rows.order.borrow_mut().scrolled(at.offset[1], at.max[1]);
        })
    }

    /// Where in the window the viewport is.
    #[must_use]
    pub fn window(&self) -> [f32; 4] {
        self.order.borrow().viewport.get()
    }

    /// How far it was scrolled when it was drawn last.
    #[must_use]
    pub fn scrolled_by(&self) -> f32 {
        self.order.borrow().scrolled
    }

    /// What a short list leaves free, above the rows that stand at its foot.
    #[must_use]
    pub fn room(&self) -> El {
        let order = self.order.borrow();
        el().grow(1.0).drawn_rect_into(&order.room)
    }

    /// A row as it is drawn, whatever is in it: the outermost element for its key.
    #[must_use]
    pub fn row(&self, at: usize, row: El) -> El {
        let mut order = self.order.borrow_mut();
        let Some((name, of, from)) = { order.rows.get(self.first + at) }
            .map(|row| (Rc::clone(&row.name), Rc::clone(&row.of), row.from))
        else {
            return row;
        };
        let way = if order.gives_way { ease(WAY) } else { curve() };
        let let_go = order.let_go.as_ref().filter(|it| it.has(&of));
        let over = i16::from(let_go.is_some());
        let ground = let_go.map(|it| {
            let first = it.rows.first().is_some_and(|first| **first == *of);
            let [left, top] = if first { it.inner } else { [0.0; 2] };
            let round = if it.rows.len() == 1 { CONTROL } else { 0.0 };
            let ground = el().pin(Some(left), Some(top), Some(0.0), Some(0.0));
            let ground = ground.paint_order(-1).inert().radius(round);
            ground.fill(it.ground)
        });
        let rows = Rc::clone(&self.order);
        let glide = order.glides.entry(name).or_default();
        let offset = || glide.offset.smooth_with(Curve::Instant).rest_with(way);
        let ground = ground.map(|ground| {
            let goes = glide.ground.smooth_with(Curve::Instant);
            ground
                .live_offset(offset())
                .live_opacity(goes.rest_with(out(GROUND_GOES)))
        });
        let comes = Transition::offset(0.0, from * (1.0 - HERE)).combined(Transition::opacity());
        col()
            .child(row.drawn_rect_into(&glide.row).live_offset(offset()))
            .children(ground)
            .drawn_rect_into(&glide.place)
            .on_focus_within_change_any(move |within, _| {
                let mut order = rows.borrow_mut();
                if within {
                    order.typed = Some(Rc::clone(&of));
                } else if order.typed.as_ref() == Some(&of) {
                    order.typed = None;
                }
            })
            // Its room is there and gone at once.
            .fold_glide(Spring::new(0.0001, 0.0))
            .fold_feather(0.0)
            .paint_order(over)
            // It fades where it stands: Rune takes the live offset from what leaves. The web app
            // lets it go along with the row above it, which is seen in two pictures.
            .transition(Transition::asymmetric(comes, Transition::opacity()))
            .transition_motion(coming(), leaving())
            .enter_delay(UNSEEN)
    }
}

/// What a row shows only under the pointer, or while the keyboard is in it: its buttons.
#[must_use]
pub fn over(part: El) -> El {
    part.group_opacity(0.0, 1.0)
        .group_motion(even(USUAL), even(USUAL))
}

/// What stands where the buttons come, and makes way for them.
///
/// It follows the nearest element above it that knows the pointer, and one with a `hover_fill` of
/// its own is such an element: there this stays, under the button, as soon as the pointer is on a
/// button beside it. The ground of what holds it is therefore a `group_fill`.
#[must_use]
pub fn under(part: El) -> El {
    part.group_opacity(1.0, 0.0)
        .group_motion(even(USUAL), even(USUAL))
}

/// When a line is seen as it is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointed {
    /// With the pointer on its row, or the keyboard in it.
    Pointer,
    /// Also without: its menu is open.
    Always,
    Never,
}

/// A line whose buttons need more room than what they take the place of: `rest`, and in its place
/// `pointed`, the same line with the buttons in it, where a long name ends before them. Nothing
/// lies over a word, and the height stays.
#[must_use]
pub fn either(rest: El, pointed: El, when: Pointed) -> El {
    let pointed = pointed.absolute(0.0, 0.0).w_full();
    let rest = rest.w_full();
    // What is pressed is always the line that has the buttons: it lies on top, seen or not. It is never
    // inert, or a button that is held would lose its press when the line changes under it, and the
    // keyboard would leave it.
    // The box is around it: what is inert itself does not hear that the pointer is on the row.
    let rest = el().w_full().child(rest.inert()).a11y_hidden();
    let (rest, pointed) = match when {
        Pointed::Pointer => (at_once(under(rest)), at_once(over(pointed))),
        Pointed::Always => (rest.opacity(0.0), pointed),
        Pointed::Never => (rest, pointed.opacity(0.0)),
    };
    el().w_full().child(rest).child(pointed)
}

/// The same line while it has no buttons. What is in it keeps its place in the tree, as the field of
/// a title and the mark of a pinned thread.
#[must_use]
pub fn alone(line: El) -> El {
    // Second, as in `either`: a key would do the same, but stand in the path of all that is in the line.
    el().w_full().child(el()).child(line.w_full())
}

/// `part`, which changes with the pointer on its row at once instead of fading.
#[must_use]
pub fn at_once(part: El) -> El {
    part.group_motion(Anim::INSTANT, Anim::INSTANT)
}

/// How a list gets from one order to the next.
struct Change<K> {
    /// The rows that would cross the others.
    crossing: Vec<K>,
    /// How many rows are seen fading in or out.
    fading: usize,
}

/// `None` where nothing moves: the same order, or a list that fills.
fn change<K: Clone + Eq + Hash>(from: &[K], to: &[K]) -> Option<Change<K>> {
    if from.is_empty() || from == to {
        return None;
    }
    let before: HashMap<&K, usize> = from.iter().enumerate().map(|(at, row)| (row, at)).collect();
    let kept: Vec<(&K, usize)> = { to.iter() }
        .filter_map(|row| before.get(row).map(|at| (row, *at)))
        .collect();
    let stays = rising(&kept.iter().map(|(_, at)| *at).collect::<Vec<_>>());
    let crossing: Vec<K> = { kept.iter().zip(stays) }
        .filter(|(_, stays)| !stays)
        .map(|((row, _), _)| (*row).clone())
        .collect();
    let gone = from.len() - kept.len();
    let come = to.len() - kept.len();
    let fading = gone + come + 2 * crossing.len();
    Some(Change { crossing, fading })
}

/// Which of `places` belong to a longest run of them that rises: these rows keep their order.
fn rising(places: &[usize]) -> Vec<bool> {
    // The ends of the runs by their length, and which came before each.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::with_capacity(places.len());
    for (at, place) in places.iter().enumerate() {
        let length = ends.partition_point(|&end| places.get(end) < Some(place));
        before.push(length.checked_sub(1).and_then(|it| ends.get(it)).copied());
        match ends.get_mut(length) {
            Some(end) => *end = at,
            None => ends.push(at),
        }
    }
    let mut run = vec![false; places.len()];
    let mut next = ends.last().copied();
    while let Some(at) = next {
        if let Some(it) = run.get_mut(at) {
            *it = true;
        }
        next = before.get(at).copied().flatten();
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crossing(from: &str, to: &str) -> Option<(String, usize)> {
        let of = |rows: &str| rows.chars().collect::<Vec<char>>();
        let change = change(&of(from), &of(to))?;
        Some((change.crossing.into_iter().collect(), change.fading))
    }

    #[test]
    fn only_what_breaks_the_order_crosses() {
        assert_eq!(crossing("abc", "abc"), None);
        assert_eq!(crossing("", "abc"), None);
        assert_eq!(crossing("abcd", "acd"), Some((String::new(), 1)));
        assert_eq!(crossing("abcd", "abxcd"), Some((String::new(), 1)));
        // The one that went to the top crosses, not the three it passed.
        assert_eq!(crossing("abcd", "dabc"), Some(("d".to_owned(), 2)));
        assert_eq!(crossing("abcd", "bcda"), Some(("a".to_owned(), 2)));
        assert_eq!(crossing("abcd", "dbx"), Some(("d".to_owned(), 5)));
    }
}
