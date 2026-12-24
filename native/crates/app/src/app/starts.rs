//! Other ways to start a thread: without a project, from a pull request, in an earlier worktree:
//! the state, and what changes it.

pub(crate) mod approval;
pub(crate) mod create;
pub(crate) mod pull;
mod repositories;

use std::collections::HashMap;

use rune::TextEdit;
use talia_native_client::commands;
use talia_native_client::commits::refusal_words;
use talia_native_client::starts::{self, Folder, Previous};
use talia_native_client::threads::{Mode, Ref, Refs, delete};
use talia_native_client::wire::Project;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::Main;
use super::notices::Notice;
use super::threads::{Draft, Menu};

#[derive(Default)]
pub struct State {
    /// What was typed over the open list of refs.
    pub search: TextEdit,
    /// The line of that list the arrows stand on, by its key.
    pub lit: Option<String>,
    /// The open list of refs.
    pub list: Option<List>,
    /// A ref is being checked out or made.
    pub busy: bool,
    /// The last ref that was picked: what an earlier pick still hears is let go.
    picked: u64,
    /// What the server said of a folder, by its path.
    pub folders: HashMap<String, Folder>,
    /// The project without a project, until the list has it.
    wanted: Option<Wanted>,
    asking: bool,
    /// The pull requests a thread can start from.
    pub pulls: pull::Pulls,
    /// A new project, or a repository looked up to clone it.
    pub making: create::Making,
    pub approval: approval::State,
    /// The repositories of the projects of several, by the project's id.
    pub repositories: HashMap<String, talia_native_client::starts::repositories::Folders>,
    /// The base branch typed for those of a folder that is none itself.
    pub base: TextEdit,
}

pub struct List {
    pub(crate) cwd: String,
    query: String,
    /// The pages that came, none while the first one is asked for.
    pub refs: Option<Refs>,
    pub loading: bool,
}

struct Wanted {
    /// The new thread to move there and the project it was in when that was asked for, or none
    /// to open one there.
    moved: Option<(String, String)>,
    project: String,
}

impl Main {
    /// The folder of threads without a project: none where the server has no such folder.
    #[must_use]
    pub fn scratch_root(&self) -> Option<&str> {
        starts::scratch_root(self.server_config().value())
    }

    /// The project is the one of threads without a project.
    #[must_use]
    pub fn is_scratch(&self, project: &Project) -> bool {
        delete::scratch(self.server_config().value(), &project.workspace_root)
    }

    /// The new thread that is open is without a project.
    #[must_use]
    pub fn draft_is_scratch(&self) -> bool {
        self.new_draft()
            .is_some_and(|draft| delete::scratch(self.server_config().value(), &draft.row.root))
    }

    /// Says why a start was not made, as the web app's toast does.
    fn refused(&mut self, title: &str, refusal: &Refusal) {
        self.notify(Notice::error(title).text(refusal_words(refusal)));
    }

    /// Puts the new thread that is open into the folder of threads without a project, which the
    /// server makes the first time.
    pub fn start_without_project(&mut self) {
        let Some(draft) = self.new_draft() else {
            return;
        };
        if self.starts.asking || self.draft_is_scratch() {
            return;
        }
        let moved = (draft.row.id.clone(), draft.row.project_id.clone());
        self.ensure_scratch(Some(moved));
    }

    /// A new thread without a project (`chat.newWithoutProject`).
    pub fn new_thread_without_project(&mut self) {
        if self.scratch_root().is_none() {
            // Nothing is known of a server that has not said what it is.
            if !self.server_config().value().is_null() {
                let notice = Notice::info("Can't start a thread without a project");
                self.notify(
                    notice.text("Off on this server: its data folder is inside a git repo"),
                );
            }
            return;
        }
        if !self.starts.asking {
            self.ensure_scratch(None);
        }
    }

    fn ensure_scratch(&mut self, moved: Option<(String, String)>) {
        self.starts.asking = true;
        let call = Call::change("projects.ensureScratch", starts::ensure_scratch());
        self.call(call, move |main, answer| {
            main.starts.asking = false;
            match answer {
                Ok(answer) => {
                    let Some(project) = answer["projectId"].as_str() else {
                        return;
                    };
                    let project = project.to_owned();
                    main.starts.wanted = Some(Wanted { moved, project });
                    main.open_scratch();
                }
                Err(refusal) => main.refused("Could not start without a project", &refusal),
            }
        });
    }

