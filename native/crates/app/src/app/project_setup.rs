//! Setting up a project, the settings page "Projects": which project's page is open, what was
//! written in its name, and the changes to what it sets. The web app's `ProjectSettingsPanel` and
//! the project scope of `useScopedSettings`.

pub mod files;
pub mod folders;
pub mod picker;
mod pictures;
pub(crate) use pictures::drawn;

use rune::{Pixels, TextEdit};
use serde_json::Value;
use talia_native_client::everywhere::Change;
use talia_native_client::places::projects;
use talia_native_client::project_setup::{self as rules, Defaults, Entry};
use talia_native_client::{Call, settings, starts, wire};

use super::Main;
use super::action_copies::{self, There};
use crate::app::notices::Notice;
use crate::app::settings::Page;

#[derive(Default)]
pub struct State {
    /// The project whose page is open; none shows the list.
    open: Option<Open>,
    /// The folder without a project was asked for, to start a chat.
    asking: bool,
    /// The list has not shown that folder yet.
    wanted: Option<String>,
    pictures: pictures::Pictures,
    picker: Option<picker::Picker>,
    files: Option<files::Files>,
    places: folders::Places,
    adding: Option<folders::Adding>,
    /// An icon was sent and not answered.
    giving: bool,
    /// An archive was sent and not answered.
    organizing: bool,
    pub(super) copies: super::project_copies::State,
    /// The scripts of the page's `t3.json` are listed, to import one.
    importing: bool,
    /// The other machines that had the project when that list was opened.
    told: Vec<There>,
}

pub struct Open {
    pub project: String,
    pub name: TextEdit,
    /// The name the server has, or was last sent.
    saved: String,
    /// The last written name that was not taken here.
    refused: Option<String>,
}

impl Main {
    /// The project's page, from anywhere.
    pub fn set_up_project(&mut self, id: &str) {
        self.places.menu = false;
        self.open_settings(Page::Projects);
        self.open_project_page(id);
    }

    pub fn open_project_page(&mut self, id: &str) {
        self.leave_project_setup();
        let found = self.view.shell.projects.iter().find(|one| one.id == id);
        let Some(title) = found.map(|one| one.title.clone()) else {
            return;
        };
        self.project_setup.open = Some(Open {
            project: id.to_owned(),
            name: TextEdit::new(&title),
            saved: title,
            refused: None,
        });
        self.close_choice();
        self.look_up_project_account(id);
        self.load_project_places(id);
        self.read_offered(true);
    }

    pub fn leave_project_page(&mut self) {
        self.leave_project_setup();
        self.project_setup.open = None;
        self.close_choice();
    }

    /// Before the page that is shown goes: the written name is kept, and the page's dialogs go
    /// with it.
    pub(super) fn leave_project_setup(&mut self) {
        self.save_project_title();
        self.project_setup.picker = None;
        self.project_setup.files = None;
        self.project_setup.adding = None;
        self.project_setup.importing = false;
        if self.action_form.as_ref().is_some_and(|form| form.on_page) {
            self.action_form = None;
        }
    }

    /// The open page and its project, while the list has it.
    #[must_use]
    pub fn project_page(&self) -> Option<(&Open, &wire::Project)> {
        let open = self.project_setup.open.as_ref()?;
        let mut projects = self.view.shell.projects.iter();
        let project = projects.find(|one| one.id == open.project)?;
        Some((open, project))
    }

    pub fn project_title_mut(&mut self) -> Option<&mut TextEdit> {
        self.project_setup.open.as_mut().map(|one| &mut one.name)
    }

    /// The server keeps pins and the archive of projects; older ones drop both.
    #[must_use]
    pub fn organizes_projects(&self) -> bool {
        let capabilities = &self.server_config().value()["environment"]["capabilities"];
        capabilities["projectOrganization"] == true
    }

    #[must_use]
    pub fn importing_scripts(&self) -> bool {
        self.project_setup.importing
    }

    /// The other machines that an import could go to when that list was opened.
    pub(crate) fn told_of_import(&self) -> &[There] {
        &self.project_setup.told
    }

    /// Of those, only the ones an import still reaches.
    pub(super) fn keep_told_of_import(&mut self, reach: &[There]) {
        let told = &mut self.project_setup.told;
        told.retain(|told| reach.iter().any(|one| one.is(told)));
    }

    /// Opens or closes the list of the scripts the page's `t3.json` has.
    pub fn toggle_import_scripts(&mut self) {
        self.project_setup.importing = !self.project_setup.importing;
        if self.project_setup.importing {
            self.project_setup.told = self.actions_reach(true, true);
            self.read_offered(true);
        }
    }

    #[must_use]
    pub fn organizing_project(&self) -> bool {
        self.project_setup.organizing || self.pinning_project()
    }

    /// Puts the project away on this server, or takes that back.
    pub fn archive_project(&mut self, project: &str, on: bool) {
        self.project_setup.organizing = true;
        let call = projects::organize(&self.new_id("command"), project, "archived", on);
        self.call(call, move |main, answer| {
            main.project_setup.organizing = false;
            if let Err(refusal) = answer {
                let title = if on {
                    "Failed to archive project"
                } else {
                    "Failed to unarchive project"
                };
                main.notify(Notice::error(title).text(refusal.text));
            }
        });
    }

