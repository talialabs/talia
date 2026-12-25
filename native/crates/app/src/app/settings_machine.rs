//! A settings page about one machine, whichever has the keyboard. This server's page shows it and
//! that server's holds it: its state and its calls are that server's, and what is pressed or typed
//! is lent to it as to the server of a pane. The machine need not be on the window, and nothing of
//! the window moves.

use rune::{TextEdit, Tx, WakeKey};
use talia_native_client::dictation::Chosen;
use talia_native_client::time::Millis;

use super::everywhere::SHARED;
use super::pane::Lent;
use super::settings::Page;
use super::settings_scope::has_picker;
use super::{App, Main, Screen};

const WAKE: WakeKey = WakeKey::new(260);

/// The pages that are about one machine and have the picker of it in their head.
pub(crate) const ONE_MACHINE: &[Page] = &[
    Page::Providers,
    Page::Secrets,
    Page::Tools,
    Page::Worktrees,
    Page::Maintenance,
    Page::Diagnostics,
];

impl App {
    /// Opens `page` about a machine that is connected. Nothing where there is none of that id.
    pub fn open_settings_of(&mut self, machine: &str, page: Page) {
        let here = self.is_front_machine(machine);
        if !here && self.machines.parked(machine).is_none() {
            return;
        }
        if let Some(main) = self.main_mut() {
            let about = (!here).then(|| machine.to_owned());
            // A page without the picker, such as that of a project, picks nothing for the others.
            if has_picker(page) {
                main.everywhere.alone = true;
                main.everywhere.remembered.server.clone_from(&about);
            }
            main.open_settings_about(page, about);
        }
        self.tend_page_machine();
    }

    /// Follows what a press on a page about another machine did at that machine's server: it led
    /// to another page, or to one of its threads. For every `poll`, before the rest.
    pub(super) fn follow_page_machine(&mut self, tx: &mut Tx) -> bool {
        let Some((machine, page)) = self.page_machine.clone() else {
            return false;
        };
        let still = self.main().is_some_and(|main| {
            main.settings_about() == Some(machine.as_str()) && main.settings_page() == Some(page)
        });
        let server = self.machines.parked_main(&machine);
        let Some(server) = server.filter(|_| still) else {
            return false;
        };
        if std::mem::take(&mut server.settings.to_thread) {
            self.page_machine = None;
            if let Some(main) = self.main_mut() {
                main.close_settings();
            }
            self.switch_machine(&machine, tx);
            return true;
        }
        let Some(next) = server.settings_page().filter(|next| *next != page) else {
            return false;
        };
        // The page of this device, where Labs leads back to, is of no machine.
        let about = (next != Page::General).then(|| machine.clone());
        self.page_machine = Some((machine, next));
        if let Some(main) = self.main_mut() {
            main.open_settings_about(next, about);
        }
        true
    }

    /// Keeps the server that a page is about showing it, and closes it there when the page goes.
    /// For every `poll`.
    pub(super) fn tend_page_machine(&mut self) -> bool {
        let mut changed = self.aim_settings(false);
        let Screen::Main(main) = &self.screen else {
            return changed;
        };
        let alone = main.everywhere.alone;
        let wanted = main.settings_about().map(str::to_owned);
        let wanted = wanted.zip(main.settings_page());
        // A server that showed it and shows it no longer: the page is about another, or gone, or
        // that server has the keyboard now and shows its own.
        if let Some((before, _)) = &self.page_machine
            && wanted.as_ref().is_none_or(|(machine, _)| machine != before)
        {
            if let Some(server) = self.machines.parked_main(before) {
                server.close_settings();
                changed = true;
            }
            self.page_machine = None;
        }
        changed |= self.close_pages_left_behind();
        let Some((machine, page)) = wanted else {
            return changed | self.tend_scope();
        };
        let mut writing = false;
        // What the search has led to is a row of that machine's page.
        let marked = self.main_mut().and_then(Main::hand_on_mark);
        if let Some(server) = self.machines.parked_main(&machine) {
            if server.settings_page() != Some(page) {
                server.open_settings(page);
                changed = true;
            }
            // Also where it had the page open already: it may have been put aside with its own.
            server.everywhere.alone = alone || !SHARED.contains(&page);
            server.mark(marked);
            writing = server.writing_in_settings();
            self.page_machine = Some((machine, page));
        } else if let Some(main) = self.main_mut() {
            // It was removed.
            main.close_settings();
            changed = true;
        }
        if let Some(main) = self.main_mut() {
            main.settings.about_written = writing;
        }
        changed | self.tend_scope()
    }

