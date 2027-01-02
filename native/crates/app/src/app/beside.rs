//! What several servers do on one window: whose place is lent, and who has the keyboard. Which of
//! them are on it, and with which panes, follows from the one row of tabs (`one_row.rs`).
//!
//! Each server keeps its [`Main`]: its connection, what is written there, its panes. One of them has
//! the keyboard and is [`App::main`]; the others are among the parked ones, those with a tab on the
//! screen without `aside`. What is done in a pane is done on the server of that pane, whichever has
//! the keyboard:
//!
//! - A handler of a pane goes through [`App::enter_pane`], which lends the pane's server the place
//!   of [`App::main`] until it is done.
//! - A press or the keyboard going into a pane gives its server the keyboard
//!   ([`App::front_server`]).
//! - A field's text is found by its pane ([`App::text_in`], [`App::field_of`]), and a field that is
//!   not looked up so takes nothing while another server has the keyboard (`pane_view`).

use std::cell::Cell;

use rune::{TextEdit, Tx};
use rune_kit::diff::DiffState;
use talia_native_client::client::Action;
use talia_native_client::tabs::Direction;
use talia_native_parts::searched::Search;

use super::going;
use super::machines;
use super::notices::Notice;
use super::one_row::Row;
use super::pane::Lent;
use super::tabs::PaneColumn;
use super::unwritten::Change;
use super::{App, Main, PaneId, Screen};

/// What several servers on the window have together.
#[derive(Default)]
pub struct Window {
    /// What is open on it.
    pub(super) row: Row,
    /// The parked server that is drawn now ([`App::drawn_in`]).
    drawing: Cell<Option<usize>>,
    /// The server with the keyboard, while something is done in a pane of another one.
    pub(super) lender: Option<String>,
    /// How wide it was last laid out.
    pub(super) width: Option<f32>,
    /// The threads that were left, on every server.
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
    /// A person asked for what is done now, from a server that has the keyboard: it goes where that
    /// leads ([`App::there`]).
    pub(super) asked: bool,
    /// The keyboard goes to what is in front once it is settled which server's that is.
    pub(crate) passes: Cell<bool>,
    /// It came to the window just now.
    pub(super) arrived: Cell<bool>,
    /// For a scene: its panes come right of those that are there ([`App::lay_out_scripted`]).
    pub(super) joins_beside: bool,
    /// What it asks of the window, which only the app can do.
    ask: Vec<Ask>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// These tabs show something beside a thread of another server, which alone can close them.
    Close(Vec<String>),
}

/// Who draws a pane of the window.
#[derive(Clone)]
pub(crate) enum Shown<'a> {
    Open(&'a str, &'a Main, PaneId),
    /// Its server could not be opened, or is not yet: that server, the pane and its tab.
    Closed(String, String, String),
}

/// The server with this pane, whether it has the keyboard or is beside the one that has it.
fn holding<'a>(
    screen: &'a mut Screen,
    machines: &'a mut machines::State,
    pane: PaneId,
) -> Option<&'a mut Main> {
    match screen {
        Screen::Main(main) if main.has_pane(pane) => Some(&mut **main),
        _ => { machines.every_parked() }.find(|main| !main.aside && main.has_pane(pane)),
    }
}

impl App {
    /// The server with the keyboard, also while another one is drawn.
    pub(crate) fn fronted(&self) -> &str {
        self.machines.current.as_deref().unwrap_or_default()
    }

    /// Something of another server than the one with the keyboard is on the window.
    pub(crate) fn side_by_side(&self) -> bool {
        self.main().is_some() && self.machines.parked_screens().any(|main| !main.aside)
    }

    pub(crate) fn on_window(&self, server: &str) -> bool {
        server == self.fronted() || { self.machines.parked(server) }.is_some_and(|main| !main.aside)
    }

    /// It is so of a server on the window.
    pub(crate) fn any_on_window(&self, is: impl Fn(&Main) -> bool) -> bool {
        let mut parked = self.machines.parked_screens().filter(|main| !main.aside);
        self.main().is_some_and(&is) || parked.any(is)
    }

