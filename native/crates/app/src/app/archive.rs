//! Archived threads: seeing, searching, unarchiving and deleting them: the state, and what changes it.
//!
//! The list is asked for when the page opens, and again whenever the server says that a thread
//! left the sidebar's list, as the web app does. Deleting goes through the same question and
//! checks as in the sidebar (`threads/delete.rs`).

use std::collections::HashSet;
use std::sync::Arc;

use rune::{PointerPress, TextEdit};
use talia_native_client::Call;
use talia_native_client::archive::{self, Entry, Group};
use talia_native_client::threads::actions;

use super::Main;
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
    /// How many threads had left the list when this was last asked for; none while the page is
    /// not open.
    seen: Option<u64>,
    search: TextEdit,
    /// The threads that are being unarchived.
    unarchiving: HashSet<String>,
    /// The thread whose menu is open, and where.
    menu: Option<(String, PointerPress)>,
    /// What had gone wrong before the page was opened, which it does not repeat.
    old_notice: Option<String>,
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
        if self.settings_page() != Some(Page::Archived) {
            self.archive.seen = None;
            self.archive.asking = None;
            self.archive.menu = None;
            self.archive.search = TextEdit::default();
            return;
        }
        let removals = self.view.shell.removals;
        if self.archive.seen == Some(removals) {
            return;
        }
        if self.archive.seen.is_none() {
            self.archive.old_notice.clone_from(&self.notice);
        }
        self.archive.seen = Some(removals);
        self.load_archive();
    }

    fn load_archive(&mut self) {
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

    /// Why something went wrong while the page was open.
    #[must_use]
    pub fn archive_problem(&self) -> Option<&str> {
        let notice = self.notice.as_deref();
        notice.filter(|_| self.notice != self.archive.old_notice)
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
        let id = thread.to_owned();
        self.archive.unarchiving.insert(id.clone());
        let command = self.new_id("command");
        let payload = actions::unarchive(&command, thread);
        self.call(Call::command(payload), move |main, answer| {
            main.archive.unarchiving.remove(&id);
            match answer {
                Err(refusal) => {
                    main.notice = Some(format!("Failed to unarchive thread. {}", refusal.text));
                }
                Ok(_) if main.settings_page() == Some(Page::Archived) => main.load_archive(),
                Ok(_) => {}
            }
        });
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
