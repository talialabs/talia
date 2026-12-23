//! The commands a turn left running that the thread still waits for, which
//! the client lists (`pendingBackgroundTasks`, `detachedAwaitedToolIds` and
//! `holdExpiredCommandIds` of `adapter.ts`).

use std::collections::HashSet;

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ProviderThreadStatus as ProviderThreadStatus;
use talia_model::*;
use talia_provider::AdapterEvent;

use super::State;
use super::emit::Emit;
use super::turn::{Turn, status_name};
use super::updates::amended;
use crate::flavor::COMMAND_HOLD;
use crate::model::{CallStatus, ToolCall};

const LIST: &str = "pendingBackgroundTasks";

#[derive(Debug, Default)]
pub(super) struct Roster {
    /// Left running by a reply that ended, each with when something was last
    /// heard of it.
    awaited: IndexMap<String, i64>,
    /// Those that ended with no turn, until a turn is asked for.
    ended: Vec<String>,
    /// Those the turn that was asked for stands for.
    claimed: Vec<String>,
    /// Given up for their silence: how they end may never be heard, so they
    /// do not count as work.
    expired: HashSet<String>,
}

impl Roster {
    /// The turn that ends now leaves these running and waits for them.
    pub fn await_left(&mut self, ids: impl IntoIterator<Item = String>, now: i64) {
        for id in ids {
            self.awaited.entry(id).or_insert(now);
        }
    }

    pub fn expire(&mut self, ids: impl IntoIterator<Item = String>) {
        self.expired.extend(ids);
    }

    /// A turn is asked for what has ended; `joins` one that is on its way.
    pub fn claim(&mut self, joins: bool) {
        if !joins {
            self.claimed.clear();
        }
        self.claimed.append(&mut self.ended);
    }

    /// A turn starts: what it was asked for is its own now.
    pub fn taken(&mut self) {
        self.ended.clear();
        self.claimed.clear();
    }

    /// When the next of the awaited commands has been silent for long enough.
    pub fn next_release(&self) -> Option<i64> {
        let heard = self.awaited.values().min()?;
        Some(heard + hold_millis())
    }
}

fn hold_millis() -> i64 {
    i64::try_from(COMMAND_HOLD.as_millis()).unwrap_or(i64::MAX)
}

fn runs(call: &ToolCall) -> bool {
    matches!(status_name(call.status), "pending" | "running")
}

fn task(id: &str, call: &ToolCall) -> Value {
    let words = |text: &Option<String>| {
        let text = text.as_deref().map(talia_prims::js::trim);
        text.filter(|text| !text.is_empty()).map(str::to_owned)
    };
    let mut task = json!({"taskId": id, "kind": "command"});
    if let Some(description) = words(&call.command).or_else(|| words(&call.title)) {
        task["description"] = json!(description);
    }
    task["awaited"] = json!(true);
    task
}

/// The list a record of a thread holds, if it holds one.
fn listed(thread: &ProviderThread) -> Option<Vec<Value>> {
    let thread = serde_json::to_value(thread).ok()?;
    thread.get(LIST)?.as_array().cloned()
}

impl State {
    /// `pendingDetachedAwaitedTasks`. `ending` is the turn that ends now.
    fn awaited_tasks(&self, session: &str, ending: Option<&Turn>) -> Vec<(String, Value)> {
        let own = ending.or(self.turn.as_ref());
        let own = own.filter(|turn| turn.session == session);
        let running = |turn: &Turn, id: &str| turn.tools.get(id).filter(|call| runs(call)).cloned();
        let awaited = self.background.roster.awaited.keys();
        awaited
            .filter_map(|id| {
                let call = own.and_then(|turn| running(turn, id)).or_else(|| {
                    let released = self.background.released.iter();
                    released
                        .filter(|turn| turn.session == session)
                        .find_map(|turn| running(turn, id))
                })?;
                Some((id.clone(), task(id, &call)))
            })
            .collect()
    }

    /// What the thread lists once `turn` is over, or nothing when it listed
    /// nothing and lists nothing.
    pub(super) fn list_at_end(&self, turn: &Turn, completed: bool) -> Option<Value> {
        let pending: Vec<Value> = if completed && !self.background.stopped {
            let tasks = self.awaited_tasks(&turn.session, Some(turn));
            let mut tasks: Vec<Value> = tasks.into_iter().map(|(_, task)| task).collect();
            if self.active.as_deref() == Some(&turn.session) {
                tasks.extend(self.pending_terminals(&turn.session));
            }
            tasks
        } else {
            Vec::new()
        };
        let had = |thread: &ProviderThread| listed(thread).is_some_and(|list| !list.is_empty());
        let had =
            had(&turn.input.provider_thread) || self.threads.get(&turn.session).is_some_and(had);
        (had || !pending.is_empty()).then(|| Value::Array(pending))
    }

    /// What it lists as a turn starts: not the command whose end asked for it
    /// (upstream's #55866).
    pub(super) fn list_at_start(&self, session: &str, thread: &ProviderThread) -> Option<Value> {
        let mut known = listed(thread).or_else(|| listed(self.threads.get(session)?))?;
        let running: HashSet<String> = (self.awaited_tasks(session, None).into_iter())
            .map(|(id, _)| id)
            .collect();
        known.retain(|task| {
            task["awaited"] != true
                || task["taskId"]
                    .as_str()
                    .is_some_and(|id| running.contains(id))
        });
        Some(Value::Array(known))
    }

