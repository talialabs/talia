//! Deleting a thread: what is asked first and what is done after (`confirmAndDeleteThread`,
//! `deleteThread`). Both removals are here; what decides whether a worktree may go is in the
//! client's `threads/delete.rs`.
//!
//! Nothing is removed before the user has pressed the button that says so, and a worktree only
//! when the server has said that no other thread uses it.

use std::sync::Arc;

use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::threads::delete;

use crate::app::Main;

/// A question that is on the screen.
pub struct Asking {
    pub thread: String,
    pub step: Step,
}

pub enum Step {
    /// "Delete thread?"
    Thread { title: String },
    /// The thread is to go; its worktree, which only it uses, too?
    Worktree { path: String, project: String },
}

impl Main {
    pub(super) fn ask_delete(&mut self, row: &ThreadRow) {
        self.threads.asking = Some(Asking {
            thread: row.id.clone(),
            step: Step::Thread {
                title: row.title.clone(),
            },
        });
    }

    #[must_use]
    pub fn asking_delete(&self) -> Option<&Asking> {
        self.threads.asking.as_ref()
    }

    /// The first question was answered with no, or left: nothing happens.
    pub fn keep_thread(&mut self) {
        self.threads.asking = None;
    }

    /// The button of the first question.
    pub fn delete_confirmed(&mut self) {
        let Some(Asking {
            thread,
            step: Step::Thread { .. },
        }) = self.threads.asking.take()
        else {
            return;
        };
        let Some(row) = self.listed(&thread).map(Arc::clone) else {
            return;
        };
        if !row.worktree || !self.asks_about_worktree(&row) {
            self.delete_thread(thread, None);
            return;
        }
        let call = Call::read(
            "orchestration.getWorktreeThreadIds",
            delete::occupants(&row.cwd),
        );
        self.call(call, move |main, answer| {
            // Without an answer the folder stays; with another question on the screen too.
            let orphaned = answer.is_ok_and(|answer| main.orphans(&row.cwd, &thread, &answer));
            if orphaned && main.threads.asking.is_none() {
                main.threads.asking = Some(Asking {
                    thread,
                    step: Step::Worktree {
                        path: row.cwd.clone(),
                        project: row.root.clone(),
                    },
                });
            } else {
                main.delete_thread(thread, None);
            }
        });
    }

    /// The answer to the second question; leaving it is a no. The thread goes either way.
    pub fn answer_worktree(&mut self, remove: bool) {
        let Some(asking) = self.threads.asking.take() else {
            return;
        };
        let Step::Worktree { path, project } = asking.step else {
            return;
        };
        self.delete_thread(asking.thread, remove.then_some((project, path)));
    }

    /// Not where the server's own rule removes them, nor for a thread without a project.
    fn asks_about_worktree(&self, row: &ThreadRow) -> bool {
        let config = self.server_config().value();
        !delete::removed_by_server(config, &row.project_id) && !delete::scratch(config, &row.root)
    }

    fn orphans(&self, worktree: &str, thread: &str, answer: &Value) -> bool {
        let projects = self.view.shell.projects.iter();
        let projects = projects.map(|project| project.workspace_root.as_str());
        delete::orphaned(worktree, thread, answer, projects)
    }

    fn delete_thread(&mut self, thread: String, worktree: Option<(String, String)>) {
        let Some(row) = self.listed(&thread).map(Arc::clone) else {
            return;
        };
        let open = self.thread_id() == Some(thread.as_str());
        // Where the user goes from the open thread: the next in the list, else the one above.
        let next = open.then(|| self.beside(&thread)).flatten();
        let command = self.new_id("command");
        let payload = delete::delete(&command, &thread);
        self.call(Call::command(payload), move |main, answer| {
            if let Err(refusal) = answer {
                main.notice = Some(format!("Failed to delete thread. {}", refusal.text));
                return;
            }
            main.drafts.remove(&thread);
            main.field.forget(&thread);
            if let Some((project, path)) = worktree {
                main.remove_worktree(thread.clone(), project, path);
            }
            // Unless the user has gone elsewhere since.
            if !open || main.thread_id() != Some(&thread) {
                return;
            }
            match next {
                Some(next) => main.open_thread(&next),
                None => main.new_thread_in(&row.project_id),
            }
        });
    }

    /// Asks the server once more who uses the folder, since another thread may have joined it
    /// while the question was open, and removes it only if still nobody does.
    fn remove_worktree(&mut self, thread: String, project: String, path: String) {
        let call = Call::read(
            "orchestration.getWorktreeThreadIds",
            delete::occupants(&path),
        );
        self.call(call, move |main, answer| {
            if !answer.is_ok_and(|answer| main.orphans(&path, &thread, &answer)) {
                return;
            }
            let payload = delete::remove_worktree(&project, &path);
            let call = Call::change("vcs.removeWorktree", payload);
            main.call(call, move |main, answer| {
                if let Err(refusal) = answer {
                    main.notice = Some(format!(
                        "Failed to delete worktree. Could not remove {}. {}",
                        delete::worktree_name(&path),
                        refusal.text
                    ));
                }
            });
        });
    }

    fn beside(&self, id: &str) -> Option<String> {
        let shown: Vec<&str> = { self.view.shell.threads.iter() }
            .filter(|row| row.section == Section::Active)
            .map(|row| row.id.as_str())
            .collect();
        let at = shown.iter().position(|one| *one == id)?;
        let next = shown.get(at + 1);
        let next = next.or_else(|| at.checked_sub(1).and_then(|before| shown.get(before)));
        next.map(|one| (*one).to_owned())
    }
}
