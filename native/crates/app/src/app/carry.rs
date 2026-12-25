//! Arranging tabs and panes with the mouse, and what the keys do for the same: the state, and what
//! changes it (the web app's `layoutDrag.ts`, `ColumnResizeHandle.tsx` and `layoutCommands.ts`).
//!
//! What is dragged is only looked at until it is dropped: a drag that is given up leaves nothing
//! behind. Where the tabs and panes are drawn is told by [`crate::drag_view`]; everything else
//! follows from the layout, which changes only through [`Main::rearrange`]. When it changes under
//! a drag, [`Main::follow_drag`] ends what no longer has something to drag.

use std::cell::RefCell;

use rune::Live;
use talia_native_client::tabs::{
    Content, Dragged, Drop, Frame, Layout, NoRoom, PaneFrame, Picked, Room, Tab, Target, ThreadRef,
    under,
};

use super::pages::Page;
use super::strip::Strip;
use super::*;
use crate::sidebar::ThreadDrag;

/// How high the row with the tabs is, at the top of a pane that is the first of its column, and of
/// one below another, with the half of the gap that is its own.
const HEADS: [f64; 2] = [44.0, 40.0];
/// From a pane to the middle of what is between two columns.
const HALF_GAP: f64 = 4.0;
/// A column's room before anything is drawn.
const ROOM: f64 = 1000.0;

#[derive(Default)]
pub struct State {
    carried: Option<Carried>,
    sized: Option<Sized>,
    /// An arrow key has moved this edge, which still has the keyboard.
    stepped: Option<Edge>,
    /// How far the row of tabs of each pane is scrolled, by its id.
    pub(super) scrolled: HashMap<String, Strip>,
}

/// Rune writes each frame into these where the elements are. A handler that is told of it
/// (`on_drawn_layout`) is not enough: Rune stops telling when the layout has caused several
/// frames in a row, and the last place is then never heard of.
#[derive(Default)]
pub(super) struct Places(RefCell<HashMap<String, Live<[f32; 4]>>>);

impl Places {
    /// For the view, to be given to the element.
    fn of(&self, id: &str) -> Live<[f32; 4]> {
        let mut all = self.0.borrow_mut();
        let place = { all.entry(id.to_owned()) }.or_insert_with(|| Live::new([0.0; 4]));
        place.clone()
    }

    /// None before it is drawn.
    fn get(&self, id: &str) -> Option<Frame> {
        let rect = self.0.borrow().get(id)?.get();
        (rect[2] > 0.0).then(|| frame(rect))
    }

    fn retain(&self, stays: impl Fn(&str) -> bool) {
        self.0.borrow_mut().retain(|id, _| stays(id));
    }
}

/// What hangs on the pointer.
pub enum Load {
    /// The tab that was grabbed, and all that move with it.
    Tabs(String, Vec<String>),
    /// A new tab, from the "+" of this pane.
    New(Content, String),
    /// A thread of the list, of any server.
    Thread(Content),
}

pub struct Carried {
    pub load: Load,
    /// The pointer.
    pub at: [f64; 2],
    /// Where a drop would do something.
    pub over: Option<Drop>,
    /// The pane whose message field takes it instead.
    pub field: Option<PaneId>,
}

/// What stands between two panes: right of this column, or below this pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edge {
    Column(String),
    Pane(String),
}

struct Sized {
    edge: Edge,
    start: f64,
    share: f64,
    room: Room,
    /// How many points a share of 1 is.
    extent: f64,
    /// As it would be.
    preview: Layout,
}

/// An edge that is being moved, for the line that is drawn on it.
pub struct Guide {
    pub upright: bool,
    /// The middle of the line, and how much of the window lies along it.
    pub at: [f64; 2],
    pub across: f64,
    /// The share of what is before the edge.
    pub share: f64,
    /// It was a key, which goes from one simple fraction to the next.
    pub stepped: bool,
}

impl Load {
    fn dragged(&self) -> Dragged<'_> {
        match self {
            Self::Tabs(_, all) => Dragged::Tabs(all),
            Self::New(content, _) | Self::Thread(content) => Dragged::Content(content),
        }
    }

    /// A row of the list, which hangs on the pointer itself.
    pub(crate) fn is_row(&self) -> bool {
        matches!(self, Self::Thread(_))
    }
}