    /// A server that had the keyboard while a page about another was open keeps none of it: it
    /// would be there again when the server is.
    fn close_pages_left_behind(&mut self) -> bool {
        let mut closed = false;
        for id in self.all_servers() {
            if let Some(server) = self.machines.parked_main(&id)
                && server.settings_about().is_some()
            {
                server.close_settings();
                closed = true;
            }
        }
        closed
    }

    /// What was typed on a page about another machine is sent there, as the app ends.
    pub(super) fn commit_page_machine(&mut self) {
        if let Some((machine, _)) = &self.page_machine
            && let Some(server) = self.machines.parked_main(machine)
        {
            server.commit_typed();
            server.commit_upkeep();
        }
    }

    /// The page Devices asks again what it may do there. The page Voice about a server that is not
    /// on the window goes on as that of one that is: its
    /// tests of a microphone and of a model are heard, and a key that was saved to be used is. When
    /// it is to be looked at again.
    pub(super) fn tick_page_machine(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let Some((machine, page)) = self.page_machine.clone() else {
            return false;
        };
        if page == Page::Devices
            && let Some(due) =
                { self.machines.parked_main(&machine) }.and_then(|main| main.ask_rights_again(now))
        {
            tx.wake_at_unix_key(super::device_settings::WAKE, due);
        }
        if page != Page::Voice {
            return false;
        }
        if self.on_window(&machine) {
            return false;
        }
        let Some(lent) = self.lend_to(machine) else {
            return false;
        };
        let (mut changed, mut way) = (false, None);
        if let Some(main) = self.main_mut() {
            changed = main.tick_dictation(now, tx) | main.tick_read_aloud(now, tx);
            way = main.take_voice_enable();
            if let Some(due) = main.dictation_changes_at() {
                tx.wake_at_unix_key(WAKE, due);
            }
        }
        if let Some(way) = way {
            self.choose_voice(Chosen::Way(way));
            changed = true;
        }
        self.give_back(lent);
        changed
    }

    pub(crate) fn is_front_machine(&self, machine: &str) -> bool {
        self.fronted() == machine
    }

    /// Lends a handler of a page about `machine` that server. None when it is gone.
    pub(crate) fn visit_machine(&mut self, machine: &str) -> Option<Option<Lent>> {
        if self.is_front_machine(machine) {
            return Some(None);
        }
        Some(Some(self.lend_to(machine.to_owned())?))
    }

    pub(crate) fn end_visit(&mut self, visit: Option<Lent>) {
        if let Some(lent) = visit {
            self.give_back(lent);
            self.wake_for_asks();
        }
    }

    /// Draws from the machine a page is about, this one where it names none.
    pub(crate) fn of_machine<T>(&self, machine: Option<&str>, draw: impl FnOnce() -> T) -> T {
        match machine {
            Some(machine) => self.drawn_in(machine, draw),
            None => draw(),
        }
    }

    /// A text that a server has once, for the field of a page that edits it: whoever types gets
    /// the text itself, so no server is lent, and the one of a page about another machine is
    /// reached where it is.
    pub(crate) fn field(
        &mut self,
        text: impl FnOnce(&mut Main) -> Option<&mut TextEdit>,
    ) -> &mut TextEdit {
        let main = match crate::pane_view::typed_on() {
            Some(machine) => {
                crate::pane_view::routed();
                self.machines.parked_main(&machine)
            }
            None => match &mut self.screen {
                Screen::Main(main) => Some(&mut **main),
                Screen::Pairing(_) => None,
            },
        };
        main.and_then(text).unwrap_or(&mut self.nowhere)
    }
}
