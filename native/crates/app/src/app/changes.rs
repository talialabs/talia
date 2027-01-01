//! What a Diff tab shows: which changes of the checkout or of a turn, the list of their files, and
//! the patches of the ones that are open.
//!
//! A thread has one Diff tab. What is open in it is an [`Open`] by the thread and not by the pane,
//! so it stays as it was while the tab is behind another one or goes to another pane. How diffs
//! are shown is one choice for all of them.

mod repositories;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use rune::Tx;
use rune_kit::diff::{DiffMode, DiffState, FileDiff, FileStatus};
use serde_json::Value;
use talia_native_client::changes::repositories::Section;
use talia_native_client::changes::{self, Against, Changed, Preview, Turn};
use talia_native_client::changes::{base, commits, tool, tree};
use talia_native_client::commits::{editors, refusal_words};
use talia_native_client::pull_code::{context, is_test};
use talia_native_client::thread::{RunStatus, Status};
use talia_native_client::time::Millis;
use talia_native_client::{Call, Refusal};
use talia_native_parts::searched::Search;

use super::Main;
use super::notices::Notice;
use super::right::Surface;

/// Patches asked for at a time.
const AT_ONCE: usize = 4;
/// About how often the view is drawn while the patches of many files come in.
const BATCHES: usize = 16;

/// Which changes are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Branch,
    Uncommitted,
    /// The turn with this number; none for the latest.
    Turn(Option<u32>),
    /// One commit of the branch.
    Commit,
    /// One file change of an agent, opened from its row.
    Call,
}

/// The list that is open over the tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Scope,
    /// The turns, behind "Turn" in the list of scopes.
    Turns,
    /// The branch's commits, behind "Commits" there.
    Commits,
    /// What the branch is compared with.
    Base,
    /// The repositories the Git scopes can read.
    Repository,
    /// The repositories the shown turn changed.
    Sections,
    /// How the lines are shown, where the header has no room for a button for each.
    Options,
}

/// The call of the agent whose changes a thread's Diff tab shows.
struct Chosen {
    /// The thread the call is one of.
    thread: String,
    item: String,
    /// Its turn, while the shown thread knows it.
    run: Option<String>,
}

/// What a diff was asked with. Another of these is another diff.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Of {
    thread: String,
    cwd: String,
    what: What,
    /// The chosen base, for the branch's changes.
    base: Option<String>,
    /// The commit that is shown.
    commit: Option<String>,
    /// Of one call of the agent: the thread it is one of, and the item.
    call: Option<(String, String)>,
    spaces: bool,
    /// Of the checkout's status when it was asked.
    revision: String,
    /// Which of the connections: what failed without one is read again on the next.
    connection: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    Checkout(Against),
    /// None while the thread has no finished turn.
    Turn(Option<Snapshot>),
    Call,
}

impl What {
    /// Whether it is the same changes, whatever has happened to them since.
    fn same_changes(self, other: Self) -> bool {
        match (self, other) {
            (Self::Turn(one), Self::Turn(two)) => {
                one.map(|one| one.ordinal) == two.map(|two| two.ordinal)
            }
            (one, two) => one == two,
        }
    }
}

/// The checkpoint of a turn as a diff of it is asked. A turn's checkpoint can be `missing` at
/// first and be taken later, or be taken again: what was answered before is then old.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Snapshot {
    ordinal: u32,
    ready: bool,
    taken: Option<Millis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Loading,
    Ready,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct File {
    pub entry: Changed,
    pub open: bool,
    /// Why its patch is not there.
    pub failed: Option<String>,
    /// Its patch is only the start of it.
    pub cut: bool,
    /// It names a test or what tests are made of.
    test: bool,
    patch: Option<FileDiff>,
    /// The whole file as the patch leaves it, once lines around the changes were opened.
    text: Option<Arc<str>>,
    /// The patch is of before the files changed again.
    stale: bool,
    asked: bool,
    /// The view has been given the patch.
    drawn: bool,
    /// The question for its text that is under way. The same file of other changes has none.
    reading: Option<u64>,
}

impl File {
    fn new(entry: Changed) -> Self {
        Self {
            test: is_test(&entry.path),
            entry,
            open: false,
            failed: None,
            patch: None,
            text: None,
            stale: false,
            asked: false,
            cut: false,
            drawn: false,
            reading: None,
        }
    }

    /// Its patch, once it has been read.
    #[must_use]
    pub fn patch(&self) -> Option<&FileDiff> {
        self.patch.as_ref()
    }

    /// Its patch, once the view has it too.
    #[must_use]
    pub fn drawn_patch(&self) -> Option<&FileDiff> {
        self.patch.as_ref().filter(|_| self.drawn)
    }
}

#[derive(Debug)]
struct Shown {
    of: Of,
    /// Answers to an earlier question are dropped.
    number: u64,
    phase: Phase,
    preview: Preview,
    files: Vec<File>,
    /// The list is asked for and not answered.
    asking: bool,
    /// The test files while they are hidden, each with its place among all of them.
    hidden: Vec<(usize, File)>,
    /// Whether they are.
    hides: bool,
    /// The patches of a turn that changed a tracked repository; none of another diff.
    sections: Vec<Section>,
    /// A person opened or closed a file here: the setting speaks only for files that are new.
    folded: bool,
}

#[derive(Default)]
pub struct State {
    /// By thread.
    scopes: HashMap<String, Scope>,
    /// What the tab is opened at: the last general choice (`defaultScope`).
    opens_at: Scope,
    pub split: bool,
    /// Long lines are cut off at the side instead of wrapped.
    pub unwrapped: bool,
    /// Changes of white space alone are shown.
    pub spaces: bool,
    spaces_by_default: bool,
    /// Files start open.
    expanded: bool,
    /// The list of the files stands beside the diff.
    pub tree: bool,
    /// The width the user has dragged that list to.
    pub tree_width: Option<f32>,
    /// What the lists of files remember, by their keys.
    pub(crate) tree_rested: HashMap<String, crate::diff_tree::Rested>,
    /// The folders of the list that are closed, by their paths.
    closed: HashSet<String>,
    /// The base chosen for a thread's branch; none for the one git finds.
    bases: HashMap<String, String>,
    /// The commit chosen for a thread.
    chosen_commits: HashMap<String, String>,
    /// The turn item chosen for a thread.
    chosen_calls: HashMap<String, Chosen>,
    /// The repository the Git scopes read for a thread instead of its folder, by its path.
    repositories: HashMap<String, String>,
    /// The repository a thread's turn diff is narrowed to, by its section's key.
    sections: HashMap<String, String>,
    /// The tabs that are open, by their thread.
    open: HashMap<String, Open>,
    /// What a thread without one reads.
    nothing: Open,
    /// The number of the last question, over all tabs.
    numbers: u64,
}

