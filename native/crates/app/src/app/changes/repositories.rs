//! The Diff tab of a project with several repositories (`DiffPanel.tsx`): the Git scopes read
//! the thread's folder or one of the repositories it reaches, and a turn's diff is shown as
//! the patch of each repository it changed, all of them or one.

use serde_json::json;
use talia_native_client::changes::Preview;
use talia_native_client::changes::repositories::{self, Section};
use talia_native_client::commits::Status;
use talia_native_client::details_card::repositories::{
    self as listed, Folder, Repository, TaskFolder,
};
use talia_native_client::{Call, Follow, News};

use super::{File, Main, Open, Scope, Surface, What};
use crate::app::threads::Draft;

/// What the server says of the repositories a thread reaches besides those it changed.
pub(super) enum Found {
    /// The worktrees of its task folder; none for a worktree that is a single checkout.
    Task(Option<TaskFolder>),
    /// The project's tracked folders, for a thread in the project folder itself.
    Folders(Vec<Folder>),
}

pub(super) struct Reached {
    /// The connection it was asked on, the thread's folder, and whether that is a worktree.
    of: (u64, String, bool),
    /// None until the server has said.
    found: Option<Found>,
}

/// The status of the repository that is read, followed so that its diff is read again when it
/// changes.
pub(super) struct Watched {
    cwd: String,
    number: u64,
    status: Option<Status>,
    ended: bool,
}

impl Watched {
    /// What of the status a diff is read anew for; none until the server has said it.
    fn revision(&self) -> Option<String> {
        let of = |status: &Status| {
            let counts = (status.changed_files, status.insertions, status.deletions);
            format!("{:?} {counts:?} {:?}", status.ref_name, status.files)
        };
        let status = self.status.as_ref().map(of);
        status.or_else(|| self.ended.then(String::new))
    }
}

impl Main {
    /// The project has tracked folders, so the server is asked which of them a thread reaches.
    fn diff_tracks(&self) -> bool {
        let row = self.thread_row();
        let project = row.and_then(|row| self.project(&row.project_id));
        project.is_some_and(|project| project.tracks_folders)
    }

    /// Every repository the Git scopes can read besides the thread's folder.
    #[must_use]
    pub fn diff_repositories(&self) -> Vec<Repository> {
        // A new thread has changed none yet, and reaches its project's all the same.
        let none = Default::default();
        let facts = match self.thread() {
            Some(thread) => &thread.rewind,
            None if self.new_draft().is_some() => &none,
            None => return Vec::new(),
        };
        let cwd = self.thread_row().map(|row| row.cwd.as_str());
        let found = self.diff().reached.as_ref();
        let (task, folders) = match found.and_then(|reached| reached.found.as_ref()) {
            Some(Found::Task(task)) => (task.as_ref(), None),
            Some(Found::Folders(folders)) => (None, Some(folders.as_slice())),
            None => (None, None),
        };
        repositories::reached(&facts.scopes, &facts.marks, task, folders, cwd)
    }

    /// The folder of the new thread that is shown. The server streams no thread for it, so the
    /// Diff tab follows the status of its checkout itself (`draftThread` in `DiffPanel.tsx`).
    fn diff_new_folder(&self) -> Option<&str> {
        self.new_draft().map(Draft::folder)
    }

    /// Whether the Diff tab is offered. For a new thread this is the web app's `diffAvailable`:
    /// its project has tracked folders, or it has a project and git has not said that its folder
    /// is in no repository.
    pub(crate) fn diff_offered(&self) -> bool {
        if self.own_changes().is_some() {
            return true;
        }
        self.new_draft().is_some_and(|draft| {
            self.tracks_folders(&draft.row.project_id)
                || !self.draft_is_scratch() && draft.refs.as_ref().is_none_or(|refs| refs.is_repo)
        })
    }

    /// The path of the repository picked for the thread.
    fn picked_repository(&self) -> Option<&str> {
        let picked = self.changes.repositories.get(self.thread_id()?);
        picked.map(String::as_str)
    }

    /// The repository the Git scopes read instead of the thread's folder: the one picked, or,
    /// where the folder is none, the first of those reached.
    #[must_use]
    pub fn diff_repository(&self) -> Option<Repository> {
        let picked = self.picked_repository();
        if picked.is_none() && !self.has_no_repository() {
            return None;
        }
        let mut all = self.diff_repositories();
        let at = all.iter().position(|one| Some(one.path.as_str()) == picked);
        let at = at.or_else(|| (self.has_no_repository() && !all.is_empty()).then_some(0))?;
        Some(all.swap_remove(at))
    }