fn frame([x, y, w, h]: [f32; 4]) -> Frame {
    let [left, top, wide, high] = [x, y, w, h].map(f64::from);
    Frame {
        left,
        top,
        right: left + wide,
        bottom: top + high,
    }
}

/// Where things are drawn.
impl Main {
    pub(crate) fn place_of_pane(&self) -> Live<[f32; 4]> {
        self.drawn_at().panes.of(&self.place)
    }

    pub(crate) fn place_of_strip(&self) -> Live<[f32; 4]> {
        self.drawn_at().strips.of(&self.place)
    }

    pub(crate) fn place_of_tab(&self, tab: &str) -> Live<[f32; 4]> {
        self.drawn_at().tabs.of(tab)
    }

    pub(crate) fn place_of_field(&self) -> Live<[f32; 4]> {
        self.drawn_at().fields.of(&self.place)
    }

    /// The panes on the screen, as they are drawn. None while a page covers them.
    #[must_use]
    pub fn pane_frames(&self) -> Vec<PaneFrame> {
        let layout = { self.layout() }.filter(|_| self.pages.open.is_none());
        let columns = { layout.into_iter() }.flat_map(|layout| &layout.workspace().columns);
        let panes = columns.flat_map(|column| column.panes.iter().enumerate());
        let filled = self.filled_place();
        panes
            .filter(|(_, pane)| filled.is_none_or(|only| only == pane.id))
            .filter_map(|(row, pane)| {
                let row = if filled.is_some() { 0 } else { row };
                let tabs = { pane.tabs.iter() }
                    .filter_map(|tab| Some((tab.id.clone(), self.drawn_at().tabs.get(&tab.id)?)));
                Some(PaneFrame {
                    pane: pane.id.clone(),
                    frame: self.drawn_at().panes.get(&pane.id)?,
                    head: HEADS[row.min(1)],
                    tabs: tabs.collect(),
                })
            })
            .collect()
    }

    /// Around all of them.
    #[must_use]
    pub fn panes_frame(&self) -> Option<Frame> {
        let frames = self.pane_frames().into_iter().map(|pane| pane.frame);
        frames.reduce(Frame::around)
    }

    /// What a pane's tabs are seen through.
    #[must_use]
    pub fn strip_frame(&self, place: &str) -> Option<Frame> {
        self.drawn_at().strips.get(place)
    }

    /// The room all columns have, for [`Layout::arrange`].
    pub(super) fn columns_room(&self) -> f64 {
        self.panes_frame()
            .map(|all| all.right - all.left)
            .filter(|wide| *wide > 0.0)
            .unwrap_or(ROOM)
    }
}

/// Several tabs at once.
impl Main {
    #[must_use]
    pub fn is_tab_picked(&self, tab: &str) -> bool {
        self.with_picked(|picked| picked.has(tab))
    }

    /// Some tabs of the pane are chosen.
    #[must_use]
    pub fn has_picked(&self) -> bool {
        let tabs = self.tab_pane().map(|pane| &pane.tabs);
        tabs.is_some_and(|tabs| tabs.iter().any(|tab| self.is_tab_picked(&tab.id)))
    }

    /// ⌘ and a click on a tab: this one too, or no longer. With ⇧, all from the last one to it.
    pub fn pick_tab(&mut self, tab: &str, range: bool) {
        if !self.is_front() {
            let place = self.place.clone();
            self.focus_place(&place);
        }
        let Some(layout) = self.tabs.layout() else {
            return;
        };
        self.with_picked(|picked| {
            if range {
                picked.range(layout, tab);
            } else {
                picked.toggle(layout, tab);
            }
        });
    }

    pub fn unpick_tabs(&mut self) {
        self.with_picked(Picked::clear);
    }

    /// Closes the chosen tabs. False when there are none.
    pub fn close_picked(&mut self) -> bool {
        let picked =
            { self.tabs.layout() }.map(|layout| self.with_picked(|picked| picked.tabs(layout)));
        let picked = picked.unwrap_or_default();
        if picked.is_empty() {
            return false;
        }
        self.close_tabs(&picked);
        true
    }

