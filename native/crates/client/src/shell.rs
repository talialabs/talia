//! The list of threads: upstream's `state/shellReducer.ts`, and the rows of the sidebar.

pub mod across;
mod asking;
pub mod groups;
pub mod inbox;
pub mod order;
pub mod remote;
mod returns;
pub mod short_drag;
mod unseen;

pub(crate) use self::asking::is_live;
pub use self::asking::{Asking, Errand};
use self::returns::Returns;

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::alerts::Facts;
use crate::background::{self, Task};
use crate::forks::lineage::Kin;
use crate::glance::Glance;
use crate::palette::{Opens, Used};
use crate::thread_pulls::identity;
use crate::threads::outbox::{Change, Queued};
use crate::threads::snooze;
use crate::time::{Millis, optional};
use crate::turns::banners::{Goal, Limited};
use crate::wire::{Location, ModelSelection, Project, ShellItem, ShellSnapshot, Thread};

/// What the sidebar shows. A thread that did not change is the same `Arc` as before.
#[derive(Clone, Debug, Default)]
pub struct ShellView {
    pub projects: Vec<Arc<Project>>,
    /// By [`Section`], in the order in which the web app lists each.
    pub threads: Vec<Arc<ThreadRow>>,
    /// The whole list has arrived.
    pub loaded: bool,
    /// How far into the server's events this is.
    pub sequence: Option<i64>,
    /// The list is the copy on this computer: the server has not sent its own.
    pub copied: bool,
    /// Counts up whenever the archive may have changed: a thread left the list, archived or
    /// deleted, or the whole list came again.
    pub removals: u64,
    /// By a thread: those under it whose approvals are answered in it too.
    pub approving: Arc<HashMap<String, Vec<String>>>,
    /// The same of those that ask a question.
    pub questioning: Arc<HashMap<String, Vec<String>>>,
    /// The threads that a thread of another server gave their work.
    pub tasks: Arc<Vec<Errand>>,
    /// Counts up with each whole list, which leaves out idle subagents again.
    pub lists: u64,
    /// Of which threads it is known since the last whole list that they are not there if they are
    /// not in [`Self::threads`]: they left the list, or their family was read
    /// ([`ShellFold::hold_family`]).
    pub settled: Arc<HashSet<String>>,
}

impl ShellView {
    #[must_use]
    pub fn thread(&self, id: &str) -> Option<&Arc<ThreadRow>> {
        self.threads.iter().find(|thread| thread.id == id)
    }

    /// The same with `rows` among the threads, each where a list of the server would have it.
    #[must_use]
    pub fn with_rows(&self, rows: &[Arc<ThreadRow>]) -> Self {
        let mut view = self.clone();
        view.threads.extend(rows.iter().cloned());
        sort(&mut view.threads);
        view
    }
}

/// Whether this is a subagent's thread by its id, which is all there is to tell of one that a whole
/// list leaves out.
#[must_use]
pub fn is_subagent_id(id: &str) -> bool {
    id.starts_with("thread:subagent:") || id.starts_with("thread:delegated-task:")
}

/// One of a project's actions (`ProjectScript`).
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectAction {
    pub name: String,
    pub command: String,
    /// The whole of it, to save the list again without losing what is not read here.
    pub raw: Value,
}

impl ProjectAction {
    /// None where a newer app has made it in another way.
    #[must_use]
    pub fn read(raw: &Value) -> Option<Self> {
        Some(Self {
            name: raw["name"].as_str()?.to_owned(),
            command: raw["command"].as_str()?.to_owned(),
            raw: raw.clone(),
        })
    }

    /// A new one, as the web app's form makes it: its id from its name, one nobody has yet
    /// (`nextProjectScriptId`), the play icon, not run by itself.
    #[must_use]
    pub fn new(name: &str, command: &str, others: &[Value]) -> Self {
        let mut base = String::new();
        for sign in name.trim().chars().map(|sign| sign.to_ascii_lowercase()) {
            if sign.is_ascii_alphanumeric() {
                base.push(sign);
            } else if !base.is_empty() && !base.ends_with('-') {
                base.push('-');
            }
        }
        base.truncate(SCRIPT_ID);
        let base = base.trim_end_matches('-');
        let base = if base.is_empty() { "script" } else { base };
        let taken = |id: &str| others.iter().any(|other| other["id"] == *id);
        let numbered = |number: usize| {
            let tail = format!("-{number}");
            let room = SCRIPT_ID - tail.len();
            format!("{}{tail}", &base[..base.len().min(room)])
        };
        let id = if taken(base) {
            (2..)
                .map(numbered)
                .find(|id| !taken(id))
                .unwrap_or_default()
        } else {
            base.to_owned()
        };
        let raw = json!({
            "id": id, "name": name.trim(), "command": command.trim(), "icon": "play",
            "runOnWorktreeCreate": false,
        });
        Self {
            name: name.trim().to_owned(),
            command: command.trim().to_owned(),
            raw,
        }
    }
}

/// The longest id of an action (`MAX_SCRIPT_ID_LENGTH`).
const SCRIPT_ID: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub struct ThreadRow {
    pub id: String,
    pub title: String,
    pub project: String,
    pub model: String,
    /// `claudeAgent`, `codex`, … or the name of another account.
    pub provider: String,
    /// The accounts it ran on before the one it is on now: what it was handed off from.
    pub handed_off_from: Arc<[String]>,
    pub access: Access,
    /// The thread is in plan mode.
    pub plan_mode: bool,
    /// What the next turn would run with.
    pub selection: ModelSelection,
    pub branch: Option<String>,
    /// The folder it works in, empty while unknown.
    pub cwd: String,
    /// It works in a worktree of its own, not in the project's folder.
    pub worktree: bool,
    /// It waits for the user and no turn runs: what was asked stays after its turn.
    pub turn_over: bool,
    pub project_id: String,
    /// What it is to other threads.
    pub kin: Kin,
    /// The lists show it: not a subagent, a side chat or a workflow's step.
    pub listed: bool,
    /// Another thread delegated work to it, which keeps it out of a mention's list.
    pub delegated: bool,
    /// The thread that started it, for a subagent run by its provider's own program. Such a one
    /// takes no messages (`isProviderNativeSubagentThread`).
    pub runs_under: Option<String>,
    /// A subagent or a side chat of it waits for the user.
    pub asking: Option<Asking>,
    /// The one below it that asked last, while [`Self::asking`] is set.
    pub(crate) newest_ask: Option<asking::Newest>,
    /// The project's folder.
    pub root: String,
    /// The project's actions.
    pub actions: Arc<Vec<Value>>,
    /// The issues it is linked to.
    pub issues: Arc<Vec<crate::issues::Link>>,
    pub state: ThreadState,
    /// Why its last run failed (`lastError`).
    pub error: Option<String>,
    pub section: Section,
    /// The newest thing the user or a run did (`resolveThreadActivityTimestamp`).
    pub at: Millis,
    /// When the running turn began.
    pub since: Option<Millis>,
    /// Its latest run, and what the agent last wrote, for a subagent's row.
    pub run: crate::thread::panel::LatestRun,
    pub said: Option<Arc<str>>,
    pub marks: Watermarks,
    /// What it has been used for, for the command palette's order.
    pub used: Used,
    /// What decides whether it is worth telling (`alerts.rs`).
    pub facts: Facts,
    /// What the row says of it (`glance.rs`).
    pub glance: Glance,
    /// The pull request its card names.
    pub pull: Option<crate::commits::pulls::PullRef>,
    /// Its linked pull requests, the dismissed ones among them.
    pub pulls: Arc<Vec<crate::thread_pulls::Link>>,
    /// The one linked by hand before there were lists, and the one of its branch. The palette
    /// finds the thread by them.
    pub linked_pull: Option<crate::commits::pulls::Linked>,
    pub branch_pull: Option<crate::commits::pulls::Linked>,
    /// The group it is in, whether or not its server has groups switched on.
    pub group: Option<Arc<crate::thread_groups::Member>>,
    /// Listed first, apart from how it is doing.
    pub pinned: bool,
    /// When the user last took it out of the settled ones, as the server writes it.
    pub unsettled_at: Option<String>,
    /// When it was settled, as the server writes it.
    pub settled_at: Option<String>,
    /// The server and the thread it goes on as, once it has been handed over (`across.rs`).
    pub moved_to: Option<(String, String)>,
    /// Its move to another machine.
    pub handoff: Option<Arc<crate::handoff::Handoff>>,
    /// The machine it was moved from, while it is not yet a normal thread here.
    pub adopt_from: Option<String>,
    /// The server would refuse a move of it: a run is held back, or it came over a link below
    /// full access.
    pub move_blocked: bool,
    /// The name of its server, where a list is of more than one; the palette searches it.
    pub server_name: Option<String>,
    /// What the thread's row says still runs. None while a run is live, when the row leaves it
    /// out: then [`crate::background::Work::derive`] says.
    pub background: Option<Arc<[Task]>>,
    /// The user has it settled (`settledOverride`), so that it offers "Un-settle".
    pub settled: bool,
    /// The server is writing it a new title.
    pub retitling: bool,
    /// When it began to.
    pub retitling_since: Option<Millis>,
    /// What only its menu needs (`thread_menu.rs`).
    pub menu: crate::thread_menu::Facts,
    /// No turn is being started or run (`threadRuntimeCanArchive`).
    pub can_archive: bool,
    /// Its newest run ended with something to see (`canMarkLatestRunUnread`).
    pub can_mark_unread: bool,
    /// The snooze it is under, while its section is [`Section::Snoozed`].
    pub snooze: Option<Snooze>,
    /// What its agent works towards.
    pub goal: Option<Arc<Goal>>,
    /// A usage limit ended its latest run.
    pub limited: Option<Arc<Limited>>,
    /// Nothing of it waits on the user or is about to run.
    may_be_snoozed: bool,
    /// When a message was written that no run has taken up.
    unadopted: Option<Millis>,
    /// Its place among the pinned ones; those without one come after, newest first.
    pub pin_key: Option<String>,
    /// What its section is sorted by, newest first.
    pub(crate) order: Millis,
    /// Where the user put it among the active ones, as the server has it.
    pub(crate) active_key: Option<String>,
    /// When the server last wrote that place.
    pub(crate) active_at: Option<Millis>,
    /// What of the thread a waiting change is judged by ([`ShellView::with_queued`]).
    pub seen: Arc<str>,
    /// A change of it waits for its server.
    pub pending: bool,
    /// Whether the server's thread takes a settle, and a snooze.
    settles: bool,
    snoozes: bool,
    /// What the Active list sorts it by (`order.rs`), smallest first.
    pub(crate) active_sort: String,
    /// The same without a Working section (`activeThreadSortKey`): where the user put it, and
    /// else when it was made or last taken out of the settled (`activeThreadAnchorTimestampMs`).
    pub(crate) made_sort: String,
    /// When the user last sent to it: what a project's folder is in order of.
    pub(crate) sent: Millis,
    /// The newest thing done in it, its making and its return from the settled among them
    /// (`sortSidebarRowsByActivity`).
    pub(crate) stirred: Millis,
    /// When it was made.
    pub(crate) created: Option<Millis>,
    /// When the user last wrote in it, as a project is ranked by it.
    pub(crate) written: Option<Millis>,
}

