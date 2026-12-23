//! The repositories the open thread changed, on the card: the status of each drawn one is
//! followed, and a Git action on a row runs in that repository's folder and nowhere else.

use std::collections::BTreeSet;

use serde_json::json;
use talia_native_client::connection::State as Connection;
use talia_native_client::details_card::repositories::{
    self, ADD_WORKTREE, Folder, Pinned, READ_FOLDERS, Repository, TaskFolder, VISIBLE,
};
use talia_native_client::{Call, Follow, News};

use super::{Checkout, STATUS, checkout_news, refusal_words};
use crate::app::Main;
use crate::app::notices::Notice;

/// The task folder of the open thread's worktree.
pub(super) struct Known {
    /// The worktree it was asked for.
    cwd: String,
    /// None until the server has said; none in it for a worktree that is a single checkout.
    folder: Option<Option<TaskFolder>>,
}

/// The list of the repositories that can be added to a thread.
pub(super) struct Picker {
    thread: String,
    /// The project's folders, or why there are none; nothing until the server has answered.
    folders: Option<Result<Vec<Folder>, String>>,
}

impl Main {
    /// Those of the open thread, none where the card does not have them.
    #[must_use]
    pub fn repositories(&self) -> Vec<Repository> {
        let Some(thread) = self.thread() else {
            return Vec::new();
        };
        if !self.card_shows("repositories") {
            return Vec::new();
        }
        let cwd = self.thread_row().map(|row| row.cwd.as_str());
        let changed = repositories::changed(&thread.rewind.scopes, &thread.rewind.marks, cwd);
        let pinned = self.commits.pinned.get(&thread.id);
        let pinned = pinned.map(Vec::as_slice).unwrap_or_default();
        let task = self.task_folder();
        repositories::sections(changed, pinned, cwd, task, self.reaches_tracked())
    }

    /// The task folder of the open thread, when its worktree is one.
    #[must_use]
    pub fn task_folder(&self) -> Option<&TaskFolder> {
        let row = self.thread_row().filter(|row| row.worktree)?;
        let known = self.commits.task.as_ref()?;
        let folder = known.folder.as_ref()?.as_ref();
        folder.filter(|_| known.cwd == row.cwd)
    }

    /// The server has said that the open thread's worktree is no task folder.
    pub(super) fn is_single_checkout(&self) -> bool {
        let cwd = self.thread_row().map(|row| row.cwd.as_str());
        let known = self.commits.task.as_ref();
        known.is_some_and(|known| Some(known.cwd.as_str()) == cwd && known.folder == Some(None))
    }

    /// The thread changes tracked folders where they are, or worktrees of them in its task
    /// folder. A worktree that is a single checkout reaches none of the project's repositories.
    #[must_use]
    pub(crate) fn reaches_tracked(&self) -> bool {
        let Some(row) = self.thread_row() else {
            return false;
        };
        if row.worktree {
            return self.task_folder().is_some();
        }
        let mut projects = self.view.shell.projects.iter();
        projects.any(|one| one.id == row.project_id && one.tracks_folders)
    }

    /// The card has "Other repositories..." under its list.
    #[must_use]
    pub fn offers_repositories(&self) -> bool {
        self.card_shows("repositories")
            && self.reaches_tracked()
            && self.card_may(READ_FOLDERS)
            && (self.task_folder().is_none() || self.card_may(ADD_WORKTREE))
    }

    /// The repository a worktree is being made of, for whichever thread asked.
    #[must_use]
    pub fn adding_worktree(&self) -> Option<&str> {
        self.commits.adding.as_deref()
    }

    #[must_use]
    pub fn repository_picker_open(&self) -> bool {
        self.commits.picker.is_some()
    }

    /// Opens or closes the list to add from. The folders are asked for each time it opens.
    pub fn toggle_repository_picker(&mut self) {
        let open = self.repository_picker_open();
        self.close_git_menus();
        if open || !self.offers_repositories() || self.adding_worktree().is_some() {
            return;
        }
        let Some(row) = self.thread_row() else { return };
        let (thread, project) = (row.id.clone(), row.project_id.clone());
        self.close_menu();
        self.commits.picker = Some(Picker {
            thread: thread.clone(),
            folders: None,
        });
        let call = Call::read("workspace.listFolders", json!({ "projectId": project }));
        self.call(call, move |main, answer| {
            let picker = main.commits.picker.as_mut();
            if let Some(picker) = picker.filter(|one| one.thread == thread) {
                picker.folders = Some(match answer {
                    Ok(answer) => Ok(repositories::folders(&answer)),
                    Err(refusal) => Err(refusal_words(&refusal)),
                });
            }
        });
    }

