//! What OpenCode runs without being asked: it wakes a session whose work beside
//! the turns has reported, or that another client wrote to. Such an execution
//! is held as it comes, a run is asked for, and the run replays it (`onWake`,
//! `runWake`, `takeRunningWake`, `replay` and `discardWakes` of
//! `v2/adapter.ts`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use hyper::Method;
use serde_json::Value;
use talia_claude_events::shared::notification;
use talia_model::*;
use talia_prims::timeout;
use talia_provider::{AdapterError, ContinuationDelivery, ContinuationRequest, StartTurn};

use super::background::Reported;
use super::shells::Ended;
use super::turn::End;
use super::{CONFIRM, Shared, State, encoded, gone};
use crate::session::Out;

/// An execution that no run of talia's has yet (`Wake`).
pub(super) struct Wake {
    /// Which of the session's wakes it is: what was asked for names it.
    id: u64,
    /// What came of it, in order.
    events: Vec<Value>,
    pub running: bool,
    /// The message the history of its run begins with.
    first: Option<String>,
    /// The subagents it started, which nothing else names before it is
    /// replayed.
    children: Vec<String>,
    shells: HeldShells,
}

/// What became of the shells a wake launched, before a run shows them.
#[derive(Default)]
pub(super) struct HeldShells {
    pub ended: HashMap<String, Ended>,
    /// Those the agent waits for, and those only a person can end.
    pub awaited: HashSet<String>,
    pub needs_user: HashSet<String>,
}

/// A run that was asked for and has not begun.
pub(super) struct AskedRun {
    wake: u64,
    detail: Option<String>,
}

/// What another client sent to the session.
pub(super) struct External {
    pub text: String,
    /// No report was there before it, so the next execution begins with it.
    pub leads: bool,
}

/// A run to ask for.
pub(super) struct Offer {
    native: String,
    wake: u64,
    thread: ThreadId,
    provider_thread: ProviderThreadId,
    detail: Option<String>,
    notification: Option<Box<talia_contracts::OrchestrationV2Notification>>,
}

/// Whether the agent itself began what this run is about (`isContinuation`).
pub(super) fn is_continuation(input: &StartTurn) -> bool {
    input.message.created_by == "agent" && input.message.creation_source == "provider"
}

/// `wakeTurnId`: what the turn is known by until its wake says better.
pub(super) fn wake_id(native: &str, input: &StartTurn) -> String {
    format!("{native}:wake:{}", input.attempt_id)
}

impl Wake {
    /// Keeps an event. `over`: it ends the execution.
    pub fn hold(&mut self, event: &Value, over: bool) {
        self.events.push(event.clone());
        if over {
            self.running = false;
        }
    }

    /// Whether it launched `shell`, as far as what is held says
    /// (`heldLaunch`).
    fn launched(&self, shell: &str) -> bool {
        self.events.iter().any(|event| {
            let metadata = &event["data"]["metadata"];
            event["type"] == "session.tool.success"
                && metadata["shellID"] == shell
                && !super::background::is_over(metadata)
        })
    }
}

impl State {
    /// The session whose last wake holds what comes of `session`: its own, or
    /// for a subagent that no call has named yet, its caller's (`holderOf`).
    pub(super) fn holder_of(&self, session: &str) -> Option<String> {
        if let Some(own) = self.threads.get(session) {
            let held = own.wakes.last().is_some_and(|wake| wake.running);
            return held.then(|| session.to_owned());
        }
        let caller = self.announced.get(session)?["parentID"].as_str()?;
        let thread = self.threads.get(caller)?;
        (thread.turn.is_none() && !thread.wakes.is_empty()).then(|| caller.to_owned())
    }

    /// Keeps `event` for the run that will have it. False when none will.
    pub(super) fn hold(&mut self, session: &str, event: &Value, over: bool) -> bool {
        let Some(holder) = self.holder_of(session) else {
            return false;
        };
        let wake = self.threads.get_mut(&holder);
        let Some(wake) = wake.and_then(|it| it.wakes.last_mut()) else {
            return false;
        };
        wake.hold(event, over && holder == session);
        true
    }

    /// The subagent `child` was made by what a wake holds.
    pub(super) fn born_in_wake(&mut self, caller: &str, child: &str) {
        if let Some(holder) = self.holder_of(caller)
            && let Some(thread) = self.threads.get_mut(&holder)
            && let Some(wake) = thread.wakes.last_mut()
        {
            wake.children.push(child.to_owned());
        }
    }

    /// A shell that a wake launched is over before the wake was replayed.
    pub(super) fn ended_in_wake(&mut self, native: &str, shell: &str, ended: Ended) {
        for session in self.sessions_of(native) {
            let wakes = self.threads.get_mut(&session).map(|it| &mut it.wakes);
            let mut wakes = wakes.into_iter().flatten();
            if let Some(wake) = wakes.find(|wake| wake.launched(shell)) {
                wake.shells.ended.insert(shell.to_owned(), ended);
                return;
            }
        }
    }

