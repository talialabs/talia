//! One row of tabs over all servers, as the web app's `layoutStore.ts` has it for all its
//! environments.
//!
//! The row belongs to the window ([`Row`]). Each server's [`Main`] works on a copy of it, which it
//! takes before a change and gives back after it ([`Main::take_row`], [`Main::give_row`]), so a
//! change made on one server is a change of the row. A tab is of one server ([`Main::is_mine`]):
//! that of its thread, or the one that opened it for a page and a new tab. A server has a [`Pane`]
//! for each pane of the row that shows a tab of its own, and none for the others; without any it
//! has a blank one and is off the window.
//!
//! [`App::settle_tabs`] follows: the servers with a tab on the screen are on the window, and the
//! one whose tab has the keyboard is [`App::main`].
//!
//! [`Pane`]: super::pane::Pane

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use rune::{PointerButton, PointerEvent, Tx};
use talia_native_client::Store;
use talia_native_client::tabs::{
    Closed, ClosedTabs, Content, Joins, Layout, Opened, Pane, Picked, Tab, Target, ThreadRef,
    server_of,
};

use super::carry::Places;
use super::{App, Main, Screen};

/// What is open on the window, shared by all servers.
#[derive(Clone, Default)]
pub(crate) struct Row(Rc<Inner>);

#[derive(Default)]
struct Inner {
    opened: RefCell<Opened>,
    /// Another one after every change.
    count: Cell<u64>,
    /// The file was read.
    read: Cell<bool>,
    filled: RefCell<HashSet<String>>,
    picked: RefCell<Picked>,
    /// A press goes to another pane just now ([`Row::press`]), and the side panel is still to
    /// follow it.
    pressed: Cell<bool>,
    follows: Cell<bool>,
    /// The mouse's button is held down ([`Row::holds`]).
    held: Cell<bool>,
    came: RefCell<Came>,
    drawn: Drawn,
}

/// Why a thread is in front, until that was looked at (`App::follow_moved`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Came {
    #[default]
    ByItself,
    /// The person went to this one.
    Chosen(ThreadRef),
    /// A tab was closed: what is in front now is what was left.
    Closed,
}

/// Where they are drawn, by id. Some may be gone.
#[derive(Default)]
pub(super) struct Drawn {
    pub(super) panes: Places,
    pub(super) strips: Places,
    pub(super) tabs: Places,
    pub(super) fields: Places,
}

impl Row {
    /// Reads what was open the last time, once. `current` is the server that is shown first, and
    /// what is of no server that is `known` is dropped. Without `known` nothing is: the list of
    /// servers could not be read whole.
    pub(super) fn read(&self, store: &Store, current: &str, known: Option<&[String]>) {
        if self.0.read.replace(true) {
            return;
        }
        let ids = &mut |kind: &str| talia_native_client::new_id(kind);
        if let Some(mut opened) = store.tabs(current, ids) {
            if let Some(known) = known {
                let there = |server: &str| known.iter().any(|one| one == server);
                opened.forget(|server| server != current && !there(server), ids);
            }
            // As a version that let threads be tabs of one pane left it.
            opened.settle(ids);
            self.put(opened);
        }
    }

    /// While `run` gives the keyboard to the pane that is pressed the side panel stays as it is:
    /// what is under the pointer does not move away before the button is let go.
    pub(super) fn press<T>(&self, run: impl FnOnce() -> T) -> T {
        let count = self.0.count.get();
        self.0.pressed.set(true);
        let result = run();
        self.0.pressed.set(false);
        if self.0.count.get() != count {
            self.0.follows.set(true);
        }
        result
    }

    /// The mouse's button went down or was let go. True when the side panel waited for that.
    fn holds(&self, held: bool) -> bool {
        self.0.held.set(held);
        !held && self.0.follows.get()
    }

    /// The side panel is still to follow, and the press that it is to follow is not over.
    fn waits(&self) -> bool {
        self.0.follows.get() && self.0.held.get()
    }

    fn put(&self, opened: Opened) {
        self.0.opened.replace(opened);
        self.0.count.set(self.0.count.get() + 1);
    }

    /// The ids of all tabs, panes and columns.
    pub(super) fn ids(&self) -> HashSet<String> {
        let opened = self.0.opened.borrow();
        let all = opened.layout.iter().flat_map(|one| &one.workspaces);
        let mut ids = HashSet::new();
        for column in all.flat_map(|one| &one.columns) {
            ids.insert(column.id.clone());
            for pane in &column.panes {
                ids.insert(pane.id.clone());
                ids.extend(pane.tabs.iter().map(|tab| tab.id.clone()));
            }
        }
        ids
    }