    /// What the open list offers: nothing while the server is asked, and why where it did not
    /// say.
    #[must_use]
    pub fn pinnable_repositories(&self) -> Option<Result<Vec<Pinned>, &str>> {
        let folders = self.commits.picker.as_ref()?.folders.as_ref()?;
        let cwd = self.thread_row().map(|row| row.cwd.as_str());
        Some(match folders {
            Ok(folders) => Ok(match self.task_folder() {
                Some(task) => repositories::addable(folders, task),
                None => repositories::pinnable(folders, &self.repositories(), cwd),
            }),
            Err(why) => Err(why),
        })
    }

    /// Takes one from the list: a thread with a task folder gets a worktree of it there, another
    /// only lists it.
    pub fn pick_repository(&mut self, repository: Pinned) {
        if self.task_folder().is_some() {
            self.add_worktree(repository);
        } else {
            self.pin_repository(repository);
        }
    }

    /// Asks the server for a worktree of one more repository in the thread's task folder. No
    /// question first, as the web app; asked once, also when the answer is lost.
    fn add_worktree(&mut self, repository: Pinned) {
        self.commits.picker = None;
        if self.commits.adding.is_some() || !self.offers_repositories() {
            return;
        }
        let Some(row) = self.thread_row() else { return };
        let (thread, cwd) = (row.id.clone(), row.cwd.clone());
        let payload = json!({"threadId": thread, "repositoryPath": repository.path});
        self.commits.adding = Some(repository.name.clone());
        let call = Call::change("workspace.addTaskFolderRepository", payload);
        self.call(call, move |main, answer| {
            main.commits.adding = None;
            match answer {
                Ok(answer) => {
                    // The answer is the folder as it is now.
                    let answer = json!({ "taskFolder": answer });
                    let known = main.commits.task.as_mut();
                    if let Some(known) = known.filter(|known| known.cwd == cwd)
                        && let Some(folder) = repositories::task_folder(&answer)
                    {
                        known.folder = Some(Some(folder));
                        main.commits.expanded = Some(thread);
                        main.follow_repositories();
                    }
                }
                Err(refusal) => {
                    let title = format!("Could not add {}", repository.name);
                    main.notify(Notice::error(title).text(refusal_words(&refusal)));
                }
            }
        });
    }

