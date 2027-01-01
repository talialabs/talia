//! The open thread's place in the list: a closed one shows its row alone.
//!
//! A shelf (Working, Snoozed, Settled), a group and a project's folder are open only where the user
//! opened them, as in the web app: opening a thread opens none of them, and closed each shows the
//! open thread's row and no other (`routeThreadOnly`).

use talia_native_client::shell::Section;

use super::Main;

impl Main {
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