    /// The servers of the shown tabs, that of the one with the keyboard first.
    pub(super) fn on_screen(&self) -> Vec<String> {
        let (mut servers, front) = self.shown("").unwrap_or_default();
        servers.sort_by_key(|server| *server != front);
        servers
    }

    /// A server was removed. What cannot be written is written with the next change.
    pub(super) fn forget(&self, store: &Store, server: &str) {
        let ids = &mut |kind: &str| talia_native_client::new_id(kind);
        let mut opened = self.0.opened.borrow().clone();
        opened.forget(|one| one == server, ids);
        self.put(opened);
        let _ = self.keep(store);
    }

    /// Writes it for the next start.
    pub(super) fn keep(&self, store: &Store) -> std::io::Result<()> {
        store.keep_tabs(&self.0.opened.borrow())
    }

    fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// The servers of the shown tabs, from the left, and that of the tab with the keyboard. A tab
    /// of nobody yet is `current`'s. None when nothing was opened.
    fn shown(&self, current: &str) -> Option<(Vec<String>, String)> {
        let opened = self.0.opened.borrow();
        let layout = opened.layout.as_ref()?;
        let of = |tab: &Tab| opened.server_of(tab).unwrap_or(current).to_owned();
        let mut servers = Vec::new();
        for server in layout.visible().map(of) {
            if !servers.contains(&server) {
                servers.push(server);
            }
        }
        Some((servers, of(layout.tab()?)))
    }

    /// The closed tabs, the last one first.
    fn closed(&self) -> Vec<Closed> {
        let opened = self.0.opened.borrow();
        let open = |one: &Closed| {
            let layout = opened.layout.as_ref();
            layout.is_some_and(|layout| layout.find_content(&one.content).is_some())
        };
        let closed = opened.closed.iter().filter(|one| !open(one));
        closed.cloned().collect()
    }
}

/// The parts that no server has a copy of.
impl Main {
    pub(super) fn drawn_at(&self) -> &Drawn {
        &self.tabs.row.0.drawn
    }

    /// The person goes to this thread. Not what a server opens while another one has the keyboard.
    pub(super) fn thread_chosen(&self, thread: &str) {
        if !self.is_quiet() {
            let chosen = Came::Chosen(self.thread_ref(thread));
            self.tabs.row.0.came.replace(chosen);
        }
    }

    /// The person went to the tab with the keyboard, whichever server it is of.
    pub(super) fn front_chosen(&self) {
        let front = self.tabs.layout.as_ref().and_then(Layout::tab);
        if let Some(Content::Chat(Target::Thread(thread))) = front.map(|tab| &tab.content)
            && !self.is_quiet()
        {
            let chosen = Came::Chosen(thread.clone());
            self.tabs.row.0.came.replace(chosen);
        }
    }

    /// Before a tab is closed: nobody chooses what comes to the front for it.
    pub(super) fn tab_closes(&self) {
        self.tabs.row.0.came.replace(Came::Closed);
    }

    /// Why the thread in front is there. Told once.
    pub(super) fn take_came(&self) -> Came {
        self.tabs.row.0.came.take()
    }

    /// What `run` opens is nobody's choice: it only follows what is in front.
    pub(super) fn choosing_nothing<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let came = self.tabs.row.0.came.borrow().clone();
        let result = run(self);
        self.tabs.row.0.came.replace(came);
        result
    }

    /// What fills the window while it has the keyboard, by `Content::key`. Not kept: a restart
    /// shows every pane again.
    pub(super) fn fills(&self, key: &str) -> bool {
        self.tabs.row.0.filled.borrow().contains(key)
    }

    /// What that hides or shows again of another server is followed there
    /// ([`Main::follow_row`]), as every change of the row is: its conversation is to come back
    /// where it was read.
    pub(super) fn set_fills(&mut self, key: String, filled: bool) {
        self.take_row();
        let row = self.tabs.row.clone();
        let mut all = row.0.filled.borrow_mut();
        let changed = if filled {
            all.insert(key)
        } else {
            all.remove(&key)
        };
        if changed {
            let before = row.0.count.get();
            row.0.count.set(before + 1);
            self.tabs.seen = before + 1;
            if self.tabs.synced == before {
                self.tabs.synced = before + 1;
            }
        }
    }

    pub(super) fn with_picked<T>(&self, run: impl FnOnce(&mut Picked) -> T) -> T {
        run(&mut self.tabs.row.0.picked.borrow_mut())
    }
}

