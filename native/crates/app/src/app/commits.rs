//! Commit, push, pull requests and opening things in an editor: the state, and what changes it.
//! The rules of when something asks first, and what a result says, are those of the web app's
//! `GitActionsControl.tsx`.

pub mod pulls;
mod repositories;

use crate::app::notices::Notice;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::commits::editors::{self, open_payload};
use talia_native_client::commits::{
    Confirmation, Items, Next, Progress, Run, Stacked, Status, Term, confirmation, failure_words,
    feature_branch_unavailable, needs_confirmation, refusal_words,
};
use talia_native_client::details_card::repositories::Pinned;
use talia_native_client::remote_open::Reach;
use talia_native_client::time::Millis;
use talia_native_client::{Call, Follow, News, commands, threads};

use super::Main;
use super::links::Followed;

/// How long what an action has done is said (`GIT_ACTION_SUCCESS_VISIBLE_MS`).
const SHOWN_FOR: Millis = 10_000;
const STATUS: &str = "subscribeVcsStatus";
/// A pull fetches: it takes as long as the remote does.
const PULL_WITHIN: Duration = Duration::from_secs(300);

#[derive(Default)]
pub struct State {
    /// The actions that run, by folder.
    runs: Vec<Running>,
    success: Option<Success>,
    /// Folders that are being pulled or made into a repository.
    plain: HashSet<String>,
    /// The list of what can be done is shown.
    pub menu: bool,
    /// The statuses of the listed repositories, by folder, and the thread they are listed for.
    others: BTreeMap<String, Checkout>,
    others_thread: Option<String>,
    /// The listed repository whose list of actions is shown, by folder.
    row_menu: Option<String>,
    /// The thread whose repositories are all listed.
    expanded: Option<String>,
    /// The repositories added by hand, by thread. Only for as long as the app runs.
    pinned: BTreeMap<String, Vec<Pinned>>,
    /// The list of those that can be added, while it is open.
    picker: Option<repositories::Picker>,
    task: Option<repositories::Known>,
    /// The repository a worktree is being made of.
    adding: Option<String>,
    pub dialog: Option<Dialog>,
    pub question: Option<Question>,
    pub pulls: pulls::State,
    /// The message of a commit that failed, offered again, by the folder it was written for.
    retained: HashMap<String, String>,
    /// The files left out of the next commit.
    excluded: HashSet<String>,
    /// The list of the editors is shown: the key of the button that opened it.
    pub editors_open: Option<&'static str>,
    /// The editor used last, by id.
    last_editor: Option<String>,
}

pub(super) struct Checkout {
    cwd: String,
    number: u64,
    status: Option<Status>,
    error: Option<String>,
}

struct Running {
    cwd: String,
    /// The name of the listed repository it runs in; none in the thread's own folder.
    name: Option<String>,
    action: Stacked,
    term: Term,
    thread: Option<String>,
    /// The server had that thread when the action began.
    known: bool,
    /// The message typed for it.
    message: Option<String>,
    by_key: bool,
    progress: Progress,
}

/// What an action has done, said for a while.
#[derive(Debug)]
pub struct Success {
    cwd: String,
    pub title: String,
    pub description: Option<String>,
    /// None until the next tick.
    until: Option<Millis>,
}

/// The dialog "Commit changes".
pub struct Dialog {
    pub(crate) cwd: String,
    /// The branch its choice of files is about.
    branch: Option<String>,
    pub message: TextEdit,
    pub new_branch: bool,
    /// The list of the two branches is shown.
    pub choosing: bool,
}

/// An action that waits for a yes, because it goes to the default branch.
pub struct Question {
    pub words: Confirmation,
    /// Why it cannot go to a branch of its own.
    pub no_branch: Option<String>,
    cwd: String,
    action: Stacked,
    branch: String,
    by_key: bool,
}