    /// Something was heard of a command whose turn is over.
    pub(super) fn heard_of_left(&mut self, call: &str, status: Option<CallStatus>, now: i64) {
        let roster = &mut self.background.roster;
        let Some(heard) = roster.awaited.get_mut(call) else {
            return;
        };
        if matches!(status_name(status), "pending" | "running") {
            *heard = now;
            return;
        }
        roster.awaited.shift_remove(call);
        // A turn that runs lists what is waited for when it ends.
        if self.turn.is_none() {
            roster.ended.push(call.to_owned());
        }
    }

    /// Between turns the list follows what the agent says it runs
    /// (`refreshSettledBackgroundRoster`).
    pub(super) fn refresh_roster(
        &mut self,
        session: &str,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        if self.turn.is_some() || self.active.as_deref() != Some(session) {
            return;
        }
        let Some(known) = self.threads.get(session) else {
            return;
        };
        let known = listed(known).unwrap_or_default();
        let awaited = known.iter().filter(|task| task["awaited"] == true);
        let mut tasks: Vec<Value> = awaited.cloned().collect();
        tasks.extend(self.pending_terminals(session));
        // It goes to the run that settled the turn, which keeps reading
        // while its list holds work: a session-scoped write would not be
        // ordered with that run's own.
        if tasks != known {
            self.list(session, tasks, true, false, out, now);
        }
    }

    /// Writes the list of a thread between its turns.
    fn list(
        &mut self,
        session: &str,
        tasks: Vec<Value>,
        idle: bool,
        session_scoped: bool,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let Some(known) = self.threads.get(session) else {
            return;
        };
        let least = known.updated_at.epoch_millis() + i64::from(self.turn.is_none());
        let at = Timestamp::from_epoch_millis(now.epoch_millis().max(least)).unwrap_or(now);
        let mut changes = json!({LIST: tasks, "updatedAt": at});
        if idle && known.status == ProviderThreadStatus::Active {
            changes["status"] = json!("idle");
        }
        let thread = amended(&self.names.driver, known, changes);
        self.threads.insert(session.to_owned(), thread.clone());
        Emit {
            names: &self.names,
            now,
            out,
        }
        .thread(thread, session_scoped);
    }

    /// Takes `ids` off a thread that no turn runs on, but for those still running.
    fn unlist(
        &mut self,
        session: &str,
        ids: &[String],
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.session == session)
        {
            return;
        }
        let Some(mut known) = self.threads.get(session).and_then(listed) else {
            return;
        };
        let running: HashSet<String> = (self.awaited_tasks(session, None).into_iter())
            .map(|(id, _)| id)
            .collect();
        let before = known.len();
        known.retain(|task| {
            let id = task["taskId"].as_str().unwrap_or_default();
            task["awaited"] != true || !ids.iter().any(|it| it == id) || running.contains(id)
        });
        if known.len() < before {
            self.list(session, known, true, true, out, now);
        }
    }

    /// The turn that was asked for what ended will not run (`clearOwner`).
    pub(super) fn unlist_claimed(&mut self, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        let claimed = std::mem::take(&mut self.background.roster.claimed);
        if !claimed.is_empty()
            && let Some(session) = self.active.clone()
        {
            self.unlist(&session, &claimed, out, now);
        }
    }

    /// `releaseSilentDetachedAwaitedCommands`: a command that waits for input
    /// does not hold its thread for ever (upstream's #56585).
    pub(super) fn release_silent(&mut self, at: i64, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        let awaited = &mut self.background.roster.awaited;
        let silent: Vec<String> = awaited
            .iter()
            .filter(|(_, heard)| **heard + hold_millis() <= at)
            .map(|(id, _)| id.clone())
            .collect();
        if silent.is_empty() {
            return;
        }
        awaited.retain(|id, _| !silent.contains(id));
        tracing::warn!("commands left running that say nothing are not waited for");
        let released = self.background.released.iter();
        let sessions: HashSet<String> = released
            .filter(|turn| silent.iter().any(|id| turn.tools.contains_key(id)))
            .map(|turn| turn.session.clone())
            .collect();
        for session in sessions {
            self.unlist(&session, &silent, out, now);
        }
    }

    /// The agent's process is over: nothing is waited for
    /// (`clearTerminatedBackgroundWork`).
    pub(super) fn drop_lists(&mut self, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        self.background.roster = Roster::default();
        let sessions: Vec<String> = self
            .threads
            .iter()
            .filter(|(_, thread)| listed(thread).is_some_and(|list| !list.is_empty()))
            .map(|(session, _)| session.clone())
            .collect();
        for session in sessions {
            let scoped = self.turn.is_none();
            self.list(&session, Vec::new(), false, scoped, out, now);
        }
    }

    /// Whether a command left running still counts as work of the session
    /// (`hasRunningDetachedOutlivingCommands`).
    pub(super) fn runs_left(&self) -> bool {
        let expired = &self.background.roster.expired;
        self.background.released.iter().any(|turn| {
            turn.tools.values().any(|call| {
                runs(call) && turn.held.given_up.contains(&call.id) && !expired.contains(&call.id)
            })
        })
    }
}
