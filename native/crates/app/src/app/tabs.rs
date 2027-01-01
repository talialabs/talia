//! Tabs and split panes: several threads, terminals, diffs and pages at once, kept over a restart: the state, and what changes it.
//!
//! What is open is a [`Layout`]. The tab that has the keyboard and the thread that is shown always
//! go together: whoever opens a thread ends in [`Main::switch`], which gives it a tab, and whoever
//! changes the tabs goes through [`Main::rearrange`], after which the thread follows.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};

use rune::PointerPress;
use serde_json::json;
use talia_native_client::shell::{ShellView, ThreadRow};
use talia_native_client::tabs::{
    Closed, ClosedTabs, Content, Destination, Direction, Ids, Layout, NewTabAt, NoRoom, Open, Pane,
    Tab, Target, ThreadRef, Where,
};
use talia_native_client::thread::agent;
use talia_native_client::work;

use super::beside::Ask;
use super::companions::{self, Held};
use super::notices::Notice;
use super::one_row::Row;
use super::pages::Page;
use super::right::Surface;
use super::*;

/// The fill that `rightPanel.toggleMaximized` made, to take back.
struct SideFill {
    tab: String,
    /// The press opened what it filled the window with.
    opened: bool,
    /// The tab that had the keyboard.
    back: Option<String>,
}

#[derive(Default)]
pub struct State {
    /// What is open on the window, and a copy of it as it was at change `seen`: what follows here
    /// is that copy, up to `companions`' own.
    pub(super) row: Row,
    pub(super) seen: u64,
    /// The change that the panes follow.
    pub(super) synced: u64,
    /// None until something is opened.
    pub(super) layout: Option<Layout>,
    pub(super) closed: ClosedTabs,
    /// The servers of the tabs that show no thread.
    pub(super) owners: BTreeMap<String, String>,
    /// The server's id.
    pub(super) environment: String,
    store: Option<Store>,
    /// The tabs of the last time, of which nothing is shown yet.
    pub(super) kept: bool,
    /// They were compared with the copy of the list only, which may lack the newest threads.
    pub(super) unsure: bool,
    /// The person went to this server, which has nothing to show before it has said something.
    pub(super) wants: bool,
    /// The tab of this server that was shown last.
    pub(super) last: Option<String>,
    /// The key of the pane whose thread went without being asked, until the keyboard is taken
    /// from it.
    left_pane: Option<String>,
    /// The side that went with a thread the person deleted or archived.
    closed_side: Option<String>,
    /// That thread was at the front, where a tab of another server is now.
    gone_from_front: bool,
    /// The thread that came in its place, if any, until the person goes to a field.
    came: Option<Option<String>>,
    /// The thread that had the keyboard on the screen this one takes the place of.
    was_at: Option<String>,
    /// The tab whose menu is open, and where.
    menu: Option<(String, PointerPress)>,
    side_fill: Option<SideFill>,
    /// What the buttons of the corner go back to.
    pub(super) turned: companions::Turned,
    /// The window was last drawn too narrow for panes beside each other.
    narrow: Cell<bool>,
    /// The window was last drawn so narrow that the web app lays what stands beside the
    /// conversation over it.
    sheet: Cell<bool>,
    /// And what it was when the pages were last followed.
    followed_narrow: bool,
    pub(super) companions: companions::State,
    /// Counts the ids of a scene.
    ids: u64,
}

impl State {
    pub(super) fn layout(&self) -> Option<&Layout> {
        self.layout.as_ref()
    }
}

/// In a narrower window the panes are shown one at a time.
const NARROW: f32 = 768.0;

/// The widest window with that sheet (`RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY`). Here the panel
/// stands beside the conversation down to [`NARROW`]; Escape puts it away in both.
const SHEET: f32 = 980.0;

/// A column of the shown panes. Widths and heights are shares.
pub struct PaneColumn<P = PaneId> {
    pub key: String,
    pub id: String,
    pub width: f32,
    pub panes: Vec<(P, f32)>,
}

/// What a tab says.
pub struct Name<'a> {
    pub title: Cow<'a, str>,
    /// Its project, for a thread.
    pub project: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub draft: bool,
}

impl Main {
    /// Reads the tabs of the last time. They are shown when the server has said what there is.
    pub(super) fn load_tabs(&mut self, store: Store, environment: String, row: Row) {
        self.tabs.row = row;
        self.take_row();
        self.tabs.kept = self.tabs.layout.is_some();
        self.load_splits(&store, &environment);
        self.tabs.environment = environment;
        self.tabs.store = Some(store);
    }

    /// For tests: [`Main::load_tabs`] after `other` has kept its own.
    #[doc(hidden)]
    pub fn tabs_as_kept_by(&mut self, other: &Self) {
        self.share_row_of(other);
        self.tabs.environment.clone_from(&other.tabs.environment);
        // Ids are counted here.
        self.tabs.ids = other.tabs.ids;
        self.tabs.kept = true;
    }

    /// Where this server's things are kept on this device.
    pub(super) fn kept_at(&self) -> Option<(&Store, &str)> {
        Some((self.tabs.store.as_ref()?, &self.tabs.environment))
    }

    pub(super) fn with_ids<T>(&mut self, run: impl FnOnce(&mut Self, Ids) -> T) -> T {
        let live = matches!(self.server, Server::Live(_));
        let mut count = self.tabs.ids;
        // Several scripted servers on one window count each for itself.
        let taken = if live {
            HashSet::new()
        } else {
            self.tabs.row.ids()
        };
        let result = run(self, &mut |kind| {
            if live {
                return talia_native_client::new_id(kind);
            }
            loop {
                count += 1;
                let id = format!("{kind}-{count}");
                if !taken.contains(&id) {
                    return id;
                }
            }
        });
        self.tabs.ids = count;
        result
    }

    /// For a scene of two scripted servers, whose panes would have the same ids: only this thread
    /// is open, and what is counted begins here.
    pub(crate) fn count_tabs_from(&mut self, first: u64, thread: &str) {
        self.tabs = State {
            ids: first,
            ..State::default()
        };
        self.show_tab_of(thread);
        self.open_row(thread);
    }

    /// Changes what is open and what is put away beside the threads, and keeps it. Every change
    /// goes through here.
    pub(super) fn arrange_with(
        &mut self,
        change: impl FnOnce(&mut companions::State, &mut Layout, Ids),
    ) {
        self.take_row();
        if !self.aside && !self.beside.behind {
            // Something else is opened before there was something to go to.
            self.tabs.wants = false;
        }
        let mut companions = self.tabs.companions.clone();
        companions.1 = self.layout_prefs();
        companions.3 = self.holds_panel();
        let keeps = self.keeps_keyboard();
        let before = self.tabs.layout.take();
        // What was asked for from elsewhere on the window is done where the keyboard is, and so is
        // what is done at a tab whose server is not there to do it.
        let front = !self.aside && !self.beside.behind && self.is_front();
        let tab = before.as_ref().and_then(Layout::tab);
        let lost = front && tab.is_some_and(|tab| !self.is_mine(tab));
        let here = (!self.beside.asked && !lost).then(|| self.place.clone());
        // What the others show stays before the person: nobody asked for something else there.
        let shown: Vec<String> = { before.iter().filter(|_| self.is_quiet()) }
            .flat_map(Layout::visible)
            .filter(|tab| !self.is_mine(tab))
            .map(|tab| tab.id.clone())
            .collect();
        let room = self.columns_room();
        let layout = self.with_ids(|_, ids| {
            let mut layout = before.clone().unwrap_or_else(|| Layout::new(ids));
            let was = layout.clone();
            // Sizes that are to be given anew are not what the person left.
            if !companions.2 {
                companions.measure(&was);
            }
            // Where the change is made is the pane that is worked for.
            if let Some(here) = here {
                focus(&mut layout, &here, ids);
            }
            change(&mut companions, &mut layout, ids);
            for tab in shown {
                let there = layout.find_tab(&tab);
                if there.is_some_and(|at| layout.pane_at(at).active.as_ref() != Some(&tab)) {
                    layout.focus_tab(&tab, ids);
                }
            }
            if let Some(pane) = keeps {
                focus(&mut layout, &pane, ids);
            }
            companions.settle(&was, &mut layout, ids);
            if before.is_some() {
                layout.arrange(&was, room, NoRoom::Shrink);
            }
            companions.take_sizes(&was, &mut layout);
            layout
        });
        self.tabs.layout = Some(layout);
        self.tabs.companions = companions;
        self.forget_turned(before.as_ref());
        self.follow_conversation();
        if self.give_row() {
            if let Some(before) = &before {
                self.follow_drag(before);
            }
            self.keep_tabs();
        }
        self.sync_panes();
        self.leave_covered_fields();
    }

