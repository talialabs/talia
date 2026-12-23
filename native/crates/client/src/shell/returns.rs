//! What the web app remembers of the list it has watched (`createInboxReturnTracker`,
//! `state/threadInbox.ts`). A thread that stops working returns to the list, and the server does
//! not date every such return: one that asks for an approval in the middle of its run, say. So
//! whoever watches notes when it saw it, and lists it as of then. And a thread that merely stopped
//! is kept among the working ones for a moment, because the run that goes on with its work may be
//! about to start.
//!
//! All of it is in memory, here as there: after a restart of the app such a thread stands where the
//! server's dates put it.

use std::collections::{HashMap, HashSet};

use super::ThreadRow;
use crate::threads::snooze;
use crate::time::Millis;
use crate::wire::Thread;

/// How long a thread that stopped working still reads as working (`WORKING_EXIT_GRACE_MS`).
const GRACE: Millis = 2_000;
/// A run that ended this long ago has nothing about to go on with it (`STALE_EXIT_MS`).
const STALE: Millis = 60_000;

#[derive(Default)]
pub(super) struct Returns {
    states: HashMap<String, State>,
    /// When a thread was seen to return.
    returned: HashMap<String, Millis>,
}

struct State {
    working: bool,
    /// It has stopped and is waited for.
    pending: Option<Pending>,
    /// What says where it stands, noted while it works or is waited for.
    marks: Option<Marks>,
    ended: Option<Millis>,
    /// When the user's place for it was written.
    ordered: Option<String>,
}

#[derive(Clone, Copy)]
struct Pending {
    deadline: Millis,
    completed: Option<Millis>,
}

/// Archived, deleted, pinned, settled, snoozed and placed, as the server writes them.
type Marks = [Option<String>; 8];

impl Returns {
    /// Looks at every thread of the list: each with its row, and whether a subagent or a side chat
    /// of it asks. Whether something was noted that the list shows.
    pub(super) fn observe<'a>(
        &mut self,
        threads: impl Iterator<Item = (&'a Thread, &'a ThreadRow, bool)>,
        now: Millis,
    ) -> bool {
        let mut changed = self.expire(now);
        let mut seen = HashSet::new();
        for (thread, row, asked) in threads {
            let id = thread.id.as_str();
            seen.insert(id);
            let previous = self.states.get(id);
            let waited_for = previous.is_some_and(|it| it.working);
            let works = row.glance.at_work && !asked;
            let marks = (works || waited_for).then(|| marks(thread));
            let has_run = thread.latest_run_id.is_some();
            let ended = has_run.then(|| row.facts.completed_at()).flatten();
            let mut pending = None;
            let mut completed = None;
            if let Some(previous) = previous.filter(|it| it.working && !works) {
                // The same time before and after a reload. Work in the background can come back
                // without a new end, and then the one seen before stands.
                completed = if ended != previous.ended {
                    ended
                } else {
                    previous.pending.and_then(|it| it.completed)
                };
                let long_ago =
                    ended.is_some_and(|ended| ended <= now - STALE) && previous.ended != ended;
                if !(long_ago
                    || previous.marks != marks
                    || actionable(thread, row, asked)
                    || excluded(thread, row, now))
                {
                    pending = Some(Pending {
                        deadline: previous.pending.map_or(now + GRACE, |it| it.deadline),
                        completed,
                    });
                }
            }
            let working = works || pending.is_some();
            if waited_for && !working {
                let at = completed.unwrap_or(now);
                changed |= self.returned.insert(id.to_owned(), at) != Some(at);
            }
            // A move seen after the return replaces it, whatever the two clocks say.
            if previous.is_some_and(|it| it.ordered != thread.active_order_at) {
                changed |= self.returned.remove(id).is_some();
            }
            changed |= previous.is_none_or(|it| it.working != working);
            let state = State {
                working,
                pending,
                marks,
                ended,
                ordered: thread.active_order_at.clone(),
            };
            self.states.insert(id.to_owned(), state);
        }
        if seen.len() < self.states.len() {
            self.states.retain(|id, _| seen.contains(id.as_str()));
            self.returned.retain(|id, _| seen.contains(id.as_str()));
            changed = true;
        }
        changed
    }

    /// Gives up waiting for those whose time is over.
    fn expire(&mut self, now: Millis) -> bool {
        let mut changed = false;
        for (id, state) in &mut self.states {
            let Some(pending) = state.pending.take_if(|it| it.deadline <= now) else {
                continue;
            };
            state.working = false;
            let at = pending.completed.unwrap_or(now);
            self.returned.insert(id.clone(), at);
            changed = true;
        }
        changed
    }

    /// When to look again, though the server has said nothing.
    pub(super) fn due(&self) -> Option<Millis> {
        let pending = self.states.values().filter_map(|state| state.pending);
        pending.map(|pending| pending.deadline).min()
    }

    /// Whether the thread is at work, or has stopped and is still waited for.
    pub(super) fn working(&self, thread: &str) -> bool {
        self.states.get(thread).is_some_and(|state| state.working)
    }

    pub(super) fn returned(&self, thread: &str) -> Option<Millis> {
        self.returned.get(thread).copied()
    }
}

fn marks(thread: &Thread) -> Marks {
    [
        &thread.archived_at,
        &thread.deleted_at,
        &thread.pinned_at,
        &thread.settled_override,
        &thread.settled_at,
        &thread.snoozed_at,
        &thread.snoozed_until,
        &thread.active_order_key,
    ]
    .map(Clone::clone)
}

/// It stopped to wait for the user, or failed: there is nothing to wait for.
fn actionable(thread: &Thread, row: &ThreadRow, asked: bool) -> bool {
    let request = thread.pending_runtime_request.as_ref();
    let mut tasks = thread.pending_background_tasks.iter();
    asked
        || request.is_some_and(|request| request.kind != "auth_refresh")
        || tasks.any(|task| task.needs_user_action)
        || thread.pending_guest_message_count > 0
        || (thread.interaction_mode == "plan" && thread.has_actionable_proposed_plan)
        || (row.facts.runtime().is_some() && thread.last_error.is_some())
        || (thread.latest_run_id.is_some() && thread.status == "failed")
}

/// The user put it elsewhere than in the list: it does not come back to it.
fn excluded(thread: &Thread, row: &ThreadRow, now: Millis) -> bool {
    thread.archived_at.is_some()
        || thread.deleted_at.is_some()
        || thread.pinned_at.is_some()
        || thread.settled_override.as_deref() == Some("settled")
        || snooze::holds(thread, &row.facts).is_some_and(|(until, _)| until > now)
}
