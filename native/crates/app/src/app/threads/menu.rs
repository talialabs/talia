//! The menu of a thread's row and what its entries do (`useThreadActionMenu`,
//! `useThreadActions`). Deleting is apart.

use std::sync::Arc;

use rune::{PointerPress, TextEdit};
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::threads::actions::{self, RowAction};
use talia_native_client::threads::snooze::{self, Preset};
use talia_native_client::time::Millis;

use crate::app::Main;

/// The menu of a row while it is open.
pub struct RowMenu {
    thread: String,
    at: PointerPress,
    /// The times "Snooze" offers, as of when the menu opened.
    pub presets: Vec<Preset>,
    pub snooze_open: bool,
}

/// The title of a thread while it is being written over in the list.
pub struct Rename {
    pub thread: String,
    pub text: TextEdit,
    original: String,
}

impl Main {
    pub(super) fn listed(&self, id: &str) -> Option<&Arc<ThreadRow>> {
        self.view.shell.threads.iter().find(|row| row.id == id)
    }

    pub fn open_row_menu(&mut self, thread: &str, at: PointerPress, now: Millis) {
        self.threads.menu = None;
        self.close_menu();
        self.threads.row_menu = Some(RowMenu {
            thread: thread.to_owned(),
            at,
            presets: snooze::presets(self.server_config().value(), now),
            snooze_open: false,
        });
    }

    pub fn show_snooze_times(&mut self, open: bool) {
        if let Some(menu) = &mut self.threads.row_menu {
            menu.snooze_open = open;
        }
    }

    pub fn close_row_menu(&mut self) {
        self.threads.row_menu = None;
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
        let command = self.new_id("command");
        let Some(payload) = action.command(&command, thread) else {
            return;
        };
        self.send_row_action(&row, action, payload);
    }

    /// A time of the "Snooze" entry.
    pub fn snooze(&mut self, thread: &str, preset: &Preset, now: Millis) {
        self.threads.row_menu = None;
        let Some(row) = self.listed(thread).map(Arc::clone) else {
            return;
        };
        let Some(until) = preset.until(now) else {
            self.notice = Some(
                "Could not snooze thread. That snooze time has passed. Choose another time.".into(),
            );
            return;
        };
        let command = self.new_id("command");
        let payload = actions::snooze(&command, thread, &until);
        self.send_row_action(&row, RowAction::Snooze, payload);
    }

    fn send_row_action(&mut self, row: &Arc<ThreadRow>, action: RowAction, payload: Value) {
        // Where the user goes if the open thread leaves the list (`settleAndAdvance`).
        let leaves = matches!(
            action,
            RowAction::Settle | RowAction::Snooze | RowAction::Archive
        ) && self.thread_id() == Some(row.id.as_str());
        let next = leaves.then(|| self.after(&row.id)).flatten();
        let (id, project) = (row.id.clone(), row.project_id.clone());
        self.call(Call::command(payload), move |main, answer| {
            if let Err(refusal) = answer {
                main.notice = Some(format!("{}. {}", action.failed(), refusal.text));
                return;
            }
            // Unless the user has gone elsewhere since.
            if !leaves || main.thread_id() != Some(&id) {
                return;
            }
            match next.as_deref().filter(|_| action != RowAction::Archive) {
                Some(next) => main.open_thread(next),
                None => main.new_thread_in(&project),
            }
        });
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
        shown.next().map(|row| row.id.clone())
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
        let title = rename.text.text.trim().to_owned();
        if title.is_empty() {
            self.notice = Some("Thread title cannot be empty".into());
            return;
        }
        if title == rename.original {
            return;
        }
        let command = self.new_id("command");
        let payload = actions::rename(&command, &rename.thread, &title);
        self.call(Call::command(payload), |main, answer| {
            if let Err(refusal) = answer {
                main.notice = Some(format!("{}. {}", RowAction::Rename.failed(), refusal.text));
            }
        });
    }
}