    /// The cross of a tab closes with it what was chosen with it.
    pub fn close_tab_or_picked(&mut self, tab: &str) {
        if !(self.is_tab_picked(tab) && self.close_picked()) {
            self.close_tab(tab);
        }
    }
}

/// Dragging.
impl Main {
    #[must_use]
    pub fn carried(&self) -> Option<&Carried> {
        self.drag.carried.as_ref()
    }

    /// A thread has left the list, for the panes or a message field.
    #[must_use]
    pub fn has_thread_out(&self) -> bool {
        self.carried()
            .is_some_and(|one| one.load.is_row() && (one.over.is_some() || one.field.is_some()))
    }

    /// The message field that takes what is dragged.
    #[must_use]
    pub fn taking_field(&self) -> Option<Frame> {
        let field = self.pane_ref(self.carried()?.field?)?;
        self.drawn_at().fields.get(field.place())
    }

    /// The tab is on its way.
    #[must_use]
    pub fn is_carried(&self, tab: &str) -> bool {
        { self.carried() }.is_some_and(
            |one| matches!(&one.load, Load::Tabs(_, all) if all.iter().any(|id| id == tab)),
        )
    }

    fn carry(&mut self, load: Load) {
        if !matches!(&load, Load::Tabs(_, all) if all.len() > 1) {
            self.unpick_tabs();
        }
        self.close_tab_menu();
        self.drag.carried = Some(Carried {
            load,
            at: [f64::NEG_INFINITY; 2],
            over: None,
            field: None,
        });
    }

    /// A tab leaves its place, with the others if several are chosen. The only one stays.
    pub fn carry_tab(&mut self, tab: &str) {
        let Some(layout) = self.layout() else { return };
        if layout.workspace().tabs().count() < 2 {
            return;
        }
        let all = if self.is_tab_picked(tab) {
            self.with_picked(|picked| picked.tabs(layout))
        } else {
            vec![tab.to_owned()]
        };
        self.carry(Load::Tabs(tab.to_owned(), all));
    }

    /// The "+" of the pane.
    pub fn carry_new_tab(&mut self) {
        // It is of the thread it is let go at, or of none.
        let content = self.with_ids(|_, ids| Content::launcher(None, ids));
        self.carry(Load::New(content, self.place.clone()));
    }

    /// A page from the foot of the list, for the thread it is let go at.
    pub fn carry_page(&mut self, page: Page) {
        if let Some(kind) = page.kind() {
            self.carry(Load::New(
                super::pages::every_project(kind),
                self.place.clone(),
            ));
        }
    }

    pub fn carry_thread(&mut self, thread: &str) {
        // A side chat is a tab of its thread's panel.
        if self.side_parent(thread).is_none() {
            self.carry(Load::Thread(self.chat(thread)));
        }
    }

    /// Over a message field nothing else is offered.
    fn carry_to_field(&mut self, at: [f32; 2], pane: PaneId) {
        if let Some(carried) = &mut self.drag.carried {
            carried.at = at.map(f64::from);
            carried.over = None;
            carried.field = Some(pane);
        }
    }

    /// The threads that are on their way as tabs, which a message can take.
    fn carried_threads(&self) -> Vec<String> {
        let Some(Load::Tabs(_, all)) = self.carried().map(|one| &one.load) else {
            return Vec::new();
        };
        let Some(layout) = self.layout() else {
            return Vec::new();
        };
        let tabs = { all.iter() }.filter_map(|tab| Some(layout.tab_at(layout.find_tab(tab)?)));
        let tabs = tabs.filter(|tab| self.is_mine(tab));
        tabs.filter_map(|tab| match &tab.content {
            Content::Chat(Target::Thread(thread)) => Some(thread.thread.clone()),
            _ => None,
        })
        .collect()
    }

    /// The pane whose message field is under a tab with a thread. Its own field does not take it
    /// (`composerTakesDrag`).
    fn field_under(&self, x: f64, y: f64) -> Option<PaneId> {
        if self.covers_panes() || self.carried_threads().is_empty() {
            return None;
        }
        let filled = self.filled_place();
        let takes = |main: &Self| {
            let shown = main.tab_pane().and_then(|pane| pane.active.as_ref());
            // Something else than a conversation has no field, and its place is an old one.
            let has_field = main.held().is_none() && main.page().is_none() && { main.thread_row() }
                .is_none_or(|row| row.runs_under.is_none());
            has_field
                && filled.is_none_or(|only| only == main.place())
                && shown.is_some_and(|tab| !main.is_carried(tab))
                && { main.drawn_at().fields.get(main.place()) }.is_some_and(|field| {
                    (field.left..field.right).contains(&x) && (field.top..field.bottom).contains(&y)
                })
        };
        let mut panes = self.panes().into_iter();
        panes.find(|pane| self.with_pane(*pane, takes) == Some(true))
    }

