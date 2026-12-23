//! The open project's folders and worktree commands: what the server has, and the changes to them.
//! Approving a command lets it run on the server's machine.

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::attached::Source;
use talia_native_client::places::projects;
use talia_native_client::project_setup::folders::{self, Added, Declared, Tracked};
use talia_native_client::starts::approval;
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal, usage};

use super::super::Main;
use crate::app::notices::Notice;

/// How long commands that have just come stand before a press on one counts.
const READING: Millis = 500;

/// What the server said of the open project's folders and commands.
#[derive(Default)]
pub struct Places {
    project: String,
    /// None before the first answer.
    pub tracked: Option<Vec<Tracked>>,
    pub suggested: Vec<Added>,
    pub problem: Option<String>,
    /// A folder was sent and the list that follows it has not come.
    pub saving: bool,
    pub commands: Vec<Declared>,
    pub commands_problem: Option<String>,
    /// When the server last said what the commands are.
    answered: Millis,
    /// An approval was sent and not answered, or what came of it is not read yet.
    pub approving: bool,
    /// The session may not use the terminal, so it may neither approve nor revoke.
    pub barred: bool,
}

/// The dialog that adds a folder (`AddTrackedFolderDialog`).
pub struct Adding {
    pub project: String,
    pub path: TextEdit,
    /// The folder that was last listed, its full path and the folders in it.
    pub listed: Option<(String, String, Vec<projects::Folder>)>,
    /// The folder that was last asked for.
    asked: String,
    pub problem: Option<String>,
}

impl Adding {
    /// The listing of the folder the field names, once it is here.
    #[must_use]
    pub fn shown(&self) -> Option<(&str, &[projects::Folder])> {
        let (folder, parent, folders) = self.listed.as_ref()?;
        (folder == projects::folder_of(&self.path.text))
            .then_some((parent.as_str(), folders.as_slice()))
    }

    /// The folder of the listing that is written whole.
    #[must_use]
    fn exact(&self) -> Option<&str> {
        let leaf = projects::leaf(&self.path.text);
        let (_, folders) = self.shown()?;
        let found = folders.iter().find(|one| one.name == leaf);
        found.map(|one| one.path.as_str())
    }

    /// What Add folder would add.
    #[must_use]
    pub fn folder(&self) -> Option<Added> {
        let listed = self.shown().map(|(parent, _)| parent);
        folders::addable(&self.path.text, listed, self.exact())
    }
}

impl Main {
    #[must_use]
    pub fn project_places(&self) -> &Places {
        &self.project_setup.places
    }

    #[must_use]
    pub fn adding_folder(&self) -> Option<&Adding> {
        self.project_setup.adding.as_ref()
    }

    pub fn adding_folder_mut(&mut self) -> Option<&mut Adding> {
        self.project_setup.adding.as_mut()
    }

    /// Reads the folders and commands of a project whose page opens. The folder without a
    /// project has neither.
    pub(super) fn load_project_places(&mut self, project: &str) {
        let mut projects = self.view.shell.projects.iter();
        let Some(found) = projects.find(|one| one.id == project) else {
            return;
        };
        if self.is_scratch(found) {
            self.project_setup.places = Places::default();
            return;
        }
        let root = found.workspace_root.clone();
        self.project_setup.places = Places {
            project: project.to_owned(),
            ..Places::default()
        };
        self.list_project_folders(project);
        let of = project.to_owned();
        self.call(folders::scan(&root), move |main, answer| {
            let Some(places) = main.places_of(&of) else {
                return;
            };
            // Without the scan nothing is offered, which is all it is for.
            if let Ok(answer) = answer {
                let tracked = places.tracked.as_deref().unwrap_or_default();
                places.suggested = folders::suggested(tracked, &answer);
            }
        });
        self.read_commands(project);
    }

    fn read_commands(&mut self, project: &str) {
        let of = project.to_owned();
        self.call(approval::read(project), move |main, answer| {
            if main.commands_came(&of, answer) {
                main.ask_may_approve(of);
            }
        });
    }

    /// Reads the open project's commands once more, as Retry does after a read that failed.
    pub fn read_commands_again(&mut self) {
        let project = self.project_setup.places.project.clone();
        if !project.is_empty() && self.project_page().is_some() {
            self.read_commands(&project);
        }
    }

    /// The connection is new: what the open page shows of the folder is asked for again, so that
    /// an approval given elsewhere is seen.
    pub(crate) fn project_page_reconnected(&mut self) {
        let project = self.project_setup.places.project.clone();
        if project.is_empty() || self.project_page().is_none() {
            return;
        }
        self.list_project_folders(&project);
        self.read_commands(&project);
        self.read_offered(true);
    }

    /// Takes what the server says of the commands; true where the page has some to show. After an
    /// error there are none: what stood there may not hold.
    fn commands_came(&mut self, project: &str, answer: Result<Value, Refusal>) -> bool {
        let heard = self.time_noted();
        let Some(places) = self.places_of(project) else {
            return false;
        };
        places.approving = false;
        places.answered = heard;
        match answer {
            Ok(answer) => {
                places.commands = folders::declared(&answer);
                places.commands_problem = None;
            }
            Err(refusal) => {
                places.commands.clear();
                places.commands_problem = Some(refusal.text);
            }
        }
        !places.commands.is_empty()
    }

    /// A check that failed says nothing, and the server refuses what may not be done.
    fn ask_may_approve(&mut self, project: String) {
        let session = Source::Own(usage::SESSION.to_owned());
        self.get_file(
            session,
            |_| None,
            move |main, file| {
                let session = file
                    .ok()
                    .and_then(|file| serde_json::from_slice::<serde_json::Value>(&file.bytes).ok());
                if let Some(places) = main.places_of(&project) {
                    places.barred = session.is_some_and(|one| !approval::may_approve(&one));
                }
            },
        );
    }