    /// Moves the draft that asked for it, once the list has the project.
    pub(super) fn open_scratch(&mut self) {
        let Some(wanted) = &self.starts.wanted else {
            return;
        };
        let mut projects = self.view.shell.projects.iter();
        if !projects.any(|one| one.id == wanted.project) {
            return;
        }
        let Some(wanted) = self.starts.wanted.take() else {
            return;
        };
        let Some((moved, from)) = wanted.moved else {
            self.new_thread_in(&wanted.project);
            return;
        };
        // Not if another thread or project was chosen since.
        let Some(pane) = self.pane_of(&moved) else {
            return;
        };
        self.in_pane(pane, |main| {
            let still = main
                .new_draft()
                .is_some_and(|draft| draft.row.id == moved && draft.row.project_id == from);
            if still {
                main.choose_project(&wanted.project);
            }
        });
    }

    /// The worktree the new thread can take over (`previousWorktreeSeed`).
    #[must_use]
    pub fn previous_worktree(&self) -> Option<Previous> {
        let draft = self.new_draft()?;
        let threads = { self.view.shell.threads.iter() }.map(|row| &**row);
        starts::previous_worktree(threads, &draft.row.project_id, draft.held())
    }

    /// The new thread works in the worktree the project's last thread worked in.
    pub fn use_previous_worktree(&mut self) {
        let Some(previous) = self.previous_worktree() else {
            return;
        };
        let branch = previous.branch.map(|name| Ref {
            name,
            ..Ref::default()
        });
        self.drop_picks();
        if let Some(draft) = self.open_draft_mut() {
            draft.take(Some(previous.path), branch);
        }
        self.threads.menu = None;
        self.reload_refs();
    }

    /// Asks what the server knows of a folder, for the words of a menu.
    fn ask_folder(&mut self, cwd: String) {
        let call = Call::read("vcs.refreshStatus", serde_json::json!({"cwd": cwd}));
        self.call(call, move |main, answer| {
            if let Ok(status) = answer {
                main.starts.folders.insert(cwd, Folder::read(&status));
            }
        });
    }

    /// The draft that is open and can still be changed.
    pub(super) fn open_draft_mut(&mut self) -> Option<&mut Draft> {
        let id = self.new_draft()?.row.id.clone();
        self.threads.draft_mut(&id)
    }

    /// What has to be asked when a list of the strip opens.
    pub(super) fn draft_menu_opened(&mut self) {
        self.clear_ref_search();
        let Some(draft) = self.new_draft() else {
            return;
        };
        let (root, project) = (draft.row.root.clone(), draft.row.project_id.clone());
        match self.threads.menu {
            Some(Menu::Base) => {
                self.ask_open_pulls(project);
                self.ask_folder(root);
                self.search_refs();
            }
            Some(Menu::Repositories) => {
                let id = draft.row.id.clone();
                let base = self.repository_base(&project);
                self.starts.base.replace_text(&base);
                self.ask_repositories(&id);
            }
            Some(Menu::Mode) => {
                if let Some(previous) = self.previous_worktree() {
                    self.ask_folder(previous.path);
                }
            }
            Some(Menu::Machine) | None => {}
        }
    }

    /// The first page of what the search field says.
    pub fn search_refs(&mut self) {
        let Some(draft) = self.new_draft() else {
            return;
        };
        let cwd = draft.folder().to_owned();
        self.search_refs_in(cwd);
    }

    /// The same for the folder of a thread that has started.
    pub(super) fn search_refs_in(&mut self, cwd: String) {
        let query = self.starts.search.text.clone();
        let kept = self.starts.list.take().and_then(|list| list.refs);
        self.starts.list = Some(List {
            cwd: cwd.clone(),
            query: query.clone(),
            refs: kept,
            loading: true,
        });
        self.ask_page(cwd, query, None);
    }

    /// The page after those the list has.
    pub fn more_refs(&mut self) {
        let Some(list) = &mut self.starts.list else {
            return;
        };
        let cursor = list.refs.as_ref().and_then(|refs| refs.next_cursor);
        if list.loading || cursor.is_none() {
            return;
        }
        list.loading = true;
        let (cwd, query) = (list.cwd.clone(), list.query.clone());
        self.ask_page(cwd, query, cursor);
    }