impl ThreadRow {
    /// A row for pictures that have no server.
    #[must_use]
    pub fn sample(id: &str, title: &str, project: &str, state: ThreadState, at: Millis) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            project: project.to_owned(),
            model: "Opus 5.5".to_owned(),
            provider: "claudeAgent".to_owned(),
            handed_off_from: Arc::default(),
            access: Access::Full,
            plan_mode: false,
            selection: ModelSelection {
                instance_id: "claudeAgent".to_owned(),
                model: "claude-opus-5-5".to_owned(),
                options: Vec::new(),
            },
            branch: Some("main".to_owned()),
            cwd: String::new(),
            worktree: false,
            turn_over: false,
            project_id: "p".to_owned(),
            kin: Kin::default(),
            listed: true,
            delegated: false,
            runs_under: None,
            asking: None,
            newest_ask: None,
            root: String::new(),
            actions: Arc::default(),
            issues: Arc::default(),
            state,
            error: None,
            section: Section::of(state, false, false),
            at,
            since: (state == ThreadState::Working).then_some(at),
            run: Default::default(),
            said: None,
            marks: Watermarks::default(),
            used: Used::default(),
            facts: Facts::default(),
            glance: Glance::default(),
            pull: None,
            pulls: Arc::default(),
            linked_pull: None,
            branch_pull: None,
            handoff: None,
            group: None,
            adopt_from: None,
            move_blocked: false,
            server_name: None,
            pinned: false,
            unsettled_at: None,
            settled_at: None,
            moved_to: None,
            background: None,
            settled: false,
            retitling: false,
            retitling_since: None,
            menu: crate::thread_menu::Facts::default(),
            can_archive: !matches!(state, ThreadState::Working | ThreadState::Starting),
            can_mark_unread: matches!(state, ThreadState::Completed | ThreadState::Failed),
            snooze: None,
            goal: None,
            limited: None,
            may_be_snoozed: !matches!(state, ThreadState::NeedsApproval | ThreadState::Starting),
            unadopted: None,
            pin_key: None,
            order: at,
            active_key: None,
            active_at: None,
            active_sort: order::implied(at),
            made_sort: order::implied(at),
            sent: at,
            stirred: at,
            created: Some(at),
            written: Some(at),
            seen: Arc::from(""),
            pending: false,
            settles: true,
            snoozes: true,
        }
    }

    /// Whether a turn runs, so that there is something to stop. As the web app, this goes by the
    /// run (`derivePhase`): a card can wait for the user after its turn.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.state.is_running() && !self.turn_over
    }

    /// What the lists say of it: a subagent that asks counts as the thread asking
    /// (`resolveThreadStatusPill`).
    #[must_use]
    pub fn shown_state(&self) -> ThreadState {
        let asked = self.asking.as_ref().map(|asking| asking.approval);
        match (self.state, asked) {
            (ThreadState::NeedsApproval, _) | (_, Some(true)) => ThreadState::NeedsApproval,
            (ThreadState::NeedsInput, _) | (_, Some(false)) => ThreadState::NeedsInput,
            (state, None) => state,
        }
    }

    /// The row as the server will tell it once it has heard that the user saw the thread as of `at`.
    pub fn visit(&mut self, at: &str) {
        let Some(seen) = crate::time::millis(at) else {
            return;
        };
        self.glance.visit(&self.facts, seen);
        self.facts.visit(seen);
        self.marks.visited = Some(at.to_owned());
        let news = matches!(
            self.state,
            ThreadState::Completed | ThreadState::Failed | ThreadState::Woke
        );
        if news && self.run.completed.is_none_or(|done| done <= seen) {
            self.state = ThreadState::Idle;
        }
    }

    /// A subagent or a side chat of it waits for the user. That is the thread's own raised hand:
    /// no snooze holds it, and it cannot be snoozed (`threadRaisedHandWhileSnoozed`, `canSnooze`).
    fn ask(&mut self, asking: Asking) {
        self.asking = Some(asking);
        self.may_be_snoozed = false;
        if let Some(snooze) = self.snooze.take() {
            (self.section, self.order) = snooze.awake;
        }
        // What waits for the user is not among those that only work.
        if self.section == Section::Working {
            self.section = Section::Active;
        }
    }

    #[must_use]
    pub fn settled(mut self) -> Self {
        self.section = Section::Settled;
        self.settled = true;
        self
    }

    #[must_use]
    pub fn snoozed(mut self, until: Millis) -> Self {
        self.snooze = Some(Snooze {
            until,
            written: crate::usage::iso(until),
            awake: (self.section, self.order),
        });
        self.section = Section::Snoozed;
        self.order = -until;
        self
    }

    /// Its place among the pinned ones, if it has one.
    #[must_use]
    pub fn pin_order(&self) -> Option<&str> {
        self.pin_key.as_deref()
    }

    /// Until when it is snoozed, as the server writes it, while its snooze holds.
    #[must_use]
    pub fn snoozed_until(&self) -> Option<&str> {
        self.snooze.as_ref().map(|snooze| snooze.written.as_str())
    }

    /// Whether it can be put away for a while (`canSnooze`).
    #[must_use]
    pub fn can_snooze(&self, now: Millis) -> bool {
        self.may_be_snoozed && !snooze::waits_for_a_run(self.unadopted, now)
    }

    /// Whether the server's thread takes this change now.
    #[must_use]
    pub fn takes(&self, change: &Change, now: Millis) -> bool {
        match change {
            Change::Settle => self.settles,
            Change::Snooze { snoozed_until } => {
                self.snoozes && crate::time::millis(snoozed_until).is_some_and(|until| until > now)
            }
        }
    }

    /// The row as the server will have it.
    fn apply(&mut self, queued: &Queued) {
        let unlisted = self.section == Section::Unlisted;
        match &queued.change {
            Change::Settle => {
                (self.settled, self.pinned, self.pin_key) = (true, false, None);
                self.settled_at = Some(queued.at.clone());
                (self.snooze, self.active_key) = (None, None);
                if !unlisted {
                    self.section = Section::Settled;
                }
                self.order = crate::time::millis(&queued.at).unwrap_or(self.order);
            }
            Change::Snooze { snoozed_until } => {
                let Some(until) = crate::time::millis(snoozed_until) else {
                    return;
                };
                let awake = match &self.snooze {
                    Some(snooze) => snooze.awake,
                    None => (self.section, self.order),
                };
                self.snooze = Some(Snooze {
                    until,
                    written: snoozed_until.clone(),
                    awake,
                });
                if !unlisted {
                    self.section = Section::Snoozed;
                }
                self.order = -until;
            }
        }
    }

    /// Its time has come: it goes back where it was, and says that it woke until the user has seen
    /// it (`threadWokeAt`).
    fn wake(&mut self) {
        let Some(snooze) = self.snooze.take() else {
            return;
        };
        (self.section, self.order) = snooze.awake;
        let seen = self.marks.visited.as_deref().and_then(crate::time::millis);
        let quiet = matches!(self.state, ThreadState::Idle | ThreadState::Completed);
        if self.settled || seen.is_some_and(|seen| seen >= snooze.until) {
            return;
        }
        self.glance.woke = true;
        // Seeing the thread then says that the wake was seen.
        let updated = crate::time::millis(&self.marks.updated);
        if updated.is_none_or(|updated| updated < snooze.until) {
            self.marks.updated = snooze.written;
        }
        // Where something else is to be said of it, that comes first.
        if quiet {
            self.state = ThreadState::Woke;
        }
    }
}

