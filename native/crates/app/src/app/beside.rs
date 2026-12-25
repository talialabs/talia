//! Several servers side by side on the window, each with its own panes (`docs/design/as-built/`,
//! "Two servers on the window").
//!
//! Each server keeps its [`Main`]: its connection, its tabs, what is written there. One of them has
//! the keyboard and is [`App::main`]; the others are among the parked ones, without `aside`. What
//! is done in a pane is done on the server of that pane, whichever has the keyboard:
//!
//! - A handler of a pane goes through [`App::enter_pane`], which lends the pane's server the place
//!   of [`App::main`] until it is done.
//! - A press or the keyboard going into a pane gives its server the keyboard
//!   ([`App::front_server`]).
//! - A field's text is found by its pane ([`App::text_in`], [`App::field_of`]), and a field that is
//!   not looked up so takes nothing while another server has the keyboard (`pane_view`).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::{TextEdit, Tx};
use rune_kit::diff::DiffState;
use talia_native_client::client::Action;
use talia_native_client::tabs::Direction;

use super::going;
use super::notices::Notice;
use super::pane::Lent;
use super::{App, Main, PaneId, Screen};

/// Whether a thread of another server can be opened beside the ones of this. While it is false one
/// server at a time is on the window, as before; what was side by side stays in the file.
pub static SEVERAL: AtomicBool = AtomicBool::new(true);

pub(super) fn several() -> bool {
    SEVERAL.load(Ordering::Relaxed)
}

/// What several servers on the window have together.
#[derive(Default)]
pub struct Window {
    /// Their environments from the left, the one with the keyboard among them. Empty while only
    /// one server is on the window.
    servers: Vec<String>,
    /// What the file says of them.
    kept: Vec<String>,
    /// The parked server that is drawn now ([`App::drawn_in`]).
    drawing: Cell<Option<usize>>,
    /// The server with the keyboard, while something is done in a pane of another one.
    lender: Option<String>,
    /// The last that was put aside: another one that is shown takes its place.
    left: Option<String>,
    /// How wide it was last laid out.
    pub(super) width: Option<f32>,
    /// Where the user has been, on every server.
    pub(super) trail: going::Trail,
}

impl Window {
    pub(super) fn drawing(&self) -> Option<usize> {
        self.drawing.get()
    }
}

/// What a server knows of it.
#[derive(Default)]
pub(crate) struct Beside {
    /// It is on the window, and another server has the keyboard.
    pub(crate) behind: bool,
    /// Other servers are on the window too.
    pub(crate) shares: bool,
    /// What it asks of the window, which only the app can do.
    pub(crate) ask: Option<Ask>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// Its last tab was closed: it leaves the window.
    Off,
    /// The keyboard goes to the server beside it.
    Go { back: bool },
    /// The place to go back or forward to is of another server.
    Travel { back: bool },
}

/// A server's part of the window.
pub(crate) enum Block<'a> {
    Open(&'a str, &'a Main),
    /// Its token could not be read, or it is not opened yet.
    Closed(&'a str),
}

impl App {
    /// The server with the keyboard, also while another one is drawn.
    pub(crate) fn fronted(&self) -> &str {
        self.machines.current.as_deref().unwrap_or_default()
    }

    /// Several servers are on the window.
    pub(crate) fn side_by_side(&self) -> bool {
        self.window.servers.len() > 1 && matches!(self.screen, Screen::Main(_))
    }

    pub(crate) fn on_window(&self, server: &str) -> bool {
        server == self.fronted() || self.window.servers.iter().any(|one| one == server)
    }

    /// It is so of a server on the window.
    pub(crate) fn any_on_window(&self, is: impl Fn(&Main) -> bool) -> bool {
        let mut parked = self.machines.parked_screens().filter(|main| !main.aside);
        self.main().is_some_and(&is) || parked.any(is)
    }