/// What an action is started with.
struct Start {
    action: Stacked,
    message: Option<String>,
    files: Option<Vec<String>>,
    feature_branch: bool,
    expected_branch: Option<String>,
    /// The question about the default branch has been answered, or is not to be asked.
    confirmed: bool,
    /// Its result is said over the window: the buttons, which say it otherwise, may be hidden.
    by_key: bool,
}

impl Start {
    fn new(action: Stacked) -> Self {
        Self {
            action,
            message: None,
            files: None,
            feature_branch: false,
            expected_branch: None,
            confirmed: false,
            by_key: false,
        }
    }
}

impl Main {
    /// The folder whose status is followed.
    pub(crate) fn status_folder(&self) -> Option<&str> {
        self.checkout.as_ref().map(|one| one.cwd.as_str())
    }

    /// Follows the status of the open thread's folder. Called whenever the view changes.
    pub(super) fn follow_checkout(&mut self) {
        let cwd = self.thread_row().map(|row| row.cwd.as_str());
        let cwd = cwd.filter(|cwd| !cwd.is_empty());
        if self.checkout.as_ref().map(|one| one.cwd.as_str()) == cwd {
            return;
        }
        let cwd = cwd.map(str::to_owned);
        if let Some(old) = self.checkout.take() {
            self.unfollow(old.number);
        }
        // Those are of the pane with the keyboard.
        if self.is_front() {
            self.commits.menu = false;
            self.commits.row_menu = None;
            self.commits.editors_open = None;
            self.commits.dialog = None;
            self.commits.question = None;
            self.commits.excluded.clear();
        }
        let Some(cwd) = cwd else { return };
        let follow = Follow::always(STATUS, json!({ "cwd": cwd }));
        let folder = cwd.clone();
        let number = self.follow(follow, move |main, news| main.status_news(&folder, news));
        self.checkout = Some(Checkout {
            cwd,
            number,
            status: None,
            error: None,
        });
    }

    fn status_news(&mut self, cwd: &str, news: News) {
        let Some(checkout) = self.checkout.as_mut() else {
            return;
        };
        if checkout.cwd != cwd {
            return;
        }
        checkout_news(checkout, news);
        if self.is_front() {
            self.dialog_follows_branch(cwd);
        }
    }

    /// A choice of files belongs to the branch it was made on.
    fn dialog_follows_branch(&mut self, cwd: &str) {
        let branch = self.git_of(cwd).and_then(|one| one.ref_name.clone());
        if let Some(dialog) = self.commits.dialog.as_mut()
            && dialog.cwd == cwd
            && dialog.branch != branch
        {
            dialog.branch = branch;
            self.commits.excluded.clear();
        }
    }

    /// Takes one event of the status' stream. Scenes give their own.
    pub fn heard_git(&mut self, event: &Value) {
        if let Some(cwd) = self.git_cwd().map(str::to_owned) {
            self.status_news(&cwd, News::Values(vec![event.clone()]));
        }
    }

    /// The status of the open thread's folder, once the server has said it.
    #[must_use]
    pub fn git(&self) -> Option<&Status> {
        self.checkout.as_ref()?.status.as_ref()
    }

    /// The open folder gets no Git at all, whatever it says of itself (`offersGit` and
    /// `folderIsRepo`, `ThreadDetailsPanel.tsx`): a "No project" thread's folder lies in the
    /// shared scratch folder, and a task folder's plain project folder can lie in someone else's
    /// repository.
    #[must_use]
    pub(crate) fn git_is_not_ours(&self) -> bool {
        let project = self
            .thread_row()
            .and_then(|row| self.project(&row.project_id));
        project.is_some_and(|project| self.is_scratch(&project))
            || self
                .task_folder()
                .is_some_and(|task| !task.project_is_worktree)
    }