    /// A message field behind another tab, or behind a pane that fills the window, does not have
    /// the caret: Rune gives the keyboard to a field that says so when it is drawn again, whatever
    /// was asked for.
    fn leave_covered_fields(&mut self) {
        let filled = self.is_filled();
        self.every_pane(|main| {
            if main.held.is_some() || filled && !main.is_drawn() {
                main.draft.focused = false;
            }
        });
    }

    /// The panes on the window that show something of this server, and the one that has the
    /// keyboard when the server has it. None where nothing was opened yet.
    pub(super) fn tab_places(&self) -> Option<(Vec<String>, String)> {
        let layout = self.layout()?;
        let places = layout.workspace().panes();
        let places = places.filter(|pane| self.shows_mine(pane));
        let places: Vec<String> = places.map(|pane| pane.id.clone()).collect();
        let focused = &layout.pane()?.id;
        let front = self.panes.front().place();
        let front = [focused.as_str(), front]
            .into_iter()
            .find(|one| places.iter().any(|it| it == *one));
        let front = front.or(places.first().map(String::as_str));
        let front = front.unwrap_or_default().to_owned();
        Some((places, front))
    }

    /// The panes of this server as they stand on the screen.
    #[must_use]
    pub fn pane_columns(&self) -> Vec<PaneColumn> {
        let shown: HashMap<String, PaneId> =
            { self.of_all_panes(|main| (main.place.clone(), main.pane())) }
                .into_iter()
                .collect();
        let columns = self.columns(|pane| shown.get(&pane.id).copied());
        if columns.is_empty() {
            let only = PaneColumn {
                key: "column:".to_owned(),
                id: String::new(),
                width: 1.0,
                panes: vec![(self.pane(), 1.0)],
            };
            return vec![only];
        }
        columns
    }

    /// The panes on the screen, as `shown` has them; those that it has none for are left out.
    pub(crate) fn columns<P>(&self, shown: impl Fn(&Pane) -> Option<P>) -> Vec<PaneColumn<P>> {
        let layout = self.drawn_layout();
        let front = layout.and_then(Layout::pane).map(|pane| &pane.id);
        let front = front.filter(|_| self.shows_one_pane());
        let columns = layout
            .into_iter()
            .flat_map(|layout| &layout.workspace().columns);
        let columns = columns.map(|column| PaneColumn {
            key: format!("column:{}", column.id),
            id: column.id.clone(),
            width: column.width as f32,
            panes: { column.panes.iter() }
                .filter(|pane| front.is_none_or(|front| pane.id == *front))
                .filter_map(|pane| Some((shown(pane)?, pane.size as f32)))
                .collect(),
        });
        let mut columns: Vec<_> = columns.filter(|column| !column.panes.is_empty()).collect();
        if front.is_some() {
            // Alone it has all the room: a share below one would leave some empty.
            for column in &mut columns {
                column.width = 1.0;
                { column.panes.iter_mut() }.for_each(|(_, height)| *height = 1.0);
            }
        }
        columns
    }

    /// Nothing is above the pane but the window's edge.
    #[must_use]
    pub fn is_at_top(&self) -> bool {
        if self.shows_one_pane() {
            return true;
        }
        let layout = self.tabs.layout.as_ref();
        let mut columns = layout
            .into_iter()
            .flat_map(|layout| &layout.workspace().columns);
        columns.all(|column| {
            !column
                .panes
                .iter()
                .skip(1)
                .any(|pane| pane.id == self.place)
        })
    }

    /// The tab with the keyboard fills the window: the other panes are there, and not drawn.
    #[must_use]
    pub fn is_filled(&self) -> bool {
        { self.focused_tab() }.is_some_and(|tab| self.fills(&tab.content.key()))
    }

    /// Only the pane with the keyboard is drawn: it fills the window, or the window is narrow
    /// (`selectShownSlots`, below `md`).
    #[must_use]
    pub fn shows_one_pane(&self) -> bool {
        self.is_filled() || self.tabs.narrow.get() && self.focused_tab().is_some()
    }

    /// The window is narrow, and the tab with the keyboard has it whole.
    #[must_use]
    pub(crate) fn is_narrow(&self) -> bool {
        self.tabs.narrow.get()
    }

    /// What stands beside the conversation would be the web app's sheet, which a panel that fills
    /// the window is not.
    #[must_use]
    pub(super) fn is_sheet_wide(&self) -> bool {
        self.is_narrow() || self.tabs.sheet.get() && !self.is_filled()
    }

    /// Before anything is drawn in a window this wide.
    pub(crate) fn drawn_in(&self, window: f32) {
        self.tabs.narrow.set(window < NARROW);
        self.tabs.sheet.set(window <= SHEET);
    }

    /// The window was laid out this wide: what that hides or shows again is followed.
    pub(super) fn follow_width(&mut self, window: f32) {
        self.drawn_in(window);
        self.list_gives_way(window);
        if self.tabs.narrow.get() != self.tabs.followed_narrow {
            self.follow_drawn_pages();
        }
    }

    pub(super) fn note_width_followed(&mut self) {
        self.tabs.followed_narrow = self.tabs.narrow.get();
    }

    /// Whether the pane is on the screen: not behind the one that fills the window, or that a
    /// narrow window shows alone.
    pub(crate) fn is_drawn(&self) -> bool {
        let front = || self.drawn_layout().and_then(Layout::pane);
        !self.shows_one_pane() || front().is_none_or(|front| front.id == self.place)
    }

    /// "Fill the window" and "Show every pane", for the tab with the keyboard. It fills again when
    /// the user comes back to it, until every pane is asked for. Nothing behind a page.
    pub fn fill(&mut self, filled: bool) {
        let tab = self.focused_tab().filter(|_| self.pages.open.is_none());
        let Some(key) = tab.map(|tab| tab.content.key()) else {
            return;
        };
        self.set_fills(key, filled);
        self.leave_covered_fields();
        self.follow_drawn_pages();
    }

    /// `rightPanel.toggleMaximized` (`toggleThreadSidePaneFill`): what stands beside the
    /// conversation fills the window, after `open` where there is nothing. A window that is
    /// filled shows every pane again, and what that press opened goes away.
    pub(crate) fn toggle_side_fill(&mut self, open: impl FnOnce(&mut Self)) -> bool {
        if self.pages.open.is_some() {
            return false;
        }
        if self.is_filled() {
            let made = self.tabs.side_fill.take();
            let filled = self.focused_tab().map(|tab| tab.id.clone());
            self.fill(false);
            if let Some(made) = made.filter(|made| Some(&made.tab) == filled.as_ref()) {
                if made.opened {
                    self.toggle_side_tabs();
                }
                if let Some(back) = made.back {
                    self.show_tab(&back);
                }
            }
            return true;
        }
        let back = self.shown_tab().map(|tab| tab.id.clone());
        let opened = !self.focus_side_tab();
        if opened {
            open(self);
            if !self.focus_side_tab() {
                return true;
            }
        }
        self.fill(true);
        let filled = self.focused_tab().map(|tab| tab.id.clone());
        self.tabs.side_fill = filled.map(|tab| SideFill { tab, opened, back });
        true
    }