    /// The server has still to say whether the repository to read is there.
    #[must_use]
    pub fn diff_resolving(&self) -> bool {
        let pending = self.diff_tracks() && { self.diff().reached.as_ref() }
            .is_none_or(|reached| reached.found.is_none());
        let found = self.diff_repository();
        let picked = self.picked_repository();
        let wanted = match picked {
            Some(path) => found.is_none_or(|one| one.path != path),
            None => found.is_none() && self.has_no_repository(),
        };
        pending && wanted
    }

    /// The folder the Git scopes read, and the lists of its commits and branches.
    pub(super) fn diff_cwd(&self) -> Option<String> {
        let folder = self.thread_row().map(|row| row.cwd.clone())?;
        Some(self.diff_repository().map_or(folder, |one| one.cwd))
    }

    /// The page of a commit on the project's forge. Only the thread's folder is a checkout of that
    /// repository: of another one's commits no address is known.
    #[must_use]
    pub fn commit_address(&self, sha: &str) -> Option<String> {
        if self.diff_repository().is_some() || self.diff_resolving() {
            return None;
        }
        let project = self.current_project()?;
        let project = { self.view.shell.projects.iter() }.find(|one| one.id == project)?;
        project.repository_identity.as_ref()?.commit_url(sha)
    }

    /// There is a checkout whose changes can be read.
    #[must_use]
    pub fn diff_is_git(&self) -> bool {
        !self.has_no_repository() || self.diff_repository().is_some()
    }

    /// The name of the thread's own folder among the repositories.
    #[must_use]
    pub fn diff_folder_name(&self) -> String {
        let row = self.thread_row();
        let project = row.and_then(|row| self.project(&row.project_id));
        project.map_or_else(|| "Project folder".to_owned(), |project| project.title)
    }

    /// Picks what the Git scopes read; none is the thread's folder.
    pub fn choose_repository(&mut self, path: Option<String>) {
        self.diff_mut().menu = None;
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if self.diff_repository().map(|one| one.path) == path {
            return;
        }
        match path {
            Some(path) => self.changes.repositories.insert(thread.clone(), path),
            None => self.changes.repositories.remove(&thread),
        };
        // A commit or a base of the repository being left means nothing in the next one.
        self.changes.bases.remove(&thread);
        self.changes.chosen_commits.remove(&thread);
        if self.diff_scope() == Scope::Commit {
            self.changes.scopes.insert(thread, Scope::Branch);
        }
        let open = self.diff_mut();
        (open.refs, open.commit_list) = (None, None);
        self.follow_diff();
    }

    /// The patches the shown turn's diff is made of, where it changed a repository.
    #[must_use]
    pub fn diff_sections(&self) -> &[Section] {
        let shown = self.diff().shown.as_ref();
        let turn = shown.filter(|shown| matches!(shown.of.what, What::Turn(_)));
        turn.map_or(&[], |shown| &shown.sections)
    }

    /// The one of them that is shown alone.
    #[must_use]
    pub fn diff_section(&self) -> Option<&Section> {
        let key = self.changes.sections.get(self.thread_id()?)?;
        self.diff_sections().iter().find(|one| one.key == *key)
    }

    /// Shows one repository's patch of the turn; none shows all of them.
    pub fn choose_section(&mut self, key: Option<String>) {
        self.diff_mut().menu = None;
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        match &key {
            Some(key) => self.changes.sections.insert(thread, key.clone()),
            None => self.changes.sections.remove(&thread),
        };
        let expanded = self.changes.expanded;
        let Some(shown) = &mut self.diff_mut().shown else {
            return;
        };
        if shown.sections.is_empty() {
            return;
        }
        let (preview, files) = of_sections(&shown.sections, key.as_deref());
        shown.show(preview, files, expanded);
        self.sort_out_tests();
        self.draw_diff();
    }

    /// Asks which repositories the thread reaches, and follows the status of the one that is
    /// read.
    pub(super) fn follow_diff_repositories(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.ask_reached(&thread);
        let git = !matches!(self.diff_scope(), Scope::Turn(_) | Scope::Call);
        let repository = self.diff_repository().filter(|_| git).map(|one| one.cwd);
        let wanted = repository.or_else(|| self.diff_new_folder().map(str::to_owned));
        let watched = self.diff().watched.as_ref();
        if watched.map(|watched| &watched.cwd) == wanted.as_ref() {
            return;
        }
        if let Some(old) = self.diff_mut().watched.take() {
            self.unfollow(old.number);
        }
        let Some(cwd) = wanted else {
            return;
        };
        // Only what is local, as for the repositories on the card.
        let payload = json!({"cwd": cwd, "includeRemote": false});
        let follow = Follow::always("subscribeVcsStatus", payload);
        let (of, folder) = (thread.clone(), cwd.clone());
        let number = self.follow(follow, move |main, news| {
            main.diff_status(&of, &folder, news);
        });
        self.diff_mut().watched = Some(Watched {
            cwd,
            number,
            status: None,
            ended: false,
        });
    }