    /// Another thread is open, beside which this one can stand.
    #[must_use]
    pub fn has_side_for(&self, thread: &str) -> bool {
        let open = self.thread_id().filter(|_| !self.on_new_tab());
        open.is_some_and(|open| open != thread) && self.side_parent(thread).is_none()
    }

    /// The pointer has moved.
    pub fn carry_to(&mut self, at: [f32; 2]) {
        let [x, y] = at.map(f64::from);
        if let Some(pane) = self.field_under(x, y) {
            self.carry_to_field(at, pane);
            return;
        }
        let Some(carried) = self.carried() else {
            return;
        };
        let dragged = carried.load.dragged();
        let over = { self.panes_frame() }
            .and_then(|all| under(x, y, &self.pane_frames(), all, dragged))
            .and_then(|over| self.layout()?.rests(dragged, &over));
        if let Some(carried) = &mut self.drag.carried {
            carried.at = [x, y];
            carried.field = None;
            carried.over = over;
        }
    }

    /// Where a tab is held, or a new one. A row of the list hears of the pointer itself.
    pub(super) fn held_at(&self) -> Option<[f32; 2]> {
        let carried = self.carried()?;
        (!carried.load.is_row()).then(|| carried.at.map(|side| side as f32))
    }

    /// For a picture: held there, whatever is under it.
    pub(crate) fn hold_over(&mut self, at: [f64; 2], over: Drop) {
        if let Some(carried) = &mut self.drag.carried {
            carried.at = at;
            carried.over = Some(over);
        }
    }

    /// Lets go. False when nothing changes in the panes; a message field adds the threads to the
    /// message.
    pub fn drop_carried(&mut self) -> bool {
        let threads = self.carried_threads();
        let Some(carried) = self.drag.carried.take() else {
            return false;
        };
        if let Some(field) = carried.field {
            for thread in &threads {
                self.drop_thread(field, thread);
            }
            return false;
        }
        let Some(over) = carried.over else {
            return false;
        };
        self.rearrange_with(|companions, layout, ids| {
            layout.let_go(carried.load.dragged(), &over, companions.below_share(), ids);
        });
        if carried.load.is_row() {
            self.front_chosen();
        }
        true
    }

    /// As if it had not been dragged.
    pub fn give_up_drag(&mut self) {
        self.drag.carried = None;
        self.drag.sized = None;
    }

    /// The layout has changed: what is chosen or dragged may be gone.
    pub(super) fn follow_drag(&mut self, before: &Layout) {
        let Some(now) = self.tabs.layout() else {
            self.drag = State::default();
            return;
        };
        self.with_picked(|picked| picked.follow(before, now));
        let drawn = self.drawn_at();
        drawn.panes.retain(|pane| now.find_pane(pane).is_some());
        drawn.strips.retain(|pane| now.find_pane(pane).is_some());
        drawn.fields.retain(|pane| now.find_pane(pane).is_some());
        drawn.tabs.retain(|tab| now.find_tab(tab).is_some());
        let drag = &mut self.drag;
        drag.sized = None;
        drag.stepped = None;
        let place = |layout: &Layout, tab: &String| {
            let at = layout.find_tab(tab)?;
            Some(layout.pane_at(at).id.clone())
        };
        let stays = |carried: &mut Carried| match &carried.load {
            Load::Tabs(_, all) => { all.iter() }
                .all(|tab| place(now, tab).is_some_and(|here| Some(here) == place(before, tab))),
            Load::New(_, pane) => now.find_pane(pane).is_some(),
            Load::Thread(_) => true,
        };
        drag.carried = drag.carried.take_if(stays);
        drag.scrolled
            .retain(|pane, _| now.find_pane(pane).is_some());
    }

