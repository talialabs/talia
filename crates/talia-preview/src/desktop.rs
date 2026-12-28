//! The app on this computer draws tabs, and says so here: upstream's
//! `preview/DesktopBrowserChannel.ts`. It tells which tabs it has, and passes
//! on what the server's browser code and a tab's page say to each other.
//!
//! Upstream's desktop app starts its server and gives it two file descriptors,
//! so there is one app from the start to the end. Here the app comes and goes
//! while the server runs; who may be it is `app_socket.rs`'s to decide.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use talia_contracts::TrimmedNonEmptyString as Name;
use talia_prims::js::slice;
use talia_prims::{Clock, timeout};
use tokio::sync::{mpsc, oneshot};

use crate::cdp::Connection;

/// The thread and the tab.
pub type Key = (String, String);

/// How long an address of a failed load may be, as JavaScript counts it.
const URL_MOST: i64 = 2048;

/// `DesktopBrowserEvent`.
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Said {
    Attached {
        thread_id: Name,
        tab_id: Name,
    },
    /// Its page went away: closed, crashed or swapped.
    Detached {
        thread_id: Name,
        tab_id: Name,
    },
    Cdp {
        thread_id: Name,
        tab_id: Name,
        message: String,
    },
    LoadFailed {
        thread_id: Name,
        tab_id: Name,
        url: String,
        code: i64,
        description: String,
    },
    Shown {
        thread_id: Name,
        tab_id: Name,
        shown: bool,
    },
}

/// A load that failed before the server was connected to the tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadFailure {
    pub url: String,
    pub code: i64,
    pub description: String,
}

/// A tab the app now has, or no longer has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub key: Key,
    pub attached: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Move,
    Click,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Awaited {
    Attached,
    Shown,
}

struct App {
    number: u64,
    outbox: mpsc::UnboundedSender<String>,
}

#[derive(Default)]
struct State {
    app: Option<App>,
    /// Whether one was here since the server started.
    seen: bool,
    /// When the last one left, while there is none.
    left: Option<Duration>,
    /// Who waits for one to come back.
    returns: Vec<oneshot::Sender<()>>,
    numbers: u64,
    attached: HashSet<Key>,
    /// A tab without a report counts as shown, so that none is taken for
    /// unwatched before the app says so.
    shown: HashMap<Key, bool>,
    failures: HashMap<Key, LoadFailure>,
    inbound: HashMap<Key, (u64, mpsc::UnboundedSender<String>)>,
    waiting: Vec<(Key, Awaited, oneshot::Sender<()>)>,
    followers: Vec<mpsc::UnboundedSender<Change>>,
}

impl State {
    fn number(&mut self) -> u64 {
        self.numbers += 1;
        self.numbers
    }

    fn shown(&self, key: &Key) -> bool {
        self.app.is_some() && self.shown.get(key).copied().unwrap_or(true)
    }

    fn changed(&mut self, key: Key, attached: bool) {
        if attached {
            self.tell(&key, Awaited::Attached);
        }
        let change = Change { key, attached };
        self.followers
            .retain(|follower| follower.send(change.clone()).is_ok());
    }

    fn tell(&mut self, key: &Key, awaited: Awaited) {
        let told = self
            .waiting
            .extract_if(.., |(of, what, _)| of == key && *what == awaited);
        for (_, _, told) in told {
            // Who waited may have given up.
            let _ = told.send(());
        }
    }

    fn wait(&mut self, key: &Key, awaited: Awaited) -> oneshot::Receiver<()> {
        self.waiting.retain(|(_, _, told)| !told.is_closed());
        let (told, answer) = oneshot::channel();
        self.waiting.push((key.clone(), awaited, told));
        answer
    }

    /// The app has nothing to do with the tab any more.
    fn forget(&mut self, key: &Key) {
        self.shown.remove(key);
        self.failures.remove(key);
        // Ends what is connected to the page.
        self.inbound.remove(key);
    }
}

/// The tabs the app on this computer draws.
pub struct Desktop {
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

impl Desktop {
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            clock,
            state: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the app in, unless there is one. What comes out of the receiver
    /// is for it, a JSON text each.
    pub fn connect(self: &Arc<Self>) -> Option<(Line, mpsc::UnboundedReceiver<String>)> {
        let mut state = self.lock();
        if state.app.is_some() {
            return None;
        }
        let number = state.number();
        let (outbox, messages) = mpsc::unbounded_channel();
        state.app = Some(App { number, outbox });
        state.seen = true;
        state.left = None;
        for told in std::mem::take(&mut state.returns) {
            // Who waited may have given up.
            let _ = told.send(());
        }
        let line = Line {
            desktop: Arc::clone(self),
            number,
        };
        Some((line, messages))
    }