impl Main {
    pub(super) fn holds_panel(&self) -> bool {
        self.tabs.row.0.pressed.get() || self.tabs.row.waits()
    }

    /// The press is over: the side panel follows to the thread that was gone to.
    fn follow_press(&mut self) -> bool {
        if !self.tabs.row.0.follows.replace(false) {
            return false;
        }
        self.arrange_with(|_, _, _| ());
        self.follow_turned();
        self.follow_drawn_pages();
        true
    }

    /// The server of a tab, where that is known.
    #[must_use]
    pub fn server_of<'a>(&'a self, tab: &'a Tab) -> Option<&'a str> {
        server_of(&self.tabs.owners, tab)
    }

    /// The tab shows something of this server.
    #[must_use]
    pub fn is_mine(&self, tab: &Tab) -> bool {
        match self.server_of(tab) {
            Some(server) => server == self.tabs.environment,
            None => !self.aside && !self.beside.behind,
        }
    }

    pub(super) fn shows_mine(&self, pane: &Pane) -> bool {
        pane.shown().is_some_and(|tab| self.is_mine(tab))
    }

    /// There is more than one pane on the window, of this server or another.
    #[must_use]
    pub fn splits(&self) -> bool {
        match self.layout() {
            Some(layout) => layout.workspace().panes().nth(1).is_some(),
            None => self.panes().len() > 1,
        }
    }

    /// The keyboard is not this server's to give: another one on the window has it, and keeps it
    /// until a person goes here. Where a person did, or has gone from here to a tab of another
    /// server, that gets it as soon as it is in front ([`pass_keyboard`]).
    pub(crate) fn passes_focus(&self) -> bool {
        let passes = !self.has_focus();
        if passes && !self.aside && !self.beside.behind || self.beside.asked {
            self.beside.passes.set(true);
        }
        passes || self.aside || self.beside.behind
    }

    /// Something of it has a tab on the screen.
    #[must_use]
    pub fn is_shown(&self) -> bool {
        self.tab_places()
            .is_none_or(|(places, _)| !places.is_empty())
    }

    /// Before the tabs are read or changed: takes what another server has changed.
    pub(super) fn take_row(&mut self) {
        let row = &self.tabs.row.0;
        if self.tabs.seen != row.count.get() {
            let opened = row.opened.borrow().clone();
            self.tabs.seen = row.count.get();
            self.tabs.layout = opened.layout;
            self.tabs.closed = opened.closed;
            self.tabs.companions.0 = opened.beside;
            self.tabs.owners = opened.owners;
        }
    }

    /// What was changed here is so for all. True when something was.
    pub(super) fn give_row(&mut self) -> bool {
        let tabs = &mut self.tabs;
        let row = tabs.row.clone();
        let row = &row.0;
        if let Some(layout) = &tabs.layout {
            let mut owners = std::collections::BTreeMap::new();
            for tab in layout.tabs() {
                if tab.content.environment().is_none() {
                    let owner = tabs.owners.get(&tab.id).unwrap_or(&tabs.environment);
                    owners.insert(tab.id.clone(), owner.clone());
                }
            }
            tabs.owners = owners;
        }
        {
            let now = row.opened.borrow();
            if now.layout == tabs.layout
                && now.closed == tabs.closed
                && now.beside == tabs.companions.0
                && now.owners == tabs.owners
            {
                return false;
            }
        }
        let opened = Opened {
            layout: tabs.layout.clone(),
            closed: tabs.closed.clone(),
            beside: tabs.companions.0.clone(),
            owners: tabs.owners.clone(),
        };
        tabs.row.put(opened);
        tabs.seen = tabs.row.0.count.get();
        true
    }

    /// For what is closed, or known of what is put away, while the tabs stay as they are.
    pub(super) fn change_closed(&mut self, change: impl FnOnce(&mut Self)) {
        self.take_row();
        change(self);
        self.give_row();
    }

    /// Of the closed tabs, for [`App::reopen_tab`].
    pub(super) fn closed_mut(&mut self) -> &mut ClosedTabs {
        &mut self.tabs.closed
    }