/// What is open in the Diff tab of one thread.
#[derive(Default)]
pub struct Open {
    pub menu: Option<Menu>,
    /// The file that was last picked in the list.
    pub picked: Option<String>,
    /// A file to bring into view once the diff it is in has been read.
    jump: Option<String>,
    /// A file that was asked for by name, which is shown even if it is a test.
    requested: Option<String>,
    shown: Option<Shown>,
    /// The changes against another base that are asked for. What is shown stays until they are there.
    other: Option<Other>,
    /// The changes are against another base than before: they are read from their start.
    pub(crate) from_start: bool,
    /// What the view draws the files from.
    pub view: DiffState,
    /// What has been read since the view was last given the files.
    undrawn: usize,
    /// What is typed in the list of bases, and where its mark is.
    pub(crate) bases: Search,
    refs: Option<Refs>,
    commit_list: Option<CommitList>,
    /// The repositories the thread reaches.
    reached: Option<repositories::Reached>,
    /// The status of the one that is read.
    watched: Option<repositories::Watched>,
    /// What the list showed when it was opened; it keeps that while it is open.
    opened_commits: Option<commits::Commits>,
}

impl Open {
    /// Opens or closes every file as the setting says now (`diffFilesCollapsed`). What one call
    /// changed is always open, and what a person folded stays.
    fn fold_all(&mut self, open: bool) {
        let shown = { self.shown.as_mut() }.filter(|shown| shown.of.what != What::Call);
        let Some(shown) = shown.filter(|shown| !shown.folded) else {
            return;
        };
        for (_, file) in &mut shown.hidden {
            (file.open, file.failed) = (open, None);
        }
        for (index, file) in shown.files.iter_mut().enumerate() {
            (file.open, file.failed) = (open, None);
            self.view.set_collapsed(index, !open);
        }
    }
}

/// The question for the branch's changes against another base.
#[derive(Debug)]
struct Other {
    of: Of,
    /// Answers to an earlier question are dropped.
    number: u64,
}

/// The branch's commits, as far as the server has answered.
#[derive(Debug)]
struct CommitList {
    cwd: String,
    base: Option<String>,
    read: Option<Result<commits::Commits, String>>,
}

/// The refs a base is chosen from, as far as the server has answered.
#[derive(Debug, Default)]
struct Refs {
    cwd: String,
    query: String,
    local: Option<Vec<base::Ref>>,
    remote: Option<Vec<base::Ref>>,
}

impl State {
    /// What is open in the Diff tab of a thread.
    #[must_use]
    pub fn of(&self, thread: Option<&str>) -> &Open {
        let open = thread.and_then(|thread| self.open.get(thread));
        open.unwrap_or(&self.nothing)
    }

    /// The same, if that thread has one.
    pub(super) fn open_in(&mut self, thread: Option<&str>) -> Option<&mut Open> {
        self.open.get_mut(thread?)
    }

    /// The view of the diff of a thread, for what is scrolled and selected in it.
    pub(crate) fn view_of(&mut self, thread: &str) -> Option<&mut DiffState> {
        Some(&mut self.open.get_mut(thread)?.view)
    }

    /// What is typed in the list of bases.
    pub(crate) fn bases_of(&mut self, thread: &str) -> Option<&mut Search> {
        Some(&mut self.open.get_mut(thread)?.bases)
    }

    fn of_mut(&mut self, thread: &str) -> &mut Open {
        self.open.entry(thread.to_owned()).or_default()
    }

    /// Whether diffs start open.
    pub(super) fn expanded_by_default(&self) -> bool {
        self.expanded
    }
}

impl Open {
    /// The files of the diff that is asked for or shown.
    pub(super) fn files(&self) -> &[File] {
        { self.shown.as_ref() }.map_or(&[], |shown| &shown.files)
    }
}

impl Main {
    /// What is open in the Diff tab of the open thread.
    #[must_use]
    pub fn diff(&self) -> &Open {
        self.changes.of(self.thread_id())
    }

    pub fn diff_mut(&mut self) -> &mut Open {
        let thread = self.thread_id().unwrap_or_default().to_owned();
        self.changes.of_mut(&thread)
    }

    /// The list over the Diff tab of a thread closes, as nobody sees it now.
    pub(super) fn close_diff_menu(&mut self, thread: &str) {
        if let Some(open) = self.changes.open_in(Some(thread)) {
            open.menu = None;
        }
    }

    /// The Diff tab of a thread was closed.
    pub(super) fn forget_diff(&mut self, thread: &str) {
        self.forget_diff_repository(thread);
        self.changes.open.remove(thread);
    }

    /// Something was read for the Diff tab of a thread. Where that is not on the screen it is drawn
    /// when it comes back ([`Main::follow_diff`]).
    fn diff_read(
        &mut self,
        thread: &str,
        take: impl FnOnce(&mut Open) -> bool,
        draw: fn(&mut Self),
    ) {
        // The tab may have been closed meanwhile, or asked something else.
        let open = self.changes.open.get_mut(thread);
        let Some(open) = open.and_then(|open| take(open).then_some(open)) else {
            return;
        };
        open.undrawn += 1;
        if let Some(pane) = self.pane_showing(thread, &Surface::Diff.id()) {
            self.in_pane(pane, |main| {
                main.ask_patches();
                draw(main);
            });
        }
    }

    #[must_use]
    pub fn diff_scope(&self) -> Scope {
        let scope = self.thread_id().and_then(|id| self.changes.scopes.get(id));
        let scope = scope.copied().unwrap_or_default();
        // A new thread has no turns and no calls: what was chosen of them shows the branch.
        if matches!(scope, Scope::Turn(_) | Scope::Call) && self.new_draft().is_some() {
            return Scope::Branch;
        }
        scope
    }

    /// The turns that changes can be shown of, the latest first. Of a turn with several
    /// checkpoints the last one counts.
    #[must_use]
    pub fn diff_turns(&self) -> Vec<Turn> {
        let turns = self.thread().map(|thread| thread.turns.to_vec());
        let mut turns = turns.unwrap_or_default();
        turns.reverse();
        turns.sort_by_key(|turn| std::cmp::Reverse(turn.ordinal));
        turns.dedup_by_key(|turn| turn.ordinal);
        turns
    }

