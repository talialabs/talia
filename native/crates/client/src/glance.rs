//! What a row of the thread list says at a glance: the word in its corner (the web app's
//! `resolveSidebarThreadStatus`), what it counts, and whether the work keeps it among those that
//! are at work (`isThreadWorking`).

pub mod card;
pub mod drafts;
pub mod marks;
pub mod preview;

use std::sync::Arc;

use crate::alerts::{Facts, Status, list_status};
use crate::background::action::Action;
use crate::connection;
use crate::shell::{ThreadRow, ThreadState};
use crate::time::{Millis, millis, optional};
use crate::wire::{BackgroundTask, Thread};

/// What the list reads of a thread beyond what the thread's view does. The one of a made-up row is
/// empty: such a row says what its [`ThreadState`] says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Glance {
    /// The status of the thread itself, with nothing that its subagents ask.
    status: Option<Status>,
    /// Work of it goes on, so that a lost connection is worth telling (`threadFollowsConnection`).
    follows: bool,
    goal: bool,
    /// An answer that the user has not seen (`hasUnseenCompletion`).
    unseen: bool,
    /// The latest run failed, and the user has seen that (the opposite of `hasUnseenRunFailure`).
    failure_seen: bool,
    /// Where the time of the work counts from, and that of the waiting.
    working_since: Option<Millis>,
    waiting_since: Option<Millis>,
    /// A snooze of it is over or was ended early, and the user has not seen that.
    pub(crate) woke: bool,
    /// It has a snooze, and the user has not seen it since it would have raised its hand: what a
    /// subagent of it asks ends the snooze then.
    raise_unseen: bool,
    /// Subagents of it that run now.
    pub subagents: u64,
    /// What it waits for is its own run or work it left running, so that it belongs to the
    /// "Working" shelf (`isThreadWorking`). What a subagent asks is seen to by the list.
    pub at_work: bool,
    /// The same, but a guest's message does not count as a stop (`isThreadRunWorking`).
    pub(crate) runs: bool,
    /// A task it gave a thread of another server is at work, and it has no state of its own
    /// (`remoteWorking`). Set by who knows both servers ([`crate::shell::remote`]).
    elsewhere: bool,
    /// It has a plan that can be carried out.
    pub(crate) plan: bool,
    /// What the task is that waits for a step of the user's, and the one that it waits for itself.
    pub(crate) step: Option<Arc<str>>,
    pub(crate) awaited: Option<Arc<str>>,
    /// The pull request of its links, or the one of its branch that the server is asked about.
    pub pull: Arc<marks::Pulls>,
}

impl Glance {
    #[must_use]
    pub fn of(thread: &Thread, facts: &Facts) -> Self {
        let runtime = facts.runtime();
        let parked = runtime == Some("idle");
        let active = matches!(
            runtime,
            Some("preparing" | "queued" | "starting" | "running" | "waiting")
        );
        let has_run = thread.latest_run_id.is_some();
        let completed = has_run.then(|| facts.completed_at()).flatten();
        let visited = optional(thread.last_visited_at.as_ref());
        let run_status = match thread.status.as_str() {
            "idle" => "completed",
            status => status,
        };
        let unseen = completed.is_some_and(|done| {
            !matches!(run_status, "interrupted" | "cancelled")
                && !thread.latest_run_quiet
                && visited.is_some_and(|seen| done > seen)
        });
        let failed_at = completed.or_else(|| {
            optional(thread.latest_run_started_at.as_ref())
                .or_else(|| optional(thread.latest_run_requested_at.as_ref()))
        });
        let failure_seen = has_run
            && run_status == "failed"
            && matches!((visited, failed_at), (Some(seen), Some(failed)) if failed <= seen);
        let working_since = match &thread.activity_run_started_at {
            Some(started) => started.as_deref().and_then(millis),
            None => {
                (has_run && completed.is_none() && thread.active_run_id == thread.latest_run_id)
                    .then(|| {
                        optional(thread.latest_run_started_at.as_ref())
                            .or_else(|| optional(thread.latest_run_requested_at.as_ref()))
                    })
                    .flatten()
            }
        };
        // `isLatestRunSettled`: in plan mode a settled run with a plan waits for the user.
        let run_settled = has_run
            && !matches!(
                run_status,
                "preparing" | "queued" | "starting" | "running" | "waiting"
            )
            && thread.active_run_id != thread.latest_run_id;
        let plan_ready =
            thread.interaction_mode == "plan" && thread.has_actionable_proposed_plan && run_settled;
        // An expired login is no question of the agent's. Work only the user can finish is one.
        let request = thread.pending_runtime_request.as_ref();
        let asks = request.is_some_and(|request| request.kind != "auth_refresh")
            || (thread.pending_background_tasks.iter()).any(|task| task.needs_user_action);
        let runs = (active || parked) && !asks && !plan_ready;
        let described = |which: fn(&BackgroundTask) -> bool| {
            let task = { thread.pending_background_tasks.iter() }.find(|task| which(task))?;
            let words = task.description.as_deref()?.trim();
            (!words.is_empty()).then(|| Arc::from(words))
        };
        let raise_unseen = thread.snoozed_until.is_some()
            && thread.settled_override.as_deref() != Some("settled")
            && (facts.raised_at()).is_some_and(|at| visited.is_none_or(|seen| seen < at));
        Self {
            pull: Arc::new(marks::Pulls::of(
                &thread.pull_requests,
                thread.branch_pull_request.as_ref(),
            )),
            status: Some(list_status(facts, None)),
            woke: raise_unseen && facts.raised_hand(),
            raise_unseen,
            follows: active || parked && facts.held(),
            goal: thread
                .goal
                .as_ref()
                .is_some_and(|goal| goal.status == "active"),
            unseen,
            failure_seen,
            working_since,
            waiting_since: completed,
            subagents: thread.running_subagent_count.unwrap_or_else(|| {
                let tasks = thread.pending_background_tasks.iter();
                tasks.filter(|task| task.kind == "subagent").count() as u64
            }),
            at_work: runs && thread.pending_guest_message_count == 0,
            runs,
            elsewhere: false,
            plan: thread.has_actionable_proposed_plan,
            step: { thread.pending_background_tasks.iter() }
                .filter(|task| task.needs_user_action)
                .find_map(|task| Action::read(task.user_action.as_ref()?))
                .map(|action| Arc::from(action.words))
                .or_else(|| described(|task| task.needs_user_action)),
            awaited: described(|task| task.awaited),
        }
    }
}

