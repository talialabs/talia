//! Starting threads and what is done with one in the list: the state, and what changes it.
//!
//! A new thread is written under the id it will have. Until the server has it, [`Main::thread_row`]
//! gives the row made up here, so that the message field, its pictures, its draft and its lists
//! work for it as for every other thread.

pub mod delete;
pub mod drafts;
pub mod menu;
pub(super) mod setup;
pub mod snooze_form;
mod starting;
mod unlisted;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use rune::Tx;
use serde_json::{Value, json};
use talia_native_client::catalog;
use talia_native_client::commits::refusal_words;
use talia_native_client::connection::State as Connection;
use talia_native_client::places::files::File;
use talia_native_client::send::{Outgoing, Picture};
use talia_native_client::shell::ThreadRow;
use talia_native_client::spread;
use talia_native_client::thread_groups::{Group, Member};
use talia_native_client::threads::visit::Due;
use talia_native_client::threads::{
    self as start, Defaults, Launch, Mode, Ref, Refs, Workspace, actions,
};
use talia_native_client::time::Millis;
use talia_native_client::unsent::{Message, New, Unsent};
use talia_native_client::wire::{ModelSelection, Project};
use talia_native_client::{Action, Call, NOT_REACHED};

use super::notices::Notice;
use super::spread::Route;
use super::ways::Then;
use super::{App, Main};
use crate::field::Chosen;

#[derive(Default)]
pub struct State {
    drafts: Vec<Draft>,
    /// Open threads that the last list left out ([`unlisted`]).
    unlisted: Vec<Arc<ThreadRow>>,
    /// Threads that are being put away together.
    leaving: Vec<String>,
    /// The list that is open beside the message field of a new thread.
    pub menu: Option<Menu>,
    /// The window is not the one the user is at.
    pub(super) away: bool,
    /// The window is closed and the app goes on: nobody looks, so nothing is asked again and again.
    pub(super) closed: bool,
    /// Something is to be seen in the window that is closed.
    pub(super) asks_window: bool,
    row_menu: Option<menu::RowMenu>,
    rename: Option<menu::Rename>,
    /// "Custom snooze" while it is open.
    snooze_form: Option<snooze_form::Form>,
    /// What a deletion is asking.
    asking: Option<delete::Asking>,
    /// The threads whose deletion is under way.
    deleting: HashSet<String>,
    /// And those whose archiving is.
    archiving: HashSet<String>,
    /// Those a command that takes them out of the list is not answered for.
    parking: HashSet<String>,
    /// Those of them that were taken back since: the answer no longer closes their tab.
    stays: HashSet<String>,
    /// The open thread that was told to leave the list.
    parting: Option<menu::Parting>,
    /// The presses of the line under a put-away conversation that are under way.
    bringing_back: Vec<(String, actions::RowAction)>,
    /// The wakes that were dismissed: the thread, and the time the server is told as seen.
    dismissed: HashMap<String, String>,
    /// The drafts of the list, and what was thrown away of them.
    listed: drafts::State,
    /// The list with what is being started.
    starts: starting::State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Mode,
    Base,
    Repositories,
    Machine,
    /// The projects, under the heading.
    Project,
}

impl State {
    /// The new threads of a screen this one takes the place of.
    pub(super) fn take_over(&mut self, old: Self) {
        self.drafts = old.drafts;
        self.unlisted = old.unlisted;
        // This screen's connections are counted from the start.
        for draft in &mut self.drafts {
            draft.read_for = None;
        }
    }
}

/// A thread that is being written.
pub struct Draft {
    pub row: ThreadRow,
    /// The model of the thread that was open when this one was begun.
    carried: Option<ModelSelection>,
    /// The model it was shown with on the machine that load moved it from, which that of this one
    /// does not replace. None after a move by hand: the other machine then says its own
    /// (`seedDraftModelSelection`). The access is never brought: that is each machine's own.
    brought: Option<ModelSelection>,
    pub(super) defaults: Defaults,
    /// Where it will work and from what, where the user said; else the settings and git say.
    pub(super) mode: Option<Mode>,
    pub(super) base: Option<Ref>,
    /// The worktree of an earlier thread that it takes.
    pub(super) worktree: Option<String>,
    pub(super) from_origin: Option<bool>,
    /// Of the project's folder; none while the server is asked.
    pub refs: Option<Refs>,
    pub stage: Stage,
    /// The launch that the server has not answered.
    launching: Option<Launching>,
    /// Its row in the list, from the moment its first message was sent.
    listed: Option<Arc<ThreadRow>>,
    /// Where the server put the launch in its log.
    made_at: Option<i64>,
    /// The launch whose answer was lost, until the list shows its thread.
    unconfirmed: Option<Launching>,
    /// A new worktree is made for it, which the server tells about as it goes.
    prepares: bool,
    /// The branch it was asked to start from, as its page said it: that of the thread's own page
    /// until the list has the thread.
    starts_from: Option<String>,
    /// The address and the branch of the pull request that was checked out for it.
    pub(super) checkout: Option<(String, String)>,
    /// The models its message goes to, while there are several: each gets a thread of its own.
    pub(super) several: Option<Vec<ModelSelection>>,
    /// The project tracks a repository in one of its folders, so a new worktree can be asked
    /// for where its own folder is none.
    pub(super) tracks: bool,
    /// It has no project: it works in its folder, whatever the settings say and whatever lies there.
    pub(super) no_project: bool,
    /// Which machine it is on, where new threads are spread.
    pub(super) route: Route,
    /// Of the new threads, the later one has the greater number.
    begun: u64,
    /// What was last asked of its folder, if anything.
    read_for: Option<Read>,
    /// The folder and the branch that the status of it last said.
    heard: Option<(String, Option<String>)>,
}

impl App {
    /// Tells every server the folders of the new threads whose pages are on the window, none
    /// where its screen is not. Looked at after each turn of the app: a new thread is begun,
    /// sent, moved and closed in many ways.
    pub(crate) fn follow_new_folders(&mut self) {
        for main in self.each_on_window_mut() {
            let folders = main.shown_new_folders();
            main.tell_new_folders(folders);
        }
        for (_, main) in self.machines.parked_mut().filter(|(_, main)| main.aside) {
            main.tell_new_folders(Vec::new());
        }
    }
}

/// What the answers about the folder of a new thread are answers to: it is asked again once this is
/// something else.
#[derive(Clone, PartialEq, Eq)]
struct Read {
    /// Which of the connections.
    connection: u64,
    project: String,
    folder: String,
    /// The project keeps repositories in folders of its own.
    tracked: bool,
}

