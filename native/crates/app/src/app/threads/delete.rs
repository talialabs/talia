//! Deleting a thread: what is asked first and what is done after (`confirmAndDeleteThread`,
//! `deleteThread`). Both removals are here; what decides whether a worktree may go is in the
//! client's `threads/delete.rs`.
//!
//! Nothing is removed before the user has pressed the button that says so, and a worktree only
//! when the server has said that nobody else uses it. No end is silent: what was not done, or may
//! not have been, is said.

use crate::app::notices::Notice;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_native_client::commits::refusal_words;
use talia_native_client::notices::undo::Claim;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::threads::delete;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use crate::app::Main;

/// Seconds after a question came up in which no button of it answers: the second press of a double
/// click must not.
const DOUBLE_CLICK: f64 = 0.5;

/// How long a question before a removal waits for its answer.
const ASKED_WITHIN: Duration = Duration::from_secs(15);

/// A question that is on the screen.
pub struct Asking {
    /// The thread as it was when the deletion was asked for.
    pub row: Arc<ThreadRow>,
    pub step: Step,
    /// When its card came up, by the window's clock.
    shown: Option<f64>,
}

pub enum Step {
    /// "Delete thread?" `also`: how many side chats and subagent threads go with it, once the
    /// server has said.
    Thread { also: Option<usize> },
    /// The thread is to go; its worktree, which only it uses, too? `along`: the threads that go
    /// with it.
    Worktree { along: Vec<String> },
    /// "Delete 3 threads?"
    Several { count: usize, whose: Option<String> },
    /// "Archive thread?". It removes nothing, and is asked in the same way only where the user
    /// wants to be asked.
    Archive,
    /// "Unpin thread?", of one or of the `count` selected. It removes nothing, and is asked in
    /// the same way only where the user wants to be asked.
    Unpin { count: Option<usize> },
}

impl Asking {
    fn new(row: Arc<ThreadRow>, step: Step) -> Self {
        Self {
            row,
            step,
            shown: None,
        }
    }
}

/// A question whose answer goes on to remove something. It is asked once: asked again on a later
/// connection, its answer would delete long after the button was pressed.
fn asked_once(method: &'static str, payload: Value) -> Call {
    Call::change(method, payload).within(ASKED_WITHIN)
}

fn kept(path: &str, why: &str) -> String {
    let name = delete::worktree_name(path);
    format!("The worktree {name} was kept: {why}")
}

impl Main {
    pub(in crate::app) fn ask_delete(&mut self, row: &Arc<ThreadRow>) {
        if self.is_deleting(&row.id) {
            return;
        }
        let asked = Asking::new(Arc::clone(row), Step::Thread { also: None });
        self.threads.asking = Some(asked);
        // Switched off, the thread goes at once; its worktree is asked about all the same.
        if !self.device().on("confirmThreadDelete") {
            self.delete_confirmed();
            return;
        }
        // The question says what else goes, as soon as the server has said.
        let thread = row.id.clone();
        let call = Call::read("orchestration.getThreadFamily", delete::family_of(&thread));
        self.call(call, move |main, answer| {
            let count = answer
                .is_ok()
                .then(|| main.goes_along(&answer, &thread).len());
            if let Some(asking) = &mut main.threads.asking
                && asking.row.id == thread
                && let Step::Thread { also } = &mut asking.step
            {
                *also = count;
            }
        });
    }

    pub(in crate::app) fn ask_archive(&mut self, row: Arc<ThreadRow>) {
        self.threads.asking = Some(Asking::new(row, Step::Archive));
    }

    /// The button of "Archive thread?".
    pub fn archive_confirmed(&mut self) {
        if let Some(Asking {
            row,
            step: Step::Archive,
            ..
        }) = self.threads.asking.take()
        {
            self.archive_asked(&row.id);
        }
    }

    #[must_use]
    pub fn asking_delete(&self) -> Option<&Asking> {
        self.threads.asking.as_ref()
    }

    #[must_use]
    pub fn is_deleting(&self, thread: &str) -> bool {
        self.threads.deleting.contains(thread)
    }

    pub(in crate::app) fn is_archiving(&self, thread: &str) -> bool {
        self.threads.archiving.contains(thread)
    }

    /// The question's card came up.
    pub fn question_shown(&mut self, clock: f64) {
        if let Some(asking) = &mut self.threads.asking {
            asking.shown = Some(clock);
        }
    }

    /// Whether a button of the question answers: not until a double click would be over.
    #[must_use]
    pub fn takes_an_answer(&self, clock: f64, double_click: f64) -> bool {
        let shown = self.threads.asking.as_ref().and_then(|asking| asking.shown);
        shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
    }

    /// The first question was answered with no, or left: nothing happens.
    pub fn keep_thread(&mut self) {
        self.threads.asking = None;
    }

    /// The button of the first question.
    pub fn delete_confirmed(&mut self) {
        let Some(Asking {
            row,
            step: Step::Thread { .. },
            ..
        }) = self.threads.asking.take()
        else {
            return;
        };
        self.delete_asked(row);
    }

