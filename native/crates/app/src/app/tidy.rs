//! Tidying the thread list: selecting several, ordering by hand, undo, its width, the filter by machine: the state, and what changes it.

use std::collections::VecDeque;
use std::sync::Arc;

use rune::Mods;
use talia_native_client::Store;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::Preset;
use talia_native_client::tidy::{self, Selection, Several};
use talia_native_client::time::Millis;
use talia_native_client::wire::Project;

use crate::app::Main;
use crate::app::notices::Notice;

#[derive(Default)]
pub struct State {
    picked: Selection,
    /// The threads that are moved or deleted together: the list does not go to one of them.
    leaving: Vec<String>,
    /// The number of the batch that is being sent.
    sending: Option<u64>,
    /// The newest batch, for what of it fails.
    batch: Option<Batch>,
    batches: u64,
    /// The threads the question about deleting several is about.
    asked: Vec<String>,
    deletion: Option<Deletion>,
    /// The width the list was dragged to, and where it is kept.
    width: Option<f32>,
    store: Option<Store>,
    /// Settled threads shown besides the first ten.
    settled_more: usize,
    /// Files of another program are held over the list.
    over: bool,
}

/// Several threads one thing was done to at once.
struct Batch {
    number: u64,
    size: usize,
    /// The titles of those the server refused, and what it said of the first.
    failed: Vec<String>,
    why: String,
    /// The one message of those whose failures are told together.
    notice: Option<u64>,
}

/// Threads that are deleted one after the other, as the web app does: a worktree is asked about
/// when the thread before it is gone.
struct Deletion {
    rest: VecDeque<String>,
    current: (String, String),
    failed: Vec<String>,
    why: String,
}

impl Main {
    /// Takes up what the list was like last time.
    pub fn load_tidy(&mut self, store: Store) {
        self.tidy.width = store.list_width();
        self.tidy.store = Some(store);
    }

    /// The width the user wants the list to have; a small window gives it less.
    #[must_use]
    pub fn list_wanted(&self) -> f32 {
        self.tidy.width.unwrap_or(tidy::LIST_WIDTH)
    }

    /// The list's edge is dragged: `to` is where the pointer asks for it, in a window of this
    /// width. Far enough in, the list hides, as the web app's does.
    pub fn resize_list(&mut self, to: f32, window: f32) {
        self.sidebar_hidden = to < tidy::HIDES_UNDER;
        if !self.sidebar_hidden {
            self.tidy.width = Some(tidy::list_width(to, window));
        }
    }

    /// The drag has ended.
    pub fn keep_list_width(&mut self) {
        let Some(store) = &self.tidy.store else {
            return;
        };
        if let Err(error) = store.keep_list_width(self.tidy.width) {
            let notice = Notice::error("The list's width was not saved");
            self.notify(notice.text(error.to_string()));
        }
    }

    /// A double click on the edge: as wide as it was before it was ever dragged.
    pub fn reset_list_width(&mut self) {
        self.sidebar_hidden = false;
        self.tidy.width = None;
        self.keep_list_width();
    }

    /// The filter by project has changed: the list starts over.
    pub(in crate::app) fn list_scope_changed(&mut self) {
        self.clear_picks();
        self.tidy.settled_more = 0;
    }

    #[must_use]
    pub fn files_over_list(&self) -> bool {
        self.tidy.over
    }

    pub fn hold_files_over_list(&mut self, over: bool) {
        self.tidy.over = over;
    }

    pub fn show_more_settled(&mut self) {
        self.tidy.settled_more += tidy::SETTLED_MORE;
    }