    pub(crate) fn blocks<'a>(&'a self, front: &'a Main) -> Vec<Block<'a>> {
        if !self.side_by_side() {
            return vec![Block::Open(self.fronted(), front)];
        }
        let block = |server: &'a String| {
            if server == self.fronted() {
                return Block::Open(server, front);
            }
            match self.machines.parked(server) {
                Some(main) => Block::Open(server, main),
                None => Block::Closed(server),
            }
        };
        self.window.servers.iter().map(block).collect()
    }

    /// Draws something of a server as if that one had the keyboard's place: what is drawn asks
    /// [`App::main`] and [`App::shown_server`].
    pub(crate) fn drawn_in<T>(&self, server: &str, draw: impl FnOnce() -> T) -> T {
        struct Back<'a>(&'a Cell<Option<usize>>, Option<usize>);
        impl Drop for Back<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let at = if server == self.fronted() {
            None
        } else {
            self.machines.parked_at(server)
        };
        let drawing = &self.window.drawing;
        let _back = Back(drawing, drawing.replace(at));
        draw()
    }

    /// Draws something of a pane, whichever server it is of: a row that is drawn later.
    pub(crate) fn drawn_pane<T>(&self, pane: PaneId, draw: impl FnOnce(&Main) -> T) -> Option<T> {
        let (server, main) = self.owner(pane)?;
        self.drawn_in(server, || main.with_pane(pane, draw))
    }

    /// The server a pane is of, where that is on the window, and its screen.
    fn owner(&self, pane: PaneId) -> Option<(&str, &Main)> {
        if let Screen::Main(main) = &self.screen
            && main.has_pane(pane)
        {
            return Some((self.fronted(), main));
        }
        let mut parked = self.machines.every_parked_by_id();
        // One out of sight is reached only through its messages.
        parked.find(|(_, main)| (!main.aside || main.speaks_from_aside()) && main.has_pane(pane))
    }

    /// The screen a pane is of.
    #[must_use]
    pub fn main_with(&self, pane: PaneId) -> Option<&Main> {
        Some(self.owner(pane)?.1)
    }

    pub fn main_with_mut(&mut self, pane: PaneId) -> Option<&mut Main> {
        self.server_with_mut(pane)
    }

    fn server_with_mut(&mut self, pane: PaneId) -> Option<&mut Main> {
        self.each_on_window_mut().find(|main| main.has_pane(pane))
    }

    /// A text that a server has once, for the field in a pane that edits it.
    pub fn field_of(
        &mut self,
        pane: PaneId,
        text: impl FnOnce(&mut Main) -> Option<&mut TextEdit>,
    ) -> &mut TextEdit {
        crate::pane_view::routed();
        let main = match &mut self.screen {
            Screen::Main(main) if main.has_pane(pane) => Some(&mut **main),
            _ => { self.machines.every_parked() }.find(|main| !main.aside && main.has_pane(pane)),
        };
        main.and_then(text).unwrap_or(&mut self.nowhere)
    }

    /// A diff that a server has, for the pane that shows it.
    pub(crate) fn diff_of(
        &mut self,
        pane: PaneId,
        diff: impl FnOnce(&mut Main) -> Option<&mut DiffState>,
    ) -> &mut DiffState {
        let main = match &mut self.screen {
            Screen::Main(main) if main.has_pane(pane) => Some(&mut **main),
            _ => { self.machines.every_parked() }.find(|main| !main.aside && main.has_pane(pane)),
        };
        main.and_then(diff).unwrap_or(&mut self.no_diff)
    }

    /// The pane is one of the server with the keyboard.
    pub(crate) fn is_fronted(&self, pane: PaneId) -> bool {
        matches!(&self.screen, Screen::Main(main) if main.has_pane(pane))
    }

    /// Does something with every server on the window, each in the place of the one with the
    /// keyboard, and that one last. True when any says so.
    pub(crate) fn each_on_window(&mut self, mut act: impl FnMut(&mut App) -> bool) -> bool {
        let mut any = false;
        if matches!(self.screen, Screen::Main(_)) {
            let beside: Vec<String> = { self.machines.every_parked_by_id() }
                .filter(|(_, main)| !main.aside)
                .map(|(id, _)| id.to_owned())
                .collect();
            for id in beside {
                if let Some(lent) = self.lend_to(id) {
                    any |= act(self);
                    self.give_back(lent);
                }
            }
        }
        any | act(self)
    }

    /// The parked server `id` changes places with [`App::main`]. False when there is none.
    fn swap_to(&mut self, id: &str) -> bool {
        let Screen::Main(main) = &mut self.screen else {
            return false;
        };
        self.machines.swap(id, main)
    }

    /// The screens on the window, the one with the keyboard first.
    pub(super) fn each_on_window_mut(&mut self) -> impl Iterator<Item = &mut Main> {
        let shown = match &mut self.screen {
            Screen::Main(main) => Some(&mut **main),
            Screen::Pairing(_) => None,
        };
        let parked = self.machines.every_parked().filter(|main| !main.aside);
        shown.into_iter().chain(parked)
    }

    /// Lends the server of a pane the place of the one with the keyboard. [`App::give_back`] ends
    /// it.
    pub(super) fn lend(&mut self, pane: PaneId) -> Option<Lent> {
        let to = self.owner(pane)?.0.to_owned();
        self.lend_to(to)
    }

    pub(super) fn lend_to(&mut self, to: String) -> Option<Lent> {
        let home = self.machines.current.clone()?;
        self.swap_to(&to).then(|| Lent {
            to,
            before: self.window.lender.replace(home.clone()),
            home,
        })
    }

    pub(super) fn give_back(&mut self, lent: Lent) {
        // Not when what was done has given a server the keyboard by itself.
        if self.machines.current.as_ref() == Some(&lent.to)
            && self.window.lender.as_ref() == Some(&lent.home)
        {
            self.swap_to(&lent.home);
        }
        self.window.lender = lent.before;
    }

    /// Something is done in a pane, or on a page, of another server: all is as it was before. For
    /// what is about the window from here on.
    pub(crate) fn stop_lending(&mut self) {
        if let Some(lender) = self.window.lender.take()
            && self.machines.current.as_deref() != Some(&lender)
        {
            self.swap_to(&lender);
        }
    }

    /// Gives a server on the window the keyboard. The one that had it stays beside it.
    pub(crate) fn front_server(&mut self, id: &str, tx: Option<&mut Tx>) -> bool {
        self.stop_lending();
        if self.machines.current.as_deref() == Some(id) {
            return true;
        }
        if self.machines.parked(id).is_none_or(|main| main.aside) {
            return false;
        }
        self.carry_view(id);
        let was = self.machines.current.clone();
        if !self.swap_to(id) {
            return false;
        }
        if let Some(old) = was.and_then(|was| self.machines.parked_main(&was)) {
            old.leave_front();
        }
        if let Some(main) = self.main_mut() {
            main.beside.behind = false;
        }
        self.machines.turn += 1;
        self.machines.open = false;
        self.seen_as_it_was();
        self.tell_menu_bar();
        self.sync_forwards();
        self.remember_front(tx);
        true
    }

    /// The server with the keyboard is the one of the next start.
    fn remember_front(&mut self, tx: Option<&mut Tx>) {
        let Some(id) = self.machines.current.clone() else {
            return;
        };
        self.keep(
            tx,
            move |store| store.choose(&id),
            |app, _, _| app.read_machines(),
        );
    }

    /// Whether a thread's row offers "Open to the side": a conversation is shown to put it beside,
    /// and it is another one.
    pub(crate) fn opens_to_the_side(&self, server: &str, thread: &str) -> bool {
        let Some(main) = self.main() else {
            return false;
        };
        let here = server == self.shown_server();
        let offers = main.with_pane(main.keyboard_pane(), |main| {
            if here {
                main.has_side_for(thread)
            } else {
                several() && main.thread_id().is_some()
            }
        });
        offers == Some(true)
    }

    /// Opens a thread of any server in a pane beside the one with the keyboard. A thread of another
    /// server brings that server's panes to the window.
    pub(crate) fn open_to_the_side(&mut self, server: &str, thread: &str, tx: &mut Tx) {
        if server == self.shown_server() {
            if let Some(main) = self.main_mut() {
                main.close_page();
                main.open_beside(thread, Direction::Right);
                crate::composer::focus(main, tx);
            }
            return;
        }
        if !several() {
            return;
        }
        let Some(home) = self.machines.current.clone() else {
            return;
        };
        self.stand_beside(&home, Direction::Right, server, thread, tx);
    }

    /// Opens a thread of another server than `home`, which is on the window, and brings that
    /// server's panes to this side of `home`'s. Where they are on the window already they stay in
    /// their place.
    pub(super) fn stand_beside(
        &mut self,
        home: &str,
        side: Direction,
        server: &str,
        thread: &str,
        tx: &mut Tx,
    ) {
        let was_there = self.on_window(server);
        if self.machines.parked(server).is_none() {
            return;
        }
        self.take_up(server);
        let Some(there) = self.machines.parked_main(server) else {
            return;
        };
        there.beside.behind = true;
        there.close_page();
        there.open_row(thread);
        // One pane comes along, not all that was open there the last time.
        if !was_there {
            there.fill(true);
        }
        let servers = &mut self.window.servers;
        if servers.is_empty() {
            servers.push(home.to_owned());
        }
        if !servers.iter().any(|one| one == server) {
            let at = servers.iter().position(|one| *one == home);
            let after = usize::from(side != Direction::Left);
            servers.insert(at.map_or(servers.len(), |at| at + after), server.to_owned());
        }
        if let Some(main) = self.main_mut() {
            main.close_page();
        }
        self.settle_window();
        self.front_server(server, Some(&mut *tx));
        self.machines.revealed = None;
        if let Some(main) = self.main() {
            tx.settle();
            tx.scroll_to_bottom_instant(main.scroll_key());
            crate::composer::focus(main, tx);
        }
    }

    /// Takes a server off the window. It stays connected, and its tabs are kept for the next time.
    pub(crate) fn take_off(&mut self, id: &str, tx: &mut Tx) {
        let Some(at) = self.window.servers.iter().position(|one| one == id) else {
            return;
        };
        if self.window.servers.len() < 2 {
            return;
        }
        if self.fronted() == id {
            // The nearest that can be shown.
            let servers = &self.window.servers;
            let nearest = { servers[..at].iter().rev() }.chain(&servers[at + 1..]);
            let open = |one: &&String| self.machines.parked(one).is_some_and(|main| !main.aside);
            let Some(next) = { nearest }.find(open).cloned() else {
                return;
            };
            self.front_server(&next, Some(&mut *tx));
        }
        self.window.servers.retain(|one| one != id);
        self.put_aside(id);
        self.settle_window();
        self.sync_forwards();
        if let Some(main) = self.main() {
            crate::tabs_view::focus(main, tx);
        }
    }

    /// The side of server `other` that this one stands on, where both are on the window.
    pub(super) fn side_on_window(&self, this: &str, other: &str) -> Option<Direction> {
        let at = |id: &str| self.window.servers.iter().position(|one| one == id);
        let (this, other) = (at(this)?, at(other)?);
        Some(if this < other {
            Direction::Left
        } else {
            Direction::Right
        })
    }

    /// Does what the servers on the window asked of it. True when one did.
    pub(crate) fn window_asks(&mut self, tx: &mut Tx) -> bool {
        // Not while something is done in a pane: this moves the servers.
        if self.window.lender.is_some() {
            return false;
        }
        let shown = self.main_mut().and_then(|main| main.beside.ask.take());
        let shown = shown.and_then(|ask| Some((self.machines.current.clone()?, ask)));
        let parked = { self.machines.parked_mut() }
            .filter_map(|(id, main)| Some((id.to_owned(), main.beside.ask.take()?)));
        let asks: Vec<(String, Ask)> = parked.chain(shown).collect();
        let asked = !asks.is_empty();
        for (id, ask) in asks {
            match ask {
                Ask::Off => self.take_off(&id, tx),
                Ask::Go { back } => self.go_beside(&id, back, tx),
                Ask::Travel { back } => self.travel(back, tx),
            }
        }
        asked
    }

    /// A press somewhere: the pane it is in gets the keyboard, and its server, before the press
    /// does anything.
    pub(crate) fn pressed_in(&mut self, pane: PaneId, tx: &mut Tx) {
        if self
            .main_with(pane)
            .is_some_and(|main| main.is_hovered(pane))
        {
            self.keyboard_in(pane, tx);
            // Who presses in a thread has seen it: the next key is meant for it.
            if let Some(main) = self.main_mut() {
                main.found_keyboard();
            }
            crate::pane_view::pressed_beside(self, tx);
        }
    }

    /// The pane with the caret, of whichever server on the window.
    pub(crate) fn caret_pane(&self, tx: &Tx) -> Option<PaneId> {
        let parked = self.machines.parked_screens().filter(|main| !main.aside);
        { self.main().into_iter().chain(parked) }
            .find_map(|main| crate::pane_view::with_caret(main, tx))
    }

    /// The keyboard is in this pane now.
    pub fn keyboard_in(&mut self, pane: PaneId, tx: &mut Tx) {
        let Some((server, _)) = self.owner(pane) else {
            return;
        };
        if !self.is_fronted(pane) || self.window.lender.is_some() {
            let server = server.to_owned();
            self.front_server(&server, Some(tx));
        }
        if let Some(main) = self.main_mut().filter(|main| !main.has_keyboard(pane)) {
            main.focus_pane(pane);
        }
    }

    /// Wakes the window when one of its servers asked something of it.
    pub(super) fn wake_for_asks(&self) {
        let shown = self.main().is_some_and(|main| main.beside.ask.is_some());
        let mut parked = self.machines.parked_screens();
        if (shown || parked.any(|main| main.beside.ask.is_some()))
            && let Some(wake) = &self.waker
        {
            wake();
        }
    }

    /// Asks once more for the token of a server that could not be opened, which stays beside the
    /// others.
    pub(crate) fn open_beside_again(&mut self, server: &str) {
        self.connect_next(vec![server.to_owned()]);
    }

    /// From a server to the one left or right of it, there to the pane that is next to it.
    fn go_beside(&mut self, from: &str, back: bool, tx: &mut Tx) {
        let servers = &self.window.servers;
        let Some(at) = servers.iter().position(|one| one == from) else {
            return;
        };
        let to = if back {
            at.checked_sub(1)
        } else {
            Some(at + 1)
        };
        let Some(to) = to.and_then(|to| servers.get(to)).cloned() else {
            return;
        };
        if !self.front_server(&to, Some(&mut *tx)) {
            return;
        }
        if let Some(main) = self.main_mut() {
            let edge = main.edge_pane(!back);
            if let Some(edge) = edge {
                main.focus_pane(edge);
            }
            crate::tabs_view::focus(main, tx);
        }
    }

    /// The servers that were side by side the last time, before any is connected.
    pub(super) fn read_window(&mut self) {
        let mut servers = self.store.window_servers();
        self.window.kept.clone_from(&servers);
        let known = &self.machines.known;
        servers.retain(|id| known.iter().any(|one| one.environment_id == *id));
        if several() && servers.len() > 1 {
            self.window.servers = servers;
        }
    }

    /// The server was removed.
    pub(super) fn window_forgets(&mut self, id: &str) -> Option<String> {
        self.window.trail.forget(id);
        let at = self.window.servers.iter().position(|one| one == id)?;
        self.window.servers.remove(at);
        let mut open = self.window.servers.iter();
        open.find(|one| self.machines.parked(one).is_some())
            .cloned()
    }

    /// It was put aside: the one that is shown next takes its place.
    pub(super) fn window_left(&mut self, id: &str) {
        self.window.left = Some(id.to_owned());
    }

    /// Makes the servers on the window fit the one that is shown, and tells each.
    pub(super) fn settle_window(&mut self) {
        let Some(current) = self.machines.current.clone() else {
            return;
        };
        let left = self.window.left.take();
        let servers = &mut self.window.servers;
        if !servers.is_empty() && !servers.contains(&current) {
            match left.and_then(|left| servers.iter().position(|one| *one == left)) {
                Some(at) => servers[at] = current.clone(),
                None => servers.clear(),
            }
        }
        if servers.len() < 2 {
            servers.clear();
        }
        let servers = servers.clone();
        let parked: Vec<(String, bool)> = { self.machines.every_parked_by_id() }
            .map(|(id, main)| (id.to_owned(), main.aside))
            .collect();
        let shares = servers.len() > 1;
        for (id, aside) in parked {
            let on = servers.contains(&id);
            if on && aside {
                self.take_up(&id);
            } else if !on && !aside {
                self.put_aside(&id);
            }
            if let Some(main) = self.machines.parked_main(&id) {
                main.beside.behind = on;
                main.beside.shares = on && shares;
            }
        }
        if let Some(main) = self.main_mut() {
            main.beside.behind = false;
            main.beside.shares = shares;
        }
        self.keep_servers();
        self.say_what_was_left();
    }

    /// What a server that was put aside had to say, on the one that is shown.
    fn say_what_was_left(&mut self) {
        if let Screen::Main(main) = &mut self.screen
            && let Some(said) = self.machines.unsaid.take()
        {
            main.notify(Notice::error(said));
        }
    }

    pub(crate) fn laid_out_width(&self) -> Option<f32> {
        self.window.width
    }

    /// The window was laid out this wide.
    pub(crate) fn window_laid_out(&mut self, width: f32) {
        self.window.width = Some(width);
        self.each_on_window(|app| {
            if let Some(main) = app.main_mut() {
                main.follow_width(width);
            }
            false
        });
    }

    fn keep_servers(&mut self) {
        if !several() || self.window.kept == self.window.servers {
            return;
        }
        let servers = self.window.servers.clone();
        self.window.kept.clone_from(&servers);
        self.keep(
            None,
            move |store| store.keep_window_servers(&servers),
            |app, kept, _| {
                if let Err(error) = kept {
                    app.say(format!("The servers side by side were not kept: {error}"));
                }
            },
        );
    }

    /// For a scene, whose servers are scripted: puts them side by side.
    pub(crate) fn lay_out_scripted(&mut self, servers: &[&str]) {
        self.window.servers = servers.iter().map(|&one| one.to_owned()).collect();
        self.window.kept.clone_from(&self.window.servers);
        self.settle_window();
    }

    fn put_aside(&mut self, id: &str) {
        if let Some(main) = self.machines.parked_main(id)
            && !main.aside
        {
            let ended = main.end_all_recordings();
            let said = main.put_aside();
            self.recorded.extend(ended);
            self.machines.keep_unsaid(said);
        }
    }

    /// Makes a server that was put aside ready to be on the window.
    pub(super) fn take_up(&mut self, id: &str) {
        let (focused, now, width) = (!self.away, self.time(), self.window.width);
        if let Some(main) = self.machines.parked_main(id)
            && main.aside
        {
            if let Some(width) = width {
                main.drawn_in(width);
            }
            main.take_up(focused, now);
        }
    }
}