    /// Whether the open folder may be made a repository (`show.git`, `ThreadDetailsPanel.tsx`):
    /// never that of a "No project" thread, of a project with several repositories or of a task
    /// folder. Not before the server has said what the folder is.
    #[must_use]
    pub fn offers_git_init(&self) -> bool {
        let Some(row) = self.thread_row() else {
            return false;
        };
        let Some(project) = self.project(&row.project_id) else {
            return false;
        };
        !self.server_config().value().is_null()
            && !self.git_is_not_ours()
            && !project.tracks_folders
            && (!row.worktree || self.is_single_checkout())
    }

    #[must_use]
    pub fn git_error(&self) -> Option<&str> {
        self.checkout.as_ref()?.error.as_deref()
    }

    pub(super) fn git_cwd(&self) -> Option<&str> {
        Some(self.checkout.as_ref()?.cwd.as_str())
    }

    /// The status that is followed of the thread's folder or of a listed repository.
    fn checkout_of(&self, cwd: &str) -> Option<&Checkout> {
        let own = self.checkout.as_ref().filter(|one| one.cwd == cwd);
        own.or_else(|| self.commits.others.get(cwd))
    }

    #[must_use]
    pub fn git_of(&self, cwd: &str) -> Option<&Status> {
        self.checkout_of(cwd)?.status.as_ref()
    }

    #[must_use]
    pub fn git_error_in(&self, cwd: &str) -> Option<&str> {
        self.checkout_of(cwd)?.error.as_deref()
    }

    fn running_in(&self, cwd: &str) -> Option<&Running> {
        self.commits.runs.iter().find(|run| run.cwd == cwd)
    }

    /// Something that changes `cwd` is under way.
    #[must_use]
    pub fn git_busy_in(&self, cwd: &str) -> bool {
        let publishing = self.git_cwd() == Some(cwd) && self.publish_busy();
        self.running_in(cwd).is_some() || self.commits.plain.contains(cwd) || publishing
    }

    /// Something that changes the open folder is under way.
    #[must_use]
    pub fn git_busy(&self) -> bool {
        let open = self.git_cwd().is_some_and(|cwd| self.git_busy_in(cwd));
        open || self.publish_busy()
    }

    /// How the action in `cwd` goes on.
    #[must_use]
    pub fn git_progress_in(&self, cwd: &str) -> Option<&Progress> {
        Some(&self.running_in(cwd)?.progress)
    }

    /// [`Main::git_progress_in`] of the open folder.
    #[must_use]
    pub fn git_progress(&self) -> Option<&Progress> {
        self.git_progress_in(self.git_cwd()?)
    }

    /// What the last action in `cwd` has done, while it is said.
    #[must_use]
    pub fn git_success_in(&self, cwd: &str) -> Option<&Success> {
        self.commits.success.as_ref().filter(|one| one.cwd == cwd)
    }

    /// [`Main::git_success_in`] of the open folder.
    #[must_use]
    pub fn git_success(&self) -> Option<&Success> {
        self.git_success_in(self.git_cwd()?)
    }

    #[must_use]
    pub fn git_items_in(&self, cwd: &str) -> Items {
        Items::of(self.git_of(cwd), self.git_busy_in(cwd))
    }

    #[must_use]
    pub fn git_items(&self) -> Items {
        Items::of(self.git(), self.git_busy())
    }

    /// Opens or closes the list of what can be done. Opening it asks for a fresh status.
    pub fn toggle_git_menu(&mut self) {
        self.commits.menu = !self.commits.menu;
        self.commits.row_menu = None;
        if !self.commits.menu {
            return;
        }
        self.commits.editors_open = None;
        self.close_menu();
        if let Some(cwd) = self.git_cwd() {
            let payload = json!({ "cwd": cwd });
            let call = Call::read("vcs.refreshStatus", payload);
            // What it finds arrives on the status' stream.
            self.call(call, |_, _| {});
        }
    }

    /// Asks for the message and the files of a commit.
    pub fn open_commit_dialog(&mut self) {
        if let Some(cwd) = self.git_cwd().map(str::to_owned) {
            self.open_commit_dialog_in(&cwd);
        }
    }

