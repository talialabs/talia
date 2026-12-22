//! What Pi does outside the turn of a run: work it starts by itself, which a
//! run of its own takes over, and tool calls that end after their turn did.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use serde_json::Value;
use talia_model::{ProviderThreadId, ProviderTurnId, ThreadId};
use talia_provider::{ContinuationDelivery, ContinuationRequest};

use super::{Shared, State, Turn};

/// Work Pi started with no turn running.
pub(super) struct Wake {
    id: u64,
    /// What Pi wrote since, for the turn that takes it.
    pub events: Vec<Value>,
}

/// Asked of the user, so it does not wait for a turn.
fn is_dialog(event: &Value) -> bool {
    matches!(
        event["method"].as_str(),
        Some("select" | "confirm" | "input" | "editor")
    )
}

impl State {
    /// The turn a call that is still running belongs to.
    pub(super) fn origin_of(&self, call: &Value) -> Option<ProviderTurnId> {
        call.as_str()
            .and_then(|call| self.open_tools.get(call))
            .cloned()
    }

    /// Runs `act` on the turn `origin` names if that one is over, else on the
    /// running turn. Nothing happens when there is neither.
    pub(super) fn on_turn(
        &mut self,
        origin: Option<&ProviderTurnId>,
        act: impl FnOnce(&mut Self, &mut Turn),
    ) {
        let past = origin.and_then(|id| self.past.iter().position(|turn| turn.id == *id));
        if let Some(at) = past {
            let mut turn = self.past.remove(at);
            act(self, &mut turn);
            self.past.insert(at, turn);
            self.prune_past();
        } else if let Some(mut turn) = self.take_turn() {
            act(self, &mut turn);
            self.put_turn(turn);
        }
    }

    /// Drops the turns that are over and nothing more can be said of.
    pub(super) fn prune_past(&mut self) {
        let settled = self.thread.as_ref().and_then(|it| it.settled.as_ref());
        let (open, subagents) = (&self.open_tools, &self.subagents);
        self.past.retain(|turn| {
            settled == Some(&turn.id)
                || open.values().any(|owner| *owner == turn.id)
                || subagents.runs_in(&turn.id)
        });
    }

    /// Whether Pi still works on something no running turn covers
    /// (`hasPendingBackgroundWork`, of one thread or of any).
    pub(super) fn has_background_work(&self, thread: Option<&ProviderThreadId>) -> bool {
        let hosted =
            |id: &ProviderThreadId| self.thread.as_ref().is_some_and(|it| it.record.id == *id);
        if self.wake.is_some() && thread.is_none_or(hosted) {
            return true;
        }
        // Upstream counts background runs for one thread only when the start
        // of a turn asks, which this cannot tell from the others.
        if thread.is_none() && !self.subagents.idle() {
            return true;
        }
        let current = self.turn().map(|turn| &turn.id);
        self.open_tools
            .values()
            .filter(|owner| Some(*owner) != current)
            .any(|owner| {
                thread.is_none_or(|thread| {
                    self.past
                        .iter()
                        .any(|turn| turn.id == *owner && turn.provider_thread == *thread)
                })
            })
    }
}

impl Shared {
    /// Forgets the work Pi started, without stopping it.
    pub(super) fn drop_wake(&self, state: &mut State) {
        state.wake = None;
        self.asked.store(0, Ordering::SeqCst);
    }

    /// Takes the work Pi started for a turn.
    pub(super) fn take_wake(&self, state: &mut State) -> Option<Wake> {
        self.asked.store(0, Ordering::SeqCst);
        state.wake.take()
    }

    /// `stopPendingWake`: nobody will take the work, so Pi is stopped rather
    /// than left to run tools unseen.
    pub(super) async fn stop_wake(&self, state: &mut State) {
        if state.wake.is_none() || state.closed {
            return;
        }
        self.drop_wake(state);
        state.stop_requested = true;
        self.cancel_prompts(state).await;
        self.connection().terminate().await;
    }

    /// Pi started with no turn running: asks for a run of its own. False when
    /// none can be had.
    pub(super) async fn begin_wake(self: &Arc<Self>, state: &mut State, event: &Value) -> bool {
        let route = state.thread.as_ref().and_then(|thread| {
            let app = thread.record.app_thread_id.clone()?;
            Some((app, thread.record.id.clone()))
        });
        let Some((thread, provider_thread)) = route.filter(|_| !state.stop_requested) else {
            return false;
        };
        state.next_wake += 1;
        let id = state.next_wake;
        state.wake = Some(Wake {
            id,
            events: vec![event.clone()],
        });
        self.asked.store(id, Ordering::SeqCst);
        if self.rolling_back.load(Ordering::SeqCst) {
            self.stop_wake(state).await;
            return true;
        }
        state.session_status("running", None);
        self.offer(id, thread, provider_thread);
        true
    }

    fn offer(self: &Arc<Self>, id: u64, thread: ThreadId, provider_thread: ProviderThreadId) {
        let asked = Arc::clone(&self.asked);
        let shared: Weak<Self> = Arc::downgrade(self);
        self.instance.host.continuations.offer(ContinuationRequest {
            delivery: ContinuationDelivery::Buffered,
            thread_id: thread,
            provider_thread_id: provider_thread,
            driver: self.instance.driver.clone(),
            detail: None,
            notification: None,
            current: Arc::new(move || asked.load(Ordering::SeqCst) == id),
            retire: Arc::new(move || {
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                tokio::spawn(async move {
                    let mut state = shared.state.lock().await;
                    if state.wake.as_ref().is_some_and(|wake| wake.id == id) {
                        shared.stop_wake(&mut state).await;
                    }
                });
            }),
        });
    }

    /// Holds a record for the turn that takes the wake. False when it is
    /// handled now.
    pub(super) fn buffer(&self, state: &mut State, kind: &str, event: &Value) -> bool {
        let open = matches!(kind, "tool_execution_update" | "tool_execution_end")
            && state.origin_of(&event["toolCallId"]).is_some();
        let now = open
            || kind == "response"
            || kind.starts_with("t3.")
            || (kind == "extension_ui_request" && is_dialog(event));
        if now || state.turn().is_some() {
            return false;
        }
        let Some(wake) = state.wake.as_mut() else {
            return false;
        };
        wake.events.push(event.clone());
        match kind {
            "agent_start" => state.session_status("running", None),
            "agent_settled" => state.session_status("ready", None),
            _ => {}
        }
        true
    }
}
