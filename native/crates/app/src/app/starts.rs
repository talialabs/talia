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
use talia_native_client::forks::lineage;
use talia_native_client::shell::ThreadRow;
use talia_native_client::starts::{self, Folder, Previous};
use talia_native_client::threads::{Mode, Ref, Refs, delete};
use talia_native_client::wire::Project;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::Main;
use super::notices::Notice;
use super::threads::{Draft, Menu, Stage};

/// Why a ref that would move a thread cannot be taken while its turn runs.
pub(crate) const BLOCKED: &str = "Stop the current turn to switch worktrees.";

#[derive(Default)]
pub struct State {
    /// What was typed over the open list of refs.
    pub search: TextEdit,
    /// The line of that list the arrows stand on, by its key.
    pub lit: Option<String>,
    /// The open list of refs.
    pub list: Option<List>,
    /// The order the rows of the open list of projects keep, by their keys.
    pub(crate) projects: Vec<String>,
    /// The open list was opened on the details card.
    pub(crate) on_card: bool,
    /// A ref is being checked out or made.
    pub busy: bool,
    /// The last ref that was picked: what an earlier pick still hears is let go.
    picked: u64,
    /// What the server said of a folder, by its path.
    pub folders: HashMap<String, Folder>,
    /// The project without a project, until the list has it.
    wanted: Option<Wanted>,
    asking: bool,
    /// Who gets the folder that is asked for: the last one that wanted it.
    whose: Option<Whose>,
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
    whose: Whose,
    project: String,
}