    /// [`Main::open_commit_dialog`] for the thread's folder or a listed repository.
    pub fn open_commit_dialog_in(&mut self, cwd: &str) {
        self.close_git_menus();
        if self.checkout_of(cwd).is_none() {
            return;
        }
        self.commits.excluded.clear();
        let retained = self.commits.retained.get(cwd).cloned();
        self.commits.dialog = Some(Dialog {
            cwd: cwd.to_owned(),
            branch: self.git_of(cwd).and_then(|one| one.ref_name.clone()),
            message: TextEdit::new(retained.unwrap_or_default()),
            new_branch: false,
            choosing: false,
        });
    }

    pub fn close_git_menus(&mut self) {
        self.commits.menu = false;
        self.commits.row_menu = None;
        self.commits.picker = None;
    }

    /// The status of the folder the dialog commits in, or of the open one without a dialog.
    #[must_use]
    pub fn dialog_status(&self) -> Option<&Status> {
        match &self.commits.dialog {
            Some(dialog) => self.git_of(&dialog.cwd),
            None => self.git(),
        }
    }

    /// Whether the dialog holds words that closing it would lose. A message kept from a failed
    /// commit stays kept.
    pub(super) fn writes_a_commit(&self) -> bool {
        self.commits.dialog.as_ref().is_some_and(|dialog| {
            let kept = self.commits.retained.get(&dialog.cwd);
            let message = dialog.message.text.trim();
            !message.is_empty() && message != kept.map_or("", |words| words.trim())
        })
    }

    pub fn close_commit_dialog(&mut self) {
        self.commits.dialog = None;
        self.commits.excluded.clear();
    }

    #[must_use]
    pub fn file_excluded(&self, path: &str) -> bool {
        self.commits.excluded.contains(path)
    }

    pub fn toggle_commit_file(&mut self, path: &str) {
        if !self.commits.excluded.remove(path) {
            self.commits.excluded.insert(path.to_owned());
        }
    }

    /// The changed files and how many of them the commit takes.
    #[must_use]
    pub fn chosen_files(&self) -> (usize, usize) {
        let files = self.dialog_status();
        let files = files.map_or(&[][..], |status| &status.files);
        let chosen = files.iter().filter(|file| !self.file_excluded(&file.path));
        (chosen.count(), files.len())
    }

    /// "Include all" or "Exclude all".
    pub fn include_all(&mut self, include: bool) {
        self.commits.excluded.clear();
        if !include && let Some(status) = self.dialog_status() {
            let paths = status.files.iter().map(|file| file.path.clone());
            self.commits.excluded = paths.collect();
        }
    }

    /// The button "Commit" of the dialog.
    pub fn submit_commit(&mut self) {
        let Some(dialog) = &self.commits.dialog else {
            return;
        };
        let (chosen, all) = self.chosen_files();
        if chosen == 0 || self.git_of(&dialog.cwd).is_none() || self.git_busy_in(&dialog.cwd) {
            return;
        }
        let cwd = dialog.cwd.clone();
        let message = dialog.message.text.trim().to_owned();
        let status = self.git_of(&cwd);
        let files = (chosen < all).then(|| {
            let files = status.map_or(&[][..], |status| &status.files).iter();
            let files = files.filter(|file| !self.file_excluded(&file.path));
            files.map(|file| file.path.clone()).collect()
        });
        let start = Start {
            message: Some(message).filter(|message| !message.is_empty()),
            files,
            feature_branch: dialog.new_branch,
            expected_branch: status.and_then(|one| one.ref_name.clone()),
            confirmed: dialog.new_branch,
            ..Start::new(Stacked::Commit)
        };
        self.commits.dialog = None;
        self.commits.retained.remove(&cwd);
        self.start_action_in(cwd, start);
    }