    /// What is open on the window was changed on another server: the panes follow. Nothing is
    /// changed by this, and a page that covers the tabs stays.
    fn follow_row(&mut self) {
        if self.tabs.synced == self.tabs.row.0.count.get() {
            return;
        }
        let before = self.tabs.layout.clone();
        self.take_row();
        self.tabs.synced = self.tabs.seen;
        if self.tabs.kept || self.tabs.wants {
            return;
        }
        if let Some(before) = &before {
            self.follow_drag(before);
        }
        let page = self.pages.open;
        let moving = std::mem::replace(&mut self.pages.moving, true);
        self.sync_panes();
        // Not where a press is still worked on, which may be a pane that has just closed.
        self.in_pane(self.keyboard_pane(), |main| {
            if main.selected != main.tab_thread() || main.selected.is_none() {
                main.follow_tab();
            }
        });
        self.follow_turned();
        self.follow_drawn_pages();
        self.pages.moving = moving;
        self.show_page_again(page);
    }

    pub(super) fn window_row(&self) -> Row {
        self.tabs.row.clone()
    }

    /// The person went to this server, which has just been connected.
    pub(super) fn go_to_tabs(&mut self) {
        self.tabs.wants = self.has_tabs();
    }

    /// One out of sight has heard of its threads: its tabs are compared with them, which stand
    /// among those of the others.
    pub(super) fn resume_unseen(&mut self) {
        if self.view.shell.loaded && (self.tabs.kept || self.tabs.unsure) {
            self.resume_tabs();
        }
    }

    /// The tabs of the last time are shown before the server has said what there is: it is
    /// compared with them when it does.
    pub(super) fn begin_tabs(&mut self) {
        if std::mem::take(&mut self.tabs.kept) {
            self.tabs.unsure = true;
            self.sync_panes();
        }
    }

    /// The window is about to have the server's own tab in front: the pane it shows, the tab it
    /// showed last, any other, or a new one. While there is nothing to go to it waits
    /// ([`State::wants`]).
    ///
    /// [`State::wants`]: super::tabs::State::wants
    pub(super) fn show_own_tab(&mut self) {
        self.take_row();
        self.tabs.wants = false;
        let Some(layout) = self.layout() else {
            match self.thread_to_open() {
                Some(first) => self.open_thread(&first),
                None => self.tabs.wants = true,
            }
            return;
        };
        if self.has_focus() {
            return;
        }
        let own = |tab: &&Tab| self.is_mine(tab);
        let seen = { layout.visible() }.filter(own).find(|tab| {
            let front = self.panes.front().place();
            { layout.find_tab(&tab.id) }.is_some_and(|at| layout.pane_at(at).id == front)
        });
        let seen = seen.or_else(|| layout.visible().find(own));
        // Not the spare workspace below, which nothing shows.
        let tabs = || layout.workspace().tabs();
        let last = || tabs().find(|tab| Some(&tab.id) == self.tabs.last.as_ref());
        let any = || tabs().filter(own).last();
        let tab = seen.or_else(|| last().filter(own)).or_else(any);
        let tab = tab.map(|tab| tab.id.clone());
        if let Some(tab) = tab {
            // Nobody chose its thread anew: one that moved to another machine is not followed again.
            self.choosing_nothing(|main| main.walk_behind(&tab));
            return;
        }
        if !self.view.shell.loaded {
            self.tabs.wants = true;
            return;
        }
        match self.first_to_open() {
            // Nobody chose this one either.
            Some(first) => self.choosing_nothing(|main| main.open_thread(&first)),
            None => self.new_tab(),
        }
    }

    /// The person has gone to this server, and it has the keyboard: so has its pane.
    pub(super) fn take_focus(&mut self) {
        self.take_row();
        if !self.has_focus() && self.is_shown() {
            let place = self.place.clone();
            self.arrange_with(|_, layout, ids| layout.focus_pane(&place, ids));
        }
    }
}

impl App {
    /// Does something on a server that changes what is open, for a person who asked for it: the
    /// window goes where that led. None when the server has no screen.
    pub(crate) fn there<T>(&mut self, server: &str, act: impl FnOnce(&mut Main) -> T) -> Option<T> {
        self.stop_lending();
        if !matches!(self.screen, Screen::Main(_)) {
            return None;
        }
        self.settle_tabs();
        let result = if server == self.fronted() {
            self.main_mut().map(act)
        } else {
            self.machines.parked(server)?;
            self.take_up(server);
            let main = self.machines.parked_main(server)?;
            main.begin_tabs();
            main.beside.asked = true;
            // Where the person was is for the server they were on to say.
            let moving = std::mem::replace(&mut main.pages.moving, true);
            let result = act(main);
            main.pages.moving = moving;
            main.beside.asked = false;
            let waits = main.tabs.wants;
            // It was gone to: what waited for another server to say something waits no longer.
            if let Some(main) = self.main_mut() {
                main.tabs.wants = false;
                main.begin_tabs();
            }
            if waits {
                self.front_server(server, None);
            }
            Some(result)
        };
        self.settle_tabs();
        result
    }