impl Glance {
    /// What the user has to do outside the thread.
    #[must_use]
    pub fn step(&self) -> Option<&str> {
        self.step.as_deref()
    }

    /// A run of it ended well and the user has not looked since.
    pub(crate) fn is_unseen(&self) -> bool {
        self.unseen
    }

    /// The user has seen the thread as of `at`; `facts` are those from before that.
    pub(crate) fn visit(&mut self, facts: &Facts, at: Millis) {
        let since = |then: Option<Millis>| then.is_some_and(|then| then > at);
        let ended = facts.completed_at();
        self.unseen &= since(ended);
        self.failure_seen = facts.run().1 == Some("failed") && !since(ended);
        self.raise_unseen &= since(facts.raised_at());
        self.woke &= self.raise_unseen;
    }

    /// Its latest run counts as not seen; `facts` have that already.
    pub(crate) fn unread(&mut self, facts: &Facts) {
        self.unseen = facts.has_result();
        (self.failure_seen, self.woke) = (false, false);
    }

    /// A task of it is at work on another server, which its own run, a wait or a failure outranks.
    /// Whether that says something new of it.
    pub(crate) fn works_elsewhere(&mut self) -> bool {
        // A guest's message is told first, and holds nothing up.
        let rests = matches!(self.status, Some(Status::Ready | Status::Request));
        self.elsewhere = rests;
        self.runs |= rests;
        rests
    }
}

/// How the server is reached, where it is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Reconnecting,
    /// It waits for a person to approve this device.
    Unapproved,
    Offline,
}

impl Link {
    /// Without [`Link::Unapproved`] while it is asked once more: who knows why the last attempt
    /// failed says that.
    #[must_use]
    pub fn of(state: &connection::State) -> Option<Self> {
        use connection::State;
        match state {
            State::Connected { .. } => None,
            State::Connecting { failures: 0 } => Some(Self::Connecting),
            State::Waiting { reason, .. } if reason.awaits_approval() => Some(Self::Unapproved),
            State::Connecting { .. } | State::Waiting { .. } => Some(Self::Reconnecting),
            State::Blocked { .. } => Some(Self::Offline),
        }
    }
}

/// What stands in the corner of a row, instead of its age.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Connecting,
    Reconnecting,
    /// The web app says "Reconnecting" here.
    Unapproved,
    Offline,
    SettingUp,
    Goal,
    Working,
    Waiting,
    Approval,
    Input,
    NeedsYou,
    Request,
    Limited,
    Failed,
    Woke,
    Done,
}