    /// Opens the Diff tab as the card's "Changes", the list behind "+" and the key do: at the
    /// scope that was last chosen in general, whatever the thread showed before.
    pub fn open_diff(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.scope_of_the_start(thread);
        }
        self.open_surface(Surface::Diff);
    }

    /// What the thread's latest turn changed; other diffs still open where they did.
    pub fn open_turn_diff(&mut self) {
        // A turn that runs has none yet: the newest there is would be that of the one before, also
        // where every diff opens at the latest turn.
        let scope = match self.changes.opens_at {
            _ if self.has_diff_of_now() => Scope::Turn(None),
            Scope::Turn(_) => Scope::default(),
            chosen => chosen,
        };
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.changes.sections.remove(&thread);
            self.changes.scopes.insert(thread, scope);
        }
        self.open_surface(Surface::Diff);
    }

    pub(super) fn scope_of_the_start(&mut self, thread: String) {
        self.changes.sections.remove(&thread);
        self.changes.scopes.insert(thread, self.changes.opens_at);
    }

    pub fn choose_scope(&mut self, scope: Scope) {
        self.diff_mut().menu = None;
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        // One older turn of one thread is nothing to open other threads at.
        if !matches!(scope, Scope::Turn(Some(_)) | Scope::Commit | Scope::Call) {
            self.changes.opens_at = scope;
        }
        // From one turn to another the repository that is shown stays.
        if !(matches!(scope, Scope::Turn(_)) && matches!(self.diff_scope(), Scope::Turn(_))) {
            self.changes.sections.remove(&thread);
        }
        self.changes.scopes.insert(thread, scope);
        self.diff_mut().requested = None;
        self.follow_diff();
    }

    /// How many of the files are tests, shown or not.
    #[must_use]
    pub fn diff_tests(&self) -> usize {
        let shown = self.diff().shown.as_ref();
        shown.map_or(0, |shown| {
            shown.hidden.len() + shown.files.iter().filter(|file| file.test).count()
        })
    }

    #[must_use]
    pub fn hides_test_files(&self) -> bool {
        self.hide_tests()
    }

    /// Hides the test files of the shown diff, or brings them back, as the setting says now.
    fn sort_out_tests(&mut self) {
        let hide = self.hide_tests();
        let open = self.diff_mut();
        let wanted = open.requested.clone();
        let Some(shown) = &mut open.shown else {
            return;
        };
        let hidden = shown.hidden.len();
        shown.sort_out(hide, wanted.as_deref());
        if hidden != shown.hidden.len() {
            self.draw_diff();
            self.ask_patches();
        }
    }

    /// Whether the list of scopes is open, or one of the lists behind it.
    #[must_use]
    pub fn scope_menu_is_open(&self) -> bool {
        let menu = self.diff().menu;
        matches!(menu, Some(Menu::Scope | Menu::Turns | Menu::Commits))
    }

    pub fn open_diff_menu(&mut self, menu: Menu) {
        let open = self.diff_mut();
        open.menu = (open.menu != Some(menu)).then_some(menu);
        match open.menu {
            Some(Menu::Commits) => self.ask_commits(),
            Some(Menu::Base) => {
                open.bases.open();
                open.refs = None;
                self.search_bases();
            }
            _ => {}
        }
    }

    /// Opens the Diff tab at what one call of the agent changed ("Open diff" on its row). `of` is
    /// the thread the call is one of: the shown one, a side chat, or where a fork has it from.
    pub fn open_call_diff(&mut self, of: &str, item: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let items = self.thread().map(|thread| thread.items.iter());
        let run = items.and_then(|mut items| items.find(|one| one.id == item)?.run.clone());
        let chosen = Chosen {
            thread: of.to_owned(),
            item: item.to_owned(),
            run,
        };
        self.changes.chosen_calls.insert(thread.clone(), chosen);
        self.changes.scopes.insert(thread, Scope::Call);
        self.open_surface(Surface::Diff);
    }

    /// The call of the agent whose changes are shown: the thread it is one of, and the item.
    pub(crate) fn diff_call(&self) -> Option<(&str, &str)> {
        if self.diff_scope() != Scope::Call {
            return None;
        }
        let chosen = self.changes.chosen_calls.get(self.thread_id()?)?;
        Some((&chosen.thread, &chosen.item))
    }

    /// The commit that is shown, while one is.
    #[must_use]
    pub fn diff_commit(&self) -> Option<&str> {
        if self.diff_scope() != Scope::Commit {
            return None;
        }
        let sha = self.changes.chosen_commits.get(self.thread_id()?);
        sha.map(String::as_str)
    }

    /// The subject of that commit, once the server has said it.
    #[must_use]
    pub fn diff_subject(&self) -> Option<&str> {
        let shown = self.diff().shown.as_ref()?;
        let sha = self.diff_commit()?;
        (shown.preview.head.as_deref() == Some(sha))
            .then_some(shown.preview.subject.as_deref())
            .flatten()
    }

    /// Shows one commit; the one that is shown, chosen again, gives the branch's changes back.
    pub fn choose_commit(&mut self, sha: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let scope = if self.diff_commit() == Some(sha) {
            Scope::Branch
        } else {
            let chosen = (thread.clone(), sha.to_owned());
            self.changes.chosen_commits.insert(chosen.0, chosen.1);
            Scope::Commit
        };
        self.diff_mut().menu = None;
        self.changes.scopes.insert(thread, scope);
        self.follow_diff();
    }

    /// Reads the branch's commits again; what was read before is shown meanwhile.
    fn ask_commits(&mut self) {
        let row = self
            .thread_row()
            .map(|row| row.id.clone())
            .zip(self.diff_cwd());
        let Some((thread, cwd)) = row else {
            return;
        };
        let base = self.chosen_diff_base().map(str::to_owned);
        let payload = commits::payload(&cwd, base.as_deref());
        let asked = (cwd.clone(), base.clone());
        let open = self.diff_mut();
        let before = open.commit_list.take();
        let before = before.filter(|list| list.cwd == cwd && list.base == base);
        let read = before.and_then(|list| list.read);
        open.opened_commits = read.clone().and_then(Result::ok);
        open.commit_list = Some(CommitList { cwd, base, read });
        let call = Call::read("review.getBranchCommits", payload);
        self.call(call, move |main, answer| {
            let open = main.changes.open.get_mut(&thread);
            let Some(list) = open.and_then(|open| open.commit_list.as_mut()) else {
                return;
            };
            if (&list.cwd, &list.base) != (&asked.0, &asked.1) {
                return;
            }
            list.read = Some(answer.map_err(|refusal| refusal_words(&refusal)).and_then(
                |answer| {
                    let read = commits::read(&answer);
                    read.ok_or_else(|| "The server's answer could not be read.".to_owned())
                },
            ));
        });
    }

    /// The commits of the list, or why there are none; none while they are being read.
    #[must_use]
    pub fn diff_commits(&self) -> Option<Result<&commits::Commits, &str>> {
        if let Some(opened) = &self.diff().opened_commits {
            return Some(Ok(opened));
        }
        let read = self.diff().commit_list.as_ref()?.read.as_ref()?;
        Some(read.as_ref().map_err(String::as_str))
    }

    /// The base the user chose for this thread; none for the one git finds.
    #[must_use]
    pub fn chosen_diff_base(&self) -> Option<&str> {
        let base = self.changes.bases.get(self.thread_id()?);
        base.map(String::as_str)
    }

    pub fn choose_diff_base(&mut self, base: Option<String>) {
        self.diff_mut().menu = None;
        self.set_diff_base(base);
    }

    /// Closes the list of bases, and leaves another one open that came in its place.
    pub(crate) fn close_bases(&mut self) {
        let open = self.diff_mut();
        open.menu.take_if(|menu| *menu == Menu::Base);
        open.bases.close();
    }

    /// Shows the changes against another base from their first file, unless one was asked for.
    pub(crate) fn start_diff(&mut self, tx: &mut Tx) {
        let open = self.diff_mut();
        open.from_start = false;
        if open.jump.is_none() {
            open.view.scroll_to_file(0, tx);
        }
    }

    /// As [`Main::choose_diff_base`], with the list left as it is.
    pub fn set_diff_base(&mut self, base: Option<String>) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        match base {
            Some(base) => self.changes.bases.insert(thread, base),
            None => self.changes.bases.remove(&thread),
        };
        self.follow_diff();
    }

    /// Asks for the refs that have what is typed in their name, unless they have been asked for.
    pub fn search_bases(&mut self) {
        let row = self
            .thread_row()
            .map(|row| row.id.clone())
            .zip(self.diff_cwd());
        let Some((thread, cwd)) = row else {
            return;
        };
        let open = self.diff_mut();
        let query = open.bases.query().to_owned();
        let asked = open.refs.as_ref();
        if asked.is_some_and(|refs| refs.cwd == cwd && refs.query == query) {
            return;
        }
        let before = open.refs.take().filter(|refs| refs.cwd == cwd);
        // What was there stays until the answer.
        let (local, remote) = before.map_or((None, None), |refs| (refs.local, refs.remote));
        open.refs = Some(Refs {
            cwd: cwd.clone(),
            query: query.clone(),
            local,
            remote,
        });
        for remote in [false, true] {
            let payload = base::payload(&cwd, remote, &query);
            let asked = (cwd.clone(), query.clone());
            let thread = thread.clone();
            let call = Call::read("vcs.listRefs", payload);
            self.call(call, move |main, answer| {
                let open = main.changes.open.get_mut(&thread);
                let Some(refs) = open.and_then(|open| open.refs.as_mut()) else {
                    return;
                };
                if (&refs.cwd, &refs.query) != (&asked.0, &asked.1) {
                    return;
                }
                let read = answer.ok().and_then(|answer| base::read(&answer));
                let side = if remote {
                    &mut refs.remote
                } else {
                    &mut refs.local
                };
                *side = Some(read.unwrap_or_default());
            });
        }
    }

    /// The bases to choose from, or none while they are being read.
    #[must_use]
    pub fn base_choices(&self) -> Option<Vec<base::Choice>> {
        let refs = self.diff().refs.as_ref()?;
        let (local, remote) = (refs.local.as_ref()?, refs.remote.as_ref()?);
        let shown = self.diff().shown.as_ref();
        let head = shown.and_then(|shown| shown.preview.head.as_deref());
        let typed = self.diff().bases.query();
        let mut choices = base::choices(local, remote, head);
        choices.retain(|choice| base::matches(choice, typed));
        Some(choices)
    }

    /// Whether the diff shown is being read, is there, or could not be read. None: there is nothing
    /// to ask for, as in a folder that is no repository.
    #[must_use]
    pub fn diff_phase(&self) -> Option<&Phase> {
        Some(&self.diff().shown.as_ref()?.phase)
    }

    /// Whether nothing more is on its way: the list is there, and the patch of every open file.
    #[must_use]
    pub fn diff_is_settled(&self) -> bool {
        self.diff_waits() == 0
    }

    /// How many answers the diff still waits for: the list, and the patch of each open file.
    #[must_use]
    pub fn diff_waits(&self) -> usize {
        let waits = |file: &&File| {
            file.open && file.failed.is_none() && (file.stale || file.patch.is_none())
        };
        let shown = self.diff().shown.as_ref().map_or(0, |shown| {
            usize::from(shown.asking) + shown.files.iter().filter(waits).count()
        });
        shown + usize::from(self.diff_goes_elsewhere())
    }

    /// Whether another base was chosen and its changes are not there yet: what is shown is still
    /// against the one before.
    #[must_use]
    pub fn diff_goes_elsewhere(&self) -> bool {
        self.diff().other.is_some()
    }

    #[must_use]
    pub fn diff_files(&self) -> &[File] {
        self.diff().files()
    }

    /// Whether the server has nothing to read in the folder ([`Preview::absent`]).
    #[must_use]
    pub fn diff_absent(&self) -> bool {
        let shown = self.diff().shown.as_ref();
        shown.is_some_and(|shown| shown.preview.absent)
    }

    #[must_use]
    pub fn diff_truncated(&self) -> bool {
        let shown = self.diff().shown.as_ref();
        shown.is_some_and(|shown| shown.preview.truncated)
    }

    /// What the branch is compared with, while the branch's changes are shown.
    #[must_use]
    pub fn diff_base(&self) -> Option<&str> {
        let shown = self.diff().shown.as_ref()?;
        if shown.of.what != What::Checkout(Against::Base) {
            return None;
        }
        let found = shown.preview.base.as_deref();
        // What was chosen is said at once.
        let found = found.filter(|_| self.diff().other.is_none());
        Some(
            found
                .or_else(|| self.chosen_diff_base())
                .unwrap_or("Automatic"),
        )
    }

    /// The repository picked instead of the thread's folder, where the changes on screen are
    /// its own: their names are told from there.
    fn changes_repository(&self) -> Option<&str> {
        let cwd = self.thread_row()?.cwd.trim_end_matches('/');
        let of = &self.diff().shown.as_ref()?.of;
        let checkout = matches!(of.what, What::Checkout(_));
        (checkout && of.cwd.trim_end_matches('/') != cwd).then_some(of.cwd.as_str())
    }

    /// The whole path of a changed file, from the path the changes name it by: from the
    /// repository picked, else from the thread folder's own repository, and of a turn that
    /// says its repositories from the folder. A tool call may also name the whole one.
    fn changed_whole(&self, path: &str) -> Option<String> {
        let cwd = self.thread_row()?.cwd.trim_end_matches('/');
        let root = match self.changes_repository() {
            Some(repository) => repository,
            None if !self.diff_sections().is_empty() => cwd,
            None => { self.git().and_then(|status| status.root.as_deref()) }.unwrap_or(cwd),
        };
        let absolute = path.starts_with('/');
        Some(if absolute {
            path.to_owned()
        } else {
            editors::join(root, path)
        })
    }

    /// Where a changed file is in the thread's folder. None for one outside.
    #[must_use]
    pub fn changed_in_folder(&self, path: &str) -> Option<String> {
        let cwd = self.thread_row()?.cwd.trim_end_matches('/');
        let whole = self.changed_whole(path)?;
        let under = whole.strip_prefix(cwd)?.strip_prefix('/')?;
        // A turn names a repository beside the folder through its parent.
        let outside = under.split('/').any(|part| part == "..");
        (!outside).then(|| under.to_owned())
    }

    /// The changes on screen are of repositories whose own folders are known, so that one that
    /// is not in the thread's folder can be opened where it is.
    fn changes_reach_elsewhere(&self) -> bool {
        self.changes_repository().is_some() || !self.diff_sections().is_empty()
    }

    /// The name of a changed file can be pressed.
    #[must_use]
    pub fn changed_opens(&self, path: &str) -> bool {
        let elsewhere = self.changes_reach_elsewhere() && self.preferred_editor().is_some();
        self.changed_in_folder(path).is_some() || elsewhere
    }

    /// Opens a changed file's tab, as pressing its name over its lines does. A repository
    /// outside the thread's folder has no tab there, so its file opens in the editor.
    pub fn open_changed_page(&mut self, path: &str) {
        if let Some(path) = self.changed_in_folder(path) {
            self.open_file_tab(&path, false);
        } else if self.changes_reach_elsewhere()
            && let Some(whole) = self.changed_whole(path)
        {
            self.open_path(&whole, None, "Unable to open file");
        }
    }

    pub fn toggle_file(&mut self, index: usize) {
        let open = self.diff_mut();
        let Some(shown) = open.shown.as_mut() else {
            return;
        };
        let Some(file) = shown.files.get_mut(index) else {
            return;
        };
        shown.folded = true;
        file.open = !file.open;
        // One that could not be read is tried again when it is opened again.
        file.failed = None;
        open.view.set_collapsed(index, !file.open);
        self.ask_patches();
    }

    /// Reads a file whole, to open lines around its changes (`createGitDiffFileContentsLoader`).
    pub(crate) fn read_diff_context(&mut self, index: usize) {
        let asked = { self.diff().shown.as_ref() }.and_then(|shown| {
            let What::Checkout(against) = shown.of.what else {
                return None;
            };
            let file = shown.files.get(index)?;
            let patch = file.drawn_patch()?;
            let new = file.entry.path.as_str();
            let old = patch.old_path.as_deref().unwrap_or(new);
            let kind = super::pull_code::change_of(patch);
            let of = (&shown.of.cwd, &shown.preview);
            let payload = changes::contents(of.0, against, of.1, (kind, old, new));
            Some((payload, shown.of.thread.clone(), new.to_owned()))
        });
        let Some((payload, thread, path)) = asked else {
            self.diff_mut().view.fail_file_text(index);
            return;
        };
        self.changes.numbers += 1;
        let question = self.changes.numbers;
        if let Some(shown) = self.diff_mut().shown.as_mut() {
            shown.files[index].reading = Some(question);
        }
        self.call(
            Call::read(changes::CONTENTS, payload),
            move |main, answer| {
                let Some(open) = main.changes.open_in(Some(&thread)) else {
                    return;
                };
                let Some(shown) = open.shown.as_mut() else {
                    return;
                };
                // The files may have been read again since: an unchanged patch still waits.
                let mut files = shown.files.iter();
                let index =
                    files.position(|one| one.entry.path == path && one.reading == Some(question));
                let Some(index) = index else {
                    return;
                };
                let file = &mut shown.files[index];
                file.reading = None;
                let text = answer
                    .map_err(|refusal| refusal_words(&refusal))
                    .and_then(|answer| {
                        let old = answer["oldContents"].as_str();
                        let new = answer["newContents"].as_str();
                        let (Some(old), Some(new)) = (old, new) else {
                            return Err("The server's answer could not be read.".to_owned());
                        };
                        let hunks = file.patch.as_ref().map(super::pull_lines::hunks);
                        if hunks.is_some_and(|hunks| context::reproduces(&hunks, old, new)) {
                            Ok(Arc::<str>::from(new))
                        } else {
                            let words = "This file changed since the diff was loaded. Refresh the \
                                     diff to expand it.";
                            Err(words.to_owned())
                        }
                    });
                // The view has another patch until the next draw, which gives it the text as well.
                let drawn = file.drawn;
                match text {
                    Ok(text) => {
                        file.text = Some(Arc::clone(&text));
                        if drawn {
                            open.view.attach_file_text(index, text);
                        }
                    }
                    Err(why) => {
                        if drawn {
                            open.view.fail_file_text(index);
                        }
                        main.notify(Notice::error("Could not open the lines").text(why));
                    }
                }
            },
        );
    }

    /// Whether the files can be read whole, and so the lines around the changes opened.
    pub(crate) fn diff_opens_lines(&self) -> bool {
        let shown = self.diff().shown.as_ref();
        shown.is_some_and(|shown| matches!(shown.of.what, What::Checkout(_)))
    }

    /// The files of which more lines can be open than the patch has, and the old and the new lines
    /// the patch has. A comment quotes the patch, so only those take one.
    pub(crate) fn lines_of_patches(&self) -> HashMap<usize, Vec<[Range<u32>; 2]>> {
        let files = self.diff_files().iter().enumerate();
        let whole = files.filter(|(_, file)| file.text.is_some());
        let lines = whole.filter_map(|(index, file)| {
            let hunks = file.drawn_patch()?.hunks.iter().map(|hunk| {
                let side = |start: u32, count: u32| start..start.saturating_add(count);
                let old = side(hunk.old_start, hunk.old_count);
                [old, side(hunk.new_start, hunk.new_count)]
            });
            Some((index, hunks.collect()))
        });
        lines.collect()
    }

    /// Closes every file, or opens them all if none is open.
    pub fn toggle_all_files(&mut self) {
        let diff = self.diff_mut();
        diff.menu = None;
        let Some(shown) = &mut diff.shown else {
            return;
        };
        shown.folded = true;
        let open = !shown.files.iter().any(|file| file.open);
        for (index, file) in shown.files.iter_mut().enumerate() {
            file.open = open;
            file.failed = None;
            diff.view.set_collapsed(index, !open);
        }
        self.ask_patches();
    }

    /// The lines of the list beside the diff.
    #[must_use]
    pub fn diff_tree(&self) -> Vec<tree::Line> {
        tree::lines(&paths(self.diff_files()), &self.changes.closed)
    }

    /// Opens or closes a folder of the list.
    pub fn toggle_folder(&mut self, path: &str) {
        if !self.changes.closed.remove(path) {
            self.changes.closed.insert(path.to_owned());
        }
    }

    /// Whether some folder of the list is closed: then all can be opened, else all closed.
    #[must_use]
    pub fn some_folder_closed(&self) -> bool {
        let folders = tree::folders(&paths(self.diff_files()));
        { folders.iter() }.any(|folder| self.changes.closed.contains(folder))
    }

    pub fn toggle_all_folders(&mut self) {
        let open = self.some_folder_closed();
        for folder in tree::folders(&paths(self.diff_files())) {
            if open {
                self.changes.closed.remove(&folder);
            } else {
                self.changes.closed.insert(folder);
            }
        }
    }

    /// A file picked in the list is opened and brought to the top of the diff.
    pub fn pick_file(&mut self, index: usize, tx: &mut Tx) {
        let Some(file) = self.diff_files().get(index) else {
            return;
        };
        let (open, path) = (file.open, file.entry.path.clone());
        self.diff_mut().picked = Some(path);
        if !open {
            self.toggle_file(index);
        }
        if let Some(shown) = &mut self.diff_mut().shown {
            shown.folded = true;
        }
        self.diff_mut().view.scroll_to_file(index, tx);
    }

    /// Brings the file at `path` into view, as soon as the diff that was asked for is read.
    pub(super) fn show_in_diff(&mut self, path: String, tx: &mut Tx) {
        // The file may sit outside the repository the view is narrowed to.
        if self.diff_section().is_some() {
            self.choose_section(None);
        }
        let open = self.diff_mut();
        (open.jump, open.requested) = (Some(path.clone()), Some(path));
        self.sort_out_tests();
        self.every_pane(|main| main.take_diff_jump(tx));
    }

    /// Goes to it, in the pane with that diff.
    pub(crate) fn take_diff_jump(&mut self, tx: &mut Tx) {
        if self.surface() != Some(&Surface::Diff) || self.diff().jump.is_none() {
            return;
        }
        let failed = match self.diff().shown.as_ref().map(|shown| &shown.phase) {
            Some(Phase::Loading) => return,
            Some(Phase::Ready) => false,
            _ => true,
        };
        let path = self.diff_mut().jump.take();
        if failed {
            return;
        }
        let files = self.diff_files().iter();
        let index = { files.enumerate() }
            .find(|(_, file)| Some(&file.entry.path) == path.as_ref())
            .map(|(index, _)| index);
        if let Some(index) = index {
            self.pick_file(index, tx);
        }
    }

    /// The panel's button is the setting "Diff layout".
    pub fn toggle_split(&mut self) {
        let layout = if self.changes.split {
            "stacked"
        } else {
            "split"
        };
        self.keep_preference("diffLayout", layout.into());
    }

    /// How diffs are shown until the panel is told otherwise: the settings of this device.
    pub(super) fn diff_defaults(&mut self, split: bool, spaces: bool, expanded: bool) {
        let changed = self.changes.expanded != expanded
            || self.changes.split != split
            || self.changes.spaces_by_default != spaces;
        if self.changes.expanded != expanded {
            self.changes.expanded = expanded;
            // Also in the diffs that are open, where a person has not said otherwise.
            for open in self.changes.open.values_mut() {
                open.fold_all(expanded);
            }
            self.every_pane(Self::follow_diff);
        }
        if self.changes.split != split {
            self.changes.split = split;
            for open in self.changes.open.values_mut() {
                open.view.set_mode(mode(split));
            }
        }
        // What the panel's own switch says stays until the setting changes.
        if self.changes.spaces_by_default != spaces {
            self.changes.spaces_by_default = spaces;
            self.changes.spaces = spaces;
            self.every_pane(Self::follow_diff);
        }
        if changed {
            self.every_pane(Self::follow_pull_settings);
        }
    }

    pub fn toggle_wrap(&mut self) {
        self.diff_mut().menu = None;
        self.changes.unwrapped = !self.changes.unwrapped;
        for open in self.changes.open.values_mut() {
            open.view.set_wrap(!self.changes.unwrapped);
        }
    }

    pub fn toggle_spaces(&mut self) {
        self.diff_mut().menu = None;
        self.changes.spaces = !self.changes.spaces;
        self.every_pane(Self::follow_diff);
    }

    pub fn refresh_diff(&mut self) {
        self.diff_mut().menu = None;
        if let Some(of) = self.wanted() {
            self.ask_diff(of);
        }
    }

    /// There is something to read again: a checkout that is known, a turn that changed files, a call.
    #[must_use]
    pub fn can_refresh_diff(&self) -> bool {
        match self.diff_scope() {
            Scope::Turn(_) => !self.diff_turns().is_empty(),
            Scope::Call => { self.thread_id() }
                .is_some_and(|thread| self.changes.chosen_calls.contains_key(thread)),
            // Until the server has said how the checkout stands there is nothing to ask for.
            Scope::Branch | Scope::Uncommitted | Scope::Commit => self.wanted().is_some(),
        }
    }

    fn wanted(&self) -> Option<Of> {
        let thread = self.thread_id()?.to_owned();
        let folder = self.thread_row()?.cwd.clone();
        let what = match self.diff_scope() {
            Scope::Turn(chosen) => {
                self.thread()?;
                let turns = self.diff_turns();
                let turn = turns.iter().find(|turn| Some(turn.ordinal) == chosen);
                What::Turn(turn.or_else(|| turns.first()).map(|turn| Snapshot {
                    ordinal: turn.ordinal,
                    ready: turn.ready,
                    taken: turn.completed,
                }))
            }
            Scope::Branch => What::Checkout(Against::Base),
            Scope::Uncommitted => What::Checkout(Against::Head),
            Scope::Commit => What::Checkout(Against::Commit),
            Scope::Call => What::Call,
        };
        let chosen = (what == What::Call)
            .then(|| self.changes.chosen_calls.get(&thread))
            .flatten();
        let cwd = match what {
            What::Checkout(_) if self.diff_resolving() => return None,
            What::Checkout(_) => self.diff_cwd()?,
            // A call's paths are told from the thread's folder.
            _ => folder,
        };
        let revision = match what {
            // A call that still runs has more to show once it ends.
            What::Call => {
                let items = self.thread().map(|thread| thread.items.iter());
                let item = items.and_then(|mut items| {
                    let chosen = chosen?;
                    items.find(|one| one.id == chosen.item)
                });
                match item {
                    Some(item) if item.status == Status::Running => "live".to_owned(),
                    _ => String::new(),
                }
            }
            // A commit stays as it is, and a turn's checkpoint is in `what`.
            What::Turn(_) | What::Checkout(Against::Commit) => String::new(),
            What::Checkout(_) => match self.diff_revision(&cwd) {
                Some(repository) => repository?,
                None => self.own_changes()?.revision.clone(),
            },
        };
        let commit = self.diff_commit().map(str::to_owned);
        let call = chosen.map(|chosen| (chosen.thread.clone(), chosen.item.clone()));
        let base = (what == What::Checkout(Against::Base))
            .then(|| self.chosen_diff_base().map(str::to_owned))
            .flatten();
        Some(Of {
            thread,
            cwd,
            what,
            base,
            commit,
            call,
            spaces: self.changes.spaces,
            revision,
            connection: self.handoff.connections,
        })
    }

    /// Asks for what the pane's Diff tab shows, unless that has been asked for. To be called
    /// whenever the view, the tab that is shown or a choice changes.
    pub(crate) fn follow_diff(&mut self) {
        if self.surface() != Some(&Surface::Diff) {
            return;
        }
        self.leave_undone_call();
        self.follow_diff_repositories();
        let Some(of) = self.wanted() else {
            (self.diff_mut().shown, self.diff_mut().other) = (None, None);
            return;
        };
        let hide = self.hide_tests();
        if { self.diff().shown.as_ref() }.is_some_and(|shown| shown.hides != hide) {
            self.sort_out_tests();
        }
        if { self.diff().other.as_ref() }.is_some_and(|other| other.of == of) {
            return;
        }
        // What was asked for is not wanted any more, as when the former base was chosen again.
        self.diff_mut().other = None;
        let open = self.diff();
        if open.shown.as_ref().is_none_or(|shown| shown.of != of) {
            self.ask_diff(of);
        } else if open.undrawn > 0 {
            // Read while the tab was behind another one.
            self.draw_diff();
            self.ask_patches();
        } else {
            // The setting may have opened files meanwhile.
            self.ask_patches();
        }
    }

    /// A call whose turn was rolled back changed nothing: the branch's changes are shown instead.
    fn leave_undone_call(&mut self) {
        if self.diff_scope() != Scope::Call {
            return;
        }
        let Some(view) = self.thread() else { return };
        let thread = view.id.clone();
        let run = self.changes.chosen_calls.get(&thread);
        let Some(run) = run.and_then(|chosen| chosen.run.as_deref()) else {
            return;
        };
        let mut runs = view.runs.iter();
        if runs.any(|one| one.id == run && one.status == RunStatus::RolledBack) {
            self.changes.scopes.insert(thread, Scope::Branch);
        }
    }

    fn ask_diff(&mut self, of: Of) {
        self.changes.numbers += 1;
        let number = self.changes.numbers;
        let shown = self.diff().shown.as_ref();
        if shown.is_some_and(|shown| shown.phase == Phase::Ready && shown.of.other_base(&of)) {
            self.ask_other_base(of, number);
            return;
        }
        self.diff_mut().other = None;
        // Of the same changes read again, what is there stays until the answer.
        let before = self.diff_mut().shown.take().filter(|shown| {
            let shown = &shown.of;
            (
                &shown.thread,
                &shown.cwd,
                &shown.base,
                &shown.commit,
                &shown.call,
            ) == (&of.thread, &of.cwd, &of.base, &of.commit, &of.call)
                && shown.spaces == of.spaces
                && shown.what.same_changes(of.what)
        });
        let folded = before.as_ref().is_some_and(|shown| shown.folded);
        let (mut phase, preview, mut files, sections) = match before {
            Some(mut shown) => {
                shown.sort_out(false, None);
                (shown.phase, shown.preview, shown.files, shown.sections)
            }
            None => (Phase::Loading, Preview::default(), Vec::new(), Vec::new()),
        };
        if matches!(phase, Phase::Failed(_)) {
            phase = Phase::Loading;
        }
        for file in &mut files {
            file.stale = true;
            file.asked = false;
            file.failed = None;
        }
        let ignore = !of.spaces;
        let call = match of.what {
            What::Call => None,
            What::Turn(None) => {
                phase = Phase::Ready;
                None
            }
            What::Turn(Some(turn)) => Some(Call::read(
                "orchestration.getTurnDiff",
                changes::turn(&of.thread, turn.ordinal, ignore),
            )),
            What::Checkout(against) => {
                let mut payload = changes::preview(&of.cwd, against, ignore);
                if let Some(base) = &of.base {
                    payload["baseRef"] = serde_json::json!(base);
                }
                if let Some(commit) = &of.commit {
                    payload["commitSha"] = serde_json::json!(commit);
                }
                Some(Call::read("review.getDiffPreview", payload))
            }
        };
        let call = call.or_else(|| {
            let (thread, item) = of.call.as_ref()?;
            Some(Call::read(
                "orchestration.getTurnItem",
                tool::payload(thread, item),
            ))
        });
        let (what, thread) = (of.what, of.thread.clone());
        self.diff_mut().shown = Some(Shown {
            of,
            number,
            phase,
            preview,
            files,
            asking: call.is_some(),
            hidden: Vec::new(),
            hides: false,
            sections,
            folded,
        });
        self.sort_out_tests();
        self.draw_diff();
        let Some(call) = call else { return };
        let folder = self.diff_folder_name();
        self.call(call, move |main, answer| {
            let expanded = main.changes.expanded;
            let narrowed = main.changes.sections.get(&thread).cloned();
            let hide = main.hide_tests();
            let take = |open: &mut Open| {
                let shown = open.shown.as_mut().filter(|one| one.number == number);
                shown
                    .map(|shown| {
                        let of = (folder.as_str(), narrowed.as_deref());
                        shown.take(what, answer, expanded, of);
                        shown.sort_out(hide, open.requested.as_deref());
                    })
                    .is_some()
            };
            main.diff_read(&thread, take, Self::draw_diff);
        });
    }

    /// Asks for the branch's changes against another base. What is shown stays where it is until they
    /// are there, and for good where the server refuses them: then the base is the one before again.
    fn ask_other_base(&mut self, of: Of, number: u64) {
        let what = of.what;
        let mut payload = changes::preview(&of.cwd, Against::Base, !of.spaces);
        if let Some(base) = &of.base {
            payload["baseRef"] = serde_json::json!(base);
        }
        let thread = of.thread.clone();
        let folder = self.diff_folder_name();
        self.diff_mut().other = Some(Other { of, number });
        let call = Call::read("review.getDiffPreview", payload);
        self.call(call, move |main, answer| {
            let (expanded, hide) = (main.changes.expanded, main.hide_tests());
            let Some(open) = main.changes.open.get_mut(&thread) else {
                return;
            };
            let Some(Other { of, .. }) = open.other.take_if(|other| other.number == number) else {
                return;
            };
            let tried = of.base.clone();
            let mut shown = Shown::new(of, number);
            shown.take(what, answer, expanded, (folder.as_str(), None));
            if let Phase::Failed(why) = shown.phase {
                let before = open.shown.as_ref().and_then(|shown| shown.of.base.clone());
                match before {
                    Some(base) => main.changes.bases.insert(thread, base),
                    None => main.changes.bases.remove(&thread),
                };
                let tried = tried.as_deref().unwrap_or("the automatic base");
                let title = format!("Couldn't compare with {tried}");
                main.notify(Notice::error(title).text(why));
                return;
            }
            shown.sort_out(hide, open.requested.as_deref());
            (open.shown, open.from_start) = (Some(shown), true);
            main.diff_read(&thread, |_| true, Self::draw_diff);
        });
    }

    /// Gives the view the files as they are now.
    fn draw_diff(&mut self) {
        let files = self.diff_files();
        let drawn = files.iter().map(|file| {
            let empty = || FileDiff::from_texts(file.entry.path.clone(), "", "");
            file.patch.clone().unwrap_or_else(empty)
        });
        let drawn = drawn.collect();
        let texts: Vec<_> = files.iter().map(|file| file.text.clone()).collect();
        let reading: Vec<bool> = files.iter().map(|file| file.reading.is_some()).collect();
        let open: Vec<bool> = files.iter().map(|file| file.open).collect();
        let (split, wrap) = (self.changes.split, !self.changes.unwrapped);
        // The checkout's files can be read whole, and the lines around the changes opened.
        let whole = self.diff_opens_lines();
        let diff = self.diff_mut();
        for file in diff.shown.iter_mut().flat_map(|shown| &mut shown.files) {
            file.drawn = file.patch.is_some();
        }
        diff.undrawn = 0;
        let diff = &mut diff.view;
        // What was opened stays open where the patch is the same.
        let opened: Vec<_> = { diff.files().iter().enumerate() }
            .filter_map(|(index, file)| Some((file.clone(), diff.gap_folds(index)?)))
            .collect();
        diff.set_files(drawn);
        diff.set_unknown_rest(whole);
        for (index, text) in texts.into_iter().enumerate() {
            if let Some(text) = text {
                diff.attach_file_text(index, text);
            }
        }
        for (file, folds) in opened {
            if let Some(index) = diff.files().iter().position(|one| *one == file) {
                diff.set_gap_folds(index, folds);
                // Nobody waits for the text of a file that is new in the list.
                if !reading[index] {
                    diff.fail_file_text(index);
                }
            }
        }
        diff.set_mode(mode(split));
        diff.set_wrap(wrap);
        for (index, open) in open.into_iter().enumerate() {
            diff.set_collapsed(index, !open);
        }
        self.mark_line_comments();
    }

    /// Gives the view a patch that has just been read, or waits for more of them: a draw copies
    /// and lays out all there is, so of many open files the patches are drawn a batch at a time.
    fn draw_batch(&mut self) {
        let open = { self.diff_files().iter() }
            .filter(|file| file.open)
            .count();
        if self.diff_is_settled() || self.diff().undrawn >= (open / BATCHES).max(1) {
            self.draw_diff();
        }
    }

    /// Asks for the patches of open files that have none, a few at a time.
    fn ask_patches(&mut self) {
        loop {
            let Some(shown) = &mut self.diff_mut().shown else {
                return;
            };
            let What::Checkout(against) = shown.of.what else {
                return;
            };
            if shown.phase != Phase::Ready
                || shown.files.iter().filter(|file| file.asked).count() >= AT_ONCE
            {
                return;
            }
            let wants = |file: &&mut File| {
                file.open
                    && !file.asked
                    && file.failed.is_none()
                    && (file.stale || file.patch.is_none())
            };
            let Some(file) = shown.files.iter_mut().find(wants) else {
                return;
            };
            file.asked = true;
            let payload = changes::file(
                &shown.of.cwd,
                against,
                &shown.preview,
                &file.entry,
                !shown.of.spaces,
            );
            let (number, path) = (shown.number, file.entry.path.clone());
            let thread = shown.of.thread.clone();
            let call = Call::read("review.getDiffPreview", payload);
            self.call(call, move |main, answer| {
                let take = |open: &mut Open| {
                    let shown = open.shown.as_mut().filter(|one| one.number == number);
                    let mut files = shown.into_iter().flat_map(|shown| {
                        let hidden = shown.hidden.iter_mut().map(|(_, file)| file);
                        shown.files.iter_mut().chain(hidden)
                    });
                    let file = files.find(|file| file.entry.path == path);
                    file.map(|file| file.take(against, answer)).is_some()
                };
                main.diff_read(&thread, take, Self::draw_batch);
            });
        }
    }
}