/// A snooze that holds until its time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snooze {
    pub until: Millis,
    /// `until` as the server writes it.
    written: String,
    /// Its section and its place there once it is awake.
    awake: (Section, Millis),
}

impl ShellView {
    /// Whether a snooze in it is over.
    #[must_use]
    pub fn wakes_due(&self, now: Millis) -> bool {
        self.threads.iter().any(|row| due(row, now))
    }

    /// The list with what waits for the server done to it (`applyQueuedTriages`); none when
    /// nothing waits for a thread of it.
    #[must_use]
    pub fn with_queued(&self, queue: &[Queued], now: Millis) -> Option<Self> {
        let waits = |row: &ThreadRow| queue.iter().find(|one| one.thread == row.id);
        if !self.threads.iter().any(|row| waits(row).is_some()) {
            return None;
        }
        let mut shown = self.clone();
        for row in &mut shown.threads {
            if let Some(queued) = waits(row) {
                let row = Arc::make_mut(row);
                if row.takes(&queued.change, now) {
                    row.apply(queued);
                }
                row.pending = true;
            }
        }
        sort(&mut shown.threads);
        Some(shown)
    }

    /// Takes the threads whose time has come off the snoozed shelf. The list is told nothing by
    /// the server when a time passes, so who draws it asks.
    pub fn wake(&mut self, now: Millis) {
        for row in self.threads.iter_mut().filter(|row| due(row, now)) {
            Arc::make_mut(row).wake();
        }
        sort(&mut self.threads);
    }
}

fn due(row: &ThreadRow, now: Millis) -> bool {
    row.snooze
        .as_ref()
        .is_some_and(|snooze| snooze.until <= now)
}

/// The list as the web app has it with its Working section switched off
/// (`sidebarWorkingShelfEnabled`): what runs is in it, and it goes by where the user put a thread or
/// else when it was made or taken back, not by what came back last. `rows`: the list's and the
/// section's, in that order.
#[must_use]
pub fn without_shelf<Row: AsRef<ThreadRow>>(mut rows: Vec<Row>) -> Vec<Row> {
    // Stable: the pinned keep their own order.
    rows.sort_by(|a, b| {
        let (a, b) = (a.as_ref(), b.as_ref());
        match (a.pinned, b.pinned) {
            (false, false) => (&a.made_sort, &a.id).cmp(&(&b.made_sort, &b.id)),
            (a, b) => b.cmp(&a),
        }
    });
    rows
}

/// The row as that list has it, for what works out a place among the Active threads (`order`): one
/// that runs is one of them, at the place [`without_shelf`] gives it.
#[must_use]
pub fn unshelved(row: &Arc<ThreadRow>) -> Arc<ThreadRow> {
    let listed = matches!(row.section, Section::Active | Section::Working);
    if !listed || row.section == Section::Active && row.active_sort == row.made_sort {
        return Arc::clone(row);
    }
    let mut row = ThreadRow::clone(row);
    row.section = Section::Active;
    row.active_sort.clone_from(&row.made_sort);
    Arc::new(row)
}

/// Sections in their order; the pinned first, except among the snoozed, which wake in turn.
fn sort(threads: &mut [Arc<ThreadRow>]) {
    threads.sort_unstable_by(|a, b| before(a, b));
}

/// Which of two rows the list has first, of one server or of two.
fn before(a: &ThreadRow, b: &ThreadRow) -> Ordering {
    fn place(row: &ThreadRow) -> (Section, bool, bool, Option<&String>) {
        let pinned = row.pinned && row.section != Section::Snoozed;
        let pin = row.pin_key.as_ref().filter(|_| pinned);
        (row.section, !pinned, pin.is_none(), pin)
    }
    // The Active list goes by its keys, every other by a time.
    fn key(row: &ThreadRow) -> Option<&str> {
        (row.section == Section::Active && !row.pinned).then_some(&row.active_sort)
    }
    place(a)
        .cmp(&place(b))
        .then_with(|| match (key(a), key(b)) {
            (Some(a), Some(b)) => a.cmp(b),
            _ => b.order.cmp(&a.order),
        })
        .then_with(|| a.id.cmp(&b.id))
}

fn moved_to(thread: &Thread) -> Option<(String, String)> {
    let handoff = thread
        .handoff
        .as_ref()
        .filter(|it| it.state == "departed")?;
    Some((handoff.environment_id.clone(), handoff.thread_id.clone()?))
}

/// The times of a thread as the server writes them, for telling it that they were seen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Watermarks {
    pub updated: String,
    pub visited: Option<String>,
    pub completed: Option<String>,
}

/// Where the web app puts a thread: the list, or one of the two shelves under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Active,
    /// A run goes on and needs nothing from the user.
    Working,
    /// Put away until a time, or until it asks for the user.
    Snoozed,
    Settled,
    /// In no list: it is shown inside another thread's view. Not while it waits for the user.
    Unlisted,
}

