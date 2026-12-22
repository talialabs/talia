//! Work OpenCode starts by itself in a thread that runs no turn, as when a
//! background task has ended and it reads the result: held until a run of
//! talia's takes it (`OpenCodeWake`, `acceptEvent`, `cancelWake`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_model::*;
use talia_provider::{ContinuationDelivery, ContinuationRequest};
use tokio::sync::watch;

use super::turns::CONFIRM;
use super::{Out, Shared, State};

pub(crate) struct Wake {
    /// Which of the session's wakes it is: a request for a run names it.
    pub id: u64,
    /// What the server said since, in order.
    pub events: Vec<Value>,
    /// A run was asked for. A message of the user's side alone can be a late
    /// update of an old one; only a busy session is work worth a run.
    pub offered: bool,
    pub cancelling: bool,
    /// Whether OpenCode turned out to run it: `None` until that is known.
    pub admitted: watch::Sender<Option<bool>>,
    /// True once the session has gone idle.
    pub settled: watch::Sender<bool>,
}

impl Wake {
    fn new(id: u64, first: Value) -> Self {
        Self {
            id,
            events: vec![first],
            offered: false,
            cancelling: false,
            admitted: watch::channel(None).0,
            settled: watch::channel(false).0,
        }
    }

    /// The first answer stands.
    fn admit(&self, running: bool) {
        self.admitted.send_if_modified(|admitted| {
            let first = admitted.is_none();
            if first {
                *admitted = Some(running);
            }
            first
        });
    }
}

/// The session of OpenCode an event is work of.
pub(super) fn session_of(event: &Value) -> Option<&str> {
    let properties = &event["properties"];
    match event["type"].as_str()? {
        "message.part.updated" => properties["part"]["sessionID"].as_str(),
        "message.updated" | "message.part.delta" | "todo.updated" | "session.compacted"
        | "session.status" | "session.idle" | "session.error" | "permission.asked"
        | "question.asked" => properties["sessionID"].as_str(),
        _ => None,
    }
}

/// What became of an event that was offered to the wakes.
pub(super) enum Held {
    /// It is handled now.
    No,
    Yes,
    /// Held, and OpenCode is at work: a run is to be asked for.
    Offer(Offer),
}

pub(super) struct Offer {
    native: String,
    wake: u64,
    thread: ThreadId,
    provider_thread: ProviderThreadId,
}

impl State {
    /// The session of a thread an event's session is, or is below.
    pub(super) fn owner_of(&self, session: &str) -> Option<String> {
        if self.threads.contains_key(session) {
            return Some(session.to_owned());
        }
        self.related.get(session).cloned()
    }

    /// `session.created` and `session.updated`: whose a session is.
    pub(super) fn relate(&mut self, info: &Value) {
        let (Some(id), Some(parent)) = (info["id"].as_str(), info["parentID"].as_str()) else {
            return;
        };
        if self.threads.contains_key(id) {
            return;
        }
        if let Some(owner) = self.owner_of(parent) {
            self.related.insert(id.to_owned(), owner);
        }
    }