    /// Adding an archived project's folder again brings the project back.
    pub(super) fn bring_project_back(&mut self, project: &str) {
        let mut projects = self.view.shell.projects.iter();
        if projects.any(|one| one.id == project && one.archived) {
            self.archive_project(project, false);
        }
    }

    /// Gives the project the written name, if that is another one.
    pub fn save_project_title(&mut self) {
        let Some(open) = &mut self.project_setup.open else {
            return;
        };
        let title = open.name.text.trim().to_owned();
        if title == open.saved {
            return;
        }
        if title.is_empty() {
            open.name.replace_text(open.saved.clone());
            self.notify(Notice::warning("Project title cannot be empty"));
            return;
        }
        open.saved.clone_from(&title);
        open.refused = None;
        let project = open.project.clone();
        self.rename_project_to(&project, &title);
    }

    /// The name was not taken: the same one can be sent again.
    pub(super) fn rename_refused(&mut self, project: &str, title: &str) {
        let mut projects = self.view.shell.projects.iter();
        let has = projects.find(|one| one.id == project);
        let has = has.map(|one| one.title.clone());
        if let Some(open) = &mut self.project_setup.open
            && open.project == project
            && open.saved == title
            && let Some(has) = has
        {
            open.saved = has;
            open.refused = Some(title.to_owned());
        }
    }

    /// The written name that is in the field and that the server does not have.
    #[must_use]
    pub fn unsaved_title(&self) -> Option<&str> {
        let (open, project) = self.project_page()?;
        let refused = open.refused.as_deref()?;
        let stands = open.name.text.trim() == refused && project.title != refused;
        stands.then_some(refused)
    }

    /// The name in the field goes to every machine that has the project, also where it is the one
    /// that is saved here.
    pub fn use_title_everywhere(&mut self) {
        let Some(open) = &mut self.project_setup.open else {
            return;
        };
        let title = open.name.text.trim().to_owned();
        if title != open.saved {
            self.save_project_title();
            return;
        }
        open.refused = None;
        let project = open.project.clone();
        self.rename_project_to(&project, &title);
    }

    /// The folder without a project gets its own name back.
    pub fn reset_scratch_title(&mut self) {
        let Some(open) = &mut self.project_setup.open else {
            return;
        };
        open.name.replace_text(rules::NO_PROJECT.to_owned());
        self.save_project_title();
    }

    /// The picture the server found for the project, once it is here.
    #[must_use]
    pub fn project_picture(&self, project: &wire::Project) -> Option<&Pixels> {
        self.project_setup.pictures.of(project)
    }

    /// What the project sets instead of the server's settings.
    #[must_use]
    pub fn project_entry(&self, project: &str) -> Entry {
        rules::entry(&self.held_settings(), project)
    }

    #[must_use]
    pub fn project_defaults(&self, project: &str) -> Defaults {
        let config = self.server_config();
        let server = settings::defaults(config);
        rules::defaults(&server, config.settings(), &self.project_entry(project))
    }

    /// Sets `key` for the project, or, with no value, lets it follow the server again: on every
    /// server that has the project.
    pub fn set_project(&mut self, project: &str, key: &str, value: Option<Value>) {
        // The commands of all projects are others on every machine: nobody is given them unseen.
        if key != action_copies::KEY {
            self.share(
                match &value {
                    Some(value) => Change::value(key, value.clone()),
                    None => Change::Inherit {
                        key: key.to_owned(),
                    },
                },
                project,
            );
        }
        let next = rules::with(&self.project_entry(project), key, value);
        let call = rules::save(project, &next);
        self.send_project_entry(project, call.payload);
    }

    /// Makes the folder of threads without a project, and starts a thread in it.
    pub fn chat_without_project(&mut self) {
        if self.project_setup.asking {
            return;
        }
        self.project_setup.asking = true;
        let call = Call::change("projects.ensureScratch", starts::ensure_scratch());
        self.call(call, |main, answer| {
            main.project_setup.asking = false;
            match answer {
                Ok(answer) => {
                    let project = answer["projectId"].as_str().map(str::to_owned);
                    main.project_setup.wanted = project;
                    main.sync_project_setup();
                }
                Err(refusal) => {
                    let notice = Notice::error("Could not start without a project");
                    main.notify(notice.text(refusal.text));
                }
            }
        });
    }

    /// Follows the list of projects: a name that was not typed over follows the server, and the
    /// thread that waits for its project begins.
    pub(crate) fn sync_project_setup(&mut self) {
        self.load_project_pictures();
        if let Some(open) = &mut self.project_setup.open {
            let mut projects = self.view.shell.projects.iter();
            let title = projects
                .find(|one| one.id == open.project)
                .map(|one| one.title.clone());
            if let Some(title) = title
                && *open.name.text == *open.saved
                && title != open.saved
            {
                open.name.replace_text(title.clone());
                open.saved = title;
            }
        }
        let Some(wanted) = &self.project_setup.wanted else {
            return;
        };
        let mut projects = self.view.shell.projects.iter();
        if !projects.any(|one| one.id == *wanted) {
            return;
        }
        let Some(wanted) = self.project_setup.wanted.take() else {
            return;
        };
        self.close_settings();
        self.new_thread_in(&wanted);
    }
}
