//! What is done with a turn: plan mode, compacting, the queue, going back, forks: the state, and what
//! changes it.

use std::collections::HashMap;
use std::path::Path;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::browse::write_new;
use talia_native_client::commands::{self, Delivery};
use talia_native_client::connection::State as Connection;
use talia_native_client::thread::task_line::TaskLine;
use talia_native_client::thread::{Kind, RunStatus};
use talia_native_client::timeline::Row;
use talia_native_client::turns::compact::{self, Asking};
use talia_native_client::turns::plan;
use talia_native_client::turns::queue;
use talia_native_client::unsent::Editing;
use talia_native_client::writing;

use super::Main;
use super::notices::Notice;

#[derive(Default)]
pub struct State {
    /// The plan whose list of actions is open, by its item.
    pub plan_menu: Option<String>,
    pub plan_save: Option<PlanSave>,
    /// The path each plan was last saved to, by its item: offered again for that plan only, as
    /// saving replaces the file.
    saved_paths: HashMap<String, String>,
    /// What the last action on a plan did, by item, and whether it failed.
    pub(super) plan_said: HashMap<String, (String, bool)>,
    /// A request to compact is on its way.
    compacting: bool,
    /// By thread: the queued message being written anew.
    edits: HashMap<String, QueueEdit>,
    /// All of a long queue is shown.
    pub queue_all: bool,
    /// The queued message being dragged, and the place it would be dropped at.
    queue_drag: Option<(String, usize)>,
    pub banners: super::banners::State,
    /// The task list that stands open over the message field, by its plan.
    pub(super) task_line_open: Option<String>,
}

/// A queued message being written anew.
struct QueueEdit {
    run: String,
    /// What it said when it was taken up.
    original: String,
    /// The text that is not in the field: the thread's own while the message is edited, and the
    /// edit while another thread is open.
    aside: String,
    saving: bool,
}

/// The question where in the workspace to save a plan.
pub struct PlanSave {
    item: String,
    /// The folder it is saved under, of the thread that was open when it was asked.
    pub root: String,
    contents: String,
    /// The file's name, offered.
    pub name: String,
    pub path: TextEdit,
    pub saving: bool,
    pub error: Option<String>,
}