    /// Keeps the event of a session that works without a turn
    /// (`acceptEvent`).
    pub(super) fn hold(&mut self, event: &Value) -> Held {
        let Some(session) = session_of(event) else {
            return Held::No;
        };
        let Some(native) = self.owner_of(session) else {
            return Held::No;
        };
        let root = session == native;
        let kind = event["type"].as_str().unwrap_or_default();
        let properties = &event["properties"];
        let status = (root && kind == "session.status")
            .then(|| properties["status"]["type"].as_str())
            .flatten();
        let busy = matches!(status, Some("busy" | "retry"));
        let idle = root && (status == Some("idle") || kind == "session.idle");
        let message = (root && kind == "message.updated" && properties["info"]["role"] == "user")
            .then(|| properties["info"]["id"].as_str())
            .flatten();
        let open = !self.closing && self.lost.is_none();
        let Some(thread) = self.threads.get_mut(&native) else {
            return Held::No;
        };
        if let Some(wake) = thread.wake.as_mut() {
            // A further run of OpenCode's in the same wake is unsettled until
            // its own idle.
            let another = message.is_some_and(|id| {
                !wake.events.iter().any(|held| {
                    held["type"] == "message.updated" && held["properties"]["info"]["id"] == id
                })
            });
            if (busy || another) && *wake.settled.borrow() {
                wake.settled = watch::channel(false).0;
            }
            if wake.cancelling {
                if !root {
                    return Held::No;
                }
                wake.events.push(event.clone());
                // OpenCode stays busy and compacts after an overflow.
                let failed = kind == "session.error"
                    && properties["error"]["name"] != "ContextOverflowError";
                if busy {
                    wake.offered = true;
                    wake.admit(true);
                } else if idle || failed {
                    wake.admit(false);
                    wake.settled.send_replace(true);
                }
                return Held::Yes;
            }
            if idle {
                wake.settled.send_replace(true);
            }
            // Idle before busy: nothing ran, so what was held was only an update.
            if !wake.offered && (idle || root && kind == "session.error") {
                wake.admit(false);
                thread.wake = None;
            } else if wake.offered || root {
                wake.events.push(event.clone());
                if wake.offered || !busy {
                    return Held::Yes;
                }
                wake.offered = true;
                wake.admit(true);
                let Some(app_thread) = thread.record.app_thread_id.clone() else {
                    return Held::Yes;
                };
                return Held::Offer(Offer {
                    native,
                    wake: wake.id,
                    thread: app_thread,
                    provider_thread: thread.record.id.clone(),
                });
            }
        }
        let Some(id) = message else {
            return Held::No;
        };
        // A subagent's session starts turns of its own.
        if !open
            || thread.child.is_some()
            || thread.turn.is_some()
            || thread.record.app_thread_id.is_none()
            || thread.user_messages.iter().any(|known| known == id)
        {
            return Held::No;
        }
        thread.user_messages.push(id.to_owned());
        self.wakes += 1;
        thread.wake = Some(Wake::new(self.wakes, event.clone()));
        Held::Yes
    }

    fn wake_of(&self, native: &str, id: u64) -> Option<&Wake> {
        let wake = self.threads.get(native)?.wake.as_ref()?;
        (wake.id == id).then_some(wake)
    }

    pub(super) fn drop_wake(&mut self, native: &str, id: u64) {
        if let Some(thread) = self.threads.get_mut(native)
            && thread.wake.as_ref().is_some_and(|wake| wake.id == id)
        {
            thread.wake = None;
        }
    }

    pub(super) fn drop_wakes(&mut self) {
        for thread in self.threads.values_mut() {
            thread.wake = None;
        }
    }

    /// A wake could not be stopped: the session takes no more turns.
    fn give_up(&mut self, out: &mut Out) {
        let detail =
            "OpenCode cancellation failed before native idle; reconnect the provider session.";
        self.lost = Some(super::events::transport(detail));
        self.session_status("error", Some(json!(detail)), out);
    }
}

impl Shared {
    /// Asks for a run that takes what a wake holds.
    pub(super) fn offer(self: &Arc<Self>, offer: Offer) {
        let Offer {
            native,
            wake,
            thread,
            provider_thread,
        } = offer;
        let shared = Arc::downgrade(self);
        let asking = (shared.clone(), native.clone());
        self.instance.host.continuations.offer(ContinuationRequest {
            delivery: ContinuationDelivery::Buffered,
            thread_id: thread,
            provider_thread_id: provider_thread,
            driver: self.instance.driver.clone(),
            detail: None,
            notification: None,
            current: Arc::new(move || {
                let (shared, native) = &asking;
                shared.upgrade().is_some_and(|shared| {
                    let state = shared.lock();
                    let held = state.wake_of(native, wake);
                    !state.closing && state.lost.is_none() && held.is_some_and(|it| !it.cancelling)
                })
            }),
            retire: Arc::new(move || {
                if let Some(shared) = shared.upgrade() {
                    let native = native.clone();
                    tokio::spawn(async move {
                        let _lifecycle = shared.lifecycle.lock().await;
                        shared.cancel_wake(&native, wake).await;
                    });
                }
            }),
        });
    }

