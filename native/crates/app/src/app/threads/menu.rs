//! The menu of a thread's row and what its entries do (`useThreadActionMenu`,
//! `useThreadActions`). Deleting is apart.

use crate::app::notices::{Notice, Undoable};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use rune::{PointerPress, TextEdit};
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::commits::refusal_words;
use talia_native_client::notices::undo::{Claim, Done};
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::threads::actions::{self, Offers, RowAction};
use talia_native_client::threads::snooze::{self, Preset};
use talia_native_client::time::Millis;

use crate::app::Main;

/// The answers to snoozes that were asked for together. The web app says their refusals in one
/// notice with how many they were, and the first one's words (`snoozeThreads`).
#[derive(Default)]
pub(in crate::app) struct Tally {
    waiting: usize,
    taken: usize,
    failed: usize,
    first: Option<String>,
}

impl Tally {
    /// One was answered, with why if it was refused. The notice once all have been.
    fn heard(&mut self, refused: Option<String>) -> Option<Notice> {
        self.waiting = self.waiting.saturating_sub(1);
        match refused {
            Some(why) => {
                self.failed += 1;
                self.first.get_or_insert(why);
            }
            None => self.taken += 1,
        }
        if self.waiting > 0 {
            return None;
        }
        let why = self.first.take()?;
        let title = match (self.taken, self.failed) {
            (0, _) => "Failed to snooze threads".to_owned(),
            (_, 1) => "Failed to snooze 1 thread".to_owned(),
            (_, failed) => format!("Failed to snooze {failed} threads"),
        };
        Some(Notice::error(title).text(why))
    }
}

/// The menu of a row while it is open.
pub struct RowMenu {
    thread: String,
    at: PointerPress,
    /// The times "Snooze" offers, as of when the menu opened.
    pub presets: Vec<Preset>,
    /// The entry whose list is open beside the menu.
    pub open: Option<Submenu>,
    /// The times alone, as the clock button of a row opens them.
    pub only_times: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submenu {
    Snooze,
    Copy,
    /// What moves it to another project or into a group.
    Organize,
}

/// What of a thread is put on the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copied {
    Link,
    ThreadId,
    Branch,
    Path,
}

/// The title of a thread while it is being written over in the list.
pub struct Rename {
    pub thread: String,
    pub text: TextEdit,
    original: String,
}

impl Main {
    pub(in crate::app) fn listed(&self, id: &str) -> Option<&Arc<ThreadRow>> {
        self.view.shell.threads.iter().find(|row| row.id == id)
    }

    pub fn open_row_menu(&mut self, thread: &str, at: PointerPress, now: Millis) {
        self.threads.menu = None;
        self.close_menu();
        self.close_tab_menu();
        self.threads.row_menu = Some(RowMenu {
            thread: thread.to_owned(),
            at,
            presets: snooze::presets(self.server_config().value(), now),
            open: None,
            only_times: false,
        });
    }

    pub fn open_snooze_menu(&mut self, thread: &str, at: (f32, f32), now: Millis) {
        let at = PointerPress { x: at.0, y: at.1 };
        self.open_row_menu(thread, at, now);
        if let Some(menu) = &mut self.threads.row_menu {
            menu.only_times = true;
        }
    }

    pub fn show_submenu(&mut self, which: Submenu, open: bool) {
        if let Some(menu) = &mut self.threads.row_menu {
            if open {
                menu.open = Some(which);
            } else if menu.open == Some(which) {
                menu.open = None;
            }
        }
    }

    /// What the menu of a row can offer here.
    #[must_use]
    pub fn offers(&self) -> Offers {
        let capabilities = &self.server_config().value()["environment"]["capabilities"];
        Offers {
            titles: capabilities["threadTitleRegeneration"].as_bool() == Some(true),
            links: !self.origin.is_empty(),
        }
    }

    /// What an entry that copies puts on the clipboard.
    pub fn copied(&mut self, thread: &str, what: Copied) -> Option<String> {
        self.close_row_menu();
        let row = self.listed(thread)?;
        let text = match what {
            Copied::Link => Some(actions::thread_link(
                &self.origin,
                &self.quotes.environment,
                thread,
            )),
            Copied::ThreadId => Some(thread.to_owned()),
            Copied::Branch => row.branch.clone(),
            Copied::Path => Some(row.cwd.clone()).filter(|path| !path.is_empty()),
        };
        if text.is_none() && what == Copied::Path {
            let notice = Notice::error("Path unavailable");
            self.notify(notice.text("This thread does not have a workspace path to copy."));
        }
        text
    }

    pub fn close_row_menu(&mut self) {
        self.threads.row_menu = None;
        self.close_title_menu();
        // Whether this session may change anything.
        self.ask_what_is_allowed();
        self.close_tab_menu();
    }