impl File {
    /// The answer to the question for its patch.
    fn take(&mut self, against: Against, answer: Result<Value, Refusal>) {
        (self.asked, self.stale) = (false, false);
        match answer {
            Ok(answer) => {
                let before = self.patch.take();
                let patch = changes::read_file(&answer, against).map(rune_kit::diff::parse);
                self.patch = patch.and_then(|patch| patch.into_iter().next());
                if self.patch != before {
                    (self.text, self.drawn) = (None, false);
                }
                self.cut = changes::file_is_cut(&answer, against);
                // Nothing in the patch: the file is as it was by now.
                if self.patch.is_none() {
                    let path = self.entry.path.clone();
                    self.patch = Some(FileDiff::from_texts(path, "", ""));
                }
            }
            Err(refusal) => self.failed = Some(refusal_words(&refusal)),
        }
    }
}

impl Of {
    /// Whether `other` are the changes of the same branch, against another base.
    fn other_base(&self, other: &Self) -> bool {
        let of = |one: &Self| (one.thread.clone(), one.cwd.clone(), one.what, one.spaces);
        self.what == What::Checkout(Against::Base)
            && of(self) == of(other)
            && self.base != other.base
    }
}

impl Shown {
    /// Nothing of it is there yet.
    fn new(of: Of, number: u64) -> Self {
        Self {
            of,
            number,
            phase: Phase::Loading,
            preview: Preview::default(),
            files: Vec::new(),
            asking: true,
            hidden: Vec::new(),
            hides: false,
            sections: Vec::new(),
            folded: false,
        }
    }

