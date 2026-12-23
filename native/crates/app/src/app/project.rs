//! The projects there are: the sidebar's menu of them, a project's name, and removing it.

use crate::app::notices::Notice;
use rune::TextEdit;
use talia_native_client::places::clones::{self, Phase, ProjectClone};
use talia_native_client::places::projects;
use talia_native_client::places::removal::{Removal, removal};
use talia_native_client::time::Millis;
use talia_native_client::wire;
use talia_native_client::{Call, Follow, NOT_CONNECTED, NOT_REACHED, News};

use super::Main;

/// How long the question stands before an agreement to it counts.
const READING: Millis = 500;

/// The dialog of one project.
pub struct Editing {
    pub project: String,
    pub name: TextEdit,
    /// The name the server has, or was last sent and has not refused.
    saved: String,
    /// The question, while the user is asked whether to remove it.
    pub removing: Option<Removal>,
    /// When it was asked.
    asked: Millis,
    /// The server is removing it.
    pub busy: bool,
    pub error: Option<String>,
}

impl Main {
    pub fn toggle_projects(&mut self) {
        self.places.menu = !self.places.menu;
    }

    pub fn close_projects(&mut self) {
        self.places.menu = false;
    }

    /// Opens the dialog of a project.
    pub fn edit_project(&mut self, id: &str) {
        let found = self.view.shell.projects.iter().find(|one| one.id == id);
        let Some(title) = found.map(|one| one.title.clone()) else {
            return;
        };
        self.places.menu = false;
        self.close_icon_picker();
        self.places.editing = Some(Editing {
            project: id.to_owned(),
            name: TextEdit::new(&title),
            saved: title,
            removing: None,
            asked: 0,
            busy: false,
            error: None,
        });
    }

    /// The dialog and its project, while the list has it.
    #[must_use]
    pub fn edited(&self) -> Option<(&Editing, &wire::Project)> {
        let editing = self.places.editing.as_ref()?;
        let mut projects = self.view.shell.projects.iter();
        let project = projects.find(|one| one.id == editing.project)?;
        Some((editing, project))
    }

    /// Gives the project the written name, if that is another one.
    pub fn save_project_name(&mut self) {
        let Some(editing) = &mut self.places.editing else {
            return;
        };
        let title = editing.name.text.trim().to_owned();
        if title.is_empty() {
            editing.name.replace_text(editing.saved.clone());
            self.notify(Notice::warning("Project title cannot be empty"));
            return;
        }
        if title == editing.saved {
            return;
        }
        editing.saved.clone_from(&title);
        let project = editing.project.clone();
        let command = self.new_id("command");
        let call = projects::rename(&command, &project, &title);
        self.call(call, move |main, answer| {
            if let Err(refusal) = answer {
                main.rename_refused(&project, &title);
                main.notify(Notice::error("Failed to rename project").text(refusal.text));
            }
        });
    }

    /// The name was not taken: the same one can be sent again.
    fn rename_refused(&mut self, project: &str, title: &str) {
        let mut projects = self.view.shell.projects.iter();
        let has = projects.find(|one| one.id == project);
        let has = has.map(|one| one.title.clone());
        if let Some(editing) = &mut self.places.editing
            && editing.project == project
            && editing.saved == title
            && let Some(has) = has
        {
            editing.saved = has;
        }
    }

    /// Leaving the dialog keeps what was written, as leaving the web app's field does. A removal
    /// that was sent cannot be called back, so the dialog stays until the server has answered.
    pub fn close_project(&mut self) {
        if self.places.editing.as_ref().is_some_and(|one| one.busy) {
            return;
        }
        self.save_project_name();
        self.places.editing = None;
    }

    /// Escape takes back one thing: the question, what was written, the dialog.
    pub fn escape_project(&mut self) {
        let Some(editing) = &mut self.places.editing else {
            return;
        };
        if editing.busy {
            return;
        }
        if editing.removing.take().is_some() {
            return;
        }
        if self.favicons.picker.take().is_some() {
            return;
        }
        if *editing.name.text == *editing.saved {
            self.places.editing = None;
        } else {
            editing.name.replace_text(editing.saved.clone());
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
                self.renew_icon(&project);
            }
            self.places.clones = read;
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
        self.edit_project(&project);
        self.ask_removal(now);
    }

    pub fn ask_removal(&mut self, now: Millis) {
        let Some(editing) = &mut self.places.editing else {
            return;
        };
        editing.removing = removal(&self.view.shell, &editing.project);
        editing.asked = now;
        editing.error = None;
    }

    pub fn keep_project(&mut self) {
        if let Some(editing) = &mut self.places.editing
            && !editing.busy
        {
            editing.removing = None;
        }
    }

    /// Closes the dialog of a removal that is under way. What comes of it is said in a notice.
    pub fn hide_project(&mut self) {
        self.places.editing = None;
    }

    /// The user agreed to the question.
    pub fn remove_project(&mut self, now: Millis) {
        let Some(editing) = &mut self.places.editing else {
            return;
        };
        // The second press of a double click has not read the question.
        if editing.busy || now - editing.asked < READING {
            return;
        }
        let Some(removal) = editing.removing.clone() else {
            return;
        };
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
                match &mut main.places.editing {
                    Some(editing) if editing.project == removal.project => {
                        editing.busy = false;
                        editing.removing = None;
                        editing.error = Some(why);
                    }
                    _ => {
                        main.notify(Notice::error(why));
                    }
                }
            }
        });
    }

    fn project_removed(&mut self, removal: &Removal) {
        let gone = &removal.project;
        let dialog = self.places.editing.as_ref();
        if dialog.is_some_and(|editing| editing.project == *gone) {
            self.places.editing = None;
        }
        let was_open = self.thread_id().is_some_and(|open| {
            removal.threads.iter().any(|thread| thread == open)
                || self.thread_row().is_some_and(|row| row.project_id == *gone)
        });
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