    /// Whether the app is here.
    #[must_use]
    pub fn available(&self) -> bool {
        self.lock().app.is_some()
    }

    /// Whether the app is here, or comes back within `limit` of its leaving:
    /// one that signs in anew is gone for a moment.
    pub async fn await_app(&self, limit: Duration) -> bool {
        let (told, rest) = {
            let mut state = self.lock();
            if state.app.is_some() {
                return true;
            }
            let Some(left) = state.left else {
                return false;
            };
            let gone = self.clock.monotonic().saturating_sub(left);
            let rest = limit.saturating_sub(gone);
            if rest.is_zero() {
                return false;
            }
            state.returns.retain(|told| !told.is_closed());
            let (told, answer) = oneshot::channel();
            state.returns.push(told);
            (answer, rest)
        };
        matches!(timeout(&*self.clock, rest, told).await, Some(Ok(())))
    }

    /// Whether a tab the app does not draw is one it could have drawn: it is
    /// here, or was since the server started.
    #[must_use]
    pub fn expected(&self) -> bool {
        self.lock().seen
    }

    /// Every tab that comes and goes from now on.
    pub fn changes(&self) -> mpsc::UnboundedReceiver<Change> {
        let (follower, changes) = mpsc::unbounded_channel();
        self.lock().followers.push(follower);
        changes
    }

    #[must_use]
    pub fn is_attached(&self, key: &Key) -> bool {
        self.lock().attached.contains(key)
    }

    /// Waits until the app has the tab, no longer than `limit`.
    pub async fn await_attached(&self, key: &Key, limit: Duration) -> bool {
        let told = {
            let mut state = self.lock();
            if state.attached.contains(key) {
                return true;
            }
            if state.app.is_none() {
                return false;
            }
            state.wait(key, Awaited::Attached)
        };
        matches!(timeout(&*self.clock, limit, told).await, Some(Ok(())))
    }

    /// Whether the app has the tab on screen.
    #[must_use]
    pub fn is_shown(&self, key: &Key) -> bool {
        self.lock().shown(key)
    }

    /// Waits until the tab is on screen, no longer than `limit`.
    pub async fn await_shown(&self, key: &Key, limit: Duration) -> bool {
        let told = {
            let mut state = self.lock();
            if state.shown(key) {
                return true;
            }
            if state.app.is_none() {
                return false;
            }
            state.wait(key, Awaited::Shown)
        };
        matches!(timeout(&*self.clock, limit, told).await, Some(Ok(())))
    }

    #[must_use]
    pub fn load_failure(&self, key: &Key) -> Option<LoadFailure> {
        self.lock().failures.get(key).cloned()
    }

    /// What drives the page of a tab the app has. The app hears of the end.
    pub fn page(self: &Arc<Self>, key: &Key) -> Option<(Connection, Drawn)> {
        let mut state = self.lock();
        if !state.attached.contains(key) {
            return None;
        }
        let number = state.number();
        let (inbound, incoming) = mpsc::unbounded_channel();
        state.inbound.insert(key.clone(), (number, inbound));
        drop(state);
        let (desktop, of) = (Arc::clone(self), key.clone());
        let connection = Connection::over(incoming, move |message| {
            desktop.command("cdp", &of, json!({ "message": message }));
        });
        let drawn = Drawn {
            desktop: Arc::clone(self),
            key: key.clone(),
            number,
            released: AtomicBool::new(false),
        };
        Some((connection, drawn))
    }

    /// The agent's pointer.
    pub fn pointer(&self, key: &Key, phase: Phase, x: f64, y: f64) {
        let phase = match phase {
            Phase::Move => "move",
            Phase::Click => "click",
        };
        self.command("pointer", key, json!({ "phase": phase, "x": x, "y": y }));
    }

    /// The size a viewer elsewhere asks for, which the page takes only while
    /// the app does not show it.
    pub fn viewer_size(&self, key: &Key, size: Option<(u32, u32)>) {
        let size = size.map(|(width, height)| json!({ "width": width, "height": height }));
        self.command("viewerSize", key, json!({ "size": size }));
    }

    /// Whether an agent works on the thread.
    pub fn turn(&self, thread_id: &str, active: bool) {
        self.send(&json!({ "type": "turn", "threadId": thread_id, "active": active }));
    }

    /// `DesktopBrowserCommand` of a tab.
    fn command(&self, kind: &str, (thread_id, tab_id): &Key, more: Value) {
        let mut message = json!({ "type": kind, "threadId": thread_id, "tabId": tab_id });
        if let (Some(message), Value::Object(more)) = (message.as_object_mut(), more) {
            message.extend(more);
        }
        self.send(&message);
    }