    /// The state of the project's page, unless another has been opened since.
    fn places_of(&mut self, project: &str) -> Option<&mut Places> {
        let places = &mut self.project_setup.places;
        (places.project == project).then_some(places)
    }

    fn list_project_folders(&mut self, project: &str) {
        let of = project.to_owned();
        self.call(folders::list(project), move |main, answer| {
            let Some(places) = main.places_of(&of) else {
                return;
            };
            places.saving = false;
            match answer {
                Ok(answer) => {
                    let tracked = folders::listed(&answer);
                    places
                        .suggested
                        .retain(|one| tracked.iter().all(|had| had.path != one.path));
                    places.tracked = Some(tracked);
                    places.problem = None;
                }
                Err(refusal) => places.problem = Some(refusal.text),
            }
        });
    }

    /// Sends one folder in or out, then reads the list again.
    fn change_folders(&mut self, project: &str, call: Call, failed: &'static str) {
        let Some(places) = self.places_of(project) else {
            return;
        };
        if places.saving {
            return;
        }
        places.saving = true;
        let of = project.to_owned();
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.list_project_folders(&of),
            Err(refusal) => {
                let unreached = refusal.tag == NOT_REACHED;
                main.notify(Notice::error(failed).text(refusal.text));
                if let Some(places) = main.places_of(&of) {
                    places.saving = false;
                }
                // It may have been done.
                if unreached {
                    main.list_project_folders(&of);
                }
            }
        });
    }

    pub fn track_folder(&mut self, project: &str, folder: &Added) {
        let command = self.new_id("command");
        let call = folders::track(&command, project, folder);
        self.change_folders(project, call, "Failed to add folder");
    }

    pub fn untrack_folder(&mut self, project: &str, path: &str) {
        let command = self.new_id("command");
        let call = folders::untrack(&command, project, path);
        self.change_folders(project, call, "Failed to remove folder");
    }

    /// Opens the dialog for the project whose page is open. Repositories next to the project's
    /// folder are the common case, so the listing starts there.
    pub fn open_add_folder(&mut self) {
        let Some((_, project)) = self.project_page() else {
            return;
        };
        let root = project.workspace_root.trim_end_matches('/');
        let beside = root.rsplit_once('/').map_or(root, |(parent, _)| parent);
        let adding = Adding {
            project: project.id.clone(),
            path: TextEdit::new(format!("{beside}/")),
            listed: None,
            asked: String::new(),
            problem: None,
        };
        self.close_choice();
        self.project_setup.adding = Some(adding);
        self.list_addable();
    }

    pub fn close_add_folder(&mut self) {
        self.project_setup.adding = None;
    }

    /// Lists the folder the field names, when it names another than before.
    pub fn list_addable(&mut self) {
        let Some(adding) = &mut self.project_setup.adding else {
            return;
        };
        if !projects::is_path(&adding.path.text) {
            return;
        }
        let folder = projects::folder_of(&adding.path.text).to_owned();
        if folder == adding.asked {
            return;
        }
        adding.asked.clone_from(&folder);
        adding.problem = None;
        self.call(projects::browse(&folder), move |main, answer| {
            let Some(adding) = &mut main.project_setup.adding else {
                return;
            };
            // Another folder is named by now.
            if adding.asked != folder {
                return;
            }
            match answer {
                Ok(answer) => {
                    let parent = answer["parentPath"].as_str().unwrap_or_default();
                    let listed = projects::folders(&answer);
                    adding.listed = Some((folder, parent.to_owned(), listed));
                }
                Err(refusal) => adding.problem = Some(refusal.text),
            }
        });
    }

    /// Writes `path` into the field, as a press on a folder of the listing does.
    pub fn set_addable(&mut self, path: String) {
        if let Some(adding) = &mut self.project_setup.adding {
            adding.path = TextEdit::new(&path);
        }
        self.list_addable();
    }

    pub fn add_written_folder(&mut self) {
        let Some(adding) = &self.project_setup.adding else {
            return;
        };
        let Some(folder) = adding.folder() else {
            return;
        };
        let project = adding.project.clone();
        if self.project_setup.places.saving {
            return;
        }
        self.project_setup.adding = None;
        self.track_folder(&project, &folder);
    }

    /// Approves a command of the open project, or takes its approval back. `drawn` is what the
    /// press was made on: nothing happens if that is not what stands there, or has not stood
    /// long enough to be read.
    pub fn approve_command(&mut self, drawn: &Declared, now: Millis) {
        let places = &mut self.project_setup.places;
        let unread = now - places.answered < READING || !places.commands.contains(drawn);
        if places.approving || unread {
            return;
        }
        let approved = !drawn.approved;
        let call = if approved {
            approval::approve(&places.project, std::slice::from_ref(&drawn.command))
        } else {
            folders::revoke(&places.project, &drawn.command.kind)
        };
        places.approving = true;
        let of = places.project.clone();
        self.call(call, move |main, answer| {
            let Err(refusal) = &answer else {
                main.commands_came(&of, answer);
                return;
            };
            let title = if approved {
                "Could not approve the command"
            } else {
                "Could not revoke the approval"
            };
            let why = if refusal.tag != NOT_REACHED || refusal.never_sent() {
                refusal.text.clone()
            } else if approved {
                "No answer; it may have been approved".to_owned()
            } else {
                "No answer; the approval may have been revoked".to_owned()
            };
            main.notify(Notice::error(title).text(why));
            if !refusal.never_sent() {
                main.read_commands(&of);
            } else if let Some(places) = main.places_of(&of) {
                places.approving = false;
            }
        });
    }
}