impl Main {
    /// It is no longer on the window. What there is to say of that is for where it is seen.
    #[must_use]
    pub(super) fn put_aside(&mut self) -> Option<String> {
        // A server put aside is not polled: its microphone would stay open, unseen.
        self.dictation_parks();
        // A page nobody sees holds no agent up. After the microphone, so that the words asked for
        // are not cancelled with their mark.
        let mut said = None;
        self.every_pane(|main| said = said.take().or(main.leave_watched_page()));
        self.close_live_pages();
        self.stop_own_pages();
        self.stop_reading();
        // A setting that was typed is for this server, not for the next one.
        self.commit_typed();
        // It hears of no key while it is aside.
        self.command_held = false;
        // A question about a profile's data is of this server: not asked over the next one.
        self.leave_profile_question();
        self.leave_draft_row();
        self.keep_unsent();
        self.keep_pull_talk();
        self.drop_link_forms();
        self.write_all_files();
        self.drop_opens();
        self.close_row_menu();
        // What waits to be confirmed named this server; it is asked again, not kept.
        self.drop_upkeep_questions();
        self.forget_credit_question();
        self.leave_file_pages();
        // What is typed into a card of this server is not kept while another is shown.
        // The forms are made anew when it is shown again.
        self.each_pane(|main| {
            main.secrets.clear();
            main.leave_usage_sources();
            main.leave_generators();
            main.close_agent_sign_in();
            main.handoff_cards.clear();
            main.link_cards.clear();
        });
        self.forget_runs();
        self.aside = true;
        self.beside = Beside::default();
        self.drop_tracker_form();
        self.drop_cloud_editor();
        said
    }