    fn ask_page(&mut self, cwd: String, query: String, cursor: Option<u64>) {
        let payload = starts::list_refs(&cwd, &query, cursor);
        let call = Call::read("vcs.listRefs", payload);
        self.call(call, move |main, answer| {
            let Some(list) = &mut main.starts.list else {
                return;
            };
            // What was typed since has its own answer.
            if list.cwd != cwd || list.query != query {
                return;
            }
            list.loading = false;
            // Of a refusal the web app's list says nothing more than that there are none.
            if let Ok(answer) = answer {
                let mut page = Refs::read(&answer);
                if cursor.is_some()
                    && let Some(mut before) = list.refs.take()
                {
                    before.refs.append(&mut page.refs);
                    page.refs = before.refs;
                }
                list.refs = Some(page);
            }
        });
    }

    /// A ref was picked in the list (`selectBranch`).
    pub fn pick_ref(&mut self, picked: Ref) {
        if self.starts.busy {
            return;
        }
        self.threads.menu = None;
        let Some(draft) = self.new_draft() else {
            return;
        };
        let (id, chooses_base) = (draft.row.id.clone(), draft.chooses_base());
        self.drop_picks();
        let number = self.starts.picked;
        // A new worktree starts from it: nothing is checked out.
        if chooses_base {
            if let Some(draft) = self.open_draft_mut() {
                draft.base = Some(picked);
            }
            return;
        }
        let Some(held) = picked.worktree.clone() else {
            self.go_to_ref(number, id, picked);
            return;
        };
        // The list can be older than a checkout made in that worktree: ask it there. Asked once:
        // the answer checks out, which must not happen after a reconnect.
        let call = Call::change("vcs.listRefs", starts::held_refs(&held, &picked.name));
        self.call(call, move |main, answer| {
            if let Err(refusal) = &answer
                && refusal.tag == NOT_REACHED
            {
                main.refused("Failed to switch ref.", refusal);
                return;
            }
            let found = answer.ok().map(|answer| Refs::read(&answer));
            let holds = found.is_some_and(|found| {
                { found.refs.iter() }.any(|one| {
                    one.name == picked.name
                        && !one.remote
                        && (one.current || one.worktree == picked.worktree)
                })
            });
            let picked = Ref {
                worktree: picked.worktree.clone().filter(|_| holds),
                ..picked
            };
            main.go_to_ref(number, id, picked);
        });
    }

    /// What an earlier pick still waits for is let go: something else was chosen since.
    pub(super) fn drop_picks(&mut self) {
        self.starts.picked += 1;
    }

    /// The draft that a pick was made for, if it is still open and nothing was picked since.
    fn picking(&mut self, number: u64, id: &str) -> Option<&mut Draft> {
        let open = self.new_draft().is_some_and(|draft| draft.row.id == id);
        if !open || self.starts.picked != number {
            return None;
        }
        self.threads.draft_mut(id)
    }

    fn go_to_ref(&mut self, number: u64, id: String, picked: Ref) {
        // Something else was chosen while the worktree was asked: nothing is checked out.
        if number != self.starts.picked || self.starts.busy {
            return;
        }
        let folders = &self.starts.folders;
        let Some(draft) = self.new_draft().filter(|draft| draft.row.id == id) else {
            return;
        };
        let checkout = folders
            .get(&draft.row.root)
            .and_then(|one| one.root.clone());
        let target =
            starts::selection_target(&draft.row.root, checkout.as_deref(), draft.held(), &picked);
        if target.reuse && !target.stays {
            if let Some(draft) = self.picking(number, &id) {
                draft.take(target.worktree, Some(picked));
            }
            self.reload_refs();
            return;
        }
        let local = if picked.remote {
            starts::local_name(&picked.name, picked.remote_name.as_deref()).to_owned()
        } else {
            picked.name.clone()
        };
        let payload = starts::switch_ref(&target.cwd, &picked.name);
        self.starts.busy = true;
        let call = Call::change("vcs.switchRef", payload);
        self.call(call, move |main, answer| {
            main.starts.busy = false;
            match answer {
                Ok(answer) => {
                    // A remote ref is checked out under the name git gave it.
                    let given = answer["refName"].as_str().filter(|_| picked.remote);
                    let branch = Ref {
                        name: given.map_or(local, str::to_owned),
                        ..Ref::default()
                    };
                    if let Some(draft) = main.picking(number, &id) {
                        draft.take(target.worktree, Some(branch));
                    }
                    main.reload_refs();
                }
                Err(refusal) => main.refused("Failed to switch ref.", &refusal),
            }
        });
    }