    /// "Commit & push", "Push" and "Create PR".
    pub fn run_git(&mut self, action: Stacked) {
        if let Some(cwd) = self.git_cwd().map(str::to_owned) {
            self.run_git_in(&cwd, action);
        }
    }

    /// Runs `action` in `cwd`, the thread's folder or a listed repository, and nowhere else.
    pub fn run_git_in(&mut self, cwd: &str, action: Stacked) {
        self.close_git_menus();
        self.start_action_in(cwd.to_owned(), Start::new(action));
    }

    /// What a result offered next, which is said as it was: only for the checkout it was offered
    /// for, since the message can outlive the look at it.
    fn run_offered(&mut self, cwd: &str, action: Stacked) {
        if self.git_of(cwd).is_some() {
            let start = Start {
                by_key: true,
                ..Start::new(action)
            };
            self.start_action_in(cwd.to_owned(), start);
        }
    }

    /// `git.commitPush`. False when the list of actions does not offer it now.
    pub(super) fn commit_push_by_key(&mut self) -> bool {
        let offered = self.git_items().commit_push;
        if offered.is_none_or(|item| item.why.is_some()) {
            return false;
        }
        self.commits.menu = false;
        self.start_action(Start {
            by_key: true,
            ..Start::new(Stacked::CommitPush)
        });
        true
    }

    fn start_action(&mut self, start: Start) {
        if let Some(cwd) = self.git_cwd().map(str::to_owned) {
            self.start_action_in(cwd, start);
        }
    }

    fn start_action_in(&mut self, cwd: String, start: Start) {
        if self.git_busy_in(&cwd) || self.checkout_of(&cwd).is_none() {
            return;
        }
        let status = self.git_of(&cwd).cloned().unwrap_or_default();
        let name = self.repository_name(&cwd);
        let on_default = !start.feature_branch && status.is_default_ref;
        if !start.confirmed
            && needs_confirmation(start.action, on_default)
            && let Some(branch) = status.ref_name.clone()
        {
            let commits = start.action.commits() && status.has_changes;
            let mut words = confirmation(start.action, &branch, commits, status.term());
            // A question about a listed repository says which one.
            if let Some(name) = &name {
                let what = words.description;
                words.description = format!("Repository {name}, branch {branch}. {what}");
            }
            self.commits.question = Some(Question {
                words,
                no_branch: feature_branch_unavailable(start.action, &branch, status.has_changes),
                cwd,
                action: start.action,
                branch,
                by_key: start.by_key,
            });
            // Asked for by a message's button, perhaps: the question is on this server's screen.
            self.goes_there(true);
            return;
        }
        let thread = self.thread_id().map(str::to_owned);
        // The server has not got a new thread yet, and is told of none.
        let known = thread.clone().filter(|_| self.new_draft().is_none());
        let on_server = known.is_some();
        let run = Run {
            action_id: self.new_id("action"),
            cwd: cwd.clone(),
            action: start.action,
            message: start.message.clone(),
            files: start.files,
            feature_branch: start.feature_branch,
            expected_branch: start.expected_branch,
            thread: known,
            project: None,
        };
        self.commits.success = None;
        self.notice = None;
        self.commits.runs.push(Running {
            cwd: cwd.clone(),
            name,
            action: start.action,
            term: status.term(),
            thread,
            known: on_server,
            message: start.message,
            by_key: start.by_key,
            progress: Progress::default(),
        });
        let follow = Follow::once(Run::METHOD, run.payload());
        self.follow(follow, move |main, news| main.action_news(&cwd, news));
    }

    /// An answer to the question about the default branch.
    pub fn answer_question(&mut self, feature_branch: bool) {
        let Some(question) = self.commits.question.take() else {
            return;
        };
        if self.git_of(&question.cwd).is_none() || (feature_branch && question.no_branch.is_some())
        {
            return;
        }
        let start = Start {
            feature_branch,
            expected_branch: Some(question.branch),
            confirmed: true,
            by_key: question.by_key,
            ..Start::new(question.action)
        };
        self.start_action_in(question.cwd, start);
    }