    pub(in crate::app) fn ask_unpin(&mut self, row: Arc<ThreadRow>, count: Option<usize>) {
        self.threads.asking = Some(Asking::new(row, Step::Unpin { count }));
    }

    /// The button of "Unpin thread?" about one thread.
    pub fn unpin_confirmed(&mut self) {
        if let Some(Asking {
            row,
            step: Step::Unpin { count: None },
            ..
        }) = self.threads.asking.take()
        {
            self.unpin_asked(&row.id);
        }
    }

    pub(in crate::app) fn take_question_about_unpinning_several(&mut self) -> bool {
        let step = self.threads.asking.as_ref().map(|asking| &asking.step);
        let several = matches!(step, Some(Step::Unpin { count: Some(_) }));
        if several {
            self.threads.asking = None;
        }
        several
    }

    pub(in crate::app) fn ask_about_several(
        &mut self,
        first: Arc<ThreadRow>,
        count: usize,
        whose: Option<String>,
    ) {
        self.threads.asking = Some(Asking::new(first, Step::Several { count, whose }));
    }

    pub(in crate::app) fn take_question_about_several(&mut self) -> bool {
        let step = self.threads.asking.as_ref().map(|asking| &asking.step);
        let several = matches!(step, Some(Step::Several { .. }));
        if several {
            self.threads.asking = None;
        }
        several
    }

    /// Deletes a thread the user has said yes to, and asks about its worktree first.
    pub(in crate::app) fn delete_asked(&mut self, row: Arc<ThreadRow>) {
        // The thread as it is now, not as it was at the first press: it may have moved to another
        // folder, or been unarchived.
        let listed = self.view.shell.thread(&row.id);
        let now = listed.or_else(|| self.archive.entry(&row.id).map(|entry| &entry.row));
        let Some(row) = now.map(Arc::clone) else {
            // Nothing is known of it any more, so nothing of its folder is touched.
            self.delete_thread(row, None, None);
            return;
        };
        if !row.worktree || !self.asks_about_worktree(&row) {
            self.delete_thread(row, None, None);
            return;
        }
        // From here on the row says that it is going.
        self.threads.deleting.insert(row.id.clone());
        let call = asked_once("orchestration.getThreadFamily", delete::family_of(&row.id));
        self.call(call, move |main, answer| {
            if let Err(refusal) = &answer
                && refusal.tag == NOT_REACHED
            {
                main.not_deleted(&row.id, &refusal.text);
                return;
            }
            // Not knowing them, those in the folder count as others and it stays.
            let along = main.goes_along(&answer, &row.id);
            main.ask_about_worktree(row, along);
        });
    }

    /// The side chats and subagents that are deleted with the thread: those the server names,
    /// if it answered, and the archived ones, which it does not.
    fn goes_along(&self, answer: &Result<Value, Refusal>, thread: &str) -> Vec<String> {
        let none = Value::Null;
        let answer = answer.as_ref().unwrap_or(&none);
        delete::goes_along(answer, thread, self.archived_hanging(thread))
    }

    fn ask_about_worktree(&mut self, row: Arc<ThreadRow>, along: Vec<String>) {
        let call = asked_once(
            "orchestration.getWorktreeThreadIds",
            delete::occupants(&row.cwd),
        );
        self.call(call, move |main, answer| match answer {
            // Only questions were sent: nothing is deleted on a connection that did not answer.
            Err(refusal) if refusal.tag == NOT_REACHED => {
                main.not_deleted(&row.id, &refusal.text);
            }
            // A server that will not say: the folder stays.
            Err(refusal) => {
                let why = format!("it is not known who else uses it. {}", refusal.text);
                let note = kept(&row.cwd, &why);
                main.delete_thread(row, None, Some(note));
            }
            Ok(answer)
                if !delete::names(&answer, &row.id) || !main.orphans(&row, &along, &answer) =>
            {
                main.delete_thread(row, None, None);
            }
            // Another question is on the screen.
            Ok(_) if main.threads.asking.is_some() => {
                let note = kept(&row.cwd, "another question was open.");
                main.delete_thread(row, None, Some(note));
            }
            Ok(_) => main.threads.asking = Some(Asking::new(row, Step::Worktree { along })),
        });
    }

    fn not_deleted(&mut self, thread: &str, why: &str) {
        self.threads.deleting.remove(thread);
        if self.deletion_ended(thread, Some(why)) {
            return;
        }
        // The line above the composer of a server that is not shown is not seen.
        if self.aside {
            self.notify(Notice::error("The thread was not deleted").text(why));
            return;
        }
        self.notice = Some(format!("The thread was not deleted. {why}"));
    }

    /// The answer to the second question; leaving it is a no. The thread goes either way.
    pub fn answer_worktree(&mut self, remove: bool) {
        let Some(asking) = self.threads.asking.take() else {
            return;
        };
        let Step::Worktree { along } = asking.step else {
            return;
        };
        self.delete_thread(asking.row, remove.then_some(along), None);
    }