impl Section {
    fn of(state: ThreadState, settled: bool, pinned: bool) -> Self {
        match state {
            _ if settled => Self::Settled,
            _ if pinned => Self::Active,
            ThreadState::Working | ThreadState::Starting => Self::Working,
            _ => Self::Active,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Full,
    Auto,
    Edits,
    Supervised,
}

/// In the order in which the web app decides (`resolveThreadStatusPill`), without the states whose
/// screens are not built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadState {
    NeedsApproval,
    NeedsInput,
    Working,
    Starting,
    Failed,
    /// A snooze of it ended, and the user has not seen that.
    Woke,
    /// An answer the user has not seen.
    Completed,
    Idle,
}

impl ThreadState {
    /// A turn runs, so that there is something to stop.
    #[must_use]
    pub fn is_running(self) -> bool {
        matches!(
            self,
            Self::NeedsApproval | Self::NeedsInput | Self::Working | Self::Starting
        )
    }
}

fn state(thread: &Thread) -> ThreadState {
    if let Some(request) = &thread.pending_runtime_request {
        return match request.kind.as_str() {
            "user_input" => ThreadState::NeedsInput,
            _ => ThreadState::NeedsApproval,
        };
    }
    let unseen = || {
        let seen = optional(thread.last_visited_at.as_ref());
        optional(thread.latest_run_completed_at.as_ref())
            .is_some_and(|done| seen.is_some_and(|seen| seen < done))
    };
    match thread.status.as_str() {
        "running" | "waiting" => ThreadState::Working,
        "preparing" | "starting" | "queued" => ThreadState::Starting,
        "failed" if unseen() => ThreadState::Failed,
        _ if unseen() => ThreadState::Completed,
        _ => ThreadState::Idle,
    }
}

/// Whether the run it is at, or else its latest one, has not ended.
fn has_turn(thread: &Thread) -> bool {
    let activity = thread.activity_run_status.as_ref();
    let status = activity.and_then(Option::as_deref);
    matches!(
        status.unwrap_or(&thread.status),
        "preparing" | "starting" | "queued" | "running" | "waiting"
    )
}

/// When the server's dates say that the thread last returned to the list.
fn returned(thread: &Thread) -> Millis {
    let created = crate::time::millis(&thread.created_at);
    let dates = [
        &thread.unsettled_at,
        &thread.latest_run_requested_at,
        &thread.latest_run_completed_at,
    ];
    let dates = dates.into_iter().filter_map(|at| optional(at.as_ref()));
    dates.chain(created).max().unwrap_or_default()
}

fn authored(thread: &Thread) -> Option<&String> {
    thread.latest_user_authored_message_at.as_ref()?.as_ref()
}

/// `getLatestUserMessageTimestamp`: what a project is ranked by in the order of the last message.
fn written(thread: &Thread) -> Option<Millis> {
    let created = || crate::time::millis(&thread.created_at);
    let updated = || crate::time::millis(&thread.updated_at);
    match &thread.latest_user_authored_message_at {
        Some(wrote) => optional(wrote.as_ref()).or_else(created).or_else(updated),
        None => (optional(thread.latest_user_message_at.as_ref()))
            .or_else(updated)
            .or_else(created),
    }
}

/// What the "Working" shelf is in order of: when the user last sent to the thread.
fn sent(thread: &Thread) -> Millis {
    // A server that says nothing of who wrote is taken by when a run was last asked for.
    let wrote = match &thread.latest_user_authored_message_at {
        Some(wrote) => optional(wrote.as_ref()),
        None => optional(thread.latest_run_requested_at.as_ref()),
    };
    crate::time::millis(&thread.created_at)
        .max(wrote)
        .unwrap_or_default()
}

/// The accounts of its history that are not the one it is on: the one of its latest work, where it
/// has had any, else the one chosen.
fn handed_off_from(thread: &Thread) -> Arc<[String]> {
    let ran = thread.latest_run_id.is_some() || matches!(thread.activity_run_status, Some(Some(_)));
    let current = thread.provider_instance_id.as_ref().filter(|_| ran);
    let current = current.unwrap_or(&thread.model_selection.instance_id);
    let history = thread.provider_instance_history.iter();
    history.filter(|one| *one != current).cloned().collect()
}

/// The facts of a thread a waiting change was asked against (`seenState`): when one of them has
/// changed by the time it could be sent, the server's state wins.
fn seen(thread: &Thread) -> Arc<str> {
    let request = thread.pending_runtime_request.as_ref();
    let facts = json!([
        thread.latest_run_id,
        thread.status,
        thread.item_count,
        request.map(|request| &request.id),
        thread.settled_override,
        thread.settled_at,
        thread.unsettled_at,
        thread.snoozed_until,
        thread.snoozed_at,
        thread.pinned_at,
        thread.pin_order_key,
        thread.active_order_key,
    ]);
    Arc::from(talia_json::stringify(&facts))
}

pub(crate) fn row(thread: &Thread, projects: &[Arc<Project>]) -> ThreadRow {
    let project = projects
        .iter()
        .find(|project| project.id == thread.project_id);
    let state = state(thread);
    let settled = thread.settled_override.as_deref() == Some("settled")
        || (thread.settled_at.is_some() && thread.settled_override.is_none());
    let pinned = thread.pinned_at.is_some() && !settled;
    // A workflow's step has no thread above that would say it asks, so it has a row while it does.
    let waits = matches!(state, ThreadState::NeedsApproval | ThreadState::NeedsInput);
    let step = thread.lineage.workflow_step == Some(true);
    // The report box shows what becomes of a report.
    let is_listed = thread.lineage.is_listed() && !crate::report_box::is_report(&thread.id);
    let listed = is_listed || (waits && step);
    let facts = Facts::of(thread);
    let glance = Glance::of(thread, &facts);
    let awake = if !listed {
        Section::Unlisted
    } else if !settled && !pinned && glance.at_work {
        // What runs, or has left work running, is on the "Working" shelf (`isThreadWorking`).
        Section::Working
    } else {
        // Whatever else runs or waits for the user is in the list itself.
        Section::of(ThreadState::Idle, settled, pinned)
    };
    let held = snooze::holds(thread, &facts).filter(|_| listed);
    let section = if held.is_some() {
        Section::Snoozed
    } else {
        awake
    };
    let created = crate::time::millis(&thread.created_at);
    let requested = optional(thread.latest_run_requested_at.as_ref());
    let started = optional(thread.latest_run_started_at.as_ref());
    let completed = optional(thread.latest_run_completed_at.as_ref());
    let wrote = optional(thread.latest_user_message_at.as_ref());
    let at = [wrote, requested, started, completed]
        .into_iter()
        .flatten()
        .max()
        .or_else(|| crate::time::millis(&thread.updated_at))
        .or(created)
        .unwrap_or_default();
    let ended = facts.completed_at().filter(|_| facts.has_run());
    let unsettled = optional(thread.unsettled_at.as_ref());
    let stirred = [created, unsettled, wrote, requested, started, ended];
    let stirred = stirred.into_iter().flatten().max().unwrap_or_default();
    let returned = returned(thread);
    let active_key = thread
        .active_order_key
        .clone()
        .filter(|key| !key.is_empty());
    let active_at = optional(thread.active_order_at.as_ref());
    let active_sort = order::sort_key(active_key.as_deref(), active_at, returned);
    let made = created
        .max(optional(thread.unsettled_at.as_ref()))
        .unwrap_or_default();
    let made_sort = active_key.clone().unwrap_or_else(|| order::implied(made));
    // `sortInboxThreadsByReturn`, `sortWorkingThreadsBySend` and `sortSettledThreads`.
    let order = match awake {
        _ if pinned => created.unwrap_or_default(),
        Section::Active => returned,
        Section::Working => sent(thread),
        Section::Settled => optional(thread.settled_at.as_ref()).unwrap_or(at),
        // Never where one is awake.
        Section::Snoozed | Section::Unlisted => at,
    };
    let snooze = held.map(|(until, written)| Snooze {
        until,
        written: written.to_owned(),
        // One that wakes is where it was: the web app does not move it up.
        awake: (awake, order),
    });
    let order = snooze.as_ref().map_or(order, |snooze| -snooze.until);
    let links: Vec<_> = thread.pull_requests.iter().map(Into::into).collect();
    let pull = crate::commits::pulls::of_thread(
        &links,
        thread.linked_pull_request.as_ref(),
        thread.branch_pull_request.as_ref(),
    );
    let limited = (thread.status == "failed"
        && thread.last_error_class.as_deref() == Some("usage_limit"))
    .then(|| thread.latest_run_id.clone())
    .flatten()
    .map(|run| {
        Arc::new(Limited {
            run,
            reset_at: thread.usage_limit_reset_at.clone(),
            stopped: completed
                .or(requested)
                .or_else(|| crate::time::millis(&thread.updated_at))
                .unwrap_or_default(),
            recovery: thread.limit_recovery.clone(),
            snoozed_until: optional(thread.snoozed_until.as_ref()),
            code: thread.last_error_code.clone(),
            settled: thread.settled_override.as_deref() == Some("settled"),
        })
    });
    ThreadRow {
        goal: thread.goal.clone().map(Arc::new),
        limited,
        pull,
        pulls: Arc::new(thread.pull_requests.clone()),
        linked_pull: thread.linked_pull_request.clone(),
        branch_pull: thread.branch_pull_request.clone(),
        handoff: thread.handoff.clone().map(Arc::new),
        adopt_from: crate::handoff::awaits_adoption(&thread.id, thread.link_origin.as_ref())
            .map(str::to_owned),
        move_blocked: thread.handoff_blocked
            || (thread.link_origin.as_ref()).is_some_and(crate::handoff::LinkOrigin::fenced),
        server_name: None,
        id: thread.id.clone(),
        title: thread.title.clone(),
        project: project.map_or_else(String::new, |project| project.title.clone()),
        model: model_name(&thread.model_selection.model),
        provider: thread.model_selection.instance_id.clone(),
        handed_off_from: handed_off_from(thread),
        access: match thread.runtime_mode.as_str() {
            "full-access" => Access::Full,
            "auto" => Access::Auto,
            "auto-accept-edits" => Access::Edits,
            _ => Access::Supervised,
        },
        plan_mode: thread.interaction_mode == "plan",
        selection: thread.model_selection.clone(),
        branch: thread.branch.clone(),
        cwd: thread.worktree_path.clone().unwrap_or_else(|| {
            project.map_or_else(String::new, |project| project.workspace_root.clone())
        }),
        worktree: thread.worktree_path.is_some(),
        turn_over: waits && !has_turn(thread),
        listed: is_listed,
        delegated: !thread.delegated_from.is_null(),
        runs_under: (thread.lineage.relationship_to_parent.as_deref() == Some("subagent")
            && thread.creation_source.as_deref() == Some("provider"))
        .then(|| thread.lineage.parent_thread_id.clone())
        .flatten(),
        asking: None,
        newest_ask: None,
        project_id: thread.project_id.clone(),
        kin: Kin::of(thread),
        root: project.map_or_else(String::new, |project| project.workspace_root.clone()),
        actions: project.map_or_else(Arc::default, |project| Arc::new(project.scripts.clone())),
        issues: Arc::new(thread.issues.clone()),
        state,
        error: thread.last_error.clone().filter(|error| !error.is_empty()),
        section,
        at,
        since: (awake == Section::Working)
            .then(|| started.or(requested))
            .flatten(),
        run: crate::thread::panel::LatestRun {
            requested,
            started,
            completed,
        },
        said: (thread.latest_visible_message["role"] == "assistant")
            .then(|| thread.latest_visible_message["text"].as_str())
            .flatten()
            .filter(|_| thread.lineage.relationship_to_parent.as_deref() == Some("subagent"))
            .map(Arc::from),
        marks: Watermarks {
            updated: thread.updated_at.clone(),
            visited: thread.last_visited_at.clone(),
            // A scheduled check that said nothing has no result (`hasUnseenCompletion`).
            completed: { thread.latest_run_completed_at.clone() }
                .filter(|_| !thread.latest_run_quiet),
        },
        used: used(thread),
        facts,
        glance,
        group: thread.group.clone().map(|group| {
            Arc::new(crate::thread_groups::Member {
                group,
                created: created.unwrap_or_default(),
                anchor: created
                    .max(optional(thread.unsettled_at.as_ref()))
                    .unwrap_or_default(),
                run: requested.max(completed).unwrap_or_default(),
                stamped: optional(thread.active_order_at.as_ref()),
            })
        }),
        pinned,
        unsettled_at: thread.unsettled_at.clone(),
        settled_at: thread.settled_at.clone(),
        moved_to: moved_to(thread),
        background: (thread.active_run_id.is_none() && thread.status != "queued")
            .then(|| background::roster(&thread.pending_background_tasks).into()),
        settled: thread.settled_override.as_deref() == Some("settled"),
        retitling: thread.title_regeneration.is_some(),
        retitling_since: { thread.title_regeneration.as_ref() }
            .and_then(|asked| crate::time::millis(asked["startedAt"].as_str()?)),
        menu: crate::thread_menu::Facts::of(thread),
        can_archive: match thread.status.as_str() {
            "queued" => thread.active_run_id.is_none(),
            status => !matches!(status, "preparing" | "starting" | "running"),
        },
        can_mark_unread: thread.latest_run_completed_at.is_some()
            && !matches!(
                thread.status.as_str(),
                "preparing" | "starting" | "running" | "waiting" | "queued"
            )
            && !matches!(thread.status.as_str(), "interrupted" | "cancelled"),
        pin_key: thread.pin_order_key.clone().filter(|_| pinned),
        order,
        active_key,
        active_at,
        active_sort,
        made_sort,
        sent: sent(thread),
        stirred,
        written: written(thread),
        created,
        seen: seen(thread),
        pending: false,
        settles: thread.pending_runtime_request.is_none()
            && !matches!(
                thread.status.as_str(),
                "preparing" | "queued" | "starting" | "running" | "waiting"
            ),
        snoozes: (thread.pending_runtime_request.as_ref())
            .is_none_or(|request| request.kind == "user_input")
            && !matches!(thread.status.as_str(), "preparing" | "queued" | "starting"),
        snooze,
        may_be_snoozed: snooze::may_be_snoozed(thread),
        unadopted: snooze::unadopted(thread),
    }
}

fn used(thread: &Thread) -> Used {
    // A record this client cannot read ranks nothing.
    let opens = thread.opens.as_ref();
    let opens = opens.and_then(|one| Opens::deserialize(one).ok());
    let wrote = optional(authored(thread));
    Used {
        // Agents write in the user's role too; only what the user wrote counts.
        activity_at: wrote
            .or_else(|| crate::time::millis(&thread.created_at))
            .or_else(|| crate::time::millis(&thread.updated_at)),
        automated: opens.is_none()
            && thread.latest_user_message_at.is_some()
            && authored(thread).is_none(),
        opens,
    }
}

/// `claude-opus-5-5` as `Opus 5.5`, and others as the web app names a slug that nobody lists. The
/// server's config has the real names; this client does not read it here.
fn model_name(model: &str) -> String {
    let Some(name) = model.strip_prefix("claude-") else {
        return crate::thread::agent_model::slug_name(model);
    };
    let mut parts = name.split('-');
    let family = parts.next().unwrap_or_default();
    // A date at the end is no part of the version.
    let version: Vec<&str> = parts.filter(|part| part.len() < 3).collect();
    let mut letters = family.chars();
    let family = letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    });
    format!("{family} {}", version.join(".")).trim().to_owned()
}