    /// The wake of `native`, or of a subagent of its, that launched `shell`,
    /// which is not known to be over (`wakeLaunchingShell`).
    fn wake_with(&mut self, native: &str, shell: &str) -> Option<&mut Wake> {
        if { self.known_shells.get(shell) }.is_some_and(Option::is_some) {
            return None;
        }
        let sessions = self.sessions_of(native);
        let sessions = { self.threads.iter_mut() }.filter(|(id, _)| sessions.contains(id));
        let mut wakes = sessions.flat_map(|(_, thread)| &mut thread.wakes);
        let wake = wakes.find(|wake| wake.launched(shell))?;
        // Its report is held behind its launch.
        let reported = wake.events.iter().any(|event| {
            let item = &event["data"]["item"];
            let metadata = &item["payload"]["metadata"];
            event["type"] == "session.inbox.enqueued"
                && item["type"] == "synthetic"
                && metadata["source"] == "shell"
                && metadata["shellID"] == shell
        });
        (!reported && !wake.shells.ended.contains_key(shell)).then_some(wake)
    }

    /// Marks a shell that no run shows yet. False when no wake launched it.
    pub(super) fn mark_in_wake(
        &mut self,
        native: &str,
        shell: &str,
        awaited: bool,
        needs_user: bool,
    ) -> bool {
        let Some(wake) = self.wake_with(native, shell) else {
            return false;
        };
        let mark = |marked: &mut HashSet<String>, on: bool| {
            if on {
                marked.insert(shell.to_owned());
            } else {
                marked.remove(shell);
            }
        };
        mark(&mut wake.shells.awaited, awaited);
        mark(&mut wake.shells.needs_user, needs_user);
        true
    }

    /// Whether a shell that no run shows yet is waited for, and whether only a
    /// person can end it.
    pub(super) fn marks_in_wake(&mut self, native: &str, shell: &str) -> (bool, bool) {
        self.wake_with(native, shell)
            .map(|it| &it.shells)
            .map_or((false, false), |it| {
                (it.awaited.contains(shell), it.needs_user.contains(shell))
            })
    }

    /// An execution of `native` began that nobody asked for (`onWake`). It
    /// reads `reports`.
    pub(super) fn wake(&mut self, native: &str, reports: Vec<Reported>) -> Option<Offer> {
        let thread = self.threads.get_mut(native)?;
        // History begins with whichever came first. A prompt leads only this
        // wake: one that is dropped must not move where a later one begins.
        let leading = { thread.external.iter() }.find(|(_, prompt)| prompt.leads);
        let leading = leading.map(|(inbox, _)| inbox.clone());
        for prompt in thread.external.values_mut() {
            prompt.leads = false;
        }
        self.wakes += 1;
        let id = self.wakes;
        thread.wakes.push(Wake {
            id,
            events: Vec::new(),
            running: true,
            first: leading.or_else(|| reports.first().map(|it| it.inbox.clone())),
            children: Vec::new(),
            shells: HeldShells::default(),
        });
        let texts: Vec<&str> = reports.iter().map(|it| it.text.as_str()).collect();
        let detail = (!texts.is_empty()).then(|| texts.join("\n\n"));
        let app_thread = thread.record.app_thread_id.clone()?;
        thread.asked.push_back(AskedRun {
            wake: id,
            detail: detail.clone(),
        });
        tracing::info!(session = %native, "OpenCode went on by itself; a run is asked for");
        let reports: Vec<_> = reports.into_iter().map(|it| it.report).collect();
        Some(Offer {
            native: native.to_owned(),
            wake: id,
            thread: app_thread,
            provider_thread: thread.record.id.clone(),
            detail,
            notification: notification(&reports).map(Box::new),
        })
    }

    /// The wake a run was asked for with these words. Runs of a thread begin
    /// in the order they were asked for, without those that were cancelled.
    fn asked_for(&mut self, native: &str, text: &str) -> Option<u64> {
        let asked = &mut self.threads.get_mut(native)?.asked;
        let same = |it: &AskedRun| it.detail.as_deref() == Some(text);
        let at = asked.iter().position(same).unwrap_or(0);
        asked.remove(at).map(|it| it.wake)
    }

    /// Nobody will hear of these wakes. The subagents they started, which
    /// nobody knows either, are to be stopped (`discardWakes`).
    pub(super) fn discard(&mut self, caller: &str, wakes: Vec<Wake>) {
        let mut born: Vec<String> = wakes.into_iter().flat_map(|it| it.children).collect();
        while let Some(child) = born.pop() {
            let Some(info) = self.announced.shift_remove(&child) else {
                continue;
            };
            self.owners.remove(&child);
            if let Some(parent) = info["parentID"].as_str()
                && let Some(parent) = self.threads.get_mut(parent)
            {
                parent.stopped.insert(child.clone());
            }
            let below = { self.announced.iter() }.filter(|(_, info)| info["parentID"] == child);
            born.extend(below.map(|(id, _)| id.clone()));
            self.strays.insert(child, caller.to_owned());
        }
    }