    /// For the pages that follow the system's colours.
    pub(crate) fn note_system_dark(&self, dark: bool) {
        self.any_on_window(|main| {
            main.browser.here.dark.set(dark);
            false
        });
    }

    /// The servers on the window with their screens, `front` with the keyboard first.
    pub(crate) fn on_screen<'a>(
        &'a self,
        front: &'a Main,
    ) -> impl Iterator<Item = (&'a str, &'a Main)> {
        let parked = self.machines.every_parked_by_id();
        std::iter::once((self.fronted(), front)).chain(parked.filter(|(_, main)| !main.aside))
    }

    /// The columns of the window, each pane with the server that draws it.
    pub(crate) fn window_columns<'a>(&'a self, front: &'a Main) -> Vec<PaneColumn<Shown<'a>>> {
        let columns = front.columns(|pane| {
            let tab = pane.shown()?;
            let server = front.server_of(tab).unwrap_or(self.fronted());
            let mut on_screen = self.on_screen(front).filter(|(id, _)| *id == server);
            let drawn = on_screen
                .find_map(|(id, main)| Some(Shown::Open(id, main, main.pane_at(&pane.id)?)));
            let closed = || Shown::Closed(server.to_owned(), pane.id.clone(), tab.id.clone());
            Some(drawn.unwrap_or_else(closed))
        });
        if !columns.is_empty() {
            return columns;
        }
        let own = { front.pane_columns().into_iter() }.map(|column| PaneColumn {
            key: column.key,
            id: column.id,
            width: column.width,
            panes: { column.panes.into_iter() }
                .map(|(pane, height)| (Shown::Open(self.fronted(), front, pane), height))
                .collect(),
        });
        own.collect()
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
        let main = holding(&mut self.screen, &mut self.machines, pane);
        main.and_then(text).unwrap_or(&mut self.nowhere)
    }

    /// A diff that a server has, for the pane that shows it.
    pub(crate) fn diff_of(
        &mut self,
        pane: PaneId,
        diff: impl FnOnce(&mut Main) -> Option<&mut DiffState>,
    ) -> &mut DiffState {
        let main = holding(&mut self.screen, &mut self.machines, pane);
        main.and_then(diff).unwrap_or(&mut self.no_diff)
    }

    /// What is typed in the list of a diff's bases, for the pane that shows it.
    pub(crate) fn bases_of(&mut self, pane: PaneId, thread: &str) -> &mut Search {
        crate::pane_view::routed();
        let main = holding(&mut self.screen, &mut self.machines, pane);
        main.and_then(|main| main.changes.bases_of(thread))
            .unwrap_or(&mut self.no_list)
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
        let old = was.and_then(|was| self.machines.parked_main(&was));
        let gone = old.is_some_and(|old| {
            old.leave_front();
            if old.settings_page().is_some() && !old.writing_in_settings() {
                // They would lie over the window again when this one is gone back to.
                old.close_settings();
            }
            old.hand_over_gone()
        });
        if let Some(main) = self.main_mut() {
            main.beside.behind = false;
            main.take_focus();
            if gone {
                main.stay_with_gone();
            }
        }
        self.machines.turn += 1;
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
        self.keep_change(
            Change::Choose(id.clone()),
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
                main.thread_id().is_some()
            }
        });
        offers == Some(true)
    }

    /// Opens a thread of any server in a pane beside the one with the keyboard.
    pub(crate) fn open_to_the_side(&mut self, server: &str, thread: &str, tx: &mut Tx) {
        // Behind a page no conversation is drawn: each of them comes anew then.
        let drawn = self.on_window(server) && { self.main() }
            .is_some_and(|main| main.settings_page().is_none() && main.page().is_none());
        self.leave_settings_for();
        let went = self.there(server, |main| {
            main.close_page();
            main.open_beside(thread, Direction::Right);
        });
        if went.is_none() {
            return;
        }
        self.machines.revealed = None;
        if let Some(main) = self.main_mut() {
            // What is read in the other panes stays where it is, also in those of another server.
            tx.settle_keep_scroll();
            if drawn {
                main.show_place(tx);
            } else {
                main.show_places(tx);
            }
            crate::composer::focus(main, tx);
        }
    }

    /// The middle button on a row of the list: beside the open thread, or as a click where there is
    /// none to stand beside.
    pub(crate) fn open_row_aside(&mut self, server: &str, thread: &str, tx: &mut Tx) {
        if self.opens_to_the_side(server, thread) {
            self.open_to_the_side(server, thread, tx);
        } else {
            self.open_there(server, tx, |main| main.open_row(thread));
            crate::composer::focus_shown(self, tx);
        }
    }

    /// Does something on a server that is connected and shows what came of it, or else what the
    /// server had open last.
    pub(crate) fn show_there(
        &mut self,
        server: &str,
        tx: Option<&mut Tx>,
        act: impl FnOnce(&mut Main),
    ) {
        self.stop_lending();
        self.machines.return_to = None;
        self.machines.removing = None;
        self.machines.said = None;
        self.machines.turn += 1;
        let was_there = self.main().is_some() && self.on_window(server);
        // Before the pairing screen, or a scene that is no server's, another one can only be shown.
        if (self.main().is_none() || self.machines.current.is_none())
            && !self.show_parked(server, None)
        {
            return;
        }
        self.there(server, |main| {
            act(main);
            if !main.has_focus() || main.layout().is_none() {
                main.show_own_tab();
            }
        });
        // What the server merely had open leaves the filter as it is.
        self.seen_as_it_was();
        let Some((tx, main)) = tx.zip(self.main_mut()) else {
            return;
        };
        if !was_there {
            tx.settle();
            main.show_places(tx);
        }
        crate::composer::focus(main, tx);
    }

    /// Does what the servers on the window asked of it. True when one did.
    pub(crate) fn window_asks(&mut self) -> bool {
        // Not while something is done in a pane: this moves the servers.
        if self.window.lender.is_some() {
            return false;
        }
        let shown = self
            .main_mut()
            .map(|main| std::mem::take(&mut main.beside.ask));
        let shown = shown.zip(self.machines.current.clone());
        let parked = { self.machines.parked_mut() }
            .map(|(id, main)| (std::mem::take(&mut main.beside.ask), id.to_owned()));
        let asks: Vec<(Ask, String)> = { parked.chain(shown) }
            .flat_map(|(asks, id)| asks.into_iter().map(move |ask| (ask, id.clone())))
            .collect();
        let asked = !asks.is_empty();
        for (ask, id) in asks {
            let Ask::Close(tabs) = ask;
            self.close_elsewhere(&id, tabs);
        }
        asked
    }

    /// Closes tabs that server `asker` could not: each on the server of what it shows. Nobody goes
    /// there for it: the question of a terminal's end is asked over the window.
    fn close_elsewhere(&mut self, asker: &str, tabs: Vec<String>) {
        let mut by_server: Vec<(String, Vec<String>)> = Vec::new();
        for tab in tabs {
            let Some(server) = self
                .server_screen(asker)
                .and_then(|main| main.owner_of(&tab))
            else {
                continue;
            };
            match by_server.iter_mut().find(|(of, _)| *of == server) {
                Some((_, all)) => all.push(tab),
                None => by_server.push((server, vec![tab])),
            }
        }
        for (server, tabs) in by_server {
            if let Some(main) = self.server_mut(&server) {
                main.close_tabs(&tabs);
            } else if let Some(main) = self.main_mut() {
                // Its server is not there to be asked.
                main.drop_tabs(&tabs);
            }
        }
        self.settle_tabs();
    }

    /// A press somewhere: the pane it is in gets the keyboard, and its server, before the press
    /// does anything.
    pub(crate) fn pressed_in(&mut self, pane: PaneId, tx: &mut Tx) {
        if self
            .main_with(pane)
            .is_some_and(|main| main.is_hovered(pane))
        {
            match self.main().map(Main::window_row) {
                Some(row) => row.press(|| self.keyboard_in(pane, tx)),
                None => self.keyboard_in(pane, tx),
            }
            tx.wake_at_unix_key(super::one_row::PRESSED, self.time() + 40);
            // Who presses in a thread has seen it: the next key is meant for it.
            if let Some(main) = self.main_mut() {
                main.found_keyboard(tx.clock(), tx.double_click_interval());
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
        // The tab with the keyboard may be of a server that is not there.
        let away = |main: &&mut Main| !main.has_keyboard(pane) || !main.has_focus();
        if let Some(main) = self.main_mut().filter(away) {
            main.focus_pane(pane);
            main.in_pane(pane, |main| main.side_caret_came(tx));
        }
    }

    /// Wakes the window when one of its servers asked something of it.
    pub(super) fn wake_for_asks(&self) {
        let shown = self.main().is_some_and(|main| !main.beside.ask.is_empty());
        let mut parked = self.machines.parked_screens();
        if (shown || parked.any(|main| !main.beside.ask.is_empty()))
            && let Some(wake) = &self.waker
        {
            wake();
        }
    }

    /// A server was removed, and its tabs with it. Gives the one whose tabs are left in front, where
    /// that is connected.
    pub(super) fn window_forgets(&mut self, id: &str) -> Option<String> {
        let store = self.store.clone();
        if let Some(main) = self.main() {
            self.window.row = main.window_row();
        }
        self.window.row.forget(&store, id);
        let mut left = self.window.row.on_screen().into_iter();
        left.find(|one| self.machines.parked(one).is_some())
    }

    /// What a server that was put aside had to say, on the one that is shown.
    pub(super) fn say_what_was_left(&mut self) {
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

    /// Takes a server off the window. It stays connected. True when it was there.
    pub(super) fn put_aside(&mut self, id: &str) -> bool {
        if let Some(main) = self.machines.parked_main(id)
            && !main.aside
        {
            let ended = main.leave_all_recordings();
            let said = main.put_aside();
            self.recorded.extend(ended);
            self.machines.keep_unsaid(said);
            return true;
        }
        false
    }

    /// Makes a server that was put aside ready to be on the window, without the keyboard. True when
    /// it was not there.
    pub(super) fn take_up(&mut self, id: &str) -> bool {
        let (focused, now, width) = (!self.away, self.time(), self.window.width);
        if let Some(main) = self.machines.parked_main(id)
            && main.aside
        {
            if let Some(width) = width {
                main.drawn_in(width);
            }
            main.beside.behind = true;
            main.take_up(focused, now);
            main.beside.arrived.set(true);
            return true;
        }
        false
    }
}

impl Main {
    /// It is no longer on the window. What there is to say of that is for where it is seen.
    #[must_use]
    pub(super) fn put_aside(&mut self) -> Option<String> {
        // A server put aside is not polled: its microphone would stay open, unseen.
        self.dictation_parks();
        self.close_background_work();
        self.close_native_work();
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
        self.beside = Beside {
            ask: std::mem::take(&mut self.beside.ask),
            ..Beside::default()
        };
        // It is not polled from here on.
        self.tick_viewer();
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
        self.act(Action::Reach);
        self.dictation_returns();
        self.follow_drawn_pages();
        // One never shown has yet to open what was open the last time.
        if self.view.shell.loaded {
            self.resume_tabs();
        }
        self.gone_while_away();
        if !self.beside.behind
            && self.thread_id().is_none()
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
        self.tick_viewer();
        self.commit_typed();
        // What waits to be confirmed is asked over the window, and this one has it no longer.
        self.drop_upkeep_questions();
        self.close_page();
        // The server that comes says who has the keyboard.
        self.usage.stood = false;
        self.close_issue_menu();
        self.close_pull_menu();
        // A merge that was pressed once is not sent by the first press on the way back.
        self.disarm_pulls();
        self.close_palette();
        // It is drawn for the server with the keyboard alone.
        self.close_floating_card();
        self.close_background_work();
        self.close_native_work();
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
        !self.splits()
    }

    /// Asks for what only the window can do.
    pub(crate) fn ask_window(&mut self, ask: Ask) {
        self.beside.ask.push(ask);
    }
}