/// The stream so far.
#[derive(Default)]
pub struct ShellFold {
    sequence: Option<i64>,
    /// The run of the server that `sequence` is of, by which it knows its log after a backup was put
    /// back. An older server does not say it.
    log: Option<String>,
    /// The sequence before the first item that could not be read, since the last snapshot.
    unread: Option<i64>,
    /// What is here came from the copy on this computer, and the server has not said yet what is
    /// different.
    copied: bool,
    /// The server in use can say what is different from the copy, and need not send all of it.
    goes_on: bool,
    projects: Vec<Arc<Project>>,
    threads: HashMap<String, Thread>,
    rows: HashMap<String, Arc<ThreadRow>>,
    removals: u64,
    lists: u64,
    settled: Arc<HashSet<String>>,
    /// Where the list was when each of these threads left it, since the last whole list.
    gone: HashMap<String, i64>,
    returns: Returns,
}

impl ShellFold {
    /// Where the stream can go on after a reconnect.
    #[must_use]
    pub fn sequence(&self) -> Option<i64> {
        self.sequence
    }

    /// The run of the server that [`ShellFold::sequence`] is of (`eventLogId`).
    pub(crate) fn log(&self) -> Option<&str> {
        self.log.as_deref()
    }

    /// Whether the view changed.
    pub fn apply(&mut self, item: ShellItem) -> bool {
        match item {
            // It only says which repositories the projects are.
            ShellItem::Snapshot {
                snapshot,
                resolved_roots: Some(roots),
            } => identity::resolve(&mut self.projects, &snapshot.projects, &roots),
            ShellItem::Synchronized { event_log_id } => {
                self.log = event_log_id.or(self.log.take());
                self.caught_up()
            }
            ShellItem::Other => false,
            ShellItem::Snapshot { snapshot, .. } => {
                self.restore(snapshot);
                true
            }
            ShellItem::Cursor { sequence } => {
                self.is_new(sequence);
                false
            }
            ShellItem::ProjectUpdated { sequence, project } => {
                self.is_new(sequence) && {
                    let mut project = *project;
                    identity::retain(&self.projects, &mut project);
                    let known = self.projects.iter().position(|old| old.id == project.id);
                    match known {
                        Some(index) => self.projects[index] = Arc::from(project),
                        None => self.projects.push(Arc::from(project)),
                    }
                    self.rebuild();
                    true
                }
            }
            ShellItem::ProjectRemoved {
                sequence,
                project_id,
            } => {
                self.is_new(sequence) && {
                    self.projects.retain(|project| project.id != project_id);
                    self.rebuild();
                    true
                }
            }
            ShellItem::ThreadUpdated {
                sequence,
                location,
                thread,
            } => {
                self.is_new(sequence)
                    && match location {
                        Location::Active => self.keep(*thread),
                        Location::Archive => self.left(&thread.id),
                    }
            }
            ShellItem::ThreadRemoved {
                sequence,
                thread_id,
            } => self.is_new(sequence) && self.left(&thread_id),
        }
    }