    /// The row whose menu is open, where, and the menu.
    #[must_use]
    pub fn row_menu(&self) -> Option<(&ThreadRow, PointerPress, &RowMenu)> {
        let menu = self.threads.row_menu.as_ref()?;
        Some((self.listed(&menu.thread)?, menu.at, menu))
    }

    /// An entry of the menu, or its key.
    pub fn row_action(&mut self, thread: &str, action: RowAction) {
        self.threads.row_menu = None;
        let Some(row) = self.listed(thread).map(Arc::clone) else {
            return;
        };
        if action == RowAction::Rename {
            self.start_rename(&row);
            return;
        }
        if action == RowAction::Delete {
            self.ask_delete(&row);
            return;
        }
        if action == RowAction::RegenerateTitle {
            self.regenerate_title(thread);
            return;
        }
        // Several at once are asked about before the first of them.
        if action == RowAction::Unpin
            && !self.sends_together()
            && self.device().on("confirmThreadUnpin")
        {
            self.ask_unpin(row, None);
            return;
        }
        let command = self.new_id("command");
        let Some(payload) = action.command(&command, thread) else {
            return;
        };
        self.send_row_action(&row, action, payload);
    }

    /// Unpins a thread the user has said yes to.
    pub(in crate::app) fn unpin_asked(&mut self, thread: &str) {
        let listed = self.listed(thread).filter(|row| row.pinned);
        let Some(row) = listed.map(Arc::clone) else {
            return;
        };
        let command = self.new_id("command");
        if let Some(payload) = RowAction::Unpin.command(&command, thread) {
            self.send_row_action(&row, RowAction::Unpin, payload);
        }
    }

    /// A time of the "Snooze" entry.
    pub fn snooze(&mut self, thread: &str, preset: &Preset, now: Millis) {
        self.snooze_counted(thread, preset, now, None);
    }

    /// The same as one of several, whose refusals are `counted` and said once.
    pub(in crate::app) fn snooze_counted(
        &mut self,
        thread: &str,
        preset: &Preset,
        now: Millis,
        counted: Option<&Rc<RefCell<Tally>>>,
    ) {
        self.close_row_menu();
        let Some(row) = self.listed(thread).map(Arc::clone) else {
            return;
        };
        let Some(until) = preset.until(now) else {
            let notice = Notice::error("Could not snooze thread");
            self.notify(notice.text("That snooze time has passed. Choose another time."));
            return;
        };
        let command = self.new_id("command");
        let payload = actions::snooze(&command, thread, &until);
        self.send_counted(&row, RowAction::Snooze, payload, counted);
    }

    /// The user has read that it woke: it is told as seen, which is all the word goes by.
    pub fn dismiss_woke(&mut self, thread: &str) {
        self.threads.row_menu = None;
        let Some(row) = self.listed(thread).map(Arc::clone) else {
            return;
        };
        let command = self.new_id("command");
        let payload = actions::visit(&command, thread, &row.marks.updated, false);
        self.call(Call::command(payload).repeatable(), |main, answer| {
            if let Err(refusal) = answer {
                let why = refusal_words(&refusal);
                main.notify(Notice::error("Could not dismiss Woke").text(why));
            }
        });
    }

    fn send_row_action(&mut self, row: &Arc<ThreadRow>, action: RowAction, payload: Value) {
        self.send_counted(row, action, payload, None);
    }

    fn send_counted(
        &mut self,
        row: &Arc<ThreadRow>,
        action: RowAction,
        payload: Value,
        counted: Option<&Rc<RefCell<Tally>>>,
    ) {
        let counted = counted.map(|tally| {
            tally.borrow_mut().waiting += 1;
            Rc::clone(tally)
        });
        // Where the user goes if the open thread leaves the list (`settleAndAdvance`). One of a
        // server that is not shown is not open in the window.
        let leaves = matches!(
            action,
            RowAction::Settle | RowAction::Snooze | RowAction::Archive
        ) && !self.aside
            && self.thread_id() == Some(row.id.as_str());
        let next = leaves.then(|| self.after(&row.id)).flatten();
        let (id, project) = (row.id.clone(), row.project_id.clone());
        let batch = self.sending_batch(row, action);
        let undo = self.before_row_action(row, action, leaves);
        self.call(Call::command(payload), move |main, answer| {
            let refused = answer.err().map(|refusal| refusal.text);
            let failed = if let Some(tally) = counted {
                let failed = refused.is_some();
                if let Some(notice) = tally.borrow_mut().heard(refused) {
                    main.notify(notice);
                }
                failed
            } else {
                main.row_answered(batch, &id, action, refused)
            };
            if failed {
                return;
            }
            // An archived thread has no place in the list whose change could be undone.
            if action == RowAction::Archive {
                main.forget_undo(&id, &[Claim::Settle, Claim::Snooze, Claim::Pin]);
            }
            if let Some(undo) = undo {
                main.offer_undo(undo);
            }
            if !matches!(
                action,
                RowAction::Settle | RowAction::Snooze | RowAction::Archive
            ) {
                return;
            }
            // Unless the user has gone elsewhere since.
            let next = next.filter(|_| action != RowAction::Archive);
            main.close_thread_tab(&id, |main| match next {
                _ if !leaves => {}
                Some(next) => main.open_thread(&next),
                None => main.new_thread_in(&project),
            });
        });
    }