    /// Stops what OpenCode does of its own, and forgets what it said. The
    /// caller holds the lifecycle lock.
    pub(super) async fn cancel_wake(&self, native: &str, id: u64) {
        let asked = {
            let mut state = self.lock();
            if state.closing || state.lost.is_some() {
                return;
            }
            let wake = state
                .threads
                .get_mut(native)
                .and_then(|it| it.wake.as_mut())
                .filter(|wake| wake.id == id);
            wake.map(|wake| {
                wake.cancelling = true;
                (wake.offered, wake.admitted.subscribe())
            })
        };
        let Some((offered, mut admitted)) = asked else {
            return;
        };
        let clock = &*self.instance.host.env.clock;
        // OpenCode saves the message before it has a run that can be stopped.
        let running = offered || {
            let known = admitted.wait_for(Option::is_some);
            let answer = talia_prims::timeout(clock, CONFIRM, known).await;
            answer
                .and_then(Result::ok)
                .is_none_or(|admitted| *admitted != Some(false))
        };
        let mut failed = false;
        if running {
            let path = format!("/session/{native}/abort");
            let abort = self.client.post(&path, None);
            failed |= !matches!(
                talia_prims::timeout(clock, CONFIRM, abort).await,
                Some(Ok(_))
            );
        }
        let below = super::turns::abort_descendants(self, native);
        let below = talia_prims::timeout(clock, CONFIRM, below).await;
        failed |= !matches!(below, Some(Ok(())));
        self.update(|state, out| {
            state.interrupt_subagents(native, out);
            let settled = state
                .wake_of(native, id)
                .is_none_or(|wake| *wake.settled.borrow());
            if failed && !settled {
                state.give_up(out);
            }
            state.drop_wake(native, id);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::record;
    use super::*;

    fn event(kind: &str, properties: Value) -> Value {
        json!({"type": kind, "properties": properties})
    }

    /// A session with one thread, on OpenCode's session `root`.
    fn state() -> State {
        let driver = crate::adapter::driver();
        let now = "2026-01-01T00:00:00.000Z";
        let session = json!({
            "id": "session", "driver": driver, "providerInstanceId": "opencode",
            "status": "ready", "cwd": "/work", "model": "a/b",
            "capabilities": crate::adapter::capabilities(),
            "createdAt": now, "updatedAt": now, "lastError": null,
        });
        let thread = json!({
            "id": "provider-thread", "driver": driver, "providerInstanceId": "opencode",
            "providerSessionId": "session", "appThreadId": "thread", "ownerNodeId": null,
            "nativeThreadRef": {"driver": driver, "nativeId": "root", "strength": "strong"},
            "nativeConversationHeadRef": null, "status": "idle", "firstRunOrdinal": null,
            "lastRunOrdinal": null, "handoffIds": [], "forkedFrom": null,
            "createdAt": now, "updatedAt": now,
        });
        let mut state = State::new(record(&driver, session).unwrap(), None);
        state.register("root", record(&driver, thread).unwrap(), None);
        state
    }

    #[test]
    fn a_message_with_no_turn_is_work_once_the_session_is_busy() {
        let mut state = state();
        let user = |id: &str| {
            let info = json!({"id": id, "role": "user"});
            event(
                "message.updated",
                json!({"sessionID": "root", "info": info}),
            )
        };
        let status = |kind: &str| {
            let status = json!({"type": kind});
            event(
                "session.status",
                json!({"sessionID": "root", "status": status}),
            )
        };
        // A late update of a message: the session goes idle without work.
        assert!(matches!(state.hold(&user("msg_a")), Held::Yes));
        assert!(matches!(state.hold(&status("idle")), Held::No));
        assert!(state.threads["root"].wake.is_none());
        // The same message again starts nothing.
        assert!(matches!(state.hold(&user("msg_a")), Held::No));
        // Work: a run is asked for once, and all of it is kept.
        assert!(matches!(state.hold(&user("msg_b")), Held::Yes));
        assert!(matches!(state.hold(&status("busy")), Held::Offer(_)));
        assert!(matches!(state.hold(&status("busy")), Held::Yes));
        assert!(matches!(state.hold(&status("idle")), Held::Yes));
        let wake = state.threads["root"].wake.as_ref().unwrap();
        assert_eq!(wake.events.len(), 4);
        assert!(*wake.settled.borrow());
    }

    #[test]
    fn an_event_belongs_to_the_session_it_names() {
        let part = event("message.part.updated", json!({"part": {"sessionID": "a"}}));
        assert_eq!(session_of(&part), Some("a"));
        let status = event("session.status", json!({"sessionID": "b"}));
        assert_eq!(session_of(&status), Some("b"));
        // Answers and new sessions are never held.
        let replied = event("permission.replied", json!({"sessionID": "c"}));
        assert_eq!(session_of(&replied), None);
        let created = event("session.created", json!({"info": {"id": "d"}}));
        assert_eq!(session_of(&created), None);
    }
}