    /// An item of the stream could not be read: what comes after it may be incomplete. True for
    /// the first one since the last snapshot, on which the list is asked for anew.
    pub fn unread(&mut self) -> bool {
        let first = self.unread.is_none();
        // What came from the copy cannot be mended by what follows: a row of it would stay.
        if self.copied {
            let unread = self.unread;
            // What was seen to return was seen, whatever is asked for anew.
            let returns = std::mem::take(&mut self.returns);
            *self = Self {
                unread,
                returns,
                ..Self::default()
            };
        }
        self.unread.get_or_insert(self.sequence.unwrap_or(0));
        first
    }

    /// Where a new subscription goes on from. A list with a hole in it is asked for whole, so
    /// that a snapshot mends it.
    #[must_use]
    pub fn resume_after(&self) -> Option<i64> {
        { self.sequence }.filter(|_| self.unread.is_none() && (!self.copied || self.goes_on))
    }

    /// After a kept list was put in: it is shown, and the next subscription asks for all of it,
    /// unless [`ShellFold::can_go_on`] says otherwise.
    pub(crate) fn set_copied(&mut self) {
        self.copied = true;
    }

    /// Whether the server that is asked next can go on from the kept list. Said before each time.
    pub(crate) fn can_go_on(&mut self, can: bool) {
        self.goes_on = can && self.copied;
    }

    /// All that was different from the kept list has come: it is the server's list now, as if that
    /// had sent the whole of it.
    fn caught_up(&mut self) -> bool {
        let caught_up = self.goes_on;
        if caught_up {
            (self.copied, self.goes_on) = (false, false);
            self.lists += 1;
        }
        caught_up
    }

    /// Whether what is here came from the copy and the server has not sent its list.
    pub(crate) fn is_copied(&self) -> bool {
        self.copied
    }

    fn is_new(&mut self, sequence: i64) -> bool {
        let new = self.sequence.is_none_or(|known| sequence > known);
        if new {
            self.sequence = Some(sequence);
        }
        new
    }

    /// The answer to `orchestration.getThreadFamily` of `asked`, which was sent when the list
    /// was the `list`th whole one ([`ShellView::lists`]): it names the idle subagents
    /// that a whole list leaves out (`omitIdleSubagents`). A row the list has wins, as do its
    /// later changes, and what left the list after the answer was made stays away
    /// (`threadFamilyRowsMissingFromShell`). An answer for an earlier whole list is not taken:
    /// what left before this one is not remembered. Whether it was taken.
    pub(crate) fn hold_family(&mut self, asked: &str, list: u64, answer: &Value) -> bool {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Family {
            snapshot_sequence: i64,
            #[serde(deserialize_with = "crate::wire::rows")]
            threads: Vec<Thread>,
        }
        // Without the server's own list there is nothing to add to.
        if self.copied || self.sequence.is_none() || list != self.lists {
            return false;
        }
        let Ok(family) = Family::deserialize(answer) else {
            return false;
        };
        for thread in family.threads {
            let left = self.gone.get(&thread.id);
            if left.is_some_and(|at| *at > family.snapshot_sequence)
                || self.threads.contains_key(&thread.id)
            {
                continue;
            }
            self.keep(thread);
        }
        Arc::make_mut(&mut self.settled).insert(asked.to_owned());
        true
    }

    fn restore(&mut self, snapshot: ShellSnapshot) {
        // A whole list does not say what was archived since the last one.
        self.removals += 1;
        self.lists += 1;
        self.settled = Arc::default();
        self.gone.clear();
        self.sequence = Some(snapshot.snapshot_sequence);
        self.log = snapshot.event_log_id.or(self.log.take());
        self.unread = None;
        let known = std::mem::take(&mut self.projects);
        let projects = snapshot.projects.into_iter().map(|mut project| {
            identity::retain(&known, &mut project);
            Arc::new(project)
        });
        self.projects = projects.collect();
        (self.copied, self.goes_on) = (false, false);
        self.threads = snapshot
            .threads
            .into_iter()
            .map(|thread| (thread.id.clone(), thread))
            .collect();
        self.rebuild();
    }

    /// Every row again; one that reads the same stays the same `Arc`.
    fn rebuild(&mut self) {
        let old = std::mem::take(&mut self.rows);
        self.rows = self
            .threads
            .iter()
            .map(|(id, thread)| {
                let row = row(thread, &self.projects);
                let row = match old.get(id) {
                    Some(old) if **old == row => Arc::clone(old),
                    _ => Arc::new(row),
                };
                (id.clone(), row)
            })
            .collect();
    }

    fn keep(&mut self, thread: Thread) -> bool {
        let row = row(&thread, &self.projects);
        let changed = self.rows.get(&thread.id).is_none_or(|old| **old != row);
        if changed {
            self.rows.insert(thread.id.clone(), Arc::new(row));
        }
        self.threads.insert(thread.id.clone(), thread);
        changed
    }

    /// The server says that a thread is archived or deleted, which may be one the list never had.
    fn left(&mut self, id: &str) -> bool {
        self.removals += 1;
        if let Some(sequence) = self.sequence {
            self.gone.insert(id.to_owned(), sequence);
        }
        Arc::make_mut(&mut self.settled).insert(id.to_owned());
        self.remove(id);
        true
    }

    fn remove(&mut self, id: &str) -> bool {
        self.threads.remove(id);
        self.rows.remove(id).is_some()
    }

    /// Notes, at `now`, which threads have stopped working since it was last asked, for the list
    /// to show them as returned. Whether the view changed by it. To be asked after what changes
    /// the list, and again at [`Self::due`].
    pub fn observe(&mut self, now: Millis) -> bool {
        let asking = asking::rolled_up(&self.threads);
        let rows = &self.rows;
        let threads = self.threads.iter().filter_map(|(id, thread)| {
            let row = rows.get(id)?;
            Some((thread, row.as_ref(), asking.contains_key(id)))
        });
        self.returns.observe(threads, now)
    }

    /// When a thread that stopped working is no longer waited for.
    #[must_use]
    pub fn due(&self) -> Option<Millis> {
        self.returns.due()
    }

    /// The row as the list has it: with what a subagent of it asks, and with what was seen of it.
    fn shown(
        &self,
        row: &Arc<ThreadRow>,
        asking: Option<&Asking>,
        newest: Option<&asking::Newest>,
    ) -> Arc<ThreadRow> {
        let seen = self.returns.returned(&row.id);
        // One that only just stopped stays among the working ones for a moment.
        let held = self.returns.working(&row.id)
            && row.section == Section::Active
            && !row.pinned
            && asking.is_none();
        if asking.is_none() && seen.is_none() && !held {
            return Arc::clone(row);
        }
        let mut row = ThreadRow::clone(row);
        if let Some(thread) = self.threads.get(&row.id) {
            if let Some(seen) = seen {
                // It outranks the user's place for it, which was given before.
                row.active_sort = order::implied(returned(thread).max(seen));
            }
            if held {
                (row.section, row.order) = (Section::Working, sent(thread));
            }
        }
        if let Some(asking) = asking {
            row.ask(asking.clone());
            row.newest_ask = newest.cloned();
        }
        Arc::new(row)
    }

