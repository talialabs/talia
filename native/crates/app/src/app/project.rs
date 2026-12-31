//! The projects there are: the sidebar's menu of them, and removing one.

use crate::app::notices::Notice;
use talia_native_client::places::clones::{self, Phase, ProjectClone};
use talia_native_client::places::removal::{Removal, removal};
use talia_native_client::time::Millis;
use talia_native_client::wire;
use talia_native_client::{Call, Follow, NOT_CONNECTED, NOT_REACHED, News};

use super::Main;

/// How long the question stands before a press of the pointer agrees to it.
const READING: Millis = 500;

/// The question before a project goes.
pub struct Editing {
    pub removing: Removal,
    /// When it was asked.
    asked: Millis,
    /// The server is removing it.
    pub busy: bool,
}

impl Main {
    pub fn toggle_projects(&mut self) {
        self.places.menu = !self.places.menu;
    }

    pub fn close_projects(&mut self) {
        self.places.menu = false;
    }

    /// The question and its project, while the list has it.
    #[must_use]
    pub fn edited(&self) -> Option<(&Editing, &wire::Project)> {
        let editing = self.places.editing.as_ref()?;
        let mut projects = self.view.shell.projects.iter();
        let project = projects.find(|one| one.id == editing.removing.project)?;
        Some((editing, project))
    }

    /// Escape takes the question back. A removal that was sent cannot be called back.
    pub fn keep_project(&mut self) {
        if self.places.editing.as_ref().is_some_and(|one| !one.busy) {
            self.places.editing = None;
        }
    }

    /// Follows the server's clones from now on: every new connection asks again.
    pub fn watch_clones(&mut self) {
        let follow = Follow::always(clones::SUBSCRIBE, serde_json::json!({}));
        self.follow(follow, |main, news| {
            if let News::Values(lists) = news {
                main.cloned(&lists);
            }
        });
    }

    /// Takes what the clones' stream says. Scenes and tests give their own.
    pub fn cloned(&mut self, lists: &[serde_json::Value]) {
        if let Some(read) = clones::read(lists) {
            // A cloned project is there before its files, so its icon is asked for again when
            // the clone moves on.
            let moved: Vec<String> = { read.iter() }
                .filter(|one| {
                    let mut before = self.places.clones.iter();
                    before
                        .find(|held| held.project_id == one.project_id)
                        .is_none_or(|held| held.phase != one.phase)
                })
                .map(|one| one.project_id.clone())
                .collect();
            for project in moved {
                self.stale_project_picture(&project);
            }
            self.places.clones = read;
            self.handoff.clones_heard = self.handoff.connections;
        }
    }

    /// The clone of the open thread's project, while it is not done.
    #[must_use]
    pub fn open_clone(&self) -> Option<&ProjectClone> {
        let project = &self.thread_row()?.project_id;
        let mut clones = self.places.clones.iter();
        clones.find(|one| one.project_id == *project && one.phase != Phase::Done)
    }

    pub fn cancel_clone(&mut self) {
        if let Some(project) = self.open_clone().map(|one| one.project_id.clone()) {
            self.act_on_clone(&project, clones::cancel, "Failed to cancel clone");
        }
    }

    pub fn retry_clone(&mut self) {
        if let Some(project) = self.open_clone().map(|one| one.project_id.clone()) {
            self.act_on_clone(&project, clones::retry, "Failed to retry clone");
        }
    }

    pub(super) fn act_on_clone(
        &mut self,
        project: &str,
        call: fn(&str) -> Call,
        failed: &'static str,
    ) {
        self.call(call(project), move |main, answer| {
            if let Err(refusal) = answer {
                main.notify(Notice::error(failed).text(refusal.text));
            }
        });
    }

    /// The project of the clone that did not arrive goes, once the user has agreed.
    pub fn remove_clone(&mut self, now: Millis) {
        let Some(project) = self.open_clone().map(|one| one.project_id.clone()) else {
            return;
        };
        self.ask_removal(&project, now);
    }

    /// Asks whether the project is to be removed, with its threads.
    pub fn ask_removal(&mut self, id: &str, now: Millis) {
        let config = self.server_config().value();
        let Some(removing) = removal(&self.view.shell, config, id) else {
            return;
        };
        self.places.menu = false;
        self.places.editing = Some(Editing {
            removing,
            asked: now,
            busy: false,
        });
    }

    /// Closes the dialog of a removal that is under way. What comes of it is said in a notice.
    pub fn hide_project(&mut self) {
        self.places.editing = None;
    }

    /// The question has stood for a moment: the second press of a double click has not read it.
    pub(crate) fn removal_is_read(&self, now: Millis) -> bool {
        let editing = self.places.editing.as_ref();
        editing.is_some_and(|one| now - one.asked >= READING)
    }

    /// The user agreed to the question.
    pub fn remove_project(&mut self) {
        let Some(editing) = &mut self.places.editing else {
            return;
        };
        if editing.busy {
            return;
        }
        let removal = editing.removing.clone();
        editing.busy = true;
        let command = self.new_id("command");
        self.call(removal.call(&command), move |main, answer| match answer {
            Ok(_) => main.project_removed(&removal),
            Err(refusal) => {
                let why = if refusal.tag != NOT_REACHED {
                    format!("Failed to remove \"{}\": {}", removal.title, refusal.text)
                } else if refusal.text == NOT_CONNECTED {
                    "Not connected; the project was not removed".to_owned()
                } else {
                    "No answer; the project may have been removed".to_owned()
                };
                let dialog = main.places.editing.as_ref();
                if dialog.is_some_and(|one| one.removing.project == removal.project) {
                    main.places.editing = None;
                }
                main.notify(Notice::error(why));
            }
        });
    }

    fn project_removed(&mut self, removal: &Removal) {
        let gone = &removal.project;
        let dialog = self.places.editing.as_ref();
        if dialog.is_some_and(|one| one.removing.project == *gone) {
            self.places.editing = None;
        }
        let was_open = self.thread_id().is_some_and(|open| {
            removal.threads.iter().any(|thread| thread == open)
                || self.thread_row().is_some_and(|row| row.project_id == *gone)
        });
        // A recording for a thread that goes with the project has nowhere to go.
        if let Some(thread) = self.dictation.thread().map(str::to_owned)
            && (removal.threads.contains(&thread)
                || (self.view.shell.thread(&thread).map(|row| &**row))
                    .or_else(|| self.threads.row(&thread))
                    .is_some_and(|row| row.project_id == *gone))
        {
            self.drop_recording_of(&thread);
        }
        self.drop_drafts_of(gone);
        if !was_open {
            return;
        }
        // To a thread that stays, else to a new one of another project.
        let mut threads = self.view.shell.threads.iter();
        let next = threads
            .find(|row| row.listed && row.project_id != *gone && !removal.threads.contains(&row.id))
            .map(|row| row.id.clone());
        let mut others = self.view.shell.projects.iter();
        let other = others.find(|one| one.id != *gone).map(|one| one.id.clone());
        match (next, other) {
            (Some(thread), _) => self.open_thread(&thread),
            (None, Some(project)) => self.new_thread_in(&project),
            (None, None) => {
                self.new_tab();
                self.leave_thread();
            }
        }
    }
}