    /// Asks which task folder the open thread's worktree is, once for each worktree and
    /// connection.
    fn follow_task_folder(&mut self) {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.commits.task = None;
            return;
        }
        let row = self.thread_row().filter(|row| row.worktree);
        // Whatever the card shows of it: what may be done with Git there depends on the answer.
        let wanted = row.filter(|_| !self.details_hidden);
        let Some(cwd) = wanted.map(|row| row.cwd.clone()) else {
            return;
        };
        if self.commits.task.as_ref().is_some_and(|one| one.cwd == cwd) {
            return;
        }
        self.commits.task = Some(Known {
            cwd: cwd.clone(),
            folder: None,
        });
        let call = Call::read("workspace.taskFolder", json!({ "worktreePath": cwd }));
        self.call(call, move |main, answer| {
            let known = main.commits.task.as_mut();
            let Some(known) = known.filter(|known| known.cwd == cwd) else {
                return;
            };
            known.folder = answer.ok().and_then(|answer| {
                let folder = repositories::task_folder(&answer);
                (folder.is_some() || answer["taskFolder"].is_null()).then_some(folder)
            });
            if matches!(known.folder, Some(Some(_))) {
                main.ask_what_is_allowed();
                main.follow_repositories();
            }
        });
    }

    /// Adds a repository to the thread's list. Nothing is asked of the server: the list is the
    /// app's own.
    pub fn pin_repository(&mut self, repository: Pinned) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.commits.picker = None;
        let pinned = self.commits.pinned.entry(thread.clone()).or_default();
        if pinned.iter().any(|one| one.path == repository.path) {
            return;
        }
        // Beyond those shown it would be added out of sight.
        if pinned.len() >= VISIBLE {
            self.commits.expanded = Some(thread);
        }
        pinned.push(repository);
        self.follow_repositories();
    }

    /// "Remove from this thread": takes it out of the app's list of pins
    /// (`unpinThreadRepository`). No call to the server, and no file is touched. One the thread
    /// changed stays listed as that.
    pub fn unpin_repository(&mut self, path: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.commits.row_menu = None;
        if let Some(pinned) = self.commits.pinned.get_mut(&thread) {
            pinned.retain(|one| one.path != path);
        }
        self.follow_repositories();
    }

    /// All of them are listed, not only the first ones.
    #[must_use]
    pub fn repositories_listed(&self) -> bool {
        let open = self.commits.expanded.as_deref();
        self.thread_id().is_some() && open == self.thread_id()
    }

    pub fn toggle_repositories(&mut self) {
        self.commits.expanded = if self.repositories_listed() {
            None
        } else {
            self.thread_id().map(str::to_owned)
        };
        self.follow_repositories();
    }

    /// Those that are drawn.
    #[must_use]
    pub fn repositories_shown(&self) -> Vec<Repository> {
        let mut listed = self.repositories();
        if !self.repositories_listed() {
            listed.truncate(VISIBLE);
        }
        listed
    }

    /// The name of the listed repository in `cwd`; none for the thread's own folder.
    #[must_use]
    pub fn repository_name(&self, cwd: &str) -> Option<String> {
        if self.status_folder() == Some(cwd) {
            return None;
        }
        let mut listed = self.repositories().into_iter();
        listed.find(|one| one.cwd == cwd).map(|one| one.name)
    }

    /// Follows the status of each repository that is drawn. Called whenever the view changes.
    pub(crate) fn follow_repositories(&mut self) {
        self.follow_task_folder();
        let thread = self.thread_id().map(str::to_owned);
        if self.commits.others_thread != thread {
            self.commits.others_thread = thread;
            self.commits.row_menu = None;
            self.commits.picker = None;
            // What was asked about another thread's repository is not asked over this one.
            let own = self.status_folder().map(str::to_owned);
            let other = |cwd: &str| own.as_deref() != Some(cwd);
            self.commits.dialog.take_if(|one| other(&one.cwd));
            self.commits.question.take_if(|one| other(&one.cwd));
        }
        if self.details_hidden || !self.offers_repositories() {
            self.commits.picker = None;
        }
        let wanted: BTreeSet<String> = if self.details_hidden {
            BTreeSet::new()
        } else {
            let shown = self.repositories_shown().into_iter();
            shown.map(|one| one.cwd).collect()
        };
        let others = self.commits.others.keys();
        let gone: Vec<String> = others
            .filter(|cwd| !wanted.contains(*cwd))
            .cloned()
            .collect();
        for cwd in gone {
            if let Some(old) = self.commits.others.remove(&cwd) {
                self.unfollow(old.number);
            }
            self.commits.row_menu.take_if(|open| *open == cwd);
        }
        for cwd in wanted {
            if self.commits.others.contains_key(&cwd) {
                continue;
            }
            // Only what is local: a remote read of every listed one would fetch on a timer.
            let follow = Follow::always(STATUS, json!({"cwd": cwd, "includeRemote": false}));
            let folder = cwd.clone();
            let number = self.follow(follow, move |main, news| {
                main.repository_news(&folder, news);
            });
            let checkout = Checkout {
                cwd: cwd.clone(),
                number,
                status: None,
                error: None,
            };
            self.commits.others.insert(cwd, checkout);
        }
    }

    fn repository_news(&mut self, cwd: &str, news: News) {
        if let Some(checkout) = self.commits.others.get_mut(cwd) {
            checkout_news(checkout, news);
            self.dialog_follows_branch(cwd);
        }
    }

    /// The folder of the listed repository whose actions are listed.
    #[must_use]
    pub fn repository_menu(&self) -> Option<&str> {
        self.commits.row_menu.as_deref()
    }

    /// Opens or closes the list of a listed repository. Where it has Git actions, opening asks
    /// for what the remote has.
    pub fn toggle_repository_menu(&mut self, cwd: &str) {
        let open = self.repository_menu() == Some(cwd);
        self.close_git_menus();
        if open || !self.commits.others.contains_key(cwd) {
            return;
        }
        self.close_menu();
        self.commits.row_menu = Some(cwd.to_owned());
        let repository = self.git_of(cwd).is_some_and(|status| status.is_repo);
        if !repository || !self.card_shows("gitActions") {
            return;
        }
        let call = Call::read("vcs.refreshStatus", json!({ "cwd": cwd }));
        // What it finds arrives on the status' stream.
        self.call(call, |_, _| {});
    }
}