    #[must_use]
    pub fn view(&self) -> ShellView {
        let asking = asking::rolled_up(&self.threads);
        let newest = asking::newest(&self.threads);
        let shown =
            |row: &Arc<ThreadRow>| self.shown(row, asking.get(&row.id), newest.get(&row.id));
        let mut threads: Vec<Arc<ThreadRow>> = self.rows.values().map(shown).collect();
        sort(&mut threads);
        ShellView {
            projects: self.projects.clone(),
            threads,
            loaded: self.sequence.is_some(),
            copied: self.copied,
            // As far as everything is known: the server then refuses to delete what was not.
            sequence: self.unread.or(self.sequence),
            removals: self.removals,
            approving: Arc::new(asking::approving(&self.threads)),
            questioning: Arc::new(asking::questioning(&self.threads)),
            tasks: Arc::new(asking::tasks(
                &self.threads,
                |id| self.rows.get(id).is_some_and(|row| row.facts.at_work()),
                &newest,
            )),
            lists: self.lists,
            settled: Arc::clone(&self.settled),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_new_action_gets_an_id_nobody_has() {
        let first = ProjectAction::new("  Run the tests! ", "cargo test", &[]);
        assert_eq!(first.raw["id"], "run-the-tests");
        assert_eq!(first.raw["icon"], "play");
        assert_eq!(first.name, "Run the tests!");
        let second = ProjectAction::new("run the tests", "x", std::slice::from_ref(&first.raw));
        assert_eq!(second.raw["id"], "run-the-tests-2");
        assert_eq!(ProjectAction::new("!!", "x", &[]).raw["id"], "script");
        let long = ProjectAction::new(&"a".repeat(40), "x", &[]);
        assert_eq!(long.raw["id"].as_str().map(str::len), Some(24));
    }

    fn item(value: serde_json::Value) -> ShellItem {
        serde_json::from_value(value).unwrap()
    }

    fn thread(id: &str, minute: u32, status: &str) -> serde_json::Value {
        json!({
            "id": id, "projectId": "p", "title": id, "status": status,
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "createdAt": "2026-12-21T09:00:00.000Z",
            "latestUserMessageAt": format!("2026-12-21T10:{minute:02}:00.000Z"),
            "latestRunRequestedAt": format!("2026-12-21T10:{minute:02}:00.000Z"),
            // The server calls a thread "idle" just when it has had no run.
            "latestRunId": (status != "idle").then_some("r"),
        })
    }

    #[test]
    fn side_chats_and_subagents_are_in_no_list() {
        let child = |id: &str, lineage: serde_json::Value| {
            let mut child = thread(id, 1, "running");
            child["lineage"] = lineage;
            child
        };
        let mut fold = ShellFold::default();
        assert!(fold.apply(item(json!({"kind": "snapshot", "snapshot": {
            "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
            "projects": [{"id": "p", "title": "A project"}],
            "threads": [
                child("agent", json!({"parentThreadId": "a", "relationshipToParent": "subagent"})),
                child("aside", json!({"parentThreadId": "a", "relationshipToParent": "fork",
                    "sideChat": true})),
                child("step", json!({"workflowStep": true})),
                child("fork", json!({"parentThreadId": "a", "relationshipToParent": "fork"})),
                thread("a", 2, "idle"),
            ],
        }}))));
        let view = fold.view();
        let sections: Vec<(&str, Section)> = { view.threads.iter() }
            .map(|row| (row.id.as_str(), row.section))
            .collect();
        let of = |id: &str| sections.iter().find(|(one, _)| *one == id).unwrap().1;
        for id in ["agent", "aside", "step"] {
            assert_eq!(of(id), Section::Unlisted, "{id}");
        }
        assert_eq!(of("fork"), Section::Working);
        assert_eq!(of("a"), Section::Active);
    }

    #[test]
    fn a_side_chat_that_waits_marks_the_thread_above_instead_of_having_a_row() {
        let aside = |waits: Option<&str>| {
            let mut aside = thread("aside", 1, "running");
            aside["lineage"] = json!({"parentThreadId": "a", "sideChat": true});
            if let Some(kind) = waits {
                aside["pendingRuntimeRequest"] = json!({"kind": kind});
            }
            serde_json::from_value::<Thread>(aside).expect("a thread")
        };
        let mut fold = ShellFold::default();
        fold.keep(serde_json::from_value(thread("a", 2, "idle")).expect("a thread"));
        for (waits, shown) in [
            (None, ThreadState::Idle),
            (Some("command"), ThreadState::NeedsApproval),
            (Some("user_input"), ThreadState::NeedsInput),
            (None, ThreadState::Idle),
        ] {
            fold.keep(aside(waits));
            let view = fold.view();
            let row = |id| view.thread(id).expect("a row");
            assert_eq!(row("aside").section, Section::Unlisted, "{waits:?}");
            assert_eq!(row("a").shown_state(), shown, "{waits:?}");
            // Its own thread is not at work, so nothing there is offered to be stopped.
            assert_eq!(row("a").state, ThreadState::Idle);
        }
    }

    /// What is shown at once is what the server's next list says, whatever the thread did.
    #[test]
    fn a_thread_that_was_seen_reads_as_the_server_will_tell_it() {
        let ended = "2026-12-21T10:20:00.000Z";
        let snoozed = json!({"snoozedUntil": "2026-12-23T09:00:00.000Z",
            "snoozedAt": "2026-12-21T10:10:00.000Z"});
        let mut marked = 0;
        for status in ["completed", "failed", "interrupted", "running", "idle"] {
            for more in [
                json!({}),
                json!({"latestRunQuiet": true}),
                json!({"lastErrorClass": "usage_limit"}),
                json!({"settledOverride": "settled"}),
                snoozed.clone(),
            ] {
                let mut before = thread("a", 1, status);
                let runs = status == "running" || status == "idle";
                before["latestRunCompletedAt"] = (!runs).then_some(ended).into();
                before["updatedAt"] = ended.into();
                before["lastVisitedAt"] = "2026-12-21T10:05:00.000Z".into();
                for (key, value) in more.as_object().expect("an object") {
                    before[key] = value.clone();
                }
                let mut after = before.clone();
                after["lastVisitedAt"] = ended.into();
                let row = |one| {
                    let one = serde_json::from_value::<Thread>(one).expect("a thread");
                    super::row(&one, &[])
                };
                let (mut seen, told) = (row(before), row(after));
                marked += usize::from(seen.state != told.state);
                seen.visit(ended);
                assert!(seen == told, "{status} {more}: {seen:?}\n{told:?}");
            }
        }
        assert!(marked > 0, "none of them had a word that goes");
    }

    /// `partitionThreadList` goes by `settledOverride` alone: a request takes no thread out.
    #[test]
    fn a_settled_parent_whose_subagent_asks_stays_settled_and_is_marked() {
        let mut parent = thread("a", 2, "idle");
        parent["settledOverride"] = json!("settled");
        let mut child = thread("child", 1, "running");
        child["lineage"] = json!({"parentThreadId": "a", "relationshipToParent": "subagent"});
        child["pendingRuntimeRequest"] = json!({"kind": "command"});
        let mut fold = ShellFold::default();
        for one in [parent, child] {
            fold.keep(serde_json::from_value(one).expect("a thread"));
        }
        let view = fold.view();
        let parent = view.thread("a").expect("a row");
        assert_eq!(parent.section, Section::Settled);
        assert_eq!(parent.shown_state(), ThreadState::NeedsApproval);
    }

    #[test]
    fn a_snoozed_thread_has_its_own_shelf_until_its_time_has_come() {
        let asleep = |id: &str, until: &str, visited: Option<&str>| {
            let mut asleep = thread(id, 1, "idle");
            asleep["snoozedUntil"] = until.into();
            asleep["snoozedAt"] = "2026-12-21T10:30:00.000Z".into();
            asleep["lastVisitedAt"] = visited.into();
            asleep["updatedAt"] = "2026-12-21T10:30:00.000Z".into();
            serde_json::from_value::<Thread>(asleep).expect("a thread")
        };
        let mut fold = ShellFold::default();
        fold.keep(asleep("late", "2026-12-23T09:00:00.000Z", None));
        fold.keep(asleep("soon", "2026-12-22T09:00:00.000Z", None));
        fold.keep(asleep(
            "seen",
            "2026-12-22T08:00:00.000Z",
            Some("2026-12-22T08:30:00.000Z"),
        ));
        fold.keep(serde_json::from_value::<Thread>(thread("new", 40, "idle")).expect("a thread"));
        let at = |written| crate::time::millis(written).expect("a time");
        let listed = |view: &ShellView| -> Vec<(String, Section, ThreadState)> {
            let rows = view.threads.iter();
            rows.map(|row| (row.id.clone(), row.section, row.state))
                .collect()
        };
        let one = |id: &str, section, state| (id.to_owned(), section, state);
        let mut view = fold.view();
        let (snoozed, idle) = (Section::Snoozed, ThreadState::Idle);
        assert_eq!(
            listed(&view),
            [
                one("new", Section::Active, idle),
                one("seen", snoozed, idle),
                one("soon", snoozed, idle),
                one("late", snoozed, idle),
            ],
            "the next to wake is first"
        );
        assert!(!view.wakes_due(at("2026-12-22T07:00:00.000Z")));

        let now = at("2026-12-22T09:00:00.000Z");
        assert!(view.wakes_due(now));
        view.wake(now);
        assert_eq!(
            listed(&view),
            [
                one("new", Section::Active, idle),
                one("seen", Section::Active, idle),
                one("soon", Section::Active, ThreadState::Woke),
                one("late", snoozed, idle),
            ],
            "one that woke is where it was; what was seen says nothing"
        );
        assert_eq!(view.threads[2].marks.updated, "2026-12-22T09:00:00.000Z");
        assert!(!view.wakes_due(now));
    }

    #[test]
    fn a_snooze_does_not_hold_a_thread_whose_subagent_asks() {
        let now = crate::time::millis("2026-12-22T09:00:00.000Z").expect("a time");
        let mut parent = thread("parent", 1, "idle");
        parent["snoozedUntil"] = "2026-12-23T09:00:00.000Z".into();
        parent["snoozedAt"] = "2026-12-21T10:30:00.000Z".into();
        let child = |request: serde_json::Value| {
            let mut child = thread("child", 2, "running");
            child["lineage"] =
                json!({"parentThreadId": "parent", "relationshipToParent": "subagent"});
            child["pendingRuntimeRequest"] = request;
            serde_json::from_value::<Thread>(child).expect("a thread")
        };
        let mut fold = ShellFold::default();
        fold.keep(serde_json::from_value::<Thread>(parent).expect("a thread"));
        fold.keep(serde_json::from_value::<Thread>(thread("new", 40, "idle")).expect("a thread"));
        let parent = |fold: &ShellFold| {
            let view = fold.view();
            let row = view.thread("parent").expect("the parent");
            (row.section, row.shown_state(), row.can_snooze(now))
        };

        fold.keep(child(serde_json::Value::Null));
        assert_eq!(parent(&fold), (Section::Snoozed, ThreadState::Idle, true));
        fold.keep(child(json!({"kind": "command_approval"})));
        assert_eq!(
            parent(&fold),
            (Section::Active, ThreadState::NeedsApproval, false)
        );
        // Answered: the snooze holds again.
        fold.keep(child(serde_json::Value::Null));
        assert_eq!(parent(&fold), (Section::Snoozed, ThreadState::Idle, true));
    }

    #[test]
    fn a_whole_list_may_have_changed_the_archive() {
        let snapshot = || {
            item(json!({"kind": "snapshot", "snapshot": {
                "schemaVersion": 1, "snapshotSequence": 4, "archivedThreads": [],
                "projects": [], "threads": [],
            }}))
        };
        let mut fold = ShellFold::default();
        fold.apply(snapshot());
        let before = fold.view().removals;
        fold.apply(snapshot());
        assert!(fold.view().removals > before);
    }

    #[test]
    fn a_family_read_before_a_newer_whole_list_is_not_taken() {
        let mut fold = ShellFold::default();
        let list = |sequence: i64| {
            item(json!({"kind": "snapshot", "snapshot": {
                "snapshotSequence": sequence, "projects": [], "threads": [],
            }}))
        };
        fold.apply(list(1));
        let answer = json!({"snapshotSequence": 1, "threads": [thread("child", 1, "completed")]});
        let first = fold.view().lists;
        assert!(fold.hold_family("parent", first, &answer));
        assert!(fold.view().thread("child").is_some());
        // The subagent was deleted meanwhile: the next whole list does not say so.
        fold.apply(list(9));
        assert!(!fold.hold_family("parent", first, &answer));
        assert!(fold.view().thread("child").is_none());
        assert!(!fold.view().settled.contains("parent"));
    }

    #[test]
    fn what_could_not_be_read_is_not_counted_as_seen() {
        let snapshot = |sequence| {
            item(json!({"kind": "snapshot", "snapshot": {
                "schemaVersion": 1, "snapshotSequence": sequence, "archivedThreads": [],
                "projects": [], "threads": [],
            }}))
        };
        let update = |sequence| {
            item(
                json!({"kind": "thread.updated", "sequence": sequence, "location": "active",
                "thread": thread("one", 1, "idle")}),
            )
        };
        let mut fold = ShellFold::default();
        fold.apply(snapshot(10));
        assert_eq!(fold.resume_after(), Some(10));
        // Asked for anew once, and from the start.
        assert!(fold.unread());
        assert_eq!(fold.resume_after(), None);
        assert!(fold.apply(update(12)));
        assert!(!fold.unread());
        // The list goes on from 12, and vouches only for what came before the gap.
        assert_eq!(fold.sequence(), Some(12));
        assert_eq!(fold.view().sequence, Some(10));
        fold.apply(snapshot(20));
        assert_eq!(fold.view().sequence, Some(20));
        assert_eq!(fold.resume_after(), Some(20));
    }

    #[test]
    fn threads_are_newest_first_and_unchanged_ones_stay_the_same() {
        let mut fold = ShellFold::default();
        assert!(fold.apply(item(json!({"kind": "snapshot", "snapshot": {
            "schemaVersion": 1, "snapshotSequence": 5, "archivedThreads": [],
            "projects": [{"id": "p", "title": "A project"}],
            "threads": [thread("one", 1, "idle"), thread("two", 2, "completed")],
        }}))));
        let before = fold.view();
        let ids = |view: &ShellView| -> Vec<String> {
            view.threads
                .iter()
                .map(|thread| thread.id.clone())
                .collect()
        };
        assert_eq!(ids(&before), ["two", "one"]);
        assert_eq!(before.threads[0].model, "Opus 5.5");
        assert_eq!(before.threads[0].project, "A project");

        let event = |sequence| {
            item(
                json!({"kind": "thread.updated", "sequence": sequence, "location": "active",
                "thread": thread("one", 3, "running")}),
            )
        };
        assert!(!fold.apply(event(5)), "it is in the snapshot");
        assert!(fold.apply(event(6)));
        let after = fold.view();
        assert_eq!(
            ids(&after),
            ["two", "one"],
            "a working one has a shelf below"
        );
        assert_eq!(after.threads[1].state, ThreadState::Working);
        assert_eq!(after.threads[1].section, Section::Working);
        assert!(Arc::ptr_eq(&before.threads[0], &after.threads[0]));

        let removed = json!({"kind": "thread.removed", "sequence": 7, "location": "active",
            "threadId": "two"});
        assert!(fold.apply(item(removed)));
        assert_eq!(ids(&fold.view()), ["one"]);
        assert!(!fold.apply(item(json!({"kind": "from the future"}))));
    }

    #[test]
    fn without_the_working_section_threads_go_by_when_they_were_made() {
        let row = |id: &str, made: Millis, pinned: bool| {
            let mut row = ThreadRow::sample(id, id, "p", ThreadState::Idle, 0);
            row.pinned = pinned;
            row.made_sort = order::implied(made);
            Arc::new(row)
        };
        let listed = without_shelf(vec![
            row("kept", 1, true),
            row("old", 2, false),
            row("working", 3, false),
        ]);
        let ids: Vec<&str> = listed.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["kept", "working", "old"]);

        // One the user put above another has the key of that place.
        let mut placed = ThreadRow::clone(&row("placed", 1, false));
        placed.made_sort = "0a".to_owned();
        let listed = without_shelf(vec![row("working", 3, false), Arc::new(placed)]);
        assert_eq!(listed[0].id, "placed");

        // What runs is placed among the others, by the key it has in that list.
        let mut runs = ThreadRow::clone(&row("runs", 5, false));
        (runs.section, runs.active_sort) = (Section::Working, "0b".to_owned());
        let shown = unshelved(&Arc::new(runs));
        assert_eq!(shown.section, Section::Active);
        assert_eq!(shown.active_sort, order::implied(5));
        let mut settled = ThreadRow::clone(&row("settled", 5, false));
        settled.section = Section::Settled;
        let settled = Arc::new(settled);
        assert!(Arc::ptr_eq(&unshelved(&settled), &settled));
    }

    #[test]
    fn pinned_threads_come_first_in_their_own_order() {
        let thread = |id: &str, created: &str, pinned: bool, key: Option<&str>| {
            let mut thread = json!({"id": id, "projectId": "p", "title": id, "status": "idle",
                "createdAt": created, "updatedAt": created});
            if pinned {
                thread["pinnedAt"] = created.into();
                thread["pinOrderKey"] = json!(key);
            }
            serde_json::from_value::<Thread>(thread).expect("a thread")
        };
        let mut fold = ShellFold::default();
        for one in [
            thread("new", "2026-12-20T10:00:00.000Z", false, None),
            thread("loose-old", "2026-12-01T10:00:00.000Z", true, None),
            thread("second", "2026-12-02T10:00:00.000Z", true, Some("b")),
            thread("loose-new", "2026-12-03T10:00:00.000Z", true, None),
            thread("first", "2026-12-01T09:00:00.000Z", true, Some("a")),
        ] {
            fold.keep(one);
        }
        let view = fold.view();
        let order: Vec<&str> = view.threads.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(order, ["first", "second", "loose-new", "loose-old", "new"]);
    }
}