    /// Makes a ref of what was typed and checks it out (`createRef`).
    pub fn create_ref(&mut self, typed: &str) {
        let name = starts::new_ref_name(typed);
        let Some(draft) = self.new_draft().filter(|_| !self.starts.busy) else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let (id, cwd) = (draft.row.id.clone(), draft.folder().to_owned());
        self.threads.menu = None;
        self.drop_picks();
        let number = self.starts.picked;
        self.starts.busy = true;
        let call = Call::change("vcs.createRef", starts::create_ref(&cwd, &name));
        self.call(call, move |main, answer| {
            main.starts.busy = false;
            match answer {
                Ok(answer) => {
                    let made = answer["refName"].as_str().map_or(name, str::to_owned);
                    let branch = Ref {
                        name: made,
                        ..Ref::default()
                    };
                    if let Some(draft) = main.picking(number, &id) {
                        let held = draft.held().map(str::to_owned);
                        draft.take(held, Some(branch));
                    }
                    main.reload_refs();
                }
                Err(refusal) => main.refused("Failed to create and switch ref.", &refusal),
            }
        });
    }

    /// Forgets what was typed over a list of refs.
    pub(crate) fn clear_ref_search(&mut self) {
        self.starts.list = None;
        self.starts.search = TextEdit::default();
        self.starts.lit = None;
    }

    /// What is typed over the branches of a thread is looked up on the server.
    pub(crate) fn search_branches(&mut self) {
        self.starts.lit = None;
        match self.menu_row().map(|row| row.cwd.clone()) {
            Some(cwd) if !self.starts.search.text.trim().is_empty() => self.search_refs_in(cwd),
            _ => self.starts.list = None,
        }
    }

    /// Makes a ref in the thread's folder, checks it out and records it for the thread
    /// (`createRef`).
    pub fn create_branch(&mut self, typed: &str) {
        let name = starts::new_ref_name(typed);
        let target = self.menu_row().map(|row| (row.id.clone(), row.cwd.clone()));
        let Some((thread, cwd)) = target.filter(|_| !name.is_empty() && !self.starts.busy) else {
            return;
        };
        self.close_menu();
        self.starts.busy = true;
        let call = Call::change("vcs.createRef", starts::create_ref(&cwd, &name));
        self.call(call, move |main, answer| {
            main.starts.busy = false;
            let answer = match answer {
                Ok(answer) => answer,
                Err(refusal) => {
                    main.refused("Failed to create and switch ref.", &refusal);
                    return;
                }
            };
            let made = answer["refName"].as_str().map_or(name, str::to_owned);
            let id = main.new_id("command");
            let command = commands::branch(&id, &thread, &made);
            main.call(Call::command(command), move |main, answer| {
                if let Err(refusal) = answer {
                    main.say(Some(&thread), refusal.text);
                }
            });
        });
    }

    /// Whether a new worktree starts from the remote's branch.
    pub fn toggle_from_origin(&mut self) {
        if let Some(draft) = self.open_draft_mut() {
            draft.from_origin = Some(!draft.from_origin());
        }
    }
}

impl Draft {
    /// A new worktree can be chosen for it: its folder is a repository, or the project tracks
    /// one in a folder.
    #[must_use]
    pub fn offers_worktree(&self) -> bool {
        self.is_repo() || self.tracks
    }

    /// The worktree of an earlier thread that this one takes.
    #[must_use]
    pub fn held(&self) -> Option<&str> {
        self.worktree.as_deref()
    }

    /// Where its git commands run.
    #[must_use]
    pub fn folder(&self) -> &str {
        self.held().unwrap_or(&self.row.root)
    }

    #[must_use]
    pub fn from_origin(&self) -> bool {
        self.from_origin.unwrap_or(self.defaults.from_origin)
    }

    /// Picking a ref chooses what a new worktree starts from, and checks nothing out.
    #[must_use]
    pub fn chooses_base(&self) -> bool {
        self.mode() == Mode::Worktree
    }

    /// The branch and the folder that picking a ref, or an earlier worktree, gave the thread.
    fn take(&mut self, worktree: Option<String>, branch: Option<Ref>) {
        let effective = self.mode();
        let mode = starts::mode_after(worktree.as_deref(), self.held(), effective);
        self.mode = Some(mode);
        self.base = branch;
        self.hold(worktree);
    }

    /// The worktree, in the row too, where the message field's lists read the folder.
    pub(super) fn hold(&mut self, worktree: Option<String>) {
        self.worktree = worktree;
        self.row.cwd = self.folder().to_owned();
        self.row.worktree = self.worktree.is_some();
    }
}