    /// The answer to the question for its files.
    fn take(
        &mut self,
        what: What,
        answer: Result<Value, Refusal>,
        expanded: bool,
        (folder, narrowed): (&str, Option<&str>),
    ) {
        self.asking = false;
        // All of them again, to be told from the new ones.
        self.sort_out(false, None);
        self.sections.clear();
        if let (What::Turn(_), Ok(answer)) = (what, &answer) {
            let sections = changes::repositories::sections(answer, folder);
            if sections.iter().any(|one| one.repository.is_some()) {
                let (preview, files) = repositories::of_sections(&sections, narrowed);
                self.sections = sections;
                self.show(preview, files, expanded);
                return;
            }
        }
        let read = answer
            .map_err(|refusal| refusal_words(&refusal))
            .and_then(|answer| {
                let read = match what {
                    What::Turn(_) => changes::read_turn(&answer).map(|(patch, cut)| {
                        let (mut preview, files) = of_patch(patch);
                        preview.truncated = cut;
                        (preview, files)
                    }),
                    What::Call => tool::read(&answer).map(|change| of_call(change, &self.of.cwd)),
                    What::Checkout(against) => {
                        changes::read_preview(&answer, against).map(|preview| {
                            let files = listed(&preview, &self.files);
                            (preview, files)
                        })
                    }
                };
                read.ok_or_else(|| "The server's answer could not be read.".to_owned())
            });
        match read {
            Ok((preview, files)) => self.show(preview, files, expanded),
            Err(reason) => {
                self.phase = Phase::Failed(reason);
                self.files.clear();
            }
        }
    }

