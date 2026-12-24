//! Archived threads: seeing, searching, unarchiving and deleting them: the state, and what changes it.
//!
//! The list is asked for when the page opens, again whenever the server says that a thread left
//! the sidebar's list, as the web app does, and when a connection comes back. Deleting goes through the same question and
//! checks as in the sidebar (`threads/delete.rs`).

use std::collections::HashSet;
use std::sync::Arc;

use rune::{PointerPress, TextEdit};
use talia_native_client::archive::{self, Entry, Group};
use talia_native_client::connection::State as Connection;
use talia_native_client::notices::undo::Claim;
use talia_native_client::threads::actions;
use talia_native_client::{Call, NOT_REACHED};

use super::Main;
use super::notices::Notice;
use super::settings::Page;

#[derive(Default)]
pub struct State {
    /// What the server last answered; none before its first answer.
    groups: Option<Vec<Group>>,
    /// Why the last asking failed.
    error: Option<String>,
    /// The number of the asking that is waited for.
    asking: Option<u64>,
    asked: u64,
    /// How many threads had left the list, and whether there was a connection, when this was
    /// last looked at; none while the page is not open.
    seen: Option<(u64, bool)>,
    search: TextEdit,
    /// The threads that are being unarchived.
    unarchiving: HashSet<String>,
    /// The thread whose menu is open, and where.
    menu: Option<(String, PointerPress)>,
}

impl State {
    /// What the page lists: none before the server has answered once.
    #[must_use]
    pub fn groups(&self) -> Option<&[Group]> {
        self.groups.as_deref()
    }

    /// What the page lists of them, as the search field has it.
    #[must_use]
    pub fn found(&self) -> Vec<Group> {
        archive::search(self.groups.clone().unwrap_or_default(), &self.search.text)
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[must_use]
    pub fn loading(&self) -> bool {
        self.asking.is_some()
    }

    #[must_use]
    pub fn search(&self) -> &TextEdit {
        &self.search
    }

    pub fn search_text(&mut self) -> &mut TextEdit {
        &mut self.search
    }

    #[must_use]
    pub fn entry(&self, thread: &str) -> Option<&Entry> {
        let mut entries = { self.groups.iter().flatten() }.flat_map(|group| &group.threads);
        entries.find(|entry| entry.row.id == thread)
    }
}

impl Main {
    /// Asks for the list when the page comes up, and again when the archive may have changed.
    pub(super) fn sync_archive(&mut self) {
        if self.own_settings_page() != Some(Page::Archived) {
            self.archive.seen = None;
            self.archive.asking = None;
            self.archive.menu = None;
            self.archive.search = TextEdit::default();
            return;
        }
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let now = (self.view.shell.removals, connected);
        // Without a connection the asking fails, and is done again once there is one.
        let due = match self.archive.seen.replace(now) {
            None => true,
            Some(before) => before != now && connected,
        };
        if due {
            self.load_archive();
        }
    }

    pub(in crate::app) fn load_archive(&mut self) {
        self.archive.asked += 1;
        let number = self.archive.asked;
        self.archive.asking = Some(number);
        self.call(archive::snapshot(), move |main, answer| {
            // A later asking is on its way, or the page is closed.
            if main.archive.asking != Some(number) {
                return;
            }
            main.archive.asking = None;
            let groups = answer
                .map_err(|refusal| refusal.text)
                .and_then(|answer| archive::read(&answer).map_err(|error| error.to_string()));
            match groups {
                Ok(groups) => main.put_archive(groups),
                Err(why) => main.archive.error = Some(why),
            }
        });
    }

    /// The server's answer; also how the pictures put theirs there.
    pub fn put_archive(&mut self, groups: Vec<Group>) {
        self.archive.groups = Some(groups);
        self.archive.error = None;
        // What was put there is the answer: nothing else is waited for.
        self.archive.asking = None;
    }

    /// The archived threads that are not in the sidebar's list: one that was unarchived is, at
    /// once, and the archive is not asked for again when another client does it.
    #[must_use]
    pub fn archived(&self) -> Vec<Group> {
        let mut groups = self.archive.found();
        for group in &mut groups {
            { &mut group.threads }.retain(|entry| self.view.shell.thread(&entry.row.id).is_none());
        }
        groups.retain(|group| !group.threads.is_empty());
        groups
    }

    /// Whether there is anything archived at all, whatever is searched for.
    #[must_use]
    pub fn has_archived(&self) -> bool {
        let mut entries = { self.archive.groups.iter().flatten() }.flat_map(|one| &one.threads);
        entries.any(|entry| self.view.shell.thread(&entry.row.id).is_none())
    }

    /// Something is being done with this archived thread.
    #[must_use]
    pub fn archive_busy(&self, thread: &str) -> bool {
        self.archive.unarchiving.contains(thread) || self.is_deleting(thread)
    }

    pub fn clear_archive_search(&mut self) {
        self.archive.search = TextEdit::default();
    }

    pub fn open_archive_menu(&mut self, thread: &str, at: PointerPress) {
        self.archive.menu = Some((thread.to_owned(), at));
    }

    pub fn close_archive_menu(&mut self) {
        self.archive.menu = None;
    }

    #[must_use]
    pub fn archive_menu(&self) -> Option<(&Entry, PointerPress)> {
        let (thread, at) = self.archive.menu.as_ref()?;
        Some((self.archive.entry(thread)?, *at))
    }

    pub fn unarchive(&mut self, thread: &str) {
        self.archive.menu = None;
        if self.archive_busy(thread) {
            return;
        }
        self.forget_undo(thread, &[Claim::Archive]);
        let id = thread.to_owned();
        self.archive.unarchiving.insert(id.clone());
        let command = self.new_id("command");
        let payload = actions::unarchive(&command, thread);
        self.call(Call::command(payload), move |main, answer| {
            main.archive.unarchiving.remove(&id);
            match answer {
                Err(refusal) => {
                    let said = if refusal.tag == NOT_REACHED && !refusal.never_sent() {
                        "It is not known whether the thread was unarchived"
                    } else {
                        "Failed to unarchive thread"
                    };
                    main.notify(Notice::error(said).text(refusal.text));
                }
                Ok(_) if main.own_settings_page() == Some(Page::Archived) => main.load_archive(),
                Ok(_) => {}
            }
        });
    }

    /// The archived threads that are deleted with another, as (child, parent): what the server
    /// does not name when an archived `thread` is deleted. None for a thread of the sidebar's
    /// list, as in the web app.
    pub(super) fn archived_hanging<'a>(
        &'a self,
        thread: &str,
    ) -> impl Iterator<Item = (&'a str, &'a str)> {
        let archived =
            self.view.shell.thread(thread).is_none() && self.archive.entry(thread).is_some();
        let groups = self
            .archive
            .groups
            .iter()
            .flatten()
            .filter(move |_| archived);
        groups
            .flat_map(|group| &group.threads)
            .filter_map(|entry| Some((entry.row.id.as_str(), entry.goes_with.as_deref()?)))
    }

    /// The question of the sidebar's "Delete…", with all that it checks.
    pub fn delete_archived(&mut self, thread: &str) {
        self.archive.menu = None;
        if self.archive_busy(thread) {
            return;
        }
        if let Some(entry) = self.archive.entry(thread) {
            let row = Arc::clone(&entry.row);
            self.ask_delete(&row);
        }
    }
}