    fn send(&self, message: &Value) {
        let text = talia_json::stringify(message);
        if let Some(app) = &self.lock().app {
            // An app that has just gone needs nothing.
            let _ = app.outbox.send(text);
        }
    }

    fn receive(&self, said: Said) {
        let mut state = self.lock();
        let key = |thread_id: Name, tab_id: Name| (thread_id.to_string(), tab_id.to_string());
        match said {
            Said::Attached { thread_id, tab_id } => {
                let key = key(thread_id, tab_id);
                state.attached.insert(key.clone());
                state.changed(key, true);
            }
            Said::Detached { thread_id, tab_id } => {
                let key = key(thread_id, tab_id);
                state.attached.remove(&key);
                state.forget(&key);
                state.changed(key, false);
            }
            Said::Cdp {
                thread_id,
                tab_id,
                message,
            } => {
                if let Some((_, inbound)) = state.inbound.get(&key(thread_id, tab_id)) {
                    let _ = inbound.send(message);
                }
            }
            Said::LoadFailed {
                thread_id,
                tab_id,
                url,
                code,
                description,
            } => {
                let failure = LoadFailure {
                    url: slice(&url, 0, Some(URL_MOST)).into_owned(),
                    code,
                    description,
                };
                state.failures.insert(key(thread_id, tab_id), failure);
            }
            Said::Shown {
                thread_id,
                tab_id,
                shown,
            } => {
                let key = key(thread_id, tab_id);
                if shown {
                    state.tell(&key, Awaited::Shown);
                }
                state.shown.insert(key, shown);
            }
        }
    }

    fn leave(&self, number: u64) {
        let mut state = self.lock();
        if state.app.as_ref().map(|app| app.number) != Some(number) {
            return;
        }
        state.app = None;
        state.left = Some(self.clock.monotonic());
        // Who waits hears that nobody comes.
        state.waiting.clear();
        let attached: Vec<Key> = state.attached.drain().collect();
        state.shown.clear();
        state.failures.clear();
        state.inbound.clear();
        for key in attached {
            state.changed(key, false);
        }
    }
}

/// The app's connection. Dropping it is the app's leaving, and takes its tabs
/// along.
pub struct Line {
    desktop: Arc<Desktop>,
    number: u64,
}

impl Line {
    /// Something the app says. What is no `DesktopBrowserEvent` is passed over;
    /// false for what is no JSON, after which nothing more is to be heard, as
    /// upstream's channel stops at it.
    #[must_use]
    pub fn hear(&self, text: &str) -> bool {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return false;
        };
        if let Ok(said) = serde_json::from_value(value) {
            self.desktop.receive(said);
        }
        true
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.desktop.leave(self.number);
    }
}

/// The page of a tab the app draws, while something drives it.
pub struct Drawn {
    desktop: Arc<Desktop>,
    key: Key,
    number: u64,
    released: AtomicBool,
}

impl Drawn {
    #[must_use]
    pub fn is_shown(&self) -> bool {
        self.desktop.is_shown(&self.key)
    }

    pub async fn await_shown(&self, limit: Duration) -> bool {
        self.desktop.await_shown(&self.key, limit).await
    }

    /// The size a viewer elsewhere asks for. Not said once the page is gone:
    /// the app may have another one for the tab.
    pub fn viewer_size(&self, size: Option<(u32, u32)>) {
        if self.is_held() {
            self.desktop.viewer_size(&self.key, size);
        }
    }

    /// Where the agent points. Not said once the page is gone.
    pub fn pointer(&self, phase: Phase, x: f64, y: f64) {
        if self.is_held() {
            self.desktop.pointer(&self.key, phase, x, y);
        }
    }

    #[must_use]
    pub fn load_failure(&self) -> Option<LoadFailure> {
        self.desktop.load_failure(&self.key)
    }

    /// Whether the app still has the page, and nobody else drives it.
    #[must_use]
    pub fn is_held(&self) -> bool {
        let state = self.desktop.lock();
        let held = state.inbound.get(&self.key);
        held.is_some_and(|(number, _)| *number == self.number)
    }

    /// Lets the page go, which stays with the app.
    pub fn release(&self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        {
            let mut state = self.desktop.lock();
            match state.inbound.get(&self.key).map(|(number, _)| *number) {
                Some(number) if number == self.number => {
                    state.inbound.remove(&self.key);
                }
                // The page is somebody else's by now.
                Some(_) => return,
                None => {}
            }
        }
        self.desktop.command("release", &self.key, json!({}));
    }
}

impl Drop for Drawn {
    fn drop(&mut self) {
        self.release();
    }
}