    /// The branch was made in `cwd`, where a new thread was being written. It may have gone to
    /// another project since: then it is not that one's.
    fn draft_got_branch(&mut self, thread: &str, cwd: &str, branch: &str) {
        let draft = self.threads.draft_mut(thread);
        let writes = |draft: &&mut super::threads::Draft| {
            draft.stage == super::threads::Stage::Writing && draft.folder() == cwd
        };
        let Some(draft) = draft.filter(writes) else {
            return;
        };
        draft.base = Some(threads::Ref {
            name: branch.to_owned(),
            ..threads::Ref::default()
        });
        self.ask_refs(thread);
    }

    fn action_news(&mut self, cwd: &str, news: News) {
        let Some(index) = self.commits.runs.iter().position(|run| run.cwd == cwd) else {
            return;
        };
        match news {
            // It is asked only once.
            News::Again => {}
            News::Values(events) => {
                for event in &events {
                    self.commits.runs[index].progress.hear(event);
                }
            }
            News::Ended(refusal) => {
                let run = self.commits.runs.remove(index);
                let Some(done) = run.progress.done else {
                    let why = failure_words(&run.progress, refusal.as_ref());
                    let title = run.action.title(run.term);
                    let title = match &run.name {
                        Some(name) => format!("{name}: {title}"),
                        None => title,
                    };
                    // It stays until it is closed, as there ("Action failed").
                    let notice = Notice::error(format!("{title} failed")).text(why).stays();
                    self.notify(match &run.thread {
                        Some(thread) => notice.in_thread(thread.clone()),
                        None => notice,
                    });
                    if let Some(message) = run.message {
                        self.commits.retained.insert(run.cwd, message);
                    }
                    return;
                };
                if done.committed {
                    self.commits.excluded.clear();
                }
                let said_in = run.thread.clone();
                // A branch made in a listed repository is not the thread's.
                let own = run.name.is_none();
                let made = run.thread.zip(done.branch).filter(|_| own);
                // The server has not got a new thread yet: the branch is written down here
                // (`persistThreadBranchSync`).
                let made = made.filter(|(thread, branch)| {
                    let there = run.known || self.view.shell.thread(thread).is_some();
                    if !there {
                        self.draft_got_branch(thread, &run.cwd, branch);
                    }
                    there
                });
                if let Some((thread, branch)) = made {
                    let command = self.new_id("command");
                    let payload = commands::branch(&command, &thread, &branch);
                    self.call(Call::command(payload), |main, answer| {
                        if let Err(refusal) = answer {
                            main.notify(Notice::error(refusal_words(&refusal)));
                        }
                    });
                }
                let (title, description) = if done.opened_request {
                    (format!("Created {}", run.term.short()), None)
                } else {
                    (done.title, done.description)
                };
                if run.by_key {
                    let notice = Notice::success(title).lasting(SHOWN_FOR);
                    let notice = match description {
                        Some(words) => notice.text(words),
                        None => notice,
                    };
                    let notice = match done.next {
                        Some(next) => offer(notice, next, said_in.clone(), run.cwd),
                        None => notice,
                    };
                    self.notify(match said_in {
                        Some(thread) => notice.in_thread(thread),
                        None => notice,
                    });
                    return;
                }
                self.commits.success = Some(Success {
                    cwd: run.cwd,
                    title,
                    description,
                    until: None,
                });
            }
        }
    }

    pub fn pull_in(&mut self, cwd: &str) {
        self.close_git_menus();
        let why = self.git_items_in(cwd).pull.map(|item| item.why);
        if why != Some(None) {
            return;
        }
        self.plain_action(cwd.to_owned(), "vcs.pull", "Pull failed", |answer| {
            let text = |name: &str| answer[name].as_str().unwrap_or_default();
            let branch = text("refName");
            if text("status") != "pulled" {
                let words = format!("{branch} is already synchronized.");
                return Some(("Already up to date".to_owned(), words));
            }
            let from = match text("upstreamRef") {
                "" => "upstream",
                upstream => upstream,
            };
            Some(("Pulled".to_owned(), format!("Updated {branch} from {from}")))
        });
    }