    /// Not where the server's own rule removes them, nor for a thread without a project.
    fn asks_about_worktree(&self, row: &ThreadRow) -> bool {
        let config = self.server_config().value();
        !row.root.is_empty()
            && !delete::removed_by_server(config, &row.project_id)
            && !delete::scratch(config, &row.root)
    }

    fn orphans(&self, row: &ThreadRow, along: &[String], answer: &Value) -> bool {
        let projects = self.view.shell.projects.iter();
        let projects = projects.map(|project| project.workspace_root.as_str());
        delete::orphaned(&row.cwd, &row.id, along, answer, projects)
    }

    /// `remove`: its worktree goes afterwards, which the threads in here may have used besides it.
    /// `note`: what is said once the thread is gone.
    fn delete_thread(
        &mut self,
        row: Arc<ThreadRow>,
        remove: Option<Vec<String>>,
        note: Option<String>,
    ) {
        self.threads.deleting.insert(row.id.clone());
        self.forget_undo(
            &row.id,
            &[Claim::Settle, Claim::Snooze, Claim::Pin, Claim::Archive],
        );
        let open = self.thread_id() == Some(row.id.as_str());
        // Where the user goes from the open thread: the next in the list, else the one above.
        let next = open.then(|| self.beside(&row.id)).flatten();
        let command = self.new_id("command");
        let payload = delete::delete(&command, &row.id);
        self.call(Call::command(payload), move |main, answer| {
            main.threads.deleting.remove(&row.id);
            if let Err(refusal) = answer {
                let unknown = refusal.tag == NOT_REACHED && !refusal.never_sent();
                let said = if unknown {
                    "It is not known whether the thread was deleted"
                } else {
                    "Failed to delete thread"
                };
                let mut why = refusal.text;
                // The folder was to go after the thread, so it has not.
                if remove.is_some() {
                    let name = delete::worktree_name(&row.cwd);
                    why = format!("{why} The worktree {name} was kept.");
                }
                let told = if unknown {
                    main.deletion_unknown(&row.id, &why)
                } else {
                    main.deletion_ended(&row.id, Some(&why))
                };
                if !told {
                    main.notify(Notice::error(said).text(why));
                }
                return;
            }
            main.forget_unsent(&row.id);
            if let Some(note) = note {
                main.notify(Notice::warning(note));
            }
            // Unless the user has gone elsewhere since.
            let leaves = open && main.thread_id() == Some(&row.id);
            let (gone, project) = (row.id.clone(), row.project_id.clone());
            if let Some(along) = remove {
                main.remove_worktree(row, along);
            }
            main.deletion_ended(&gone, None);
            if !leaves {
                return;
            }
            main.keeping_picks(|main| {
                main.close_thread_tab(&gone, |main| match next {
                    Some(next) => main.open_thread(&next),
                    None => main.new_thread_in(&project),
                });
            });
        });
    }

    /// Asks the server once more who uses the folder, since another thread may have joined it
    /// while the question was open, and removes it only if still nobody does. The server is not
    /// told to force it, so it keeps a folder with changes.
    fn remove_worktree(&mut self, row: Arc<ThreadRow>, along: Vec<String>) {
        let call = asked_once(
            "orchestration.getWorktreeThreadIds",
            delete::occupants(&row.cwd),
        );
        self.call(call, move |main, answer| {
            match answer {
                Err(refusal) => {
                    let why = format!("it is not known who else uses it. {}", refusal.text);
                    main.notify(Notice::warning(kept(&row.cwd, &why)));
                    return;
                }
                Ok(answer) if !main.orphans(&row, &along, &answer) => {
                    main.notify(Notice::warning(kept(&row.cwd, "another thread uses it.")));
                    return;
                }
                Ok(_) => {}
            }
            let payload = delete::remove_worktree(&row.root, &row.cwd);
            let call = Call::change("vcs.removeWorktree", payload);
            main.call(call, move |main, answer| {
                let Err(refusal) = answer else { return };
                let name = delete::worktree_name(&row.cwd);
                let notice = if refusal.tag == NOT_REACHED && !refusal.never_sent() {
                    let said = format!("It is not known whether the worktree {name} was removed");
                    Notice::error(said).text(refusal.text)
                } else {
                    let why = refusal_words(&refusal);
                    let why = format!("Could not remove {name}. {why}");
                    Notice::error("Failed to delete worktree").text(why)
                };
                main.notify(notice);
            });
        });
    }

    fn beside(&self, id: &str) -> Option<String> {
        let shown: Vec<&str> = { self.view.shell.threads.iter() }
            .filter(|row| row.section == Section::Active)
            .filter(|row| row.id == id || !self.leaves_too(&row.id))
            .map(|row| row.id.as_str())
            .collect();
        let at = shown.iter().position(|one| *one == id)?;
        let next = shown.get(at + 1);
        let next = next.or_else(|| at.checked_sub(1).and_then(|before| shown.get(before)));
        next.map(|one| (*one).to_owned())
    }
}