#[derive(Clone)]
struct Launching {
    text: String,
    pictures: Vec<Picture>,
    files: Vec<File>,
    /// False while the server takes the pictures: the launch has not gone.
    sent: bool,
    /// None for one that was asked for before the app was closed.
    chosen: Option<Took>,
}

/// The model and the access that a launch took along.
#[derive(Clone)]
pub(crate) struct Took {
    /// What was picked in the field then.
    pub(crate) picked: Chosen,
    /// What went, which can be another: the one that takes over, or the nearest its account takes.
    pub(crate) model: ModelSelection,
    pub(crate) access: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    Writing,
    /// The server is asked to start it, with this first message.
    Sending(String),
    /// It was asked for with this before the app was closed, and only the server's own list says
    /// whether it was started. Its field can be written in; nothing is sent until then.
    Asked(String),
    /// The server has it; the list does not show it yet.
    Started,
}

impl Draft {
    #[must_use]
    pub fn mode(&self) -> Mode {
        if self.no_project {
            return Mode::Checkout;
        }
        // Each of several threads gets a worktree of its own.
        if self.several.is_some() && self.refs.as_ref().is_none_or(|refs| refs.is_repo) {
            return Mode::Worktree;
        }
        // A folder without git can only work in itself, and so can a thread that took a worktree.
        let plain = self.refs.as_ref().is_some_and(|refs| !refs.is_repo);
        if self.worktree.is_some() || (plain && !self.tracks) {
            return Mode::Checkout;
        }
        self.mode.unwrap_or(self.defaults.mode)
    }

    #[must_use]
    pub fn has_no_project(&self) -> bool {
        self.no_project
    }

    #[must_use]
    pub fn is_repo(&self) -> bool {
        self.refs.as_ref().is_some_and(|refs| refs.is_repo)
    }

    /// The branch a new worktree starts from, or the one the folder has checked out.
    #[must_use]
    pub fn base(&self) -> Option<&Ref> {
        let current = self.refs.as_ref().and_then(Refs::current);
        match self.mode() {
            Mode::Checkout => current.or(self.base.as_ref()),
            Mode::Worktree => {
                { self.base.as_ref() }.or_else(|| self.refs.as_ref().and_then(Refs::default_base))
            }
        }
    }

    #[must_use]
    pub fn branch_words(&self) -> String {
        start::branch_words(self.mode(), self.base(), self.from_origin())
    }

    /// The row again, with what the project and the settings say.
    fn aim(&mut self, project: &Project, config: &Value, has_threads: bool) {
        self.defaults = start::defaults(config, &project.id, &project.workspace_root, has_threads);
        self.no_project =
            talia_native_client::starts::without_project(config, &project.workspace_root);
        let model = { self.brought.clone() }
            .or_else(|| self.defaults.model.clone())
            .or_else(|| {
                let carried = self.carried.clone();
                carried.filter(|one| spread::offers(config, &project.id, &one.instance_id))
            })
            .or_else(|| self.defaults.first_model.clone())
            .unwrap_or_default();
        let group = self.row.group.take();
        self.row = start::draft_row(&self.row.id, project, model, &self.defaults.access);
        self.row.group = group;
        self.hold(self.worktree.clone());
    }
}

pub(super) const ACCESS_UNKNOWN: &str = "Not sent. The server has not told its settings yet. \
     Choose an access to send without them.";
pub(super) const UNKNOWN_LAUNCH: &str = "It is not known whether the thread was started.";
pub(super) const STARTED_BEFORE: &str =
    "The thread was started. Look at it before you send these words.";

impl State {
    fn find(&self, id: &str) -> Option<&Draft> {
        self.drafts.iter().find(|draft| draft.row.id == id)
    }

    fn unconfirmed(&self, id: &str) -> Option<&Launching> {
        let draft = self.drafts.iter().find(|draft| draft.row.id == id);
        draft.and_then(|draft| draft.unconfirmed.as_ref())
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut Draft> {
        self.drafts.iter_mut().find(|draft| draft.row.id == id)
    }

    pub(super) fn each_draft(&mut self, change: impl FnMut(&mut Draft)) {
        self.drafts.iter_mut().for_each(change);
    }

    /// The draft of a thread that was asked for with a new worktree.
    fn prepares(&self, id: &str) -> Option<&Draft> {
        self.find(id)
            .filter(|draft| draft.prepares && draft.stage != Stage::Writing)
    }

    /// The draft of a thread whose first message is sent, until the list has the thread.
    fn starting(&self, id: &str) -> Option<&Draft> {
        self.find(id)
            .filter(|draft| matches!(draft.stage, Stage::Sending(_) | Stage::Started))
    }

    /// The models of a new thread whose message goes to several.
    pub(super) fn several(&self, id: &str) -> Option<&[ModelSelection]> {
        self.find(id)?.several.as_deref()
    }

    pub(super) fn draft_mut(&mut self, id: &str) -> Option<&mut Draft> {
        self.find_mut(id)
    }

    /// The row of a thread the list does not have.
    pub(super) fn row(&self, id: &str) -> Option<&ThreadRow> {
        let written = self.find(id).map(|draft| &draft.row);
        written.or_else(|| Some({ self.unlisted.iter() }.find(|row| row.id == id)?))
    }
}

/// Where a new thread works, which goes with it to another machine's screen.
pub(super) struct Placed {
    pub(super) route: Route,
    pub(super) mode: Option<Mode>,
    pub(super) base: Option<Ref>,
    pub(super) from_origin: Option<bool>,
    pub(super) several: Option<Vec<ModelSelection>>,
    pub(super) carried: Option<ModelSelection>,
    pub(super) brought: Option<ModelSelection>,
}

impl Main {
    #[must_use]
    pub fn viewing(&self) -> bool {
        !self.threads.away
    }

    /// Whether the window has the user's eyes: nothing counts as seen while it has not.
    pub fn set_viewing(&mut self, viewing: bool) {
        self.threads.away = !viewing;
        self.sync_devices();
    }