    /// "Sync ref": what upstream has, or else what the branch is ahead.
    pub fn sync_in(&mut self, cwd: &str) {
        if self.git_of(cwd).is_some_and(|status| status.behind > 0) {
            self.pull_in(cwd);
        } else {
            self.run_git_in(cwd, Stacked::Push);
        }
    }

    /// "Initialize Git".
    pub fn init_git(&mut self) {
        self.commits.menu = false;
        if !self.offers_git_init() {
            return;
        }
        if let Some(cwd) = self.git_cwd().map(str::to_owned) {
            self.plain_action(cwd, "vcs.init", "Git initialization failed", |_| None);
        }
    }

    /// An action with one answer, done on `cwd`.
    fn plain_action(
        &mut self,
        cwd: String,
        method: &'static str,
        failed: &'static str,
        said: fn(&Value) -> Option<(String, String)>,
    ) {
        if self.git_busy_in(&cwd) || self.checkout_of(&cwd).is_none() {
            return;
        }
        self.commits.success = None;
        self.notice = None;
        self.commits.plain.insert(cwd.clone());
        // What fails is of the thread it was asked from, as in T3 Code: it lasts, so it must not
        // lie over another thread or page without saying which folder it is about.
        let thread = self.thread_id().map(str::to_owned);
        let call = Call::change(method, json!({ "cwd": cwd })).within(PULL_WITHIN);
        self.call(call, move |main, answer| {
            main.commits.plain.remove(&cwd);
            match answer {
                Ok(answer) => {
                    main.commits.success = said(&answer).map(|(title, description)| Success {
                        cwd,
                        title,
                        description: Some(description),
                        until: None,
                    });
                }
                Err(refusal) => {
                    let mut notice = Notice::error(failed).text(refusal_words(&refusal));
                    // "Pull failed" stays there; "Git initialization failed" does not.
                    if method == "vcs.pull" {
                        notice = notice.stays();
                    }
                    main.notify(match thread {
                        Some(thread) => notice.in_thread(thread),
                        None => notice,
                    });
                }
            }
        });
    }

    /// The editors that the server has, by id and name.
    #[must_use]
    pub fn editors(&self) -> Vec<(&'static str, &'static str)> {
        editors::editors(self.settings.config().value())
    }

    /// The one that "Open in …" takes.
    #[must_use]
    pub fn preferred_editor(&self) -> Option<(&'static str, &'static str)> {
        editors::preferred(&self.editors(), self.commits.last_editor.as_deref())
    }

    /// The one that "Open in …" takes for the thread's folder, of [`Main::folder_editors`].
    #[must_use]
    pub fn folder_preferred(&self) -> Option<(&'static str, &'static str)> {
        editors::preferred(&self.folder_editors(), self.commits.last_editor.as_deref())
    }

    /// The editor that was used last.
    pub(super) fn used_editor(&mut self, editor: &str) {
        self.commits.last_editor = Some(editor.to_owned());
    }

    /// Opens the open thread's folder, in the preferred editor when none is named.
    pub fn open_folder(&mut self, editor: Option<&'static str>) {
        self.commits.editors_open = None;
        let folder = self.thread_row().map(|row| row.cwd.clone());
        let Some(folder) = folder.filter(|folder| !folder.is_empty()) else {
            return;
        };
        match self.folder_reach() {
            Reach::Here => self.open_path(&folder, editor, "Unable to open"),
            Reach::Over(host) => {
                if let Some(editor) = editor.or_else(|| Some(self.folder_preferred()?.0)) {
                    self.open_over_ssh(&host, &folder, editor, false);
                }
            }
            Reach::Nowhere => {}
        }
    }