    /// The tab with the keyboard, whichever pane is worked for, if there are other panes.
    pub(super) fn focused_tab(&self) -> Option<&Tab> {
        let layout = self.layout()?;
        layout
            .tab()
            .filter(|_| layout.workspace().panes().count() > 1)
    }

    /// Goes to the pane beside, above or below. False when there is none, and behind a page, where
    /// nobody would see it.
    pub fn go_to_pane(&mut self, direction: Direction) -> bool {
        if self.pages.open.is_some() {
            return false;
        }
        let focused = |main: &Self| Some(main.layout()?.pane()?.id.clone());
        let before = focused(self);
        self.rearrange_behind(|layout, ids| layout.focus_direction(direction, ids));
        focused(self) != before
    }

    /// The tab of this server that is shown, to come back to.
    pub(super) fn note_last_tab(&mut self, place: &str) {
        let layout = self.tabs.layout.as_ref();
        let mut panes = layout.into_iter().flat_map(|one| one.workspace().panes());
        let shown = panes.find(|pane| pane.id == place).and_then(Pane::shown);
        if let Some(tab) = shown.map(|tab| tab.id.clone()) {
            self.tabs.last = Some(tab);
        }
    }

    /// The server of a tab by its id.
    pub(crate) fn owner_of(&self, tab: &str) -> Option<String> {
        let layout = self.tabs.layout.as_ref()?;
        let tab = layout.tab_at(layout.find_tab(tab)?);
        self.server_of(tab).map(str::to_owned)
    }

    /// Closes tabs of a server that is not there.
    pub(crate) fn drop_tabs(&mut self, tabs: &[String]) {
        self.tab_closes();
        self.rearrange(|layout, ids| layout.close_all(tabs, ids));
    }

    pub(crate) fn layout_pane_of(&self, tab: &str) -> Option<&Pane> {
        let layout = self.tabs.layout.as_ref()?;
        Some(layout.pane_at(layout.find_tab(tab)?))
    }

    /// A side of its own that has nothing in it yet.
    pub fn new_pane(&mut self, side: Direction) {
        self.rearrange(|layout, ids| {
            let launcher = Content::launcher(None, ids);
            layout.open_side(launcher, side, ids);
        });
    }

    pub(super) fn focus_place(&mut self, place: &str) {
        self.rearrange(|layout, ids| layout.focus_pane(place, ids));
    }

    /// What is open, with the keyboard where the next change would be made; none until it is shown.
    pub(super) fn layout_as_it_is(&self) -> Option<Layout> {
        let mut layout = self.layout()?.clone();
        let mut count = 0;
        focus(&mut layout, &self.place, &mut |kind| {
            count += 1;
            format!("{kind}-as-it-is-{count}")
        });
        Some(layout)
    }

    /// [`Main::arrange`], after which the thread of the tab with the keyboard is shown.
    pub(super) fn rearrange(&mut self, change: impl FnOnce(&mut Layout, Ids)) {
        self.rearrange_with(|_, layout, ids| change(layout, ids));
    }

    pub(super) fn rearrange_with(
        &mut self,
        change: impl FnOnce(&mut companions::State, &mut Layout, Ids),
    ) {
        self.close_tab_menu();
        self.close_page();
        self.leading(|main| {
            main.arrange_with(change);
            // A tab of another server is in front now: what follows here is not to take that back.
            let left = !main.is_quiet() && !main.has_focus();
            let behind = main.beside.behind;
            main.beside.behind |= left;
            if main.is_front() || main.keeps_keyboard().is_some() {
                main.follow_tab();
            } else {
                // The keyboard has left the pane in which this was done.
                main.follow_front();
            }
            main.beside.behind = behind;
        });
        self.follow_turned();
        // The keyboard may have gone to a pane that is drawn alone.
        self.follow_drawn_pages();
    }

    /// [`Main::rearrange`] for what stands beside the threads. A page stays where it is.
    pub(super) fn arrange_companions(
        &mut self,
        change: impl FnOnce(&mut companions::State, &mut Layout, Ids),
    ) {
        let page = self.pages.open;
        self.rearrange_with(change);
        self.show_page_again(page);
    }

    /// The pane with the keyboard shows something of this server. Also when nothing is open.
    pub(crate) fn has_focus(&self) -> bool {
        let pane = self.layout().and_then(Layout::pane);
        pane.is_none_or(|pane| self.shows_mine(pane))
    }

    /// What is open on the window. None before the server has said what there is.
    #[must_use]
    pub fn layout(&self) -> Option<&Layout> {
        let waits = self.tabs.kept || self.tabs.wants;
        self.tabs.layout.as_ref().filter(|_| !waits)
    }

    /// Another layout or placement was chosen: what was measured under the old one is forgotten
    /// (`forgetCompanionShares`).
    pub(super) fn forget_companion_shares(&mut self) {
        self.take_row();
        let beside = &mut self.tabs.companions.0;
        beside.panel_shares.clear();
        (beside.share, beside.panel_share) = (None, None);
        self.give_row();
        self.tabs.companions.2 = true;
        self.arrange_with(|_, _, _| {});
    }

    pub(super) fn companions(&self) -> &companions::State {
        &self.tabs.companions
    }

    /// What the shown tab of the pane shows instead of a conversation.
    pub(super) fn tab_held(&self) -> Option<Held> {
        self.tabs.companions.held_by(self.shown_tab()?)
    }

    fn keep_tabs(&mut self) {
        let Some(store) = &self.tabs.store else {
            return;
        };
        if let Err(error) = self.tabs.row.keep(store) {
            self.notify(Notice::error("The open tabs were not saved").text(error.to_string()));
        }
    }

    pub(super) fn follow_tab(&mut self) {
        self.drop_file_head();
        // A pane that is worked for until its press is done may have closed, with a tab of another
        // server in its place.
        let shown = self.shown_tab().filter(|tab| self.is_mine(tab));
        let shown = shown.map(|tab| tab.content.clone());
        match shown {
            // A press in the conversation can have opened something in another pane, which has the
            // keyboard now: opening the same thread again would take it back.
            Some(Content::Chat(target))
                if !self.is_front() && self.selected.as_deref() == Some(id_of(&target)) => {}
            // A side chat that has a tab of its own stays in it.
            Some(Content::Chat(target)) if self.side_parent(id_of(&target)).is_some() => {
                self.choosing_nothing(|main| {
                    main.chose_thread(id_of(&target));
                    main.clear_picks();
                    main.open_alone(id_of(&target));
                });
            }
            Some(Content::Chat(target)) => {
                self.choosing_nothing(|main| main.open_thread(id_of(&target)));
            }
            // What a new tab is opened from stays behind it, as long as it has a tab itself.
            Some(Content::Launcher { context, .. }) => {
                let left = { self.thread_id() }.is_some_and(|id| self.tab_of(id).is_none());
                if left {
                    self.leave_thread();
                }
                // Opened from a surface, it has nothing behind it: its thread comes there, unless
                // another pane has it.
                let of = context.as_ref().map(id_of).filter(|id| {
                    self.selected.is_none()
                        && self.tab_of(id).is_some()
                        && self.pane_of(id).is_none()
                });
                if let Some(id) = of {
                    self.bring_behind(id);
                }
            }
            Some(Content::Surface { .. }) => self.follow_held(),
            // `sync_panes` has left the thread.
            Some(Content::Page { .. }) | None => {}
        }
        self.follow_conversation();
    }