impl Main {
    /// Why the context cannot be compacted now, in the web app's words. `None` when it can.
    #[must_use]
    pub fn compact_unavailable(&self) -> Option<&'static str> {
        let provider = self
            .selection()
            .and_then(|selection| self.catalog().provider(&selection.instance_id));
        let supported = provider.is_some_and(|provider| {
            let mut commands = provider.provided.machine.commands.iter();
            commands.any(|command| command.name == "compact")
        });
        compact::unavailable(Asking {
            working: self.is_running(),
            pending: self.approvals().next().is_some() || self.question().is_some(),
            supported,
            compactable: self.thread().is_some_and(compact::has_conversation),
            other: self.turns.compacting
                || self.missing_folder().is_some()
                || !matches!(self.view.connection, Connection::Connected { .. }),
        })
    }

    /// Sends `/compact` by itself; what is typed stays.
    pub fn compact(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if self.compact_unavailable().is_some() {
            return;
        }
        let id = self.new_id("command");
        let message = commands::message(&id, &thread, compact::COMMAND, Delivery::Auto);
        self.turns.compacting = true;
        self.call(Call::command(message), move |main, answer| {
            main.turns.compacting = false;
            if let Err(refusal) = answer {
                // The server's reason, as the web app gives it.
                let why = if refusal.text.is_empty() {
                    "Failed to compact context.".to_owned()
                } else {
                    refusal.text
                };
                main.say(Some(&thread), why);
            }
        });
    }

    /// The queued run whose words are in the message field.
    #[must_use]
    pub fn editing_queued(&self) -> Option<&str> {
        self.queued_edit().map(|edit| edit.run.as_str())
    }

    /// The open thread's.
    fn queued_edit(&self) -> Option<&QueueEdit> {
        self.turns.edits.get(self.thread_id()?)
    }

    fn queued_edit_mut(&mut self) -> Option<&mut QueueEdit> {
        let thread = self.thread_id()?.to_owned();
        self.turns.edits.get_mut(&thread)
    }

    fn take_queued_edit(&mut self) -> Option<QueueEdit> {
        let thread = self.thread_id()?.to_owned();
        self.turns.edits.remove(&thread)
    }

    /// The thread's own words, while a queued message has the field.
    pub(super) fn own_words_while_editing(&self) -> Option<&str> {
        self.queued_edit().map(|edit| edit.aside.as_str())
    }

    /// [`Main::own_words_while_editing`], to be changed.
    pub(super) fn kept_while_editing(&mut self) -> Option<&mut String> {
        self.queued_edit_mut().map(|edit| &mut edit.aside)
    }

    /// What the field holds apart from a question's answer: while a question has the field,
    /// what waits beside it.
    pub(super) fn message_words(&self) -> String {
        match &self.asking {
            Some(asking) => asking.kept.clone(),
            None => self.draft_words(),
        }
    }

    pub(super) fn set_message_words(&mut self, words: String) {
        match &mut self.asking {
            Some(asking) => asking.kept = words,
            None => self.set_draft_words(&words),
        }
    }

    /// Why queued messages cannot be edited now, in the web app's words.
    #[must_use]
    pub fn edit_blocked(&self) -> Option<&'static str> {
        if self.question().is_some() {
            return Some("Answer the question to edit queued messages");
        }
        // The field stays while a key in it is saved.
        self.keys_block().filter(|_| self.is_saving_keys())
    }

    /// Of a thread that is gone.
    pub(super) fn forget_queued_edit(&mut self, thread: &str) {
        self.turns.edits.remove(thread);
    }

    /// What this pane's edits of queued messages hold, by thread: to be kept on the disk.
    pub(super) fn queued_edits(&self) -> Vec<(String, Editing)> {
        let edits = self.turns.edits.iter().map(|(thread, edit)| {
            let text = if self.selected.as_ref() == Some(thread) {
                self.message_words()
            } else {
                edit.aside.clone()
            };
            let kept = Editing {
                run: edit.run.clone(),
                original: edit.original.clone(),
                text,
            };
            (thread.clone(), kept)
        });
        edits.collect()
    }

    /// Another screen takes this one's place: the edits wait for it to have the queue, and the
    /// field gets the thread's own words back.
    pub(super) fn put_queued_edits_aside(&mut self) {
        let edits = self.queued_edits();
        self.end_queued_edit();
        self.turns.edits.clear();
        self.unsent.edits.extend(edits);
    }

    /// An edit that was kept comes back once the thread's queue is here: into the queued message
    /// while that still waits, else into the field.
    fn restore_queued_edit(&mut self) {
        // A question has the field: its answer is not to be written over.
        if self.asking.is_some() || self.queued_edit().is_some() {
            return;
        }
        let Some(thread) = self.thread() else {
            return;
        };
        if !thread.loaded || Some(thread.id.as_str()) != self.thread_id() {
            return;
        }
        let id = thread.id.clone();
        let Some(kept) = self.unsent.edits.get(&id) else {
            return;
        };
        let mut queued = thread.queued.iter();
        let queued = queued.find(|one| one.run == kept.run && one.editable);
        // It says this already: the edit was saved.
        let saved = queued.is_some_and(|one| one.text.trim() == kept.text.trim());
        let waits = queued.is_some();
        let Some(kept) = self.unsent.edits.remove(&id) else {
            return;
        };
        if saved {
            return;
        }
        if waits {
            self.finish_recording_before_edit(&id);
            let edit = QueueEdit {
                run: kept.run,
                original: kept.original,
                aside: self.draft_words(),
                saving: false,
            };
            self.turns.edits.insert(id, edit);
            self.set_draft_words(&kept.text);
        } else if kept.text.trim() != kept.original.trim() {
            self.put_back(&id, kept.text);
            // What went with the queued message went with it: its chips would name nothing.
            self.follow_chips(&id);
            self.notice = Some("Your unsaved edit was kept in the composer.".to_owned());
        }
    }

    /// Takes a queued message's words into the field; the thread's own are kept aside.
    pub fn edit_queued(&mut self, run: &str) {
        if self.edit_blocked().is_some() || self.queued_edit().is_some_and(|e| e.saving) {
            return;
        }
        self.cancel_queued_edit();
        self.leave_quotes();
        let Some(thread) = self.thread() else {
            return;
        };
        let Some(one) = thread
            .queued
            .iter()
            .find(|one| one.run == run && one.editable)
        else {
            return;
        };
        let (thread, text) = (thread.id.clone(), one.text.clone());
        self.finish_recording_before_edit(&thread);
        let edit = QueueEdit {
            run: run.to_owned(),
            original: text.clone(),
            aside: self.draft_words(),
            saving: false,
        };
        self.turns.edits.insert(thread, edit);
        self.set_draft_words(&text);
    }

    /// Changes the words of the open edit of the queued message `run`, wherever it is: in a
    /// pane's field, beside it, or kept until the queue is here. False when it is open no more.
    pub(super) fn change_queued_edit(
        &mut self,
        thread: &str,
        run: &str,
        change: impl Fn(&str) -> String,
    ) -> bool {
        let mut changed = false;
        self.every_pane(|main| {
            let open = main.turns.edits.get(thread);
            if changed || !open.is_some_and(|edit| edit.run == run) {
                return;
            }
            if main.selected.as_deref() == Some(thread) {
                let words = change(&main.message_words());
                main.set_message_words(words);
            } else if let Some(edit) = main.turns.edits.get_mut(thread) {
                edit.aside = change(&edit.aside);
            }
            changed = true;
        });
        let kept = self.unsent.edits.get_mut(thread);
        if let Some(kept) = kept.filter(|kept| !changed && kept.run == run) {
            kept.text = change(&kept.text);
            changed = true;
        }
        changed
    }

    /// Leaves the message as it was and puts the thread's own words back.
    pub fn cancel_queued_edit(&mut self) {
        if self.queued_edit().is_none_or(|edit| edit.saving) || self.is_saving_keys() {
            return;
        }
        if let Some(edit) = self.take_queued_edit() {
            self.leave_quotes();
            self.set_message_words(edit.aside);
        }
    }

    /// The thread's own words go back into the field, also while the edit is being saved: the
    /// screen is replaced, and what the field holds goes with the thread.
    pub(super) fn end_queued_edit(&mut self) {
        if let Some(edit) = self.take_queued_edit() {
            self.leave_quotes();
            self.set_message_words(edit.aside);
        }
    }

    /// What Send does while a queued message is edited.
    pub(super) fn save_queued_edit(&mut self) {
        let text = self.message_to_send();
        let Some(edit) = self.queued_edit().filter(|edit| !edit.saving) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        if text == edit.original.trim() {
            self.cancel_queued_edit();
            return;
        }
        let run = edit.run.clone();
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let id = self.new_id("command");
        let command = queue::edit(&id, &thread, &run, &text);
        if let Some(edit) = self.queued_edit_mut() {
            edit.saving = true;
        }
        self.notice = None;
        self.call(Call::command(command), move |main, answer| {
            let edit = main.turns.edits.get_mut(&thread);
            let Some(edit) = edit.filter(|edit| edit.run == run) else {
                return;
            };
            edit.saving = false;
            if answer.is_err() {
                main.say(Some(&thread), "Could not save the edited queued message.");
                return;
            }
            let shown = main.thread_id() == Some(thread.as_str());
            // While another thread is open the edit's words are kept beside its field.
            let words = if shown {
                main.message_words()
            } else {
                main.turns.edits[&thread].aside.clone()
            };
            if writing::as_sent(&words).trim() != text {
                // What was typed while it was saved stays, to be saved again.
                if let Some(edit) = main.turns.edits.get_mut(&thread) {
                    edit.original = text;
                }
                if shown {
                    let said = "The earlier edit was saved. Review your newer changes and save \
                                again.";
                    main.notice = Some(said.to_owned());
                }
            } else if shown {
                main.end_queued_edit();
            } else {
                // Saved while another thread is open: its own words are still in the drafts.
                main.turns.edits.remove(&thread);
            }
        });
    }

    /// Puts the field's text aside and takes the other one, for the thread of the edit: when it
    /// is left and when it is come back to.
    pub(super) fn swap_queued_edit(&mut self) {
        if self.editing_queued().is_none() {
            return;
        }
        let shown = self.draft_words();
        let kept = self.queued_edit_mut();
        let Some(taken) = kept.map(|edit| std::mem::replace(&mut edit.aside, shown)) else {
            return;
        };
        self.set_draft_words(&taken);
    }

    /// The message started or was taken away from elsewhere: what was written anew is kept if
    /// the field has nothing of its own, and said to be lost if not.
    pub(super) fn watch_queued_edit(&mut self) {
        self.restore_queued_edit();
        let gone = self.queued_edit().is_some_and(|edit| {
            let open = self.thread_id();
            let thread = self
                .thread()
                .filter(|thread| Some(thread.id.as_str()) == open);
            !edit.saving
                && thread.is_some_and(|thread| {
                    thread.loaded && thread.queued.iter().all(|one| one.run != edit.run)
                })
        });
        if !gone {
            return;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(edit) = self.take_queued_edit() else {
            return;
        };
        let changed = self.message_words().trim() != edit.original.trim();
        if changed && edit.aside.is_empty() {
            self.lost_queued_edit(&thread, true);
            return;
        }
        self.set_message_words(edit.aside);
        if changed {
            self.lost_queued_edit(&thread, false);
        }
    }

    /// The web app's message of an edit whose queued message is gone.
    fn lost_queued_edit(&mut self, thread: &str, kept: bool) {
        let row = self.view.shell.thread(thread);
        let of = row.map_or_else(String::new, |row| format!(" in “{}”", row.title));
        let fate = if kept {
            "kept in the composer"
        } else {
            "discarded"
        };
        let title = "Queued message is no longer queued";
        let notice = if kept {
            Notice::info(title)
        } else {
            Notice::warning(title)
        };
        self.notify(notice.text(format!("Your unsaved edit{of} was {fate}.")));
    }

    /// "Send now": into the turn that runs, or with nothing running as a turn of its own.
    pub fn send_queued(&mut self, run: &str) {
        if self.missing_folder().is_some() {
            return;
        }
        let Some(thread) = self.thread() else {
            return;
        };
        let active = thread
            .runs
            .iter()
            .any(|run| run.status == RunStatus::Running);
        if active {
            self.queued(run, true);
            return;
        }
        let thread = thread.id.clone();
        let id = self.new_id("command");
        self.queue_command(
            queue::start(&id, &thread, run),
            "Could not send queued message",
        );
    }

    /// One place up or down the queue.
    pub fn move_queued(&mut self, run: &str, down: bool) {
        let Some(thread) = self.thread() else {
            return;
        };
        let runs: Vec<&str> = thread.queued.iter().map(|one| one.run.as_str()).collect();
        let at = runs.iter().position(|one| *one == run);
        let Some(before) = at.and_then(|at| queue::moved(&runs, at, down)) else {
            return;
        };
        let (thread, before) = (thread.id.clone(), before.map(str::to_owned));
        let id = self.new_id("command");
        let command = queue::reorder(&id, &thread, run, before.as_deref());
        self.queue_command(command, "Could not move the queued message");
    }

    /// The line of the agent's task list over the message field. A turn that is over loses it
    /// while the next message is on its way.
    #[must_use]
    pub fn task_line(&self) -> Option<&TaskLine> {
        let thread = self.thread()?;
        let line = thread.task_line.as_ref()?;
        (!line.settled || self.sending_words(&thread.id).next().is_none()).then_some(line)
    }

    /// Whether the line's list stands open.
    #[must_use]
    pub fn task_line_is_open(&self, plan: &str) -> bool {
        self.turns.task_line_open.as_deref() == Some(plan)
    }

    pub fn toggle_task_line(&mut self, plan: &str) {
        self.turns.task_line_open = (!self.task_line_is_open(plan)).then(|| plan.to_owned());
    }

    /// The queued message being dragged and the place it would be dropped at.
    #[must_use]
    pub fn dragged_queued(&self) -> Option<(&str, usize)> {
        let (run, to) = self.turns.queue_drag.as_ref()?;
        Some((run, *to))
    }

    /// Shows the queued message at place `to` while it is dragged there.
    pub fn drag_queued(&mut self, run: &str, to: usize) {
        self.turns.queue_drag = Some((run.to_owned(), to));
    }

    /// Ends a drag: with `keep` the message is moved to where it was shown.
    pub fn drop_queued(&mut self, keep: bool) {
        let Some((run, to)) = self.turns.queue_drag.take().filter(|_| keep) else {
            return;
        };
        let Some(thread) = self.thread() else {
            return;
        };
        let runs: Vec<&str> = thread.queued.iter().map(|one| one.run.as_str()).collect();
        let at = runs.iter().position(|one| *one == run);
        let Some(before) = at.and_then(|at| queue::dropped(&runs, at, to)) else {
            return;
        };
        let (thread, before) = (thread.id.clone(), before.map(str::to_owned));
        let id = self.new_id("command");
        let command = queue::reorder(&id, &thread, &run, before.as_deref());
        self.queue_command(command, "Could not move the queued message");
    }

    fn queue_command(&mut self, command: Value, failed: &'static str) {
        self.notice = None;
        self.call(Call::command(command), move |main, answer| {
            if let Err(refusal) = answer {
                main.notify(Notice::error(failed).text(refusal.text));
            }
        });
    }

    fn plan_text(&self, id: &str) -> Option<&str> {
        self.rows.iter().find_map(|entry| match &entry.row {
            Row::Item(item) if item.id == id => match &item.kind {
                Kind::Plan { text, .. } => Some(text.as_str()),
                _ => None,
            },
            _ => None,
        })
    }

    pub fn open_plan_menu(&mut self, id: &str) {
        let same = self.turns.plan_menu.as_deref() == Some(id);
        self.turns.plan_menu = (!same).then(|| id.to_owned());
    }

    /// What "Copy to clipboard" copies; the list is closed.
    pub fn take_plan_to_copy(&mut self) -> Option<String> {
        let id = self.turns.plan_menu.take()?;
        self.plan_text(&id).map(plan::export)
    }

    pub fn download_plan(&mut self, folder: &Path) {
        let Some(id) = self.turns.plan_menu.take() else {
            return;
        };
        let Some(text) = self.plan_text(&id) else {
            return;
        };
        let said = match write_new(
            folder,
            &plan::file_name(text),
            plan::export(text).as_bytes(),
        ) {
            Ok(path) => (format!("Downloaded to {}", path.display()), false),
            Err(error) => (format!("Could not download plan: {error}"), true),
        };
        self.plan_said(id, said);
    }

    fn workspace(&self) -> Option<&str> {
        let cwd = self.thread_row().map(|row| row.cwd.as_str())?;
        (!cwd.is_empty()).then_some(cwd)
    }

    /// Whether "Save to workspace" has somewhere to save.
    #[must_use]
    pub fn can_save_plan(&self) -> bool {
        self.workspace().is_some()
    }

    pub fn ask_where_to_save_plan(&mut self) {
        let Some(id) = self.turns.plan_menu.take() else {
            return;
        };
        let (Some(root), Some(text)) = (self.workspace(), self.plan_text(&id)) else {
            return;
        };
        let name = plan::file_name(text);
        let path = self.turns.saved_paths.get(&id).unwrap_or(&name);
        self.turns.plan_save = Some(PlanSave {
            path: TextEdit::new(path.as_str()),
            item: id,
            root: root.to_owned(),
            contents: plan::export(text),
            name,
            saving: false,
            error: None,
        });
    }

    /// Not while the file is written.
    pub fn close_plan_save(&mut self) {
        if self
            .turns
            .plan_save
            .as_ref()
            .is_some_and(|save| !save.saving)
        {
            self.turns.plan_save = None;
        }
    }

    pub fn save_plan(&mut self) {
        let Some(save) = &mut self.turns.plan_save else {
            return;
        };
        if save.saving {
            return;
        }
        let path = save.path.text.trim().to_owned();
        if path.is_empty() {
            save.error = Some("Enter a workspace path".to_owned());
            return;
        }
        save.saving = true;
        save.error = None;
        let payload = plan::write_file(&save.root, &path, &save.contents);
        let item = save.item.clone();
        let typed = save.path.text.to_string();
        self.turns.saved_paths.insert(item.clone(), typed);
        self.call(
            Call::change("projects.writeFile", payload),
            move |main, answer| main.plan_saved(&item, answer),
        );
    }

    fn plan_saved(&mut self, item: &str, answer: Result<Value, talia_native_client::Refusal>) {
        // One save at a time: the question stays open until the answer is here.
        match answer {
            Ok(saved) => {
                self.turns.plan_save = None;
                let path = saved["relativePath"].as_str().unwrap_or_default();
                let words = format!("Plan saved to workspace: {path}");
                self.plan_said(item.to_owned(), (words, false));
            }
            Err(refusal) => {
                if let Some(save) = &mut self.turns.plan_save {
                    save.saving = false;
                    save.error = Some(format!("Could not save plan. {}", refusal.text));
                }
            }
        }
    }

    fn plan_said(&mut self, item: String, said: (String, bool)) {
        self.turns.plan_said.insert(item, said);
        self.refold();
    }
}