/// Who asked for the folder of threads without a project.
enum Whose {
    /// A new thread that begins there.
    New,
    /// The new thread that moves there, and the project it was in when that was asked for.
    Draft(String, String),
    /// The window, which comes here from another server for it (`scratch`).
    Window,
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
        if self.draft_is_scratch() {
            return;
        }
        let moved = (draft.row.id.clone(), draft.row.project_id.clone());
        self.ensure_scratch(Whose::Draft(moved.0, moved.1));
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
        self.ensure_scratch(Whose::New);
    }

    /// Makes that folder for the window, which looks for it with [`Main::scratch_made`].
    pub(super) fn make_scratch(&mut self) {
        self.starts.wanted = None;
        // It may be here already: the server need not be asked.
        match self.scratch_project() {
            Some(project) => {
                let whose = Whose::Window;
                self.starts.wanted = Some(Wanted { whose, project });
            }
            None => self.ensure_scratch(Whose::Window),
        }
    }

    /// The project the window asked for, once the list has it.
    pub(super) fn scratch_made(&mut self) -> Option<String> {
        let wanted = self.starts.wanted.as_ref()?;
        let there =
            matches!(wanted.whose, Whose::Window) && self.project(&wanted.project).is_some();
        if !there {
            return None;
        }
        self.starts.wanted.take().map(|wanted| wanted.project)
    }

    /// The new thread with this id does not go there any more.
    pub(super) fn forget_scratch_for(&mut self, id: &str) {
        let of_it = |whose: &Whose| matches!(whose, Whose::Draft(draft, _) if draft == id);
        let starts = &mut self.starts;
        starts.whose = starts.whose.take().filter(|whose| !of_it(whose));
        starts.wanted = starts.wanted.take().filter(|one| !of_it(&one.whose));
    }

    pub(super) fn forget_scratch_for_window(&mut self) {
        let of_it = |whose: &Whose| matches!(whose, Whose::Window);
        let starts = &mut self.starts;
        starts.whose = starts.whose.take().filter(|whose| !of_it(whose));
        starts.wanted = starts.wanted.take().filter(|one| !of_it(&one.whose));
    }

    /// The new threads that wait for another machine's folder.
    pub(super) fn drafts_moving(&mut self, ids: &[String]) {
        self.threads.each_draft(|draft| {
            draft.route.preparing = ids.contains(&draft.row.id);
        });
    }

    /// The server or its list has yet to say something of the folder.
    pub(super) fn makes_scratch(&self) -> bool {
        self.starts.asking || self.starts.wanted.is_some()
    }

    /// The project of threads without a project, where the list has it.
    pub(super) fn scratch_project(&self) -> Option<String> {
        let mut projects = self.view.shell.projects.iter();
        let scratch = projects.find(|project| self.is_scratch(project))?;
        Some(scratch.id.clone())
    }

    fn ensure_scratch(&mut self, whose: Whose) {
        self.starts.wanted = None;
        self.starts.whose = Some(whose);
        if std::mem::replace(&mut self.starts.asking, true) {
            return;
        }
        let call = Call::change("projects.ensureScratch", starts::ensure_scratch());
        self.call(call, move |main, answer| {
            main.starts.asking = false;
            // Nobody waits for it any more.
            let Some(whose) = main.starts.whose.take() else {
                return;
            };
            match answer {
                Ok(answer) => {
                    let Some(project) = answer["projectId"].as_str() else {
                        return;
                    };
                    let project = project.to_owned();
                    main.starts.wanted = Some(Wanted { whose, project });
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
        if matches!(wanted.whose, Whose::Window) || !projects.any(|one| one.id == wanted.project) {
            return;
        }
        let Some(wanted) = self.starts.wanted.take() else {
            return;
        };
        let Whose::Draft(moved, from) = wanted.whose else {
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
    pub(crate) fn ask_folder(&mut self, cwd: String) {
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

    /// The open list of a new thread, for what draws a pane. It is that of the thread with the
    /// keyboard, which can also be in its files or its changes: another new thread has the same
    /// buttons and no list.
    pub(crate) fn draft_menu(&self) -> Option<Menu> {
        let of = self.with_pane(self.keyboard_pane(), Self::talk_pane);
        self.threads.menu.filter(|_| of == Some(self.pane()))
    }

    /// The open list stands at its row of the details card, which is there.
    pub(crate) fn draft_menu_on_card(&self) -> bool {
        self.starts.on_card && !self.card_hidden()
    }

    /// Whether a new thread is open that can choose where it works (`composer.workspace`). Of
    /// several models each gets a worktree of its own.
    pub(crate) fn chooses_workspace(&self) -> bool {
        self.several_models().is_none()
            && self
                .new_draft()
                .is_some_and(|draft| draft.stage == Stage::Writing && draft.offers_worktree())
    }

    /// "Work in" was offered while nobody knew what the folder is; its open list does not stay
    /// without its button. That is in the pane with the keyboard, whichever one had an answer.
    pub(super) fn close_lost_workspaces(&mut self) {
        let front = self.keyboard_pane();
        if self.threads.menu == Some(Menu::Mode)
            && self.with_pane(front, Self::chooses_workspace) != Some(true)
        {
            self.threads.menu = None;
        }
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
                self.ask_ref_rights();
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
            Some(Menu::Machine | Menu::Project) | None => {}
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
        let off = { self.new_draft() }.is_some_and(|draft| !self.draft_takes_ref(draft, &picked));
        if self.starts.busy || off {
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
        self.confirm_held(held, picked, move |main, picked| {
            main.go_to_ref(number, id, picked);
        });
    }

    /// The list can be older than a checkout made in a worktree: asks it there, and goes on with
    /// the ref as it is found. Asked once: what follows checks out, which must not happen after a
    /// reconnect.
    fn confirm_held(
        &mut self,
        held: String,
        picked: Ref,
        then: impl FnOnce(&mut Main, Ref) + 'static,
    ) {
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
            then(main, picked);
        });
    }

    /// What an earlier pick still waits for is let go: something else was chosen since.
    pub(super) fn drop_picks(&mut self) {
        self.starts.picked += 1;
    }

    /// The draft that a pick was made for, if it is still open and nothing was picked since.
    fn draft_picking(&mut self, number: u64, id: &str) -> Option<&mut Draft> {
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
        let writes = !self.session_denies_write();
        let folders = &self.starts.folders;
        let Some(draft) = self.new_draft().filter(|draft| draft.row.id == id) else {
            return;
        };
        let checkout = folders
            .get(&draft.row.root)
            .and_then(|one| one.root.clone());
        let target =
            starts::selection_target(&draft.row.root, checkout.as_deref(), draft.held(), &picked);
        // A session that may not write takes a worktree's ref as it is there.
        if target.reuse && !(target.stays && writes) {
            if let Some(draft) = self.draft_picking(number, &id) {
                draft.take(target.worktree, Some(picked));
            }
            self.reload_refs();
            return;
        }
        // The worktree does not have it any more, and git would have to write.
        if !writes {
            return;
        }
        self.check_out(&target.cwd, &picked, move |main, name| {
            let branch = Ref {
                name,
                ..Ref::default()
            };
            if let Some(draft) = main.draft_picking(number, &id) {
                draft.take(target.worktree, Some(branch));
            }
            main.reload_refs();
        });
    }

    /// Checks a ref out in `cwd` and goes on with the name it is checked out under: a remote one
    /// is checked out under the name git gave it.
    fn check_out(
        &mut self,
        cwd: &str,
        picked: &Ref,
        then: impl FnOnce(&mut Main, String) + 'static,
    ) {
        let remote = picked.remote;
        let local = if remote {
            starts::local_name(&picked.name, picked.remote_name.as_deref()).to_owned()
        } else {
            picked.name.clone()
        };
        let payload = starts::switch_ref(cwd, &picked.name);
        self.starts.busy = true;
        let call = Call::change("vcs.switchRef", payload);
        self.call(call, move |main, answer| {
            main.starts.busy = false;
            match answer {
                Ok(answer) => {
                    let given = answer["refName"].as_str().filter(|_| remote);
                    then(main, given.map_or(local, str::to_owned));
                }
                Err(refusal) => main.refused("Failed to switch ref.", &refusal),
            }
        });
    }

    /// Where taking a ref leads a thread that has started (`resolveBranchSelectionTarget`).
    fn ref_target(&self, row: &ThreadRow, picked: &Ref) -> starts::Target {
        let folder = self.starts.folders.get(&row.root);
        let checkout = folder.and_then(|one| one.root.as_deref());
        let held = row.worktree.then_some(row.cwd.as_str());
        starts::selection_target(&row.root, checkout, held, picked)
    }

    /// The thread's turn runs and taking this ref would move it to another folder
    /// (`isWorktreeChangeBlocked`).
    pub(crate) fn ref_blocked(&self, row: &ThreadRow, picked: &Ref) -> bool {
        row.is_running() && !self.ref_target(row, picked).stays
    }

    /// Asks what the session may do, for the lines of a list of refs that is opened.
    pub(crate) fn ask_ref_rights(&mut self) {
        self.check_again();
        self.ask_what_is_allowed();
    }

    /// The list of a thread that has started takes this one (its items' `disabled`, turned
    /// round): the session may change threads, git may write or need not, and the turn that runs
    /// stays in its folder. Nothing before the server has said what the session may do, as the
    /// web app: a checkout that the thread could not record would leave the two apart.
    pub(crate) fn takes_ref(&self, row: &ThreadRow, picked: &Ref) -> bool {
        self.may_operate()
            && (picked.worktree.is_some() || self.may_write_code())
            && !self.ref_blocked(row, picked)
    }

    /// Whether that list makes new refs (`canCreateBranch`): git writes, and the thread records.
    pub(crate) fn makes_refs(&self) -> bool {
        self.may_operate() && self.may_write_code()
    }

    /// The new thread's list takes this one: a base, or a ref that a worktree has, needs no
    /// checkout.
    pub(crate) fn draft_takes_ref(&self, draft: &Draft, picked: &Ref) -> bool {
        draft.chooses_base() || picked.worktree.is_some() || !self.session_denies_write()
    }

    /// A ref was picked for a thread that has started (`selectBranch`).
    pub fn take_ref(&mut self, picked: Ref) {
        let Some(row) = self.menu_row() else {
            return;
        };
        // One checkout at a time (`isBranchActionPending`).
        if self.starts.busy || !self.takes_ref(row, &picked) {
            return;
        }
        let thread = row.id.clone();
        // With "New worktree" the branch is only what the worktree will start from: nothing is
        // checked out (`isSelectingWorktreeBase`).
        let base_only = self.waits_for_worktree(row);
        self.close_menu();
        self.drop_picks();
        let number = self.starts.picked;
        if base_only {
            self.record_workspace(thread, &picked.name, None);
            return;
        }
        match picked.worktree.clone() {
            None => self.move_to_ref(number, thread, picked),
            Some(held) => self.confirm_held(held, picked, move |main, picked| {
                main.move_to_ref(number, thread, picked);
            }),
        }
    }

    fn move_to_ref(&mut self, number: u64, thread: String, picked: Ref) {
        // Something else was chosen while the worktree was asked: nothing is checked out.
        if number != self.starts.picked || self.starts.busy {
            return;
        }
        let Some(row) = self.view.shell.thread(&thread) else {
            return;
        };
        if self.ref_blocked(row, &picked) {
            self.notify(Notice::warning(BLOCKED));
            return;
        }
        // The worktree may not have it any more, and then git would have to write.
        if !self.takes_ref(row, &picked) {
            return;
        }
        let target = self.ref_target(row, &picked);
        if target.reuse && !(target.stays && self.may_write_code()) {
            self.record_workspace(thread, &picked.name, target.worktree.as_deref());
            return;
        }
        self.check_out(&target.cwd, &picked, move |main, name| {
            main.record_workspace(thread, &name, target.worktree.as_deref());
        });
    }

    /// Records where a thread is now (`setThreadBranch`), as the thread is by now: a turn that
    /// began during the checkout keeps it where it is. One that moves to another folder lets its
    /// agent's session go, which started in the folder it was in (`stopThreadSession`).
    fn record_workspace(&mut self, thread: String, branch: &str, worktree: Option<&str>) {
        let Some(row) = self.view.shell.thread(&thread) else {
            return;
        };
        let moves = worktree != row.worktree.then_some(row.cwd.as_str());
        if moves && row.is_running() {
            self.notify(Notice::warning(BLOCKED));
            return;
        }
        let view = if self.thread_id() == Some(thread.as_str()) {
            self.thread()
        } else {
            self.side_chat(&thread).and_then(|chat| chat.view())
        };
        let sessions = view.filter(|_| moves);
        let sessions: Vec<String> = sessions
            .into_iter()
            .flat_map(|view| view.origins.sessions.sessions.iter())
            .map(|(id, _)| id.clone())
            .collect();
        for session in sessions {
            let command = self.new_id("command");
            let payload = lineage::detach(&command, &thread, &session);
            self.call(Call::command(payload), |_, _| {});
        }
        let id = self.new_id("command");
        let command = commands::workspace(&id, &thread, branch, worktree);
        self.call(Call::command(command), move |main, answer| {
            if let Err(refusal) = answer {
                main.refused(
                    "Checkout switched, but the thread could not be updated",
                    &refusal,
                );
            }
        });
    }

    /// Makes a ref of what was typed and checks it out (`createRef`).
    pub fn create_ref(&mut self, typed: &str) {
        let name = starts::new_ref_name(typed);
        let free = !self.starts.busy && !self.session_denies_write();
        let Some(draft) = self.new_draft().filter(|_| free) else {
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
                    if let Some(draft) = main.draft_picking(number, &id) {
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
        let free = !self.starts.busy && self.makes_refs();
        let Some((thread, cwd)) = target.filter(|_| !name.is_empty() && free) else {
            return;
        };
        self.close_menu();
        self.drop_picks();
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
    /// one in a folder. A folder nobody has answered for yet counts as a repository, as it does
    /// when the thread is sent (`knownIsGitRepo ?? true`). Never without a project.
    #[must_use]
    pub fn offers_worktree(&self) -> bool {
        let repository = self.refs.as_ref().is_none_or(|refs| refs.is_repo);
        !self.no_project && (repository || self.tracks)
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