    /// The conversation is drawn anew when its tab comes back, or its pane from behind another.
    pub(super) fn follow_conversation(&mut self) {
        // A tab of another server is not drawn by this one.
        let shows = self
            .shown_tab()
            .is_none_or(|tab| matches!(tab.content, Content::Chat(_)) && self.is_mine(tab));
        self.conversation_shows(shows && self.is_drawn());
    }

    /// The pane shows a surface: its conversation is left, and the thread is the surface's.
    fn follow_held(&mut self) {
        let left = self.selected.is_some();
        if left {
            self.put_away();
            self.refold();
        }
        let thread = self.held().map(|held| held.thread.clone());
        // After a start, or from a tab without a thread, nobody has asked for this one yet.
        if self.is_front() && (left || self.own_thread().is_none()) {
            let streamed = thread.and_then(|id| self.streamed_thread(&id));
            self.act(Action::Open(streamed));
        }
        self.tell_followed();
    }

    /// No thread is open.
    pub(super) fn leave_thread(&mut self) {
        self.put_away();
        self.refold();
        if self.is_front() {
            self.act(Action::Open(None));
        }
        self.tell_followed();
    }

    /// "Open in main view": a side chat or a subagent takes the place of the thread whose window it
    /// was, whose tab of it goes.
    pub fn tab_to_main_view(&mut self, tab: &str, thread: &str) {
        self.close_tab_menu();
        self.arrange_with(|companions, layout, ids| {
            if let Some(at) = layout.find_tab(tab) {
                companions.keep(layout.tab_at(at));
            }
            layout.close(tab, ids);
        });
        // A side chat too, which `open_thread` puts beside its thread.
        self.chose_thread(thread);
        self.open_alone(thread);
    }

    /// A file of a thread's folder by its whole path, as "Copy path" gives it.
    #[must_use]
    pub fn path_of(&self, thread: Option<&str>, path: &str) -> Option<String> {
        let row = thread.and_then(|thread| self.listed(thread));
        match row.filter(|row| !row.cwd.is_empty()) {
            Some(row) => Some(work::whole_path(path, Some(&row.cwd))),
            None => self.absolute(path),
        }
    }

    pub(super) fn chat(&self, thread: &str) -> Content {
        Content::Chat(self.target(thread))
    }

    pub(super) fn target(&self, thread: &str) -> Target {
        Target::Thread(self.thread_ref(thread))
    }

    pub(super) fn thread_ref(&self, thread: &str) -> ThreadRef {
        ThreadRef {
            environment: self.tabs.environment.clone(),
            thread: thread.to_owned(),
        }
    }

    /// The tab that is shown in the pane.
    fn shown_tab(&self) -> Option<&Tab> {
        self.layout_pane()?.shown()
    }

    /// The thread of that tab.
    pub(super) fn tab_thread(&self) -> Option<String> {
        match &self.shown_tab()?.content {
            Content::Chat(target) => Some(id_of(target).to_owned()),
            _ => None,
        }
    }

    /// The layout's own pane: before the first change that is the one with the keyboard.
    fn layout_pane(&self) -> Option<&Pane> {
        let layout = self.tabs.layout.as_ref()?;
        if self.place.is_empty() {
            return layout.pane().filter(|pane| self.shows_mine(pane));
        }
        let mut panes = layout.workspace().panes();
        panes.find(|pane| pane.id == self.place)
    }

    /// The thread has a tab in the pane.
    pub(super) fn has_tab(&self, thread: &str) -> bool {
        let chat = self.chat(thread);
        let pane = self.layout_pane();
        pane.is_some_and(|pane| pane.tabs.iter().any(|tab| tab.content.key() == chat.key()))
    }

    /// In any pane.
    pub(super) fn has_a_tab(&self, thread: &str) -> bool {
        let chat = self.chat(thread);
        let layout = self.tabs.layout.as_ref();
        layout.is_some_and(|layout| layout.tabs().any(|tab| tab.content.key() == chat.key()))
    }

    /// Goes to the thread's tab if that is in another pane. A thread is never in two.
    pub(super) fn go_to_other_pane(&mut self, thread: &str) -> bool {
        self.take_row();
        let chat = self.chat(thread);
        // A pane that shows something of another server now has it too.
        let elsewhere = self.layout().is_some_and(|layout| {
            let mut panes = layout.workspace().panes();
            let at = layout.find_content(&chat).map(|at| &layout.pane_at(at).id);
            at.is_some_and(|at| *at != self.place && panes.any(|pane| pane.id == *at))
        });
        if elsewhere {
            self.rearrange(|layout, ids| layout.show(chat, ids));
        }
        elsewhere
    }

    pub(super) fn tab_of(&self, thread: &str) -> Option<&Tab> {
        let layout = self.tabs.layout.as_ref()?;
        let at = layout.find_content(&self.chat(thread))?;
        Some(layout.tab_at(at))
    }

    /// The tabs of the pane.
    #[must_use]
    pub fn tab_pane(&self) -> Option<&Pane> {
        self.layout_pane().filter(|_| !self.tabs.kept)
    }

    #[must_use]
    pub fn can_close_tab(&self, tab: &str) -> bool {
        { self.tabs.layout.as_ref() }.is_some_and(|layout| layout.can_close(tab))
    }

    /// A new tab is shown, which offers what can be opened in it.
    #[must_use]
    pub fn on_new_tab(&self) -> bool {
        self.shown_tab()
            .is_some_and(|tab| tab.content.is_launcher())
    }