    /// The settled threads the shelf lists: the first ones, and the open one if it is further
    /// down.
    #[must_use]
    pub fn settled_listed<'a>(&self, all: &[&'a Arc<ThreadRow>]) -> Vec<&'a Arc<ThreadRow>> {
        let open = |row: &&Arc<ThreadRow>| self.thread_id() == Some(row.id.as_str());
        let limit = tidy::SETTLED_FIRST + self.tidy.settled_more;
        tidy::page(all, open, limit)
    }

    /// The projects, the pinned ones first (`pickable`).
    #[must_use]
    pub fn projects_in_order(&self) -> Vec<&Arc<Project>> {
        let mut projects: Vec<&Arc<Project>> = self.view.shell.projects.iter().collect();
        projects.sort_by_key(|project| project.pinned_at.is_none());
        projects
    }

    /// The server can pin projects (`projectOrganization`).
    #[must_use]
    pub fn pins_projects(&self) -> bool {
        let capabilities = &self.server_config().value()["environment"]["capabilities"];
        capabilities["projectOrganization"].as_bool() == Some(true)
    }

    pub fn toggle_project_pin(&mut self, project: &str) {
        let found = self
            .view
            .shell
            .projects
            .iter()
            .find(|one| one.id == project);
        let Some(pinned) = found.map(|one| one.pinned_at.is_some()) else {
            return;
        };
        let command = self.new_id("command");
        let call = tidy::pin_project(&command, project, !pinned);
        self.call(call, move |main, answer| {
            if let Err(refusal) = answer {
                let said = if pinned {
                    "Failed to unpin project"
                } else {
                    "Failed to pin project"
                };
                main.notify(Notice::error(said).text(refusal.text));
            }
        });
    }

    #[must_use]
    pub fn picked(&self) -> &[String] {
        self.tidy.picked.ids()
    }

    #[must_use]
    pub fn is_picked(&self, thread: &str) -> bool {
        self.tidy.picked.contains(thread)
    }

    /// False when nothing was selected.
    pub fn clear_picks(&mut self) -> bool {
        let had = !self.tidy.picked.is_empty();
        self.tidy.picked.clear();
        had
    }

    /// The rows of the list from the top, a closed shelf's left out.
    fn shown_order(&self) -> Vec<&str> {
        let rows = |section| {
            { self.view.shell.threads.iter() }
                .filter(move |row| row.section == section && self.in_scope(&row.project_id))
        };
        let mut order: Vec<&str> = rows(Section::Active).map(|row| row.id.as_str()).collect();
        for (section, asked) in [
            (Section::Working, self.working_open),
            (Section::Snoozed, self.snoozed_open),
            (Section::Settled, self.settled_open),
        ] {
            let chosen = rows(section).any(|row| self.thread_id() == Some(row.id.as_str()));
            if asked.unwrap_or(chosen) {
                let mut shelf: Vec<&Arc<ThreadRow>> = rows(section).collect();
                if section == Section::Settled {
                    shelf = self.settled_listed(&shelf);
                }
                order.extend(shelf.into_iter().map(|row| row.id.as_str()));
            }
        }
        order
    }

    /// A press on a row with ⌘, Ctrl or Shift selects. True when this was one.
    pub fn pick_press(&mut self, thread: &str, mods: Mods) -> bool {
        if !mods.cmd && !mods.shift {
            self.clear_picks();
            return false;
        }
        let order = self.shown_order();
        let open = self.thread_id().filter(|id| order.contains(id));
        let mut picked = self.tidy.picked.clone();
        if mods.cmd {
            picked.toggle(thread, open);
        } else {
            picked.range_to(thread, &order, open);
        }
        self.tidy.picked = picked;
        true
    }

    /// The selected threads the list still has, in the order in which they were picked.
    #[must_use]
    pub fn picked_rows(&self) -> Vec<&ThreadRow> {
        let threads = &self.view.shell.threads;
        { self.tidy.picked.ids().iter() }
            .filter_map(|id| threads.iter().find(|row| row.id == *id))
            .map(AsRef::as_ref)
            .collect()
    }

    /// Whether this one leaves the list with those being moved.
    pub(in crate::app) fn leaves_too(&self, thread: &str) -> bool {
        self.tidy.leaving.iter().any(|one| one == thread)
    }

    pub(in crate::app) fn sending_batch(&self) -> Option<u64> {
        self.tidy.sending
    }

    fn targets(&self, action: Several) -> Vec<String> {
        { tidy::targets(action, &self.picked_rows()).into_iter() }
            .map(|row| row.id.clone())
            .collect()
    }

    /// Does to each of `ids` what `one` does to one thread, as one batch.
    fn each(&mut self, ids: Vec<String>, one: impl Fn(&mut Self, &str)) {
        self.tidy.batches += 1;
        let number = self.tidy.batches;
        self.tidy.batch = Some(Batch {
            number,
            size: ids.len(),
            failed: Vec::new(),
            why: String::new(),
            notice: None,
        });
        self.tidy.sending = Some(number);
        self.tidy.leaving.clone_from(&ids);
        for id in &ids {
            one(self, id);
        }
        self.tidy.sending = None;
        self.tidy.leaving.clear();
    }

    /// An entry of the menu of several threads, but the times of "Snooze".
    pub fn several(&mut self, action: Several) {
        self.close_row_menu();
        let ids = self.targets(action);
        let row = match action {
            Several::Unpin => RowAction::Unpin,
            Several::Settle => RowAction::Settle,
            Several::MarkUnread => RowAction::MarkUnread,
            Several::RegenerateTitle => RowAction::RegenerateTitle,
            Several::Delete => {
                self.ask_delete_several(ids);
                return;
            }
            // Its times are picked one by one.
            Several::Snooze => return,
        };
        self.clear_picks();
        self.each(ids, |main, id| main.row_action(id, row));
    }

    pub fn snooze_several(&mut self, preset: &Preset, now: Millis) {
        let ids = self.targets(Several::Snooze);
        self.snooze_all(ids, preset, now);
    }

    fn snooze_all(&mut self, ids: Vec<String>, preset: &Preset, now: Millis) {
        self.close_row_menu();
        if preset.until(now).is_none() {
            let notice = Notice::error("Could not snooze thread");
            self.notify(notice.text("That snooze time has passed. Choose another time."));
            return;
        }
        self.clear_picks();
        self.each(ids, |main, id| main.snooze(id, preset, now));
    }

    /// "Custom…" of the menu of several: the dialog of one thread, for all of them.
    pub fn snooze_several_custom(&mut self, now: Millis) {
        let ids = self.targets(Several::Snooze);
        if let Some(first) = ids.first() {
            self.open_snooze_form(first, now);
            self.snooze_form_for(ids);
        }
    }

    /// The dialog was answered for these.
    pub(in crate::app) fn snoozed_by_form(
        &mut self,
        ids: Vec<String>,
        preset: &Preset,
        now: Millis,
    ) {
        self.snooze_all(ids, preset, now);
    }

    /// The server refused what was done to a thread. `batch`: it was done to several at once.
    pub(in crate::app) fn row_failed(
        &mut self,
        batch: Option<u64>,
        thread: &str,
        action: RowAction,
        why: String,
    ) {
        let title = self.listed(thread).map(|row| row.title.clone());
        let (Some(number), Some(title)) = (batch, title) else {
            self.notify(Notice::error(action.failed()).text(why));
            return;
        };
        let together = matches!(action, RowAction::Snooze | RowAction::RegenerateTitle);
        let current = { self.tidy.batch.as_mut() }.filter(|batch| batch.number == number);
        let Some(current) = current.filter(|_| together) else {
            let notice = Notice::error(action.failed());
            self.notify(notice.text(tidy::named(&[&title], &why)));
            return;
        };
        if current.failed.is_empty() {
            current.why = why;
        }
        current.failed.push(title);
        let failed = current.failed.len();
        let said = if action == RowAction::Snooze {
            tidy::snooze_failed(failed, current.size)
        } else {
            tidy::titles_failed(failed, current.size)
        };
        let titles: Vec<&str> = current.failed.iter().map(String::as_str).collect();
        let notice = Notice::error(said).text(tidy::named(&titles, &current.why));
        match current.notice {
            Some(old) => self.replace_notice(old, notice),
            None => {
                let new = self.notify(notice);
                if let Some(batch) = &mut self.tidy.batch {
                    batch.notice = Some(new);
                }
            }
        }
    }

    fn ask_delete_several(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        let Some(first) = self.listed(&ids[0]).map(Arc::clone) else {
            return;
        };
        let count = ids.len();
        self.tidy.asked = ids;
        self.ask_about_several(first, count);
    }

    /// The button of "Delete 3 threads?".
    pub fn delete_several_confirmed(&mut self) {
        if !self.take_question_about_several() {
            return;
        }
        let ids = std::mem::take(&mut self.tidy.asked);
        // One that is under way takes these along.
        if let Some(deletion) = &mut self.tidy.deletion {
            self.tidy.leaving.extend(ids.iter().cloned());
            deletion.rest.extend(ids);
            return;
        }
        self.tidy.leaving.clone_from(&ids);
        self.tidy.deletion = Some(Deletion {
            rest: ids.into(),
            current: Default::default(),
            failed: Vec::new(),
            why: String::new(),
        });
        self.delete_next();
    }

    fn delete_next(&mut self) {
        loop {
            let Some(deletion) = &mut self.tidy.deletion else {
                return;
            };
            let Some(id) = deletion.rest.pop_front() else {
                break;
            };
            let row = { self.view.shell.threads.iter() }.find(|row| row.id == id);
            let Some(row) = row.map(Arc::clone).filter(|row| !self.is_deleting(&row.id)) else {
                continue;
            };
            if let Some(deletion) = &mut self.tidy.deletion {
                deletion.current = (row.id.clone(), row.title.clone());
            }
            self.delete_asked(row);
            return;
        }
        self.tidy.leaving.clear();
        let Some(deletion) = self.tidy.deletion.take() else {
            return;
        };
        if !deletion.failed.is_empty() {
            let titles: Vec<&str> = deletion.failed.iter().map(String::as_str).collect();
            let notice = Notice::error("Failed to delete threads");
            self.notify(notice.text(tidy::named(&titles, &deletion.why)));
        }
    }

    /// A deletion has come to its end. True when it was one of several, whose failures are told
    /// together.
    pub(in crate::app) fn deletion_ended(&mut self, thread: &str, failure: Option<&str>) -> bool {
        let ours = { self.tidy.deletion.as_mut() }.filter(|one| one.current.0 == thread);
        let Some(deletion) = ours else {
            return false;
        };
        match failure {
            Some(why) => {
                if deletion.failed.is_empty() {
                    deletion.why = why.to_owned();
                }
                let title = std::mem::take(&mut deletion.current.1);
                deletion.failed.push(title);
            }
            None => self.tidy.picked.remove(|one| one == thread),
        }
        self.delete_next();
        true
    }
}