    /// Takes the test files out of the list, or puts them back where they were.
    fn sort_out(&mut self, hide: bool, wanted: Option<&str>) {
        for (at, file) in self.hidden.drain(..) {
            self.files.insert(at.min(self.files.len()), file);
        }
        self.hides = hide;
        if !hide {
            return;
        }
        for (at, file) in std::mem::take(&mut self.files).into_iter().enumerate() {
            if file.test && wanted != Some(file.entry.path.as_str()) {
                self.hidden.push((at, file));
            } else {
                self.files.push(file);
            }
        }
    }

    /// The files that are shown from now on. Those of a turn come with their patches; which are
    /// open stays.
    fn show(&mut self, preview: Preview, mut files: Vec<File>, expanded: bool) {
        self.sort_out(false, None);
        for file in &mut files {
            let before = { self.files.iter() }.find(|before| before.entry.path == file.entry.path);
            file.open |= before.map_or(expanded, |before| before.open);
        }
        (self.phase, self.preview, self.files) = (Phase::Ready, preview, files);
    }
}

fn paths(files: &[File]) -> Vec<&str> {
    files.iter().map(|file| file.entry.path.as_str()).collect()
}

fn mode(split: bool) -> DiffMode {
    if split {
        DiffMode::Split
    } else {
        DiffMode::Unified
    }
}