    #[must_use]
    pub fn tab_name(&self, tab: &Tab) -> Name<'_> {
        if let Some(held) = self.held_of(tab) {
            let row = self.view.shell.thread(&held.thread);
            return Name {
                title: match &held.surface {
                    Surface::Terminal(tab) => {
                        self.title_of(&held.thread, self.active_in(&held.thread, tab))
                    }
                    Surface::Browser(tab) => self.browser_title(&held.thread, tab),
                    Surface::Side(chat) => match self.view.shell.thread(chat) {
                        Some(row) if row.kin.agent => agent::title(&row.title),
                        Some(row) => row.title.clone(),
                        None => held.surface.title(),
                    },
                    Surface::Linked {
                        machine, thread, ..
                    } => (self.linked(machine, thread))
                        .map_or_else(|| held.surface.title(), |read| read.title()),
                    other => other.title(),
                }
                .into(),
                project: row.map(|row| &*row.project),
                project_id: row.map(|row| &*row.project_id),
                draft: false,
            };
        }
        let target = match &tab.content {
            Content::Chat(target) => target,
            other => {
                let page = match other {
                    Content::Page { kind, .. } => Page::of(*kind),
                    _ => None,
                };
                return Name {
                    title: page.unwrap_or(Page::NewTab).title().into(),
                    project: None,
                    project_id: None,
                    draft: false,
                };
            }
        };
        let id = id_of(target);
        let row = { self.view.shell.thread(id) }.map(|row| &**row);
        let written = self.threads.row(id);
        // From the press of Send it is a thread's tab, with the title the server is told.
        let named = self.is_unlisted(id) || self.starting(id).is_some();
        let row = row.or_else(|| written.filter(|_| named));
        Name {
            title: match row {
                Some(row) if row.kin.agent => agent::title(&row.title).into(),
                Some(row) => row.title.as_str().into(),
                None => "New thread".into(),
            },
            project: { row.or(written) }.map(|row| &*row.project),
            project_id: { row.or(written) }.map(|row| &*row.project_id),
            draft: row.is_none(),
        }
    }

    /// What opens by itself would take the place of a thread of another server.
    fn takes_anothers_place(&mut self, thread: &str) -> bool {
        self.take_row();
        if !self.is_quiet() || self.has_a_tab(thread) {
            return false;
        }
        self.own_side()
            .and_then(Pane::shown)
            .is_some_and(|tab| !self.is_mine(tab))
    }

    /// The side that is worked for, which another server's can be in front of.
    pub(super) fn own_side(&self) -> Option<&Pane> {
        let layout = self.layout()?;
        let own = self.layout_pane().filter(|pane| self.shows_mine(pane));
        let Some(own) = own else {
            return layout.front_side();
        };
        if layout.sides().any(|side| side.id == own.id) {
            return Some(own);
        }
        let of = own.thread().and_then(|thread| layout.side_of(thread));
        of.or_else(|| layout.front_side())
    }

    /// The thread has become the open one: it is in the front side now, or gone to where it is on
    /// the screen. One that nobody asked for leaves another server's alone.
    pub(super) fn show_tab_of(&mut self, thread: &str) {
        if self.takes_anothers_place(thread) {
            return;
        }
        let chat = self.chat(thread);
        self.arrange_with(|_, layout, ids| layout.show_thread(chat, ids));
        // A page of the thread that was there is watched no more.
        self.follow_drawn_pages();
    }

    /// A new thread takes the place of the one that is shown, unless it is on the screen.
    pub(super) fn give_tab_to(&mut self, thread: &str) {
        self.show_tab_of(thread);
    }

    /// A new thread that came from another server has the tab it had there (`was`), or one of its
    /// own.
    pub(super) fn place_arrival(&mut self, id: &str, was: Option<&str>) {
        self.take_row();
        let chat = self.chat(id);
        let layout = self.tabs.layout.as_ref();
        let there = was.filter(|was| {
            layout
                .is_some_and(|all| all.find_tab(was).is_some() && all.find_content(&chat).is_none())
        });
        match there {
            Some(tab) => self.rearrange(|layout, ids| {
                layout.replace(tab, chat, false, ids);
                layout.focus_tab(tab, ids);
            }),
            None => self.show_tab_of(id),
        }
    }

    /// Something has been opened: where nothing is now, the user closed it.
    pub(super) fn has_tabs(&self) -> bool {
        self.tabs.layout.is_some()
    }

    /// With the first list of threads: opens what was open the last time. True when that was a
    /// thread.
    pub(super) fn resume_tabs(&mut self) -> bool {
        let pane = self.keyboard_key();
        let was = self.tabs.was_at.take();
        let was = self.keyboard_thread().map(str::to_owned).or(was);
        let resumed = self.choosing_nothing(Self::resume_kept_tabs);
        // It went while the app or its connection was away, and the person may be typing for it.
        let went = was.is_some_and(|was| {
            self.keyboard_thread() != Some(&was)
                && !self.is_deleting(&was)
                && !self.is_archiving(&was)
        });
        if went {
            self.tabs.left_pane = Some(pane);
            self.stay_with_gone();
        }
        resumed
    }

    fn resume_kept_tabs(&mut self) -> bool {
        self.take_row();
        let kept = std::mem::take(&mut self.tabs.kept);
        let wants = std::mem::take(&mut self.tabs.wants);
        let opened = self.resume_what_is_there(kept);
        if wants && self.has_tabs() && !self.has_focus() {
            self.sync_panes();
            self.show_own_tab();
            return self.selected.is_some();
        }
        opened
    }

    fn resume_what_is_there(&mut self, kept: bool) -> bool {
        if self.view.shell.copied {
            self.tabs.unsure = true;
            // Its panes may be there already ([`Main::begin_tabs`]), with nothing in them yet.
            let empty = self.selected.is_none() && self.tab_thread().is_some();
            if kept || empty {
                self.sync_panes();
                self.follow_tab();
            }
            return (kept || empty) && self.selected.is_some();
        }
        if !(std::mem::take(&mut self.tabs.unsure) || kept) {
            return false;
        }
        let gone = |tab: &&Tab| match &tab.content {
            Content::Chat(target) => !self.is_there(target),
            Content::Launcher { .. } => false,
            Content::Surface { thread, .. } => {
                self.held_of(tab).is_none() || !self.is_there(&Target::Thread(thread.clone()))
            }
            // Of a later version.
            Content::Page { kind, .. } => Page::of(*kind).is_none(),
        };
        let gone: Vec<String> = { self.tabs.layout.iter() }
            .flat_map(Layout::tabs)
            .filter(|tab| self.is_mine(tab))
            .filter(gone)
            .map(|tab| tab.id.clone())
            .collect();
        let mut beside = self.tabs.companions.0.clone();
        let own = format!("{}:", self.tabs.environment);
        let there = |key: &str| {
            let thread = key.strip_prefix(&own);
            thread.is_none_or(|thread| self.is_there(&self.target(thread)))
        };
        beside.retain(there);
        // Of what is open nowhere, and was not closed lately.
        let of = |content: &Content| match content {
            Content::Surface { surface, .. } => Some(surface.clone()),
            _ => None,
        };
        let tabs = { self.tabs.layout.iter() }
            .flat_map(Layout::tabs)
            .map(|tab| &tab.content);
        let named: HashSet<String> = { tabs.chain(self.tabs.closed.contents()) }
            .filter_map(of)
            .chain(
                beside
                    .sides
                    .values()
                    .flat_map(|side| side.contents())
                    .filter_map(of),
            )
            .collect();
        beside.names.retain(|surface, _| named.contains(surface));
        self.tabs.companions.0 = beside;
        self.rearrange_behind(|layout, ids| {
            layout.close_where(|tab| gone.contains(&tab.id), ids);
        });
        // Nothing of it is there any more: that is no arrangement to keep. A new tab that another
        // server has open is one.
        let own = |tab: &Tab| self.is_mine(tab);
        let blank = { self.tabs.layout.as_ref() }
            .is_some_and(|all| all.workspace().is_blank() && all.workspace().tabs().all(own));
        let is_blank = |_: &mut Layout| blank;
        if !gone.is_empty() && self.tabs.layout.take_if(is_blank).is_some() {
            self.give_row();
        }
        self.selected.is_some()
    }

    fn is_there(&self, target: &Target) -> bool {
        // A side chat stands beside its thread's conversation.
        self.side_parent(id_of(target)).is_none() && self.has_row(target)
    }

    /// Its server has it, as a thread or as a side chat.
    fn has_row(&self, target: &Target) -> bool {
        let id = id_of(target);
        let Target::Thread(thread) = target else {
            return false;
        };
        thread.environment == self.tabs.environment
            && (self.view.shell.thread(id).is_some()
                || self.threads.row(id).is_some()
                || self.may_be_left_out(id))
    }

    /// Closes the tabs of threads that `before` had and the list has no more, such as the side
    /// chats of a deleted one, and those of `left_out` ([`Main::follow_unlisted`]). A new thread
    /// takes the place of the last. The one being deleted here stays if it is alone: the answer to
    /// that says where the user goes.
    pub(super) fn close_gone_tabs(&mut self, before: &ShellView, left_out: &[Arc<ThreadRow>]) {
        // A list that is not there yet says nothing about its threads.
        let shell = &self.view.shell;
        let known = shell.loaded && !shell.copied && !self.tabs.kept && !self.tabs.unsure;
        let Some(layout) = self.tabs.layout.as_ref().filter(|_| known) else {
            return;
        };
        let had = |id: &str| {
            let left_out = || left_out.iter().find(|row| row.id == id);
            before.thread(id).or_else(left_out).cloned()
        };
        // The one in front, taken away elsewhere: what is typed for it is for no other thread.
        let taken = self.keyboard_thread().is_some_and(|id| {
            had(id).is_some()
                && shell.thread(id).is_none()
                && !self.is_unlisted(id)
                && !self.may_be_left_out(id)
                && !self.is_deleting(id)
                && !self.is_archiving(id)
        });
        let taken = taken.then(|| self.keyboard_key());
        // What stood beside one that is gone.
        let left: Vec<String> = { layout.tabs() }
            .filter(|tab| self.is_mine(tab))
            .filter(|tab| match &tab.content {
                Content::Surface { thread, .. } => {
                    let target = Target::Thread(thread.clone());
                    // Those of a side chat with a side of its own stay with it.
                    let stays = layout.side_of(thread).is_some() && self.has_row(&target);
                    !stays && !self.is_there(&target)
                }
                _ => false,
            })
            .map(|tab| tab.id.clone())
            .collect();
        let mine = layout.tabs().filter(|tab| self.is_mine(tab));
        let gone = mine.filter_map(|tab| match &tab.content {
            // It can be a side chat, by "Open in main view".
            Content::Chat(target) if !self.has_row(target) => {
                Some((tab.id.clone(), had(id_of(target))?))
            }
            _ => None,
        });
        let mut gone: Vec<_> = gone.collect();
        if !left.is_empty() {
            self.tab_closes();
            self.rearrange_behind(|layout, ids| layout.close_all(&left, ids));
        }
        // The shown one last, so that none of the others is gone to on the way.
        gone.sort_by_key(|(_, row)| self.thread_id() == Some(row.id.as_str()));
        let was = self.keyboard_key();
        for (tab, row) in gone {
            if !self.is_only_side(&tab) {
                self.tab_closes();
                self.rearrange_behind(|layout, ids| layout.close(&tab, ids));
            } else if !self.is_deleting(&row.id) {
                let page = self.pages.open;
                self.new_thread_in(&row.project_id);
                self.show_page_again(page);
            }
        }
        if let Some(pane) = taken {
            self.tabs.left_pane = Some(pane);
            self.stay_with_gone();
        } else if was != self.keyboard_key() {
            self.tabs.closed_side = Some(was);
        }
    }

    /// What is typed is still meant for the thread that went, not for the one that is there now.
    pub(super) fn stay_with_gone(&mut self) {
        self.tabs.came = Some(self.keyboard_thread().map(str::to_owned));
        self.tabs.gone_from_front = !self.has_focus();
    }

    /// The person was at a thread on the screen this one takes the place of, or at one that had
    /// just gone from there.
    pub(super) fn take_over_keyboard(&mut self, old: &mut Self) {
        // Replaced again before anything was said, a terminal's is known from the time before.
        let before = old.tabs.was_at.take();
        self.tabs.was_at = old.keyboard_thread().map(str::to_owned).or(before);
        self.tabs.left_pane = old.tabs.left_pane.take();
        self.tabs.came = old.tabs.came.take();
    }

    /// Takes the keyboard from the pane whose thread has just gone elsewhere, so that neither
    /// letters nor Return reach the one that comes in its place.
    pub(super) fn leave_gone_thread(&mut self, tx: &mut Tx) {
        // The person deleted or archived it, and goes on in the thread on the other side.
        if let Some(side) = self.tabs.closed_side.take()
            && tx.focus_within(&side)
        {
            crate::tabs_view::focus(self, tx);
        }
        let Some(pane) = self.tabs.left_pane.take() else {
            return;
        };
        // The card of the only pane is beside it, not in it.
        let card = self.is_alone() && tx.focus_within("details-column");
        if !self.beside.behind && (card || tx.focus_within(&pane)) {
            tx.blur();
        }
    }

    /// A tab of another server came in the place of the thread that went, and that one has the
    /// keyboard now: what is typed is not for that one either. True when it is so.
    pub(super) fn hand_over_gone(&mut self) -> bool {
        let handed = std::mem::take(&mut self.tabs.gone_from_front);
        handed && self.tabs.came.take().is_some()
    }

    /// It went while its server was not on the screen: nobody was typing there.
    pub(super) fn gone_while_away(&mut self) {
        self.tabs.left_pane = None;
        self.tabs.came = None;
        self.tabs.gone_from_front = false;
    }

    /// Whether a key that nothing has taken may still be meant for a thread that went elsewhere.
    pub(crate) fn meant_for_gone(&self) -> bool {
        let came = self.tabs.came.as_ref();
        came.is_some_and(|came| came.as_deref() == self.keyboard_thread())
    }

    /// The person has gone to a field or a button, or has pressed in the thread.
    pub(crate) fn found_keyboard(&mut self, clock: f64, wait: f64) {
        self.tabs.came = None;
        self.tabs.gone_from_front = false;
        self.every_pane(|main| main.secrets.turned_elsewhere(clock, wait));
    }

    /// [`Main::rearrange`], which leaves a page that covers the thread where it is.
    pub(super) fn rearrange_behind(&mut self, change: impl FnOnce(&mut Layout, Ids)) {
        let page = self.pages.open;
        self.rearrange(change);
        self.show_page_again(page);
    }

    /// Goes to a tab, behind a page that covers the panes.
    pub(super) fn walk_behind(&mut self, tab: &str) {
        let page = self.pages.open;
        self.show_tab(tab);
        self.show_page_again(page);
    }

    /// No other thread is on the screen, and no empty side: with this conversation all would go.
    fn is_only_side(&self, tab: &str) -> bool {
        self.tabs.layout.as_ref().is_some_and(|layout| {
            let has_it = |pane: &Pane| pane.tabs.iter().any(|one| one.id == tab);
            let mut sides = layout.sides();
            sides.next().is_some_and(has_it) && sides.next().is_none()
        })
    }

    /// For tests: how many tabs there are, in all panes.
    #[doc(hidden)]
    #[must_use]
    pub fn tabs_open(&self) -> usize {
        self.tabs
            .layout
            .as_ref()
            .map_or(0, |layout| layout.workspace().tabs().count())
    }

    /// The tab gives way to the next thread that is opened, and looks like it.
    #[must_use]
    pub fn shows_ghost(&self, tab: &str) -> bool {
        { self.tabs.layout.as_ref() }.is_some_and(|layout| layout.shows_ghost(tab))
    }

    /// The thread has left the user's sight for good. If it was the open one, the tab beside it is
    /// shown, or without one what `next` opens.
    pub(super) fn close_thread_tab(&mut self, thread: &str, next: impl FnOnce(&mut Self)) {
        let tab = self.tab_of(thread).map(|tab| tab.id.clone());
        let open = self.thread_id() == Some(thread);
        let Some(tab) = tab else {
            if open {
                next(self);
            }
            return;
        };
        if open && self.is_only_side(&tab) {
            next(self);
        }
        // What came next may have taken its place. Without anything to open instead it stays.
        let tab = self.tab_of(thread).map(|tab| tab.id.clone());
        let stays = |tab: &String| {
            let mut shown = self.layout().into_iter().flat_map(Layout::visible);
            self.is_only_side(tab) && shown.any(|one| one.id == *tab)
        };
        if let Some(tab) = tab.filter(|tab| !stays(tab)) {
            self.tab_closes();
            self.rearrange_behind(|layout, ids| layout.close(&tab, ids));
        }
    }

    /// A click on a thread in the list: it takes the place of the one in front, with the tabs it
    /// had and the one of them that was shown.
    pub fn open_row(&mut self, thread: &str) {
        self.take_row();
        let was = self.front_left(thread).filter(|_| !self.has_a_tab(thread));
        // One step for the way back.
        self.leading(|main| {
            main.open_thread(thread);
            let tab = main.tabs.layout.as_ref().and_then(|layout| {
                let is_it = |tab: &Tab| Some(tab.content.key()) == was;
                Some(layout.tab_at(layout.find(is_it)?).id.clone())
            });
            if let Some(tab) = tab.filter(|_| main.thread_id() == Some(thread)) {
                main.show_tab(&tab);
            }
        });
        self.front_chosen();
    }

    /// Opens a thread in a side of its own right of the front one, or brings it there.
    pub fn open_to_side(&mut self, thread: &str) {
        self.open_beside(thread, Direction::Right);
    }

    /// Opens a thread in a side of its own beside the front one, or brings it there.
    pub fn open_beside(&mut self, thread: &str, side: Direction) {
        if let Some(parent) = self.side_parent(thread) {
            self.open_beside(&parent, side);
            self.open_side_chat(thread);
            return;
        }
        let chat = self.chat(thread);
        self.rearrange(|layout, ids| layout.open_side(chat, side, ids));
        self.front_chosen();
    }

    pub fn show_tab(&mut self, tab: &str) {
        self.rearrange(|layout, ids| layout.focus_tab(tab, ids));
        self.front_chosen();
    }

    /// The next tab, or the one before, going round.
    pub fn step_tab(&mut self, back: bool) {
        self.rearrange(|layout, ids| layout.focus_adjacent(back, ids));
        self.front_chosen();
    }

    /// The tab stays when another thread, or another file, is opened.
    pub fn keep_tab(&mut self, tab: &str) {
        self.close_tab_menu();
        self.arrange_with(|companions, layout, _| {
            layout.keep(tab);
            if let Some(at) = layout.find_tab(tab) {
                companions.keep(layout.tab_at(at));
            }
        });
    }

    /// Something was done in the shown tab, so that it is no longer only looked at.
    pub(super) fn keep_shown_tab(&mut self) {
        if let Some(tab) = self.shown_tab().map(|tab| tab.id.clone()) {
            self.keep_tab(&tab);
        }
    }

    /// An empty tab, which offers what can be opened: with a thread its windows, for one of its
    /// tabs.
    pub fn new_tab(&mut self) {
        let context = self.panel_thread().map(Target::Thread);
        let at = self.layout_prefs().new_tab_at();
        self.rearrange(|layout, ids| {
            // From the panel or below a conversation it is with that, too.
            if let Some(side) = layout.front_side().map(|side| side.id.clone()) {
                layout.focus_pane(&side, ids);
            }
            let launcher = Content::launcher(context, ids);
            layout.open(launcher, Open::InPane, at, ids);
        });
    }

    /// "+" of a pane: beside a conversation the tab offers what can stand there.
    pub fn add_tab(&mut self) {
        if self.is_side_pane() {
            self.add_to_panel();
        } else {
            self.new_tab();
        }
    }

    /// The thread whose empty side pane is the shown tab.
    #[must_use]
    pub fn empty_panel_of(&self) -> Option<&ThreadRef> {
        self.shown_tab()?.content.empty_panel_of()
    }

    /// The thread whose windows the shown new tab offers. None in a side that has no thread yet.
    #[must_use]
    pub fn launcher_thread(&self) -> Option<&ThreadRef> {
        let content = &self.shown_tab()?.content;
        content.thread().filter(|_| content.is_launcher())
    }

    /// The new tab that is shown.
    pub(super) fn shown_launcher(&self) -> Option<&str> {
        let tab = self.shown_tab().filter(|tab| tab.content.is_launcher())?;
        Some(&tab.id)
    }

    pub(super) fn is_launcher(&self, tab: &str) -> bool {
        let layout = self.layout();
        let at = layout.and_then(|layout| Some(layout.tab_at(layout.find_tab(tab)?)));
        at.is_some_and(|tab| tab.content.is_launcher())
    }

    /// The pane of the thread that the shown new tab opens something for: the one it was opened
    /// from, or what the pane still has behind it.
    #[must_use]
    pub fn launcher_pane(&self) -> Option<PaneId> {
        let of = match &self.shown_tab()?.content {
            Content::Launcher { context, .. } => context.as_ref().map(id_of),
            _ => return None,
        };
        let on_screen = |thread: &str| {
            let shows = |main: &Self| (main.thread_id() == Some(thread)).then(|| main.pane());
            let any = || self.of_all_panes(shows).into_iter().flatten().next();
            self.pane_of(thread).or_else(any)
        };
        { of.and_then(on_screen) }.or_else(|| self.thread_id().map(|_| self.pane()))
    }

    /// Opens something in the place of the shown new tab.
    pub fn from_launcher<T>(&mut self, open: impl FnOnce(&mut Self) -> T) -> Option<T> {
        let launcher = self.shown_launcher()?.to_owned();
        let pane = self.launcher_pane()?;
        self.right.launcher = Some(launcher);
        let opened = self.in_pane(pane, open);
        self.right.launcher = None;
        opened
    }

    /// Closes a tab, which can be opened again. A thread goes on; with a terminal's tab its shell
    /// ends, which is asked first and is for good.
    pub fn close_tab(&mut self, tab: &str) {
        self.tab_closes();
        if let Some(held) = self.held_in(tab) {
            self.close_tab_menu();
            self.close_surface_of(&held.thread, &held.surface.id());
            return;
        }
        if self.is_held_elsewhere(tab) {
            self.ask_window(Ask::Close(vec![tab.to_owned()]));
            return;
        }
        self.remember_tab(tab);
        self.rearrange(|layout, ids| layout.close(tab, ids));
    }

    /// Closes the page that covers the tabs, else the tab with the keyboard. False for the last new
    /// tab, which stays.
    pub fn close_shown_tab(&mut self) -> bool {
        if self.pages.open.is_some() {
            self.close_page();
            return true;
        }
        if self.close_picked() || self.has_focus() && self.close_shown_panel_tab() {
            return true;
        }
        // The tab in front may be of a server that is not there.
        let tab = match self.has_focus() {
            true => self.shown_tab(),
            false => self.layout().and_then(Layout::tab),
        };
        let tab = tab.map(|tab| tab.id.clone());
        let tab = tab.filter(|tab| self.can_close_tab(tab));
        tab.map(|tab| self.close_tab(&tab)).is_some()
    }

    pub fn close_other_tabs(&mut self, tab: &str) {
        let others: Vec<String> = { self.layout_pane_of(tab).into_iter() }
            .flat_map(|pane| &pane.tabs)
            // The conversation stays: with it all of them would go.
            .filter(|one| one.id != tab && !matches!(one.content, Content::Chat(_)))
            .map(|one| one.id.clone())
            .collect();
        self.rearrange(|layout, ids| layout.focus_tab(tab, ids));
        self.close_tabs(&others);
    }

    /// Closes several tabs of one pane, each as [`Main::close_tab`] does. Terminals stay until
    /// the one question about all of them is answered.
    pub(super) fn close_tabs(&mut self, tabs: &[String]) {
        let (away, tabs): (Vec<String>, Vec<String>) =
            { tabs.iter().cloned() }.partition(|one| self.is_held_elsewhere(one));
        if !away.is_empty() {
            self.ask_window(Ask::Close(away));
        }
        let (held, others): (Vec<String>, Vec<String>) =
            { tabs.into_iter() }.partition(|one| self.held_in(one).is_some());
        for one in &others {
            self.remember_tab(one);
        }
        let mut asked = Vec::new();
        self.terminal.closing.clear();
        for one in &held {
            self.close_tab(one);
            asked.append(&mut self.terminal.closing);
        }
        self.tab_closes();
        self.rearrange(|layout, ids| layout.close_all(&others, ids));
        self.terminal.closing = asked;
    }

    /// What a tab shows instead of a conversation.
    fn held_in(&self, tab: &str) -> Option<Held> {
        let layout = self.tabs.layout.as_ref()?;
        self.held_of(layout.tab_at(layout.find_tab(tab)?))
    }

    /// None for one of another server, which knows what it is.
    #[must_use]
    pub fn held_of(&self, tab: &Tab) -> Option<Held> {
        let own = Some(tab).filter(|tab| self.is_mine(tab))?;
        self.tabs.companions.held_by(own)
    }

    /// The tab shows something beside a thread of another server, which alone can close it.
    fn is_held_elsewhere(&self, tab: &str) -> bool {
        let layout = self.tabs.layout.as_ref();
        let tab = layout.and_then(|layout| Some(layout.tab_at(layout.find_tab(tab)?)));
        tab.is_some_and(|tab| matches!(tab.content, Content::Surface { .. }) && !self.is_mine(tab))
    }

    /// The tab of a surface is about to be closed. A shell does not come back, and so is not
    /// remembered; a page does, at its address.
    pub(super) fn remember_surface(&mut self, thread: &str, surface: &str) {
        self.take_row();
        let content = Content::Surface {
            thread: self.thread_ref(thread),
            surface: surface.to_owned(),
        };
        let layout = self.tabs.layout.as_ref();
        let at = layout.and_then(|layout| Some((layout.find_content(&content)?, layout)));
        let Some((at, layout)) = at.filter(|_| !surface.starts_with("terminal:")) else {
            return;
        };
        let closed = Closed {
            content,
            pane: layout.pane_at(at).id.clone(),
            index: at.tab,
        };
        if let Some(tab) = surface.strip_prefix("browser:") {
            let known = self.tab_or_held(thread, tab);
            let url = known.map(|tab| tab.url.clone()).unwrap_or_default();
            let profile = self.browser_profile_of(thread, tab);
            let names = &mut self.tabs.companions.0.names;
            names.insert(surface.to_owned(), json!({"url": url, "profile": profile}));
        }
        self.change_closed(|main| main.closed_mut().remember(closed));
    }

    /// A closed surface or page can be opened again.
    fn is_openable(&self, content: &Content) -> bool {
        let (thread, surface) = match content {
            Content::Surface { thread, surface } => (thread, surface),
            Content::Page { kind, .. } => return Page::of(*kind).is_some(),
            _ => return false,
        };
        let known = match self.tabs.companions.held_in(content) {
            Some(held) => !matches!(held.surface, Surface::Terminal(_)),
            None => false,
        };
        let named = self.tabs.companions.0.names.contains_key(surface);
        known
            && (named || !surface.starts_with("browser:"))
            && self.is_there(&Target::Thread(thread.clone()))
    }

    pub(super) fn remember_tab(&mut self, tab: &str) {
        self.take_row();
        let Some(layout) = &self.tabs.layout else {
            return;
        };
        let Some(at) = layout.find_tab(tab) else {
            return;
        };
        let content = layout.tab_at(at).content.clone();
        if matches!(content, Content::Chat(_) | Content::Page { .. }) {
            let closed = Closed {
                content,
                pane: layout.pane_at(at).id.clone(),
                index: at.tab,
            };
            self.change_closed(|main| main.closed_mut().remember(closed));
        }
    }

    /// It was closed, and this server can show it again.
    pub(super) fn can_reopen(&self, content: &Content) -> bool {
        match content {
            Content::Chat(target) => self.is_there(target),
            other => self.is_openable(other),
        }
    }

    /// Opens the tab of this server that was closed last where it was. False when there is none.
    pub fn reopen_tab(&mut self) -> bool {
        self.take_row();
        let Some(layout) = &self.tabs.layout else {
            return false;
        };
        let mut closed = std::mem::take(&mut self.tabs.closed);
        let found = closed.take(layout, |content| self.can_reopen(content));
        self.tabs.closed = closed;
        self.give_row();
        let Some(Closed {
            content,
            pane,
            index,
        }) = found
        else {
            return false;
        };
        // What stands beside a conversation opens where that is now.
        if let Some(Held { thread, surface }) = self.tabs.companions.held_in(&content) {
            if let Surface::Browser(_) = surface {
                let kept = self.tabs.companions.0.names.remove(&surface.id());
                let of = |name: &str| Some(kept.as_ref()?[name].as_str()?.to_owned());
                let url = of("url").filter(|url| !url.is_empty());
                self.reopen_browser_tab(thread, url, of("profile").as_deref());
                return true;
            }
            let of = content.thread();
            let there = self.layout().is_some_and(|layout| {
                let at = layout.find_pane(&pane);
                at.is_some_and(|at| layout.pane_at(at).thread() == of)
            });
            if there {
                let index = Some(index);
                self.arrange_companions(|_, layout, ids| {
                    layout.place(content, &Destination::Pane { pane, index }, ids);
                });
                self.look_at_surface(&thread, &surface);
            } else {
                self.open_surface_of(&thread, &surface, None);
            }
            return true;
        }
        self.rearrange(|layout, ids| {
            let blank = layout.workspace().is_blank();
            match (
                &content,
                content.thread().map(|of| layout.side_of(of).is_some()),
            ) {
                // A side of its own again, unless nothing else is open.
                (Content::Chat(_), _) if blank => layout.show_thread(content, ids),
                (Content::Chat(_), _) => layout.open_side(content, Direction::Right, ids),
                (_, Some(false)) => {
                    let of = content.thread().cloned().map(Target::Thread);
                    if let Some(of) = of {
                        layout.show_thread(Content::Chat(of), ids);
                    }
                    let end = layout.pane().map(|pane| Destination::end_of(&pane.id));
                    if let Some(end) = end {
                        layout.place(content, &end, ids);
                    }
                }
                _ if layout.find_pane(&pane).is_some() => {
                    let index = Some(index);
                    layout.place(content, &Destination::Pane { pane, index }, ids);
                }
                _ => {
                    let at = NewTabAt::AfterCurrent;
                    layout.open_window(content, Where::Tabs, at, 0.0, ids);
                }
            }
        });
        self.front_chosen();
        true
    }

    /// The menu of a tab. For a thread of the list it is the thread's menu too.
    pub fn open_tab_menu(&mut self, tab: &str, at: PointerPress, now: Millis) {
        self.take_row();
        let thread = { self.tabs.layout.iter() }
            .flat_map(Layout::tabs)
            .find(|one| one.id == tab)
            .filter(|tab| self.is_mine(tab))
            .and_then(|tab| match &tab.content {
                Content::Chat(target) => Some(id_of(target).to_owned()),
                _ => None,
            });
        match thread {
            Some(thread) => self.open_title_menu(&thread, Some(at), now),
            None => self.close_row_menu(),
        }
        self.tabs.menu = Some((tab.to_owned(), at));
    }

    pub fn close_tab_menu(&mut self) {
        // For a tab with a thread it is the first part of the thread's menu.
        if self.tabs.menu.take().is_some() {
            self.drop_title_menu();
        }
    }

    /// The tab whose menu is open, and where.
    #[must_use]
    pub fn tab_menu(&self) -> Option<(&Tab, PointerPress)> {
        let (id, at) = self.tabs.menu.as_ref()?;
        let mut tabs = self.tabs.layout.as_ref()?.tabs();
        let tab = tabs.find(|tab| tab.id == *id)?;
        Some((tab, *at))
    }
}

fn focus(layout: &mut Layout, pane: &str, ids: Ids) {
    let has_it = layout.pane().is_some_and(|focused| focused.id == pane);
    if !has_it && layout.find_pane(pane).is_some() {
        layout.focus_pane(pane, ids);
    }
}

pub(super) fn id_of(target: &Target) -> &str {
    match target {
        Target::Thread(thread) => &thread.thread,
        Target::Draft(draft) => draft,
    }
}