    /// A thread, or an empty side, is on its way, and no window of a thread.
    pub(crate) fn carries_side(&self) -> bool {
        let tab = self.carried_tab();
        tab.is_some_and(
            |tab| match (&tab.content, self.carried().map(|one| &one.load)) {
                (Content::Chat(_), _) => true,
                (content, Some(Load::New(..))) => content.is_launcher(),
                _ => false,
            },
        )
    }

    pub(crate) fn is_panel_place(&self, pane: &str) -> bool {
        self.layout().is_some_and(|layout| layout.is_panel(pane))
    }

    /// The tab that is drawn at the pointer.
    #[must_use]
    pub fn carried_tab(&self) -> Option<Tab> {
        let content = match &self.carried()?.load {
            Load::Tabs(tab, _) => {
                let layout = self.layout()?;
                return Some(layout.tab_at(layout.find_tab(tab)?).clone());
            }
            Load::New(content, _) | Load::Thread(content) => content.clone(),
        };
        Some(Tab::new(content, &mut |_| "carried".to_owned()))
    }

    /// The pane is all there is, and empty: what is dropped into it fills it.
    #[must_use]
    pub fn is_filled_by_drop(&self) -> bool {
        let is_blank = { self.layout() }.is_some_and(|layout| layout.workspace().is_blank());
        is_blank && { self.carried_tab() }.is_some_and(|tab| !tab.content.is_launcher())
    }
}

impl App {
    /// A row of the list is over the panes, over the message field of one, or has left them (no
    /// `at`).
    pub(crate) fn carry_row(
        &mut self,
        row: &ThreadDrag,
        at: Option<[f32; 2]>,
        field: Option<PaneId>,
    ) {
        // A page of the server with the keyboard covers the panes of all.
        let covered = self.main().is_some_and(Main::covers_panes);
        // A side chat is a tab of its thread's panel.
        let there = self.server_screen(&row.server);
        let has_place = there.is_some_and(|there| there.side_parent(&row.thread).is_none());
        // A group's heading has no place in the panes.
        let at = at.filter(|_| row.heading.is_none() && !covered && has_place);
        let content = Content::Chat(Target::Thread(ThreadRef {
            environment: row.server.to_string(),
            thread: row.thread.clone(),
        }));
        for (nth, main) in self.each_on_window_mut().enumerate() {
            // The one with the keyboard comes first. A field is lit by its own server.
            let holds = field.map_or(nth == 0, |pane| main.has_pane(pane));
            let Some(at) = at.filter(|_| holds) else {
                if main.carried().is_some() {
                    main.give_up_drag();
                }
                continue;
            };
            if main.carried().is_none() {
                main.carry(Load::Thread(content.clone()));
            }
            match field {
                Some(pane) => main.carry_to_field(at, pane),
                None => main.carry_to(at),
            }
        }
    }

    /// The row was let go over the panes. The thread gets the keyboard when something came of it.
    pub(crate) fn drop_among_panes(&mut self, tx: &mut Tx) {
        self.stop_lending();
        if !self.main_mut().is_some_and(Main::drop_carried) {
            return;
        }
        self.settle_tabs();
        self.machines.revealed = None;
        if let Some(main) = self.main() {
            crate::tabs_view::focus(main, tx);
        }
    }
}

/// Sizes.
impl Main {
    /// The layout as it is drawn: while an edge is dragged, as it would be.
    pub(super) fn drawn_layout(&self) -> Option<&Layout> {
        let preview = self.drag.sized.as_ref().map(|sized| &sized.preview);
        preview.or_else(|| self.layout())
    }

    fn sizing(&self, edge: &Edge) -> Option<Sized> {
        let layout = self.layout()?;
        let all = self.panes_frame()?;
        let (start, room, extent) = match edge {
            Edge::Column(id) => {
                let wide = all.right - all.left;
                let share = share_of_column(layout, id)?;
                (share, Room::of_column(wide), wide)
            }
            Edge::Pane(id) => {
                let high = all.bottom - all.top;
                let size = layout.pane_at(layout.find_pane(id)?).size;
                (size, layout.room_of_pane(id, high)?, high)
            }
        };
        Some(Sized {
            edge: edge.clone(),
            start,
            share: start,
            room,
            extent,
            preview: layout.clone(),
        })
    }