    /// Opens the tab that was closed last, of whichever server. False when there is none.
    pub(crate) fn reopen_tab(&mut self) -> bool {
        self.stop_lending();
        self.settle_tabs();
        let Some(main) = self.main() else {
            return false;
        };
        let found = main.tabs.row.closed().into_iter().find_map(|one| {
            let own = one.content.environment().unwrap_or(self.fronted());
            let screen = if own == self.fronted() {
                main
            } else {
                self.screen_of(own)?
            };
            screen.can_reopen(&one.content).then(|| own.to_owned())
        });
        found.is_some_and(|server| self.there(&server, Main::reopen_tab) == Some(true))
    }

    /// The servers on the window follow from what is open: one with a tab on the screen is there,
    /// and the one whose tab has the keyboard has it. For every `poll`, and after what a person
    /// did on a server. True when another one has the keyboard.
    pub(crate) fn settle_tabs(&mut self) -> bool {
        if self.window.lender.is_some() || !self.share_row() {
            return false;
        }
        let was = self.fronted().to_owned();
        let mut moved = false;
        // What one of them does when it follows can change what is open once more.
        for _ in 0..4 {
            let Some(row) = self.main().map(|main| main.tabs.row.clone()) else {
                break;
            };
            let count = row.0.count.get();
            let current = self.fronted().to_owned();
            let Some((servers, front)) = row.shown(&current) else {
                moved |= self.put_all_aside(&[]);
                break;
            };
            let state = self.main().map(|main| (main.tabs.kept, main.tabs.wants));
            let (kept, wants) = state.unwrap_or_default();
            let waits = kept || wants;
            // One that was gone to and has nothing to show yet is alone on the window: the others
            // are not drawn, and what they say is brought to it.
            let servers = if wants { Vec::new() } else { servers };
            let goes = front != current && !waits && self.machines.parked(&front).is_some();
            moved |= self.put_all_aside(&servers);
            for server in &servers {
                moved |= self.take_up(server);
                if let Some(main) = self.machines.parked_main(server) {
                    main.begin_tabs();
                    main.follow_row();
                }
            }
            if let Some(main) = self.main_mut() {
                main.beside.behind = false;
                main.follow_row();
            }
            if goes {
                self.front_server(&front, None);
            }
            if !goes && row.0.count.get() == count {
                break;
            }
        }
        self.say_what_was_left();
        if moved {
            self.sync_forwards();
        }
        was != self.fronted()
    }

    /// Puts aside every server but these and the one with the keyboard.
    fn put_all_aside(&mut self, stay: &[String]) -> bool {
        let mut moved = false;
        let parked: Vec<String> = { self.machines.every_parked_by_id() }
            .map(|(id, _)| id.to_owned())
            .filter(|id| !stay.contains(id))
            .collect();
        for id in parked {
            moved |= self.put_aside(&id);
            if let Some(main) = self.machines.parked_main(&id) {
                main.follow_row();
            }
        }
        moved
    }

    /// Every server works on the row of the one with the keyboard. False without one. Those that
    /// were connected have it from the start ([`Row::read`]); scripted ones come to it here.
    fn share_row(&mut self) -> bool {
        let Some(current) = self.machines.current.clone() else {
            return false;
        };
        let Screen::Main(main) = &mut self.screen else {
            return false;
        };
        let row = main.tabs.row.clone();
        self.window.row = row.clone();
        main.is_called(&current);
        let alone = |main: &Main| !main.tabs.row.is(&row);
        if self.machines.parked_screens().any(alone) {
            for (id, main) in self.machines.parked_mut() {
                if !main.tabs.row.is(&row) {
                    main.is_called(id);
                    main.join(row.clone());
                }
            }
        }
        true
    }