    /// Opens a changed file of the checkout.
    pub fn open_changed_file(&mut self, path: &str) {
        let status = self.dialog_status();
        let Some(root) = status.and_then(|status| status.root.as_deref()) else {
            self.notify(Notice::error("Editor opening is unavailable."));
            return;
        };
        let path = editors::join(root, path);
        self.open_path(&path, None, "Unable to open file");
    }

    pub(crate) fn open_path(
        &mut self,
        path: &str,
        editor: Option<&'static str>,
        failed: &'static str,
    ) {
        let Some(editor) = editor.or_else(|| Some(self.preferred_editor()?.0)) else {
            return;
        };
        self.commits.last_editor = Some(editor.to_owned());
        let call = Call::change(editors::OPEN, open_payload(path, editor));
        self.call(call, move |main, answer| {
            if let Err(refusal) = answer {
                main.notify(Notice::error(failed).text(refusal_words(&refusal)));
            }
        });
    }

    /// Notes when what is shown began, and takes away what has been said long enough. True when
    /// something went.
    pub(super) fn tick_git(&mut self, now: Millis) -> bool {
        for run in &mut self.commits.runs {
            run.progress.stamp(now);
        }
        let unasked = self.commits.pulls.tick(now)
            | self.pull_talk_tick(now)
            | self.pull_branch_tick(now)
            | self.pull_head_tick(now)
            | self.row_merge_tick(now)
            | self.pull_guide_tick(now);
        let Some(success) = self.commits.success.as_mut() else {
            return unasked;
        };
        let until = *success.until.get_or_insert(now + SHOWN_FOR);
        let over = until <= now;
        if over {
            self.commits.success = None;
        }
        over || unasked
    }

    /// When what is shown here changes by itself.
    pub(super) fn git_changes_at(&self, now: Millis) -> Option<Millis> {
        let running = !self.commits.runs.is_empty();
        let second = running.then(|| now - now % 1_000 + 1_000);
        let gone = self.commits.success.as_ref().and_then(|one| one.until);
        let asks = self.commits.pulls.changes_at();
        let closes = self.pull_talk_changes_at();
        second
            .into_iter()
            .chain(gone)
            .chain(asks)
            .chain(closes)
            .chain(self.pull_branch_changes_at())
            .chain(self.pull_head_changes_at())
            .chain(self.row_merge_changes_at())
            .chain(self.pull_guide_changes_at())
            .min()
    }
}

fn checkout_news(checkout: &mut Checkout, news: News) {
    match news {
        News::Again => checkout.error = None,
        News::Values(events) => {
            for event in &events {
                Status::apply(&mut checkout.status, event);
            }
        }
        News::Ended(refusal) => checkout.error = refusal.as_ref().map(refusal_words),
    }
}

/// The button of a result, as the web app's toast has it.
fn offer(notice: Notice, next: Next, thread: Option<String>, cwd: String) -> Notice {
    match next {
        Next::OpenRequest { label, url } => notice
            .action_tx(&label, move |main, tx| {
                // Beside the thread where it can be read, else in the browser.
                let opened = match main.follow_link(&url, false) {
                    Followed::Done => true,
                    Followed::Browser(url) => tx.open_url(&url).is_ok(),
                    Followed::Nothing => false,
                };
                if !opened {
                    main.notify(Notice::error("Unable to open pull request link").text(url));
                }
            })
            .action_goes(),
        Next::Run { label, action } => notice.action(&label, move |main| {
            // In the pane that shows the thread, which may not be the one with the keyboard.
            match thread.and_then(|thread| main.pane_of(&thread)) {
                Some(pane) => {
                    main.in_pane(pane, |main| main.run_offered(&cwd, action));
                }
                None => main.run_offered(&cwd, action),
            }
        }),
    }
}