    /// Tells the server that the open thread has been seen. Returns when to be asked again.
    pub fn visit(&mut self, now: Millis) -> Option<Millis> {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        // A thread chosen from the kept list may give way to another: it has not been looked at.
        let kept = self.view.shell.copied;
        if self.threads.away || !connected || kept || self.page().is_some() {
            self.visits.look_away();
            return None;
        }
        let row = self.thread_id().and_then(|id| self.view.shell.thread(id));
        let Some(row) = row.cloned() else {
            self.visits.leave();
            return None;
        };
        match self.visits.due(&row.id, &row.marks, now) {
            Due::Nothing => None,
            Due::At(due) => Some(due),
            Due::Send {
                visited_at,
                opened,
                watched,
            } => {
                let command = self.new_id("command");
                let payload = actions::visit(&command, &row.id, &visited_at, opened);
                let thread = row.id.clone();
                // One that comes back finds "Done" there until the server has heard of it.
                if watched {
                    self.show_seen(&thread, &visited_at);
                }
                // No press of a person: it may arrive twice.
                self.call(
                    Call::command(payload).repeatable(),
                    move |main, answer| match answer {
                        Ok(_) => main.visits.arrived(&thread),
                        Err(refusal) => {
                            main.visits.lost(&thread, &refusal);
                            main.show_unseen(&thread);
                        }
                    },
                );
                None
            }
        }
    }

    /// A visit that failed over a connection that is gone goes once more over the next.
    pub(crate) fn forget_failed_visit(&mut self) {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.visits.disconnected();
        }
    }

    /// The user says that the thread was seen up to `at` (`markThreadVisited`).
    pub(super) fn mark_visited(&mut self, thread: &str, at: &str) {
        let command = self.new_id("command");
        let payload = actions::visit(&command, thread, at, false);
        self.show_seen(thread, at);
        let id = thread.to_owned();
        self.call(Call::command(payload).repeatable(), move |main, answer| {
            if let Err(refusal) = answer {
                main.show_unseen(&id);
                let notice = Notice::error("Failed to mark thread read");
                main.notify(notice.text(refusal.text));
            }
        });
    }

    /// The new thread that is open, while the server's list does not have it.
    #[must_use]
    pub fn new_draft(&self) -> Option<&Draft> {
        let id = self.thread_id()?;
        if self.view.shell.thread(id).is_some() {
            return None;
        }
        let draft = self.threads.find(id)?;
        (draft.stage != Stage::Started).then_some(draft)
    }

    /// The new thread that is open, while its own page is shown, where it is written. Once its
    /// first message is sent the page is the thread's, as in the web app (`resolveDraftHeroState`):
    /// what is sent stands where it stays, and the field where the next message is written.
    #[must_use]
    pub fn draft_page(&self) -> Option<&Draft> {
        self.new_draft()
            .filter(|draft| !matches!(draft.stage, Stage::Sending(_)))
    }

    /// The row of the pane's thread, while that is one that was written here: a new thread, until
    /// the list has it and the server has said that it was started.
    pub(super) fn written_row(&self) -> Option<&ThreadRow> {
        let row = self.thread_row()?;
        self.threads.find(&row.id).map(|_| row)
    }