    /// What `action` ends of what could be undone (`useThreadActions`), and how to undo it.
    fn before_row_action(
        &mut self,
        row: &ThreadRow,
        action: RowAction,
        open: bool,
    ) -> Option<Undoable> {
        let ends: &[Claim] = match action {
            RowAction::Pin => &[Claim::Pin, Claim::Settle, Claim::Snooze],
            RowAction::Unpin => &[Claim::Pin],
            // Settling supersedes undos that would un-settle it.
            RowAction::Settle => &[Claim::Settle, Claim::Pin, Claim::Snooze],
            RowAction::Unsettle => &[Claim::Settle],
            RowAction::Snooze | RowAction::Wake => &[Claim::Snooze],
            RowAction::Archive => &[Claim::Archive],
            _ => &[],
        };
        self.forget_undo(&row.id, ends);
        let done = match action {
            RowAction::Settle => Done::Settled,
            RowAction::Snooze => Done::Snoozed,
            RowAction::Unpin => Done::Unpinned,
            RowAction::Archive => Done::Archived,
            _ => return None,
        };
        Some(self.undoable(done, row, open && done == Done::Archived))
    }

    /// `mod+shift+s` and `mod+shift+p` on the open thread. True when the letter was one of them.
    pub fn thread_key(&mut self, typed: &str) -> bool {
        let Some(row) = self.thread_id().and_then(|id| self.listed(id)) else {
            return false;
        };
        let action = match typed {
            "s" | "S" if row.settled => RowAction::Unsettle,
            "s" | "S" => RowAction::Settle,
            "p" | "P" if row.pinned => RowAction::Unpin,
            "p" | "P" => RowAction::Pin,
            _ => return false,
        };
        let id = row.id.clone();
        self.row_action(&id, action);
        true
    }

    /// The thread the list shows under this one.
    fn after(&self, id: &str) -> Option<String> {
        let mut shown = self
            .view
            .shell
            .threads
            .iter()
            .filter(|row| row.section == Section::Active)
            .skip_while(|row| row.id != id);
        shown.next()?;
        let next =
            shown.find(|row| !self.leaves_too(&row.id) && !self.threads.leaving.contains(&row.id));
        next.map(|row| row.id.clone())
    }

    /// Does the same to each of several threads; one of them is not what is opened next.
    pub(in crate::app) fn on_leaving(&mut self, ids: &[String], act: impl Fn(&mut Self, &str)) {
        self.threads.leaving = ids.to_vec();
        for id in ids {
            act(self, id);
        }
        self.threads.leaving.clear();
    }

    fn start_rename(&mut self, row: &ThreadRow) {
        self.threads.rename = Some(Rename {
            thread: row.id.clone(),
            text: TextEdit::new(row.title.clone()),
            original: row.title.clone(),
        });
    }

    #[must_use]
    pub fn renaming(&self) -> Option<&Rename> {
        self.threads.rename.as_ref()
    }

    pub fn renaming_text(&mut self) -> Option<&mut TextEdit> {
        self.threads.rename.as_mut().map(|rename| &mut rename.text)
    }

    pub fn cancel_rename(&mut self) {
        self.threads.rename = None;
    }

    pub fn commit_rename(&mut self) {
        let Some(rename) = self.threads.rename.take() else {
            return;
        };
        self.rename_thread(rename.thread, &rename.text.text, &rename.original);
    }

    /// Gives the thread what was written over its title, from the list or from the title itself.
    pub(in crate::app) fn rename_thread(&mut self, thread: String, text: &str, original: &str) {
        let title = text.trim().to_owned();
        if title.is_empty() {
            self.notify(Notice::warning("Thread title cannot be empty"));
            return;
        }
        if title == original {
            return;
        }
        let command = self.new_id("command");
        let payload = actions::rename(&command, &thread, &title);
        self.call(Call::command(payload), |main, answer| {
            if let Err(refusal) = answer {
                main.notify(Notice::error(RowAction::Rename.failed()).text(refusal.text));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::Tally;

    fn said(answers: &[Option<&str>]) -> Vec<bool> {
        let mut tally = Tally {
            waiting: answers.len(),
            ..Tally::default()
        };
        { answers.iter() }
            .map(|answer| tally.heard(answer.map(str::to_owned)).is_some())
            .collect()
    }

    #[test]
    fn snoozes_refused_together_are_said_once_after_the_last_answer() {
        assert_eq!(said(&[Some("no"), Some("no")]), [false, true]);
        assert_eq!(said(&[Some("no"), None, None]), [false, false, true]);
        assert_eq!(said(&[None, None]), [false, false]);
    }
}