    pub fn grab_edge(&mut self, edge: &Edge) {
        self.drag.stepped = None;
        self.drag.sized = self.sizing(edge);
    }

    /// The pointer is this far from where it took the edge.
    pub fn drag_edge(&mut self, moved: f32) {
        let Some(layout) = self.layout().cloned() else {
            return;
        };
        let Some(sized) = &mut self.drag.sized else {
            return;
        };
        if moved != 0.0 || sized.share != sized.start {
            let share = sized.start + f64::from(moved) / sized.extent;
            sized.share = sized.room.hold(share);
            sized.preview = layout;
            resize(&mut sized.preview, &sized.edge, sized.share, sized.extent);
        }
    }

    pub fn drop_edge(&mut self) {
        let Some(sized) = self.drag.sized.take() else {
            return;
        };
        if (sized.share - sized.start).abs() * sized.extent >= 0.5 {
            self.rearrange(|layout, _| {
                resize(layout, &sized.edge, sized.share, sized.extent);
            });
        }
    }

    /// An arrow key on an edge: to the next third or half.
    pub fn step_edge(&mut self, edge: &Edge, grows: bool) {
        let Some(sized) = self.sizing(edge) else {
            return;
        };
        let share = sized.room.step(sized.start, grows, sized.extent);
        if share != sized.start {
            self.rearrange(|layout, _| resize(layout, edge, share, sized.extent));
        }
        self.drag.stepped = Some(edge.clone());
    }

    /// An edge no longer has the keyboard.
    pub fn leave_edge(&mut self) {
        self.drag.stepped = None;
    }

    #[must_use]
    pub fn is_grabbed(&self, edge: &Edge) -> bool {
        { self.drag.sized.as_ref() }.is_some_and(|sized| sized.edge == *edge)
    }

    /// The line on the edge that is being moved.
    #[must_use]
    pub fn edge_guide(&self) -> Option<Guide> {
        let grabbed = self.drag.sized.as_ref().map(|sized| &sized.edge);
        let edge = grabbed.or(self.drag.stepped.as_ref())?;
        let layout = self.drawn_layout()?;
        let columns = &layout.workspace().columns;
        let stepped = grabbed.is_none();
        let frame = |pane: &str| self.drawn_at().panes.get(pane);
        match edge {
            Edge::Column(id) => {
                let column = columns.iter().find(|column| column.id == *id)?;
                let all = self.panes_frame()?;
                let across = all.bottom - all.top;
                Some(Guide {
                    upright: true,
                    at: [
                        frame(&column.panes.first()?.id)?.right + HALF_GAP,
                        all.top + across / 2.0,
                    ],
                    across,
                    share: share_of_column(layout, id)?,
                    stepped,
                })
            }
            Edge::Pane(id) => {
                let above = frame(id)?;
                Some(Guide {
                    upright: false,
                    at: [(above.left + above.right) / 2.0, above.bottom],
                    across: above.right - above.left,
                    share: layout.pane_at(layout.find_pane(id)?).size,
                    stepped,
                })
            }
        }
    }
}

/// Without the mouse.
impl Main {
    /// A page is in their place.
    #[must_use]
    pub fn covers_panes(&self) -> bool {
        self.pages.open.is_some()
    }

    /// The pane that fills the window now.
    fn filled_place(&self) -> Option<&str> {
        let front = { self.layout() }.and_then(Layout::pane);
        front
            .filter(|_| self.shows_one_pane())
            .map(|pane| &*pane.id)
    }
}

/// Of the window: the columns' widths need not add up to 1.
fn share_of_column(layout: &Layout, id: &str) -> Option<f64> {
    let columns = &layout.workspace().columns;
    let total: f64 = columns.iter().map(|column| column.width).sum();
    let column = columns.iter().find(|column| column.id == id)?;
    Some(column.width / total.max(f64::EPSILON))
}

fn resize(layout: &mut Layout, edge: &Edge, share: f64, extent: f64) {
    match edge {
        Edge::Column(id) => {
            let total: f64 = { layout.workspace().columns.iter() }
                .map(|column| column.width)
                .sum();
            let unit = extent / total.max(f64::EPSILON);
            layout.drag_edge(id, share, NoRoom::Shrink, extent, unit);
        }
        Edge::Pane(id) => layout.resize_pane(id, share),
    }
}