    fn ask_reached(&mut self, thread: &str) {
        if !self.diff_tracks() {
            self.diff_mut().reached = None;
            return;
        }
        let Some(row) = self.thread_row() else {
            return;
        };
        let of = (self.handoff.connections, row.cwd.clone(), row.worktree);
        let project = row.project_id.clone();
        if { self.diff().reached.as_ref() }.is_some_and(|reached| reached.of == of) {
            return;
        }
        let call = if of.2 {
            Call::read("workspace.taskFolder", json!({ "worktreePath": of.1 }))
        } else {
            Call::read("workspace.listFolders", json!({ "projectId": project }))
        };
        // With the line back it is asked again, and what is known stays until the answer.
        let before = { self.diff_mut().reached.take() }
            .filter(|reached| (&reached.of.1, reached.of.2) == (&of.1, of.2));
        self.diff_mut().reached = Some(Reached {
            of: of.clone(),
            found: before.and_then(|reached| reached.found),
        });
        let thread = thread.to_owned();
        self.call(call, move |main, answer| {
            // What cannot be read reaches nothing.
            let answer = answer.unwrap_or_default();
            let found = if of.2 {
                Found::Task(listed::task_folder(&answer))
            } else {
                Found::Folders(listed::folders(&answer))
            };
            main.diff_told(&thread, |open| {
                let reached = open.reached.as_mut().filter(|reached| reached.of == of);
                reached.map(|reached| reached.found = Some(found)).is_some()
            });
        });
    }

    fn diff_status(&mut self, thread: &str, cwd: &str, news: News) {
        self.diff_told(thread, |open| {
            let watched = open.watched.as_mut().filter(|one| one.cwd == cwd);
            let Some(watched) = watched else {
                return false;
            };
            match news {
                News::Again => watched.ended = false,
                News::Values(events) => {
                    for event in &events {
                        Status::apply(&mut watched.status, event);
                    }
                }
                News::Ended(_) => watched.ended = true,
            }
            true
        });
    }

    /// Something was heard that may change what the Diff tab of a thread asks for.
    fn diff_told(&mut self, thread: &str, take: impl FnOnce(&mut Open) -> bool) {
        let open = self.changes.open.get_mut(thread);
        if !open.is_some_and(take) {
            return;
        }
        if let Some(pane) = self.pane_showing(thread, &Surface::Diff.id()) {
            self.in_pane(pane, Self::follow_diff);
        }
    }

    /// What of a followed status a diff is asked with: a repository's, or a new thread's folder.
    /// The outer none while the folder of a thread the server has is read.
    pub(super) fn diff_revision(&self, of: &str) -> Option<Option<String>> {
        let watched = self.diff().watched.as_ref();
        let read = match self.diff_repository() {
            Some(repository) => repository.cwd,
            None => self.diff_new_folder()?.to_owned(),
        };
        (read == of).then(|| {
            let watched = watched.filter(|watched| watched.cwd == of);
            watched.and_then(Watched::revision)
        })
    }

    pub(super) fn forget_diff_repository(&mut self, thread: &str) {
        let open = self.changes.open.get_mut(thread);
        if let Some(watched) = open.and_then(|open| open.watched.take()) {
            self.unfollow(watched.number);
        }
    }
}

/// The files of the chosen section, or of all of them, each named from the thread's folder.
pub(super) fn of_sections(sections: &[Section], chosen: Option<&str>) -> (Preview, Vec<File>) {
    let one = sections.iter().find(|one| Some(one.key.as_str()) == chosen);
    let shown = one.map_or(sections, std::slice::from_ref);
    let mut files = Vec::new();
    for section in shown {
        let mut parsed = rune_kit::diff::parse(&section.patch);
        if !section.relative_path.is_empty() {
            for file in &mut parsed {
                for path in [&mut file.old_path, &mut file.new_path]
                    .into_iter()
                    .flatten()
                {
                    *path = format!("{}/{path}", section.relative_path);
                }
            }
        }
        files.extend(super::of_files(parsed));
    }
    let preview = Preview {
        truncated: shown.last().is_some_and(|one| one.cut),
        ..Preview::default()
    };
    (preview, files)
}