    /// For a scene, whose servers are scripted: the panes of one come right of what is there.
    pub(crate) fn lay_out_scripted(&mut self, servers: &[&str]) {
        let mut closed = Vec::new();
        for id in servers {
            if let Some(main) = self.machines.parked_main(id) {
                main.beside.joins_beside = true;
            } else if *id != self.fronted() {
                closed.push(*id);
            }
        }
        self.settle_tabs();
        let Some(main) = self.main() else {
            return;
        };
        // One that could not be opened has a tab all the same.
        let row = main.window_row();
        for id in closed {
            let ids = &mut |kind: &str| format!("{kind}-{id}");
            let mut layout = Layout::new(ids);
            let thread = ThreadRef {
                environment: id.to_owned(),
                thread: "thread".to_owned(),
            };
            layout.show(Content::Chat(Target::Thread(thread)), ids);
            let own = Opened {
                layout: Some(layout),
                ..Opened::default()
            };
            let mut all = row.0.opened.borrow().clone();
            all.take_in(id, own, Joins::Right, ids);
            row.put(all);
        }
        self.settle_tabs();
    }
}

/// Scripted servers, each of which began with a row of its own.
impl Main {
    /// Its threads are this server's.
    fn is_called(&mut self, id: &str) {
        if self.tabs.environment == id {
            return;
        }
        self.take_row();
        let before = std::mem::replace(&mut self.tabs.environment, id.to_owned());
        let opened = self.tabs.row.0.opened.borrow().clone();
        self.tabs.row.put(opened.named(&before, id));
        self.take_row();
        self.machine = id.to_owned();
        self.every_pane(|main| main.quotes.environment = id.to_owned());
        self.sync_panes();
    }

    /// Comes to the row of the window with what it had open.
    fn join(&mut self, row: Row) {
        let own = self.tabs.row.0.opened.borrow().clone();
        let joins = if self.beside.joins_beside {
            Joins::Right
        } else {
            Joins::Behind
        };
        self.tabs.row = row;
        let mut all = self.tabs.row.0.opened.borrow().clone();
        // Two scenes count the same ids.
        let environment = self.tabs.environment.clone();
        self.with_ids(|_, ids| all.take_in(&environment, own, joins, ids));
        self.tabs.row.put(all);
        // They were counted on the other row.
        (self.tabs.seen, self.tabs.synced) = (0, 0);
    }

    /// What was open there is open here too, for a test in which this one takes its place.
    pub(super) fn share_row_of(&mut self, other: &Self) {
        self.tabs.row = other.tabs.row.clone();
        self.tabs.seen = 0;
        self.take_row();
    }
}

/// A press is over, or has changed what is in front: the side panel may follow
/// ([`Main::follow_press`]).
pub(super) const PRESSED: rune::WakeKey = rune::WakeKey::new(271);

impl App {
    /// The mouse's button went down in the window. A finger does not count: nothing says when it is
    /// lifted.
    pub(crate) fn button_down(&self, button: PointerButton, at: &PointerEvent) {
        if let Some(main) = self.main()
            && button == PointerButton::Primary
            && !at.touch()
        {
            main.tabs.row.holds(true);
        }
    }

    /// Where the pointer is. Rune tells it once more when the button is let go, which it tells in no
    /// other way; not when that is outside the window, where the next move inside tells it.
    pub(crate) fn pointer_at(&mut self, at: &PointerEvent, tx: &mut Tx) {
        self.presses.moved([at.window_x, at.window_y]);
        if !at.pressing {
            self.button_up(tx);
        }
    }

    pub(crate) fn button_up(&self, tx: &mut Tx) {
        if self.main().is_some_and(|main| main.tabs.row.holds(false)) {
            tx.wake_at_unix_key(PRESSED, self.time());
        }
    }
}

/// The keyboard goes to what is in front now, after a server without it was given it by something
/// that a person did on another one.
pub(crate) fn pass_keyboard(app: &mut App, tx: &mut Tx) -> bool {
    let followed = { app.main_mut() }
        .filter(|main| !main.tabs.row.waits())
        .is_some_and(Main::follow_press);
    let went = app.settle_tabs() | followed;
    let mut passes = false;
    let shown = match &app.screen {
        Screen::Main(main) => Some(&**main),
        Screen::Pairing(_) => None,
    };
    let arrived = shown.is_some_and(|main| main.beside.arrived.get());
    for main in shown.into_iter().chain(app.machines.parked_screens()) {
        passes |= main.beside.passes.take();
        main.beside.arrived.set(false);
    }
    if passes && let Some(main) = app.main_mut() {
        if arrived {
            // One that was in sight stays as it is.
            tx.settle();
            main.show_places(tx);
        }
        crate::tabs_view::focus(main, tx);
        // One that has nothing to go to yet would ask again at every turn.
        main.beside.passes.set(false);
    }
    went | passes
}