impl Mark {
    /// The web app's words.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Connecting => "Connecting",
            Self::Reconnecting => "Reconnecting",
            Self::Unapproved => "Waiting for approval",
            Self::Offline => "Offline",
            Self::SettingUp => "Setting up",
            Self::Goal => "Goal",
            Self::Working => "Working",
            Self::Waiting => "Waiting",
            Self::Approval => "Approval",
            Self::Input => "Input",
            Self::NeedsYou => "Needs you",
            Self::Request => "Request",
            Self::Limited => "Limited",
            Self::Failed => "Failed",
            Self::Woke => "Woke",
            Self::Done => "Done",
        }
    }

    /// What talia says in the row: the web app's words, but for what the user has to do.
    #[must_use]
    pub fn said(self) -> &'static str {
        match self {
            Self::NeedsYou => "Action required",
            mark => mark.words(),
        }
    }

    /// What a screen reader is told of the row.
    #[must_use]
    pub fn spoken(self) -> &'static str {
        match self {
            Self::Connecting | Self::SettingUp => "connecting",
            Self::Reconnecting => "reconnecting",
            Self::Unapproved => "its machine is waiting to approve this device",
            Self::Offline => "offline",
            Self::Goal => "working on a goal",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Approval => "pending approval",
            Self::Input => "awaiting input",
            Self::NeedsYou => "needs you",
            Self::Request => "guest request",
            Self::Limited => "usage limited",
            Self::Failed => "failed",
            Self::Woke => "woke from snooze",
            Self::Done => "completed",
        }
    }
}

/// The word of a row, and since when it counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub mark: Option<Mark>,
    pub since: Option<Millis>,
    /// The row steps back: it is busy, or read and with nothing new
    /// (`shouldRecedeThreadListRow`). The open one never does.
    pub recedes: bool,
}

/// Whether a snooze of it is over and the user has not seen that, whatever else the row says.
#[must_use]
pub fn woke(row: &ThreadRow) -> bool {
    row.glance.woke
        || row.state == ThreadState::Woke
        || row.asking.is_some() && row.glance.raise_unseen
}

/// What the row says while the server is reached as `link` says.
#[must_use]
pub fn shown(row: &ThreadRow, link: Option<Link>) -> Shown {
    let glance = &row.glance;
    let own = glance.status.unwrap_or(match row.state {
        ThreadState::NeedsApproval => Status::Approval,
        ThreadState::NeedsInput => Status::Input,
        ThreadState::Working => Status::Working,
        ThreadState::Starting => Status::Preparing,
        ThreadState::Failed => Status::Failed,
        ThreadState::Woke | ThreadState::Completed | ThreadState::Idle => Status::Ready,
    });
    // What a subagent asks counts as the thread asking.
    let status = match &row.asking {
        Some(asking) if asking.approval => Status::Approval,
        Some(_) if own != Status::Approval => Status::Input,
        None if own == Status::Ready && glance.elsewhere => Status::Working,
        _ => own,
    };
    let follows = match glance.status {
        Some(_) => glance.follows,
        None => matches!(row.state, ThreadState::Working | ThreadState::Starting),
    };
    let unseen = match glance.status {
        Some(_) => glance.unseen,
        None => row.state == ThreadState::Completed,
    };
    let rest = || {
        let done = || unseen.then_some(Mark::Done);
        woke(row).then_some(Mark::Woke).or_else(done)
    };
    let mark = match status {
        Status::Approval => Some(Mark::Approval),
        Status::Input => Some(Mark::Input),
        Status::Action => Some(Mark::NeedsYou),
        Status::Request => Some(Mark::Request),
        _ if follows && link.is_some() => link.map(|link| match link {
            Link::Connecting => Mark::Connecting,
            Link::Reconnecting => Mark::Reconnecting,
            Link::Unapproved => Mark::Unapproved,
            Link::Offline => Mark::Offline,
        }),
        Status::Preparing => Some(Mark::SettingUp),
        Status::Working if glance.goal => Some(Mark::Goal),
        Status::Working => Some(Mark::Working),
        Status::Waiting => Some(Mark::Waiting),
        Status::Limited => Some(Mark::Limited),
        Status::Failed if !glance.failure_seen => Some(Mark::Failed),
        Status::Failed | Status::Ready => rest(),
    };
    let since = match mark {
        Some(Mark::SettingUp | Mark::Goal | Mark::Working) => match glance.status {
            Some(_) => glance.working_since,
            None => row.since,
        },
        Some(Mark::Waiting) => glance.waiting_since,
        _ => None,
    };
    let quiet = !unseen && !woke(row);
    let recedes = match status {
        _ if matches!(
            mark,
            Some(Mark::Connecting | Mark::Reconnecting | Mark::Unapproved | Mark::Offline)
        ) =>
        {
            false
        }
        Status::Preparing | Status::Working | Status::Waiting => true,
        Status::Approval | Status::Ready => quiet,
        Status::Failed => glance.failure_seen && quiet,
        Status::Input | Status::Action | Status::Request | Status::Limited => false,
    };
    Shown {
        mark,
        since,
        recedes,
    }
}
