//! The open thread's place in the list: a closed shelf shows its row alone, and the group or
//! folder it lies in is open.
//!
//! A shelf (Working, Snoozed, Settled) is open only where the user opened it, as in the web app:
//! closed it shows the open thread's row and no other (`routeThreadOnly`).
//!
//! Opening a thread opens the group or folder it lies in, also one closed by hand before; so does
//! a thread that moves somewhere else while it is open. What is closed by hand while it is open stays
//! closed until another thread is opened, or this one again from somewhere else than the list,
//! also when it leaves that place and comes back; its own row stays to be seen.
//! What the user left open or closed is kept as it was: it holds again once the thread is left.

use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::thread_groups::{self, Part};

use super::tidy::working_shelf;
use super::{App, Main};

/// A part of the list that opens for the open thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fold {
    Group(Part, String),
    Folder(String),
}

/// What was closed by hand while a thread was open.
struct Shut {
    server: String,
    thread: String,
    folds: Vec<Fold>,
}

impl Shut {
    fn of(&self, main: &Main) -> bool {
        self.server == main.server() && main.thread_id() == Some(self.thread.as_str())
    }
}

/// What the window knows of it. Every server's screen holds the same one.
#[derive(Default)]
pub(crate) struct Window {
    shut: Option<Shut>,
}

impl Main {
    /// Where the list has this thread: without a Working shelf, and in a group, one that runs is
    /// among the active ones.
    pub(super) fn drawn_section(&self, row: &ThreadRow) -> Section {
        let grouped = row.group.is_some() && thread_groups::enabled(self.server_config().value());
        match row.section {
            Section::Working if grouped || !working_shelf(self) => Section::Active,
            section => section,
        }
    }

    /// Whether this was closed by hand while the open thread was.
    pub(super) fn is_shut(&self, fold: &Fold) -> bool {
        self.selected_window(|window| {
            let shut = window.shut.as_ref().filter(|shut| shut.of(self));
            shut.is_some_and(|shut| shut.folds.contains(fold))
        })
    }

    /// Something was opened or closed by hand.
    pub(super) fn keep_shut(&self, fold: Fold, closed: bool) {
        let Some(thread) = self.thread_id() else {
            return;
        };
        self.selected_window(|window| {
            let before = window.shut.take().filter(|shut| shut.of(self));
            let mut folds = before.map(|shut| shut.folds).unwrap_or_default();
            folds.retain(|one| *one != fold);
            folds.extend(closed.then_some(fold));
            window.shut = Some(Shut {
                server: self.server().to_owned(),
                thread: thread.to_owned(),
                folds,
            });
        });
    }

    /// The user asks for a thread: what it lies in is open, whatever was closed by hand.
    pub(super) fn open_its_place(&self) {
        self.selected_window(|window| window.shut = None);
    }

    /// Opens the thread of a row in the list. The row of the open one that is left of a closed
    /// place opens nothing.
    pub(super) fn open_listed(&mut self, id: &str) {
        let shut = self.selected_window(|window| window.shut.take());
        self.open_thread(id);
        if let Some(shut) = shut.filter(|shut| shut.of(self)) {
            self.selected_window(|window| window.shut = Some(shut));
        }
    }

    fn shelf_asked(&self, section: Section) -> Option<bool> {
        match section {
            Section::Working => self.working_open,
            Section::Snoozed => self.snoozed_open,
            Section::Settled => self.settled_open,
            Section::Active | Section::Unlisted => None,
        }
    }

    /// Whether a shelf is open: only where the user opened it. A closed one shows the open
    /// thread's own row.
    pub(crate) fn shelf_open(&self, section: Section) -> bool {
        self.shelf_asked(section) == Some(true)
    }

    /// The same for the window's list, short or not.
    pub(super) fn shelf_open_here(&self, section: Section) -> bool {
        if self.lists_short() {
            return section == Section::Working || self.low_open_in_short(section);
        }
        self.shelf_open(section)
    }

    /// Whether a closed shelf still shows this thread's row: it is the open one of a server
    /// that is shown, and is not just being settled or snoozed away (`parkedRouteThreadKey`).
    pub(super) fn stays_on_shelf(&self, section: Section, thread: &str) -> bool {
        !self.aside
            && self.thread_id() == Some(thread)
            && (section == Section::Working || !self.departs(thread))
    }

    /// Opens or closes a shelf.
    pub(crate) fn turn_shelf(&mut self, section: Section, open: bool) {
        let (asked, shelf) = match section {
            Section::Working => (&mut self.working_open, 0),
            Section::Snoozed => (&mut self.snoozed_open, 1),
            Section::Settled => (&mut self.settled_open, 2),
            Section::Active | Section::Unlisted => return,
        };
        *asked = Some(open);
        self.keep_shelf(shelf, open);
    }
}

impl App {
    /// Keeps in step with the open thread. What was closed while another one was open says nothing
    /// any more.
    pub(super) fn follow_selected(&mut self) {
        let Some(main) = self.main() else {
            return;
        };
        main.selected_window(|window| {
            window.shut = window.shut.take().filter(|shut| shut.of(main));
        });
    }
}