    /// The folders of the new threads that a pane shows, which have no thread on the server whose
    /// folder is followed. Not those that get no Git.
    fn shown_new_folders(&mut self) -> Vec<String> {
        let shown = self.of_all_panes(|main| {
            let draft = main.threads.find(main.thread_id()?)?;
            (!main.git_is_not_ours()).then(|| draft.row.cwd.clone())
        });
        let mut folders = Vec::new();
        for folder in shown.into_iter().flatten() {
            if !folder.is_empty() && !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        folders
    }

    /// Before the server hears which thread is open now: a folder that a new thread has come to
    /// show is followed first, so that one it has from the thread before is not given up and asked
    /// again. Nothing is given up here; that comes after, with [`App::follow_new_folders`].
    pub(super) fn add_new_folders(&mut self) {
        let mut folders = self.new_folders.clone();
        for folder in self.shown_new_folders() {
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        self.tell_new_folders(folders);
    }

    fn tell_new_folders(&mut self, folders: Vec<String>) {
        if self.new_folders != folders {
            self.new_folders.clone_from(&folders);
            self.act(Action::Folders(folders));
        }
    }

    /// The draft of a thread that is being started, while the list does not have it.
    pub(super) fn starting(&self, id: &str) -> Option<&Draft> {
        let draft = self.threads.starting(id)?;
        self.view.shell.thread(id).is_none().then_some(draft)
    }

    /// The branch that a thread which is being started was asked to start from, until it works in
    /// its folder.
    pub(crate) fn starts_from(&self, thread: &ThreadRow) -> Option<&str> {
        match self.starting(&thread.id) {
            Some(draft) => draft.starts_from.as_deref(),
            None => self.worktree_starts_from(thread),
        }
    }

    /// Why the branch of the open thread cannot be changed yet, if it cannot.
    pub(crate) fn branch_waits(&self) -> Option<&'static str> {
        let thread = self.thread_row()?;
        if self.makes_worktree(thread) {
            return Some("The branch can be changed once the worktree is there.");
        }
        let starting = self.starting(&thread.id).is_some();
        starting.then_some("The branch can be changed once the thread has started.")
    }

    /// Where a started thread works, in words.
    pub(crate) fn checkout_words<'a>(&self, thread: &'a ThreadRow) -> &'a str {
        if self.makes_worktree(thread) {
            return Mode::Worktree.words();
        }
        crate::panel::checkout_words(thread)
    }

    /// The thread to stream when `id` is shown: none for one the server has not got.
    pub(super) fn streamed_thread(&self, id: &str) -> Option<String> {
        let unsent = self.threads.find(id);
        let unsent = unsent.is_some_and(|draft| draft.stage != Stage::Started);
        (!unsent || self.view.shell.thread(id).is_some()).then(|| id.to_owned())
    }

    /// The drafts the list now has as threads are done with.
    pub(super) fn forget_started(&mut self) {
        self.titles_answered();
        let shell = &self.view.shell;
        { &mut self.threads.drafts }.retain(|draft| {
            matches!(draft.stage, Stage::Sending(_) | Stage::Asked(_))
                || shell.thread(&draft.row.id).is_none()
        });
    }

    /// What was being written for a project that is gone.
    pub(super) fn drop_drafts_of(&mut self, project: &str) {
        let gone: Vec<String> = { self.threads.drafts.iter() }
            .filter(|draft| draft.row.project_id == project)
            .map(|draft| draft.row.id.clone())
            .collect();
        { &mut self.threads.drafts }.retain(|draft| draft.row.project_id != project);
        for id in gone {
            self.forget_unsent(&id);
        }
    }

    /// A new thread in the project of the open one, else of the newest, else the first there is.
    pub fn new_thread(&mut self) {
        let shell = &self.view.shell;
        let open = self.thread_row().map(|row| row.project_id.clone());
        let project = open
            .or_else(|| shell.threads.first().map(|row| row.project_id.clone()))
            .filter(|id| shell.projects.iter().any(|project| project.id == *id))
            .or_else(|| self.first_project().map(|project| project.id.clone()));
        match project {
            Some(project) => self.new_thread_in(&project),
            None => self.ask_add_project(),
        }
    }

    /// Takes a new thread that is being written off this screen, to be put on another: its
    /// machine, where it works, its base branch and whether that starts from the remote.
    pub(super) fn remove_draft(&mut self, id: &str) -> Option<Placed> {
        let at = { self.threads.drafts.iter() }
            .position(|draft| draft.row.id == id && draft.stage == Stage::Writing)?;
        let draft = self.threads.drafts.remove(at);
        self.threads.menu = None;
        Some(Placed {
            route: draft.route,
            mode: draft.mode,
            base: draft.base,
            from_origin: draft.from_origin,
            several: draft.several,
            carried: draft.carried,
            brought: draft.brought,
        })
    }

    /// Opens the new thread that came from another screen, in this project. False where the
    /// project is gone.
    pub(super) fn adopt_draft(
        &mut self,
        project: &str,
        id: &str,
        placed: Placed,
        tab: Option<&str>,
    ) -> bool {
        let Some(project) = self.project(project) else {
            return false;
        };
        self.begin_thread(&project.id, id.to_owned(), |main, id| {
            main.place_arrival(id, tab)
        });
        let has_threads = self.has_threads(&project.id);
        let config = self.settings.config().value();
        let Some(draft) = self.threads.drafts.iter_mut().find(|one| one.row.id == id) else {
            return false;
        };
        (draft.carried, draft.brought) = (placed.carried, placed.brought);
        draft.aim(&project, config, has_threads);
        (draft.route, draft.mode, draft.base) = (placed.route, placed.mode, placed.base);
        draft.from_origin = placed.from_origin;
        true
    }

    /// Lets go of the sends that wait for a machine, `but` these threads'. True when there was one.
    pub(super) fn drop_wanted_drafts(&mut self, but: &[String]) -> bool {
        let waiting = { self.threads.drafts.iter_mut() }
            .filter(|draft| !but.contains(&draft.row.id))
            .filter_map(|draft| draft.route.wanted.take());
        waiting.count() > 0
    }

    /// A new thread of the project that nothing is in yet, the open one before the others: "New
    /// thread" takes it, and one that something is written in stays in the list
    /// (`useHandleNewThread`).
    pub(super) fn empty_draft(&self, project: &str, group: Option<&str>) -> Option<String> {
        let empty = |draft: &&Draft| {
            draft.row.project_id == project
                // A group's new thread stays that group's; an ordinary one does not become one.
                && draft.row.group.as_deref().map(|it| it.group.id.as_str()) == group
                && draft.stage == Stage::Writing
                && !self.holds_content(draft)
                // One with a checkout, made or on its way, is that pull request's: not for another.
                && draft.checkout.is_none()
                // So is one given a branch's worktree: the next asking is not for that folder.
                && draft.worktree.is_none()
                && !self.awaits_checkout(&draft.row.id)
        };
        let open = self.thread_id().and_then(|id| self.threads.find(id));
        let found = open
            .filter(empty)
            .or_else(|| self.threads.drafts.iter().find(empty));
        found.map(|draft| draft.row.id.clone())
    }

    /// The time of day, so that the drafts of several servers have one order.
    fn next_begun(&self) -> u64 {
        let begun = self.threads.drafts.iter().map(|draft| draft.begun);
        let now = u64::try_from(self.outbox_time()).unwrap_or_default();
        now.max(begun.max().unwrap_or_default() + 1)
    }

    /// The group a new thread was begun in.
    pub(super) fn draft_group(&self, id: &str) -> Option<Group> {
        let member = self.threads.find(id)?.row.group.as_deref()?;
        Some(member.group.clone())
    }

    /// Opens the new thread of a project: the one being written, or another.
    pub fn new_thread_in(&mut self, project: &str) {
        self.new_thread_of(project, None);
    }

    /// The same for a thread that starts in `group`.
    pub fn new_thread_of(&mut self, project: &str, group: Option<Group>) {
        let Some(project) = self.project(project) else {
            return;
        };
        let of = group.as_ref().map(|group| group.id.as_str());
        let id = self.empty_draft(&project.id, of);
        let id = id.unwrap_or_else(|| self.new_id("thread"));
        self.start_over(&project, &id);
        self.begin_thread(&project.id, id.clone(), |main, id| main.give_tab_to(id));
        // Also takes the group's current name.
        if let Some(draft) = self.threads.find_mut(&id) {
            draft.row.group = group.map(|group| Arc::new(Member::drafted(group)));
        }
    }

    /// An empty new thread that is taken again starts with the model the settings say now, not with
    /// the one that was picked in it before it was left. One on the screen keeps its pick
    /// (`useHandleNewThread`). A picked access stays, as upstream's does: it may also be that of a
    /// prompt that comes back from a send to several models.
    fn start_over(&mut self, project: &Project, id: &str) {
        // A server that is not on the window keeps its panes, which nobody sees.
        let seen = self.pane_of(id).is_some() && !self.aside;
        if self.threads.find(id).is_none() || seen {
            return;
        }
        if let Some(chosen) = self.field.chosen.get_mut(id) {
            chosen.model = None;
        }
        let from = self.thread_row().filter(|row| row.id != id);
        let carried = from.map(|row| row.selection.clone());
        let has_threads = self.has_threads(&project.id);
        let config = self.settings.config().value();
        let Some(draft) = self.threads.drafts.iter_mut().find(|one| one.row.id == id) else {
            return;
        };
        draft.several = None;
        draft.brought = None;
        if let Some(carried) = carried.filter(|selection| !selection.model.is_empty()) {
            draft.carried = Some(carried);
        }
        draft.aim(project, config, has_threads);
    }

    /// Opens the new thread of this id, with what is written where it is one already.
    fn begin_thread(&mut self, project: &str, id: String, place: impl FnOnce(&mut Self, &str)) {
        let Some(project) = self.project(project) else {
            return;
        };
        if self.threads.find(&id).is_none() {
            let carried = self.thread_row().map(|row| row.selection.clone());
            let mut draft = Draft {
                row: start::draft_row(&id, &project, ModelSelection::default(), "full-access"),
                carried: carried.filter(|selection| !selection.model.is_empty()),
                brought: None,
                defaults: Defaults::default(),
                mode: None,
                base: None,
                worktree: None,
                from_origin: None,
                refs: None,
                stage: Stage::Writing,
                launching: None,
                listed: None,
                made_at: None,
                unconfirmed: None,
                prepares: false,
                starts_from: None,
                checkout: None,
                several: None,
                tracks: false,
                no_project: false,
                route: Route::default(),
                begun: self.next_begun(),
                read_for: None,
                heard: None,
            };
            draft.aim(
                &project,
                self.server_config().value(),
                self.has_threads(&project.id),
            );
            self.threads.drafts.push(draft);
        }
        place(self, &id);
        self.open_thread(&id);
        self.ask_refs(&id);
    }

    /// Another project for the new thread that is open; what was written goes with it.
    pub fn choose_project(&mut self, project: &str) {
        let Some(draft) = self.new_draft() else {
            return;
        };
        if draft.stage != Stage::Writing || draft.row.project_id == project {
            return;
        }
        let id = draft.row.id.clone();
        // What is written goes along (`moveDraftToProject`); an empty one gives way to the empty
        // one that the project has.
        let holds = self.holds_content(draft);
        self.drop_picks();
        let taken = !holds && self.empty_draft(project, None).is_some();
        let Some(project) = self.project(project) else {
            return;
        };
        if taken {
            self.new_thread_in(&project.id);
            return;
        }
        // What is checked out in the project it leaves is not for it.
        self.leave_checkout(&id);
        let has_threads = self.has_threads(&project.id);
        let config = self.settings.config().value();
        if let Some(draft) = self.threads.drafts.iter_mut().find(|one| one.row.id == id) {
            (draft.base, draft.mode, draft.refs) = (None, None, None);
            (draft.worktree, draft.from_origin) = (None, None);
            draft.checkout = None;
            draft.brought = None;
            draft.aim(&project, config, has_threads);
        }
        self.threads.menu = None;
        self.ask_refs(&id);
    }

    pub(super) fn project(&self, id: &str) -> Option<Project> {
        let found = self.view.shell.projects.iter().find(|one| one.id == id)?;
        Some(Project::clone(found))
    }

    fn has_threads(&self, project: &str) -> bool {
        let mut threads = self.view.shell.threads.iter();
        threads.any(|row| row.project_id == project)
    }

    /// What the settings say changed: the threads being written start with it.
    pub(super) fn aim_drafts(&mut self) {
        let drafts: Vec<String> = { self.threads.drafts.iter() }
            .filter(|draft| draft.stage == Stage::Writing)
            .map(|draft| draft.row.id.clone())
            .collect();
        for id in drafts {
            self.aim_draft(&id);
        }
    }

    fn aim_draft(&mut self, id: &str) {
        let project = self.threads.find(id).map(|draft| &draft.row.project_id);
        let Some(project) = project.and_then(|project| self.project(project)) else {
            return;
        };
        let has_threads = self.has_threads(&project.id);
        let config = self.settings.config().value();
        if let Some(draft) = self.threads.drafts.iter_mut().find(|one| one.row.id == id) {
            draft.aim(&project, config, has_threads);
        }
    }

    /// The refs of the folder of the open new thread, asked anew.
    pub(super) fn reload_refs(&mut self) {
        if let Some(id) = self.new_draft().map(|draft| draft.row.id.clone()) {
            self.ask_refs(&id);
        }
    }

    pub(super) fn ask_refs(&mut self, id: &str) {
        self.ask_repositories(id);
        // Nothing can answer now: [`Main::follow_drafts`] asks once something can.
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return;
        }
        let Some(draft) = self.threads.find(id) else {
            return;
        };
        let (id, cwd) = (id.to_owned(), draft.folder().to_owned());
        let read = self.folder_read(draft);
        if let Some(draft) = self.threads.find_mut(&id) {
            draft.read_for = Some(read);
        }
        let call = Call::read("vcs.listRefs", json!({"cwd": cwd}));
        self.call(call, move |main, answer| {
            let Some(draft) = main.threads.find_mut(&id) else {
                return;
            };
            // Another project or worktree can have been chosen since.
            if draft.folder() != cwd {
                return;
            }
            match answer {
                Ok(answer) => draft.refs = Some(Refs::read(&answer)),
                Err(refusal) => main.say(None, refusal_words(&refusal)),
            }
            main.close_lost_workspaces();
            // It may be in no repository.
            main.every_pane(Self::follow_diff);
        });
        // Every change of a new thread's project or worktree comes through here.
        self.every_pane(Self::follow_diff);
    }

    fn folder_read(&self, draft: &Draft) -> Read {
        Read {
            connection: self.handoff.connections,
            project: draft.row.project_id.clone(),
            folder: draft.folder().to_owned(),
            tracked: self.tracks_folders(&draft.row.project_id),
        }
    }

    /// Asks what the new threads do not know of their folders: the server can answer only now, or
    /// their project has changed. Once for each such state, however often the list is heard.
    pub(super) fn follow_drafts(&mut self) {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return;
        }
        self.hear_branches();
        let due: Vec<String> = { self.threads.drafts.iter() }
            .filter(|draft| draft.stage != Stage::Started)
            .filter(|draft| draft.read_for.as_ref() != Some(&self.folder_read(draft)))
            .map(|draft| draft.row.id.clone())
            .collect();
        for id in due {
            self.ask_refs(&id);
        }
    }

    /// Another branch is checked out in the followed folder of a new thread, or it has become a
    /// repository: its refs, which say what it starts from, are asked anew.
    fn hear_branches(&mut self) {
        for draft in &mut self.threads.drafts {
            // One that is sent starts from what it was sent with.
            if !matches!(draft.stage, Stage::Writing | Stage::Asked(_)) {
                continue;
            }
            let Some(changes) = self.view.folders.get(draft.folder()) else {
                continue;
            };
            let heard = (changes.cwd.clone(), changes.branch.clone());
            if draft.heard.as_ref() == Some(&heard) {
                continue;
            }
            draft.heard = Some(heard);
            let differs = draft.refs.as_ref().is_some_and(|refs| {
                let current = refs.current().map(|one| one.name.as_str());
                !refs.is_repo || current != changes.branch.as_deref()
            });
            if differs {
                draft.read_for = None;
            }
        }
    }

    pub fn open_draft_menu(&mut self, menu: Menu) {
        self.threads.menu = (self.threads.menu != Some(menu)).then_some(menu);
        self.starts.on_card = false;
        self.close_menu();
        self.draft_menu_opened();
    }

    /// `onEnvModeChange`: a new worktree leaves the taken one, and the switch of the remote is the
    /// setting's again.
    pub fn choose_mode(&mut self, mode: Mode) {
        self.drop_picks();
        let mut left = false;
        if let Some(draft) = self.open_draft_mut() {
            // The base that stands on the button stays the thread's branch.
            if draft.mode() == Mode::Worktree && draft.base.is_none() {
                draft.base = draft.base().cloned();
            }
            (draft.mode, draft.from_origin) = (Some(mode), None);
            left = mode == Mode::Worktree && draft.worktree.is_some();
            if left {
                draft.hold(None);
            }
        }
        self.threads.menu = None;
        if left {
            self.reload_refs();
        }
    }

    /// Whether the new thread's access is the person's own pick or that of its machine. Before the
    /// server has told its settings, what the field says is neither.
    pub(crate) fn knows_access(&self, id: &str) -> bool {
        let chosen = self.field.chosen.get(id).and_then(|one| one.access);
        chosen.is_some() || self.server_config().value()["settings"].is_object()
    }

    /// Starts the new thread with what is in the message field.
    pub(super) fn launch(&mut self, tx: &mut Tx, then: Option<Then>) {
        let Some(draft) = self.new_draft().filter(|one| one.stage == Stage::Writing) else {
            return;
        };
        if draft.several.is_some() {
            self.launch_several();
            return;
        }
        let worktree = draft.mode() == Mode::Worktree;
        let chosen = { draft.base.as_ref() }.or_else(|| draft.base().filter(|_| worktree));
        let workspace = talia_native_client::starts::strategy(
            worktree,
            draft.held(),
            chosen.map(|one| one.name.as_str()),
            draft.refs.as_ref().is_none_or(|refs| refs.is_repo),
            draft.from_origin(),
        );
        let several = draft.tracks && worktree && draft.held().is_none();
        // Nor has the folder of one of several been read: there is no branch to choose yet.
        let unread = several && draft.refs.is_none() && chosen.is_none();
        let plain = draft.refs.as_ref().is_some_and(|refs| !refs.is_repo);
        let from_origin = draft.from_origin();
        let (id, project) = (draft.row.id.clone(), draft.row.project_id.clone());
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.notice = Some("Not sent. Not connected.".into());
            return;
        }
        let server = &self.server_config().value()["environment"]["capabilities"];
        let workspace = if unread && server["worktreeLaunchWithoutBaseRef"] == true {
            // No base is named and the server decides, as in the web app (`planComposerTurn`).
            let plain = self.repository_base(&project);
            Some(Workspace::Tracked {
                base: None,
                plain_base: (!plain.is_empty()).then_some(plain),
                from_origin,
                repositories: self.sent_repositories(&project),
            })
        } else if several {
            talia_native_client::starts::repositories::workspace(
                workspace,
                plain,
                &self.repository_base(&project),
                from_origin,
                self.sent_repositories(&project),
            )
        } else {
            workspace
        };
        let Some(workspace) = workspace else {
            self.notice = Some("Select a base branch before sending in New worktree mode.".into());
            return;
        };
        if !self.knows_access(&id) {
            self.notice = Some(ACCESS_UNKNOWN.into());
            return;
        }
        let model = self.thread_row().map(|row| self.sent_selection(row));
        let model = model.filter(|one| !one.model.is_empty());
        let Some((model, access)) = model.zip(self.access()) else {
            self.notice = Some("Choose a model first.".into());
            return;
        };
        let prepares = matches!(
            workspace,
            Workspace::Worktree { .. } | Workspace::Tracked { .. }
        );
        // A project's own commands set a new worktree up only once a person has approved them.
        if prepares && self.asks_commands_first(&id, &project, then) {
            return;
        }
        let took = Took {
            picked: self.field.chosen.get(&id).cloned().unwrap_or_default(),
            model: model.clone(),
            access,
        };
        let text = self.message_to_send();
        let context = self.with_thread_context(self.message_context(&id, &text), &text);
        let launch = Launch {
            context,
            group: self.draft_group(&id),
            thread: id.clone(),
            message: self.new_id("message"),
            project,
            text,
            model,
            access: access.to_owned(),
            workspace,
            pictures: Vec::new(),
            files: Vec::new(),
            reuse: false,
        };
        let pictures = self.field.take(&id);
        let launch = Launch {
            files: self.take_files(&id),
            pictures: pictures.clone(),
            ..launch
        };
        if let Some(draft) = self.threads.find_mut(&id) {
            draft.stage = Stage::Sending(launch.text.clone());
            draft.prepares = prepares;
            draft.starts_from = draft.is_repo().then(|| draft.branch_words());
            // The one the server is told: the tab has it once, and not first the other.
            draft.row.title = start::title(&launch.text, pictures.len());
            draft.launching = Some(Launching {
                text: launch.text.clone(),
                pictures: pictures.clone(),
                files: launch.files.clone(),
                sent: false,
                chosen: Some(took),
            });
        }
        self.list_started(&launch);
        self.show_sent(
            &id,
            &Outgoing {
                id: launch.message.clone(),
                text: launch.text.clone(),
                pictures: pictures.clone(),
                files: launch.files.clone(),
                context: launch.context.clone(),
                ..Outgoing::default()
            },
        );
        self.watch_setup();
        // Another `TextEdit` would lose the keyboard's focus.
        self.draft.replace_text("");
        self.notice = None;
        self.doubts.remove(&id);
        self.forget_gone_draft(&id);
        self.threads.menu = None;
        // The conversation begins with this message; where another one stood says nothing of it.
        self.navigate.away = false;
        self.follow_sent(tx);
        // The field stands at another place from now on, and the next key is for it: whether the
        // keyboard was in it, also when Send was clicked, or on Send, pressed by Space.
        let kept = self.draft.focused || tx.focused() == Some("send");
        if kept && self.has_keyboard(self.pane()) {
            crate::composer::focus(self, tx);
        }
        if pictures.is_empty() {
            self.send_launch(launch, json!([]));
            return;
        }
        let payload = start::persist(&launch.thread, &launch.message, &pictures);
        let call = Call::change("assets.persistChatAttachments", payload);
        self.call(call, move |main, answer| match answer {
            Ok(answer) => main.send_launch(launch, answer["attachments"].clone()),
            Err(refusal) => main.launch_refused(&launch.thread, &refusal.text),
        });
    }

    fn send_launch(&mut self, launch: Launch, attachments: Value) {
        let command = self.new_id("command");
        let id = launch.thread.clone();
        let draft = self.threads.find_mut(&id);
        let Some(launching) = draft.and_then(|one| one.launching.as_mut()) else {
            return;
        };
        launching.sent = true;
        let attachments = talia_native_client::send::with_sources(attachments, &launching.pictures);
        let title = start::title(&launch.text, launching.pictures.len());
        let payload = launch.payload(&command, &title, attachments);
        // A message of the user's, so it is sent again after a broken connection, with its
        // `commandId`: the server starts the thread once. After the minute that a call waits, it
        // is never sent again by itself.
        let call = Call::change("orchestration.launchThread", payload).repeatable();
        let message = launch.message.clone();
        self.call(call, move |main, answer| match answer {
            Ok(answer) => {
                let sequence = answer["sequence"].as_i64();
                main.sent_answered(&id, &message, sequence);
                if let Some(draft) = main.threads.find_mut(&id) {
                    draft.made_at = sequence;
                }
                main.launched(&id);
            }
            // The server may have it, and the list says so. After an unanswered launch of other
            // words the list only says that one of the two was started.
            Err(refusal)
                if refusal.tag == NOT_REACHED
                    && main.view.shell.thread(&id).is_some()
                    && main.threads.unconfirmed(&id).is_none() =>
            {
                // It has the message: its row goes once the thread is read.
                main.sent_answered(&id, &message, Some(0));
                main.launched(&id);
            }
            Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                main.launch_unanswered(&id, &refusal.text);
            }
            Err(refusal) => main.launch_refused(&id, &refusal.text),
        });
    }

    fn launched(&mut self, id: &str) {
        self.link_checkout(id);
        let launching = self.threads.find_mut(id).and_then(|draft| {
            draft.stage = Stage::Started;
            draft.unconfirmed = None;
            draft.launching.take()
        });
        if let Some(took) = launching.and_then(|one| one.chosen) {
            self.field.launched_with(id, took);
        }
        self.field.replies.remove(id);
        match self.pane_of(id) {
            Some(pane) if self.has_keyboard(pane) => {
                self.act(Action::Open(Some(id.to_owned())));
            }
            Some(_) => self.tell_followed(),
            None => {}
        }
        self.forget_started();
        self.background_launched(id);
    }

    /// The message is the field's again.
    fn give_launch_back(&mut self, id: &str, launching: Launching) {
        if let Some(draft) = self.threads.find_mut(id) {
            draft.stage = Stage::Writing;
            draft.row.title = start::NEW_THREAD.to_owned();
        }
        // What the settings said since the launch was not taken in: it goes with what they say now.
        self.aim_draft(id);
        self.forget_sent(id);
        self.field.give_back(id, launching.pictures);
        self.give_files_back(id, launching.files);
        self.put_back(id, launching.text);
    }

    /// Nothing was started.
    fn launch_refused(&mut self, id: &str, reason: &str) {
        let draft = self.threads.find_mut(id);
        let Some(launching) = draft.and_then(|one| one.launching.take()) else {
            return;
        };
        self.give_launch_back(id, launching);
        self.mark_gone_files(id, reason);
        // One started in background has its own words for this.
        let may_run = self.threads.unconfirmed(id).is_some();
        let background = self.background_refused(id, reason, may_run);
        // This launch was refused, but an earlier one of this thread may have started it.
        if self.threads.unconfirmed(id).is_some() {
            self.say_launch_unknown(id, reason, background);
            self.settle_unanswered();
            return;
        }
        self.say_of(id, format!("Not sent. {reason}"));
        if !background {
            self.tell_elsewhere(id, reason);
        }
    }

    /// Says over another thread that this one did not start, with the way back to it.
    fn tell_elsewhere(&mut self, id: &str, why: &str) {
        if self.pane_of(id).is_some() {
            return;
        }
        let draft = id.to_owned();
        let notice = Notice::error("Could not start thread").text(why);
        self.notify(
            notice
                .action("Open draft", move |main| {
                    main.close_settings();
                    main.open_draft(&draft);
                })
                .action_goes(),
        );
    }

    /// The server may have the thread. The words go back, to be sent by a person if at all; the
    /// same thread id keeps a second thread from being made of them.
    fn launch_unanswered(&mut self, id: &str, reason: &str) {
        let draft = self.threads.find_mut(id);
        let Some(launching) = draft.and_then(|one| one.launching.take()) else {
            return;
        };
        self.give_launch_back(id, launching.clone());
        // Started in background and not open: a toast of its own says so, and the field when the
        // thread is opened.
        let background = self.background_refused(id, reason, true);
        self.say_launch_unknown(id, reason, background);
        // The server takes one launch of a thread: what it has, if anything, is the first.
        if let Some(draft) = self.threads.find_mut(id) {
            draft.unconfirmed.get_or_insert(launching);
        }
        // The list may have it already.
        self.settle_unanswered();
    }

    /// `told`: a toast has said it already.
    fn say_launch_unknown(&mut self, id: &str, reason: &str, told: bool) {
        let said = format!("{UNKNOWN_LAUNCH} {reason} Look at the list before you send it again.");
        self.doubts.insert(id.to_owned(), said.clone());
        if !told {
            self.say_in(Some(id), said);
        }
    }

    /// The launches that are under way on a screen this one takes the place of: their answers go
    /// with it, and nothing is sent again by itself.
    pub(super) fn return_launches(&mut self) {
        let waiting: Vec<(String, bool)> = { self.threads.drafts.iter() }
            // One that was asked for before the app was closed waits for the server's list.
            .filter(|draft| matches!(draft.stage, Stage::Sending(_)))
            .filter_map(|draft| {
                let launching = draft.launching.as_ref()?;
                Some((draft.row.id.clone(), launching.sent))
            })
            .collect();
        for (id, sent) in waiting {
            if sent {
                self.launch_unanswered(&id, "The server had not confirmed it.");
            } else {
                self.launch_refused(&id, "Its pictures were still on the way.");
            }
        }
    }

    /// The list has a thread whose launch was not answered: it was started after all. What went
    /// back into the field and was not touched since leaves it, so that it is not said twice.
    pub(super) fn settle_unanswered(&mut self) {
        let arrived: Vec<(String, Launching)> = { self.threads.drafts.iter_mut() }
            .filter(|draft| draft.stage == Stage::Writing)
            .filter(|draft| self.view.shell.thread(&draft.row.id).is_some())
            .filter_map(|draft| Some((draft.row.id.clone(), draft.unconfirmed.take()?)))
            .collect();
        for (id, launch) in arrived {
            // Its words are in the field of the pane that shows it.
            let pane = self.pane_of(&id).unwrap_or(self.pane());
            self.in_pane(pane, |main| main.settle_launch(&id, &launch));
            if let Some(draft) = self.threads.find_mut(&id) {
                draft.launching = Some(launch);
            }
            self.launched(&id);
        }
    }

    fn settle_launch(&mut self, id: &str, launch: &Launching) {
        let open = self.thread_id() == Some(id);
        let words = if open {
            self.draft_words()
        } else {
            self.drafts.get(id).cloned().unwrap_or_default()
        };
        let mut kept = self.field.take(id);
        let mut files = self.take_files(id);
        let held = !words.is_empty() || !files.is_empty() || !kept.is_empty();
        // What was written behind it since is another message (`put_back`), and stays.
        let rest = if words.trim() == launch.text {
            Some("")
        } else {
            { words.strip_prefix(&launch.text) }.and_then(|rest| rest.strip_prefix("\n\n"))
        };
        let rest =
            rest.filter(|_| kept.starts_with(&launch.pictures) && files.starts_with(&launch.files));
        let untouched = rest.is_some();
        if let Some(rest) = rest {
            kept.drain(..launch.pictures.len());
            files.drain(..launch.files.len());
            if open && rest.is_empty() {
                self.draft.replace_text("");
            } else if open {
                self.set_draft_words(rest);
            } else if rest.is_empty() {
                self.drafts.remove(id);
            } else {
                self.drafts.insert(id.to_owned(), rest.to_owned());
            }
        }
        self.field.give_back(id, kept);
        self.give_files_back(id, files);
        self.doubts.remove(id);
        let unknown = |one: &str| one.starts_with(UNKNOWN_LAUNCH);
        if open && self.notice.as_deref().is_some_and(unknown) {
            self.notice = None;
        }
        // Words that stay are not those of the thread that was started, or not all.
        if !untouched && held {
            self.doubts.insert(id.to_owned(), STARTED_BEFORE.to_owned());
            if open {
                self.notice = Some(STARTED_BEFORE.to_owned());
            }
        }
    }

    /// The new threads that hold something, for the disk.
    pub(super) fn unsent_new_threads(&self, all: &mut BTreeMap<String, Unsent>) {
        for draft in &self.threads.drafts {
            let id = &draft.row.id;
            if draft.stage == Stage::Started || !all.contains_key(id) && draft.launching.is_none() {
                continue;
            }
            let one = all.entry(id.clone()).or_insert_with(|| Unsent {
                thread: id.clone(),
                ..Unsent::default()
            });
            one.new = Some(New {
                project: draft.row.project_id.clone(),
                worktree: draft.mode.map(|mode| mode == Mode::Worktree),
                base: draft.base.clone(),
                held: draft.worktree.clone(),
                from_origin: draft.from_origin,
                checkout: draft.checkout.clone(),
                carried: draft.carried.as_ref().map(catalog::selection),
                brought: draft.brought.as_ref().map(catalog::selection),
                begun: draft.begun,
                group: draft.row.group.as_deref().map(|it| it.group.clone()),
            });
            let message = draft.launching.as_ref().map(|launching| Message {
                text: launching.text.clone(),
                pictures: launching.pictures.clone(),
                files: launching.files.clone(),
            });
            // After a launch that was not answered, a thread in the list does not say that these
            // words are in it: they stay the field's.
            if draft.unconfirmed.is_some() {
                if let Some(message) = message {
                    one.written = message;
                }
            } else {
                one.asked = message;
            }
        }
    }

    /// The server's own list has the thread that was asked for before the app was closed, or the
    /// message goes back into its field: nothing is sent that a person does not send again.
    pub(super) fn settle_asked(&mut self) {
        // The copy of the list on this computer can be older than the launch.
        if self.view.shell.copied {
            return;
        }
        let asked: Vec<String> = { self.threads.drafts.iter() }
            .filter(|draft| matches!(draft.stage, Stage::Asked(_)))
            .map(|draft| draft.row.id.clone())
            .collect();
        for id in asked {
            if self.view.shell.thread(&id).is_some() {
                // What was written since stays in the thread's field.
                self.threads.drafts.retain(|draft| draft.row.id != id);
                if self.thread_id() == Some(id.as_str()) {
                    self.act(Action::Open(Some(id)));
                }
            } else {
                self.launch_refused(&id, super::unsent::CLOSED);
            }
        }
    }

    /// A new thread read from disk, with what it was asked and did not answer. See
    /// [`Main::settle_asked`].
    pub(super) fn restore_new_thread(&mut self, id: &str, new: &New, asked: Option<Message>) {
        let Some(project) = self.project(&new.project) else {
            return;
        };
        let carried = new.carried.clone();
        let brought = new.brought.clone();
        let mode = |worktree| {
            if worktree {
                Mode::Worktree
            } else {
                Mode::Checkout
            }
        };
        let mut draft = Draft {
            row: start::draft_row(id, &project, ModelSelection::default(), "full-access"),
            carried: carried.and_then(|one| serde_json::from_value(one).ok()),
            brought: brought.and_then(|one| serde_json::from_value(one).ok()),
            defaults: Defaults::default(),
            mode: new.worktree.map(mode),
            base: new.base.clone(),
            worktree: new.held.clone(),
            from_origin: new.from_origin,
            refs: None,
            stage: Stage::Writing,
            launching: None,
            listed: None,
            made_at: None,
            unconfirmed: None,
            prepares: false,
            starts_from: None,
            checkout: new.checkout.clone(),
            several: None,
            tracks: false,
            no_project: false,
            route: Route::default(),
            begun: new.begun,
            read_for: None,
            heard: None,
        };
        let group = new.group.clone().map(Member::drafted);
        draft.row.group = group.map(Arc::new);
        draft.aim(
            &project,
            self.server_config().value(),
            self.has_threads(&project.id),
        );
        let asked = asked.map(|mut message| {
            for picture in &message.pictures {
                self.make_thumbnail(picture);
            }
            self.tag_files(&mut message.files);
            Launching {
                text: message.text,
                pictures: message.pictures,
                files: message.files,
                sent: false,
                chosen: None,
            }
        });
        if let Some(asked) = &asked {
            draft.stage = Stage::Asked(asked.text.clone());
        }
        draft.launching = asked;
        self.threads.drafts.push(draft);
        self.ask_refs(id);
    }
}
