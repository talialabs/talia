//! The goal OpenCode works towards: what a thread says of it, and the turn that
//! stays open while OpenCode goes on for it, one execution after the other
//! (`updateGoal`, `readGoal`, `refreshGoal` and `goalHoldsTurn` of
//! `v2/adapter.ts`).

use std::sync::Arc;

use hyper::Method;
use serde_json::{Value, json};
use talia_prims::timeout;

use super::{INVENTORY, Shared, State, encoded};
use crate::session::Out;
use crate::version;

/// What is known of a session's goal, besides what its thread says.
#[derive(Default)]
pub(super) struct Goal {
    /// Counts what is learnt, so that an older answer changes nothing.
    revision: u64,
    /// The thread says what OpenCode said last.
    fresh: bool,
    /// OpenCode is being asked again.
    refreshing: bool,
}

/// `NativeGoal` as a thread shows it. `None` for what OpenCode never sends.
fn read(goal: &Value) -> Option<Value> {
    if goal.is_null() {
        return Some(Value::Null);
    }
    let objective = goal["objective"].as_str().filter(|it| !it.is_empty())?;
    let status = goal["status"].as_str();
    let status = status.filter(|it| matches!(*it, "active" | "paused" | "complete"))?;
    let rounds = goal["rounds"].as_u64()?;
    let mut shown = json!({ "objective": objective, "status": status, "checks": rounds });
    if let Some(reason) = goal.get("reason") {
        shown["lastCheck"] = reason.as_str()?.into();
    }
    Some(shown)
}

impl Goal {
    /// What was learnt before the events were lost may be old, and no answer
    /// that is still to come is newer.
    pub fn forget(&mut self) {
        *self = Self {
            revision: self.revision + 1,
            ..Self::default()
        };
    }
}

impl State {
    /// `goalHoldsTurn`: OpenCode goes on by itself as long as its goal is
    /// active, and that is the same turn.
    pub(super) fn goal_holds(&self, native: &str) -> bool {
        self.threads.get(native).is_some_and(|thread| {
            let active = || {
                let record = serde_json::to_value(&thread.record);
                record.is_ok_and(|it| it["goal"]["status"] == "active")
            };
            thread.goal.refreshing || (thread.goal.fresh && active())
        })
    }

    /// `updateGoal`
    fn put_goal(&mut self, out: &mut Out, native: &str, goal: Value) {
        if let Some(thread) = self.threads.get_mut(native) {
            thread.goal = Goal {
                revision: thread.goal.revision + 1,
                fresh: true,
                refreshing: false,
            };
        }
        self.thread(out, native, json!({ "goal": goal, "updatedAt": out.now }));
    }

    /// OpenCode is to be asked again, unless it is already.
    pub(super) fn doubt_goal(&mut self, native: &str) -> bool {
        let thread = self.threads.get_mut(native);
        let Some(thread) = thread.filter(|it| !it.goal.refreshing) else {
            return false;
        };
        thread.goal = Goal {
            revision: thread.goal.revision + 1,
            fresh: false,
            refreshing: true,
        };
        true
    }

    fn goal_revision(&self, native: &str) -> Option<u64> {
        self.threads.get(native).map(|it| it.goal.revision)
    }
}

impl Shared {
    /// `readGoal`. False when something newer was heard meanwhile, or nothing
    /// was learnt.
    pub(super) async fn read_goal(&self, native: &str) -> bool {
        let asked = {
            let state = self.lock();
            let thread = state.threads.get(native);
            thread.map(|it| (it.directory.clone(), it.goal.revision))
        };
        let Some((directory, revision)) = asked else {
            return false;
        };
        let path = format!(
            "/api/rpc/opencode.goal/get?location%5Bdirectory%5D={}",
            encoded(&directory)
        );
        let body = json!({ "input": { "sessionID": native } });
        let ask = self.call(Method::POST, &path, Some(body));
        let answer = timeout(&*self.instance.host.env.clock, INVENTORY, ask).await;
        let goal = answer.and_then(Result::ok);
        let goal = goal.and_then(|it| read(it.get("output")?));
        let Some(goal) = goal else {
            tracing::warn!("could not read an OpenCode goal");
            return false;
        };
        let _one = self.order.lock().await;
        self.update(|state, out| {
            let current = state.goal_revision(native) == Some(revision);
            if current {
                state.put_goal(out, native, goal);
            }
            current
        })
    }

    /// OpenCode says that a goal changed.
    pub(super) fn goal_changed(self: &Arc<Self>, native: &str, goal: &Value) {
        let probed = self.instance.probed_version().unwrap_or_default();
        if !version::native_goals(&probed) {
            return;
        }
        let doubted = self.update(|state, out| match read(goal) {
            Some(goal) => {
                state.put_goal(out, native, goal);
                state.end_if_settled(out, native);
                false
            }
            None => state.doubt_goal(native),
        });
        if doubted {
            self.refresh_goal(native);
        }
    }

    /// Asks for a goal that is in doubt. Until then it holds the turn; an
    /// answer that does not come lets it go (`refreshGoal`).
    pub(super) fn refresh_goal(self: &Arc<Self>, native: &str) {
        let (shared, native) = (Arc::clone(self), native.to_owned());
        tokio::spawn(async move {
            let revision = shared.lock().goal_revision(&native);
            let applied = shared.read_goal(&native).await;
            let _one = shared.order.lock().await;
            shared.update(|state, out| {
                if state.goal_revision(&native) == revision {
                    if let Some(thread) = state.threads.get_mut(&native) {
                        thread.goal.refreshing = false;
                    }
                } else if !applied {
                    // Whatever is newer settles the turn.
                    return;
                }
                state.end_if_settled(out, &native);
            });
        });
    }
}