    /// Says anew of `native`, those below and those above it what runs.
    fn sync_all(&mut self, out: &mut Out, native: &str) {
        for session in self.sessions_of(native).into_iter().rev() {
            self.sync_one(out, &session);
        }
        self.sync_roster(out, native);
    }
}

impl Shared {
    /// Asks for a run that takes what the wake holds (`offerWake`). One that
    /// is cancelled before it starts leaves the wake to a later run or to Stop.
    pub(super) fn offer(self: &Arc<Self>, offer: Offer) {
        let Offer { native, wake, .. } = offer;
        let shared = Arc::downgrade(self);
        let asking = (shared.clone(), native.clone());
        self.instance.host.continuations.offer(ContinuationRequest {
            delivery: ContinuationDelivery::Buffered,
            thread_id: offer.thread,
            provider_thread_id: offer.provider_thread,
            driver: self.driver().clone(),
            detail: offer.detail,
            notification: offer.notification,
            current: Arc::new(move || {
                let (shared, native) = &asking;
                shared.upgrade().is_some_and(|shared| {
                    let state = shared.lock();
                    let thread = state.threads.get(native);
                    thread.is_some_and(|it| it.wakes.iter().any(|held| held.id == wake))
                })
            }),
            retire: Arc::new(move || {
                if let Some(shared) = shared.upgrade()
                    && let Some(thread) = shared.lock().threads.get_mut(&native)
                {
                    thread.asked.retain(|it| it.wake != wake);
                }
            }),
        });
    }

    /// The turn of a run that was asked for (`runWake`).
    pub(super) async fn run_wake(
        self: &Arc<Self>,
        native: &str,
        input: &StartTurn,
        directory: &str,
    ) -> Result<(), AdapterError> {
        let _one = self.order.lock().await;
        let window = self.listed_window(directory, input.model_selection.model.as_ref());
        self.begin(native, input, window, false)?;
        let held = self.update(|state, out| {
            let asked = state.asked_for(native, &input.message.text);
            let held = state.threads.get_mut(native).and_then(|thread| {
                let at = thread.wakes.iter().position(|it| Some(it.id) == asked)?;
                // Runs cannot change places: earlier ones never came.
                let missed: Vec<Wake> = thread.wakes.drain(..at).collect();
                let wake = thread.wakes.remove(0);
                // Undo and fork cut where its history begins.
                if let (Some(turn), Some(first)) = (thread.turn.as_mut(), &wake.first) {
                    let first = out.native_ref(first, "weak");
                    turn.record.insert("nativeTurnRef".to_owned(), first);
                }
                if wake.running {
                    thread.unsettled = false;
                }
                Some((missed, wake))
            });
            let Some((missed, wake)) = held else {
                state.finish(out, native, End::Completed);
                return None;
            };
            state.discard(native, missed);
            Some(wake)
        });
        let Some(wake) = held else {
            return Ok(());
        };
        let (shared, top) = (Arc::clone(self), native.to_owned());
        tokio::spawn(async move { shared.stop_strays(&top).await });
        self.replay(wake).await;
        self.update(|state, out| state.sync_all(out, native));
        Ok(())
    }

    /// A person's turn joins what runs already, which then needs no run of its
    /// own (`takeRunningWake`). The caller holds the order of the events.
    pub(super) async fn take_running_wake(self: &Arc<Self>, native: &str) {
        let wake = {
            let mut state = self.lock();
            let thread = state.threads.get_mut(native);
            thread.and_then(|it| it.wakes.pop_if(|wake| wake.running))
        };
        if let Some(wake) = wake {
            self.replay(wake).await;
            self.update(|state, out| state.sync_all(out, native));
        }
    }

    async fn replay(self: &Arc<Self>, wake: Wake) {
        self.lock().replaying = wake.shells;
        for event in &wake.events {
            self.route(event, true).await;
        }
        self.lock().replaying = HeldShells::default();
    }

    /// One after the other; one that does not answer must not hold up the
    /// events (`stopStrays`).
    pub(super) async fn stop_strays(&self, native: &str) {
        let strays: Vec<String> = {
            let state = self.lock();
            let mine = { state.strays.iter() }.filter(|(_, it)| state.root_of(it) == native);
            mine.map(|(child, _)| child.clone()).collect()
        };
        for child in strays {
            if self.interrupt_session(&child).await {
                self.lock().strays.shift_remove(&child);
            }
        }
    }

    /// Whether what `session` ran was told to stop, or is gone.
    pub(super) async fn interrupt_session(&self, session: &str) -> bool {
        let path = format!("/api/session/{}/interrupt", encoded(session));
        let stop = self.call(Method::POST, &path, None);
        match timeout(&*self.instance.host.env.clock, CONFIRM, stop).await {
            Some(Ok(_)) => true,
            Some(Err(error)) if gone(&error) => true,
            _ => {
                tracing::warn!("could not stop an OpenCode subagent");
                false
            }
        }
    }
}