    /// It is on the window again.
    pub(super) fn take_up(&mut self, focused: bool, now: talia_native_client::time::Millis) {
        self.aside = false;
        // What it opens by itself leaves no place behind.
        let moving = std::mem::replace(&mut self.pages.moving, true);
        // The cards' forms were dropped when it was put aside.
        self.each_pane(Main::refold);
        // The window may have been left or come back to while it was put aside.
        self.window_is(focused, now);
        // Another running app may have changed what holds on this device.
        self.take_up_choices();
        // One that waits to try again does so now.
        self.act(Action::RetryNow);
        self.dictation_returns();
        self.follow_drawn_pages();
        // One never shown has yet to open what was open the last time.
        if self.view.shell.loaded {
            self.resume_tabs();
        }
        self.gone_while_away();
        if self.thread_id().is_none()
            && let Some(first) = self.thread_to_open()
        {
            self.open_thread(&first);
        }
        self.pages.moving = moving;
    }

    /// Another server on the window has the keyboard: what is only up while one is here is closed.
    fn leave_front(&mut self) {
        self.leave_draft_row();
        self.beside.behind = true;
        self.commit_typed();
        // What waits to be confirmed is asked over the window, and this one has it no longer.
        self.drop_upkeep_questions();
        self.close_page();
        self.close_issue_menu();
        self.close_pull_menu();
        // A merge that was pressed once is not sent by the first press on the way back.
        self.disarm_pulls();
        self.close_palette();
        // It is drawn for the server with the keyboard alone.
        self.close_floating_card();
        self.close_row_menu();
        self.close_tab_menu();
        self.put_away_what_hangs();
        self.dictation_parks();
        self.stop_reading();
        // An app that fills the window is drawn for the server with the keyboard alone.
        self.leave_full();
        self.give_up_drag();
        self.lose_the_keyboard();
    }

    /// The menus and the cards under the pointer, which only the server with the keyboard has
    /// over the window: they would be there again, at their old place, when it gets it back.
    fn put_away_what_hangs(&mut self) {
        self.close_link_menu();
        self.close_link_card();
        self.close_draft_row_menu();
        self.close_card_menu();
        self.close_lineage_actions();
        self.close_linked_menu();
        self.close_table_menu();
        self.close_terminal_menu();
        self.close_entry_menu();
        self.close_git_menus();
        self.pasted.attach_menu = None;
        self.drop_thread_card();
        self.drop_issue_card();
        self.drop_pull_size();
    }

    /// One conversation is on the window and nothing beside it.
    pub(crate) fn is_alone(&self) -> bool {
        self.panes().len() == 1 && !self.beside.shares
    }

    /// Asks for what only the window can do.
    pub(crate) fn ask_window(&mut self, ask: Ask) {
        self.beside.ask = Some(ask);
    }
}