/// The files of a new list, with what was known of the ones that were there.
fn listed(preview: &Preview, before: &[File]) -> Vec<File> {
    let of = |entry: &Changed| {
        let known = before
            .iter()
            .find(|file| file.entry.path == entry.path)
            .cloned();
        match known {
            Some(mut file) => {
                file.entry = entry.clone();
                file
            }
            None => File::new(entry.clone()),
        }
    };
    preview.files.iter().map(of).collect()
}

/// What one call changed, its files open and named from the thread's folder.
fn of_call(change: tool::ToolDiff, cwd: &str) -> (Preview, Vec<File>) {
    let parsed = match &change.texts {
        Some((path, before, after)) => vec![FileDiff::from_texts(path.clone(), before, after)],
        None => rune_kit::diff::parse(&change.patch),
    };
    let inside = format!("{}/", cwd.trim_end_matches('/'));
    let named = |mut parsed: FileDiff| {
        // Claude records whole paths.
        for path in [&mut parsed.old_path, &mut parsed.new_path] {
            if let Some(path) = path
                && let Some(rest) = path.strip_prefix(&inside)
            {
                *path = rest.to_owned();
            }
        }
        parsed
    };
    let mut files = of_files(parsed.into_iter().map(named).collect());
    for file in &mut files {
        file.open = true;
    }
    let preview = Preview {
        truncated: change.cut,
        ..Preview::default()
    };
    (preview, files)
}

/// The files of one patch of several.
fn of_patch(patch: &str) -> (Preview, Vec<File>) {
    (Preview::default(), of_files(rune_kit::diff::parse(patch)))
}

fn of_files(parsed: Vec<FileDiff>) -> Vec<File> {
    let file = |parsed: FileDiff| {
        let change_type = match parsed.status {
            FileStatus::Added => "new",
            FileStatus::Deleted => "deleted",
            FileStatus::Renamed | FileStatus::Copied => "rename-changed",
            FileStatus::Modified => "change",
        };
        let entry = Changed {
            path: parsed.path().to_owned(),
            previous_path: parsed.old_path.clone(),
            change_type: Some(change_type.to_owned()),
            additions: parsed.additions() as u64,
            deletions: parsed.deletions() as u64,
        };
        File {
            patch: Some(parsed),
            ..File::new(entry)
        }
    };
    let mut files: Vec<File> = parsed.into_iter().map(file).collect();
    files.sort_by(|a, b| changes::by_path(&a.entry.path, &b.entry.path));
    files
}
