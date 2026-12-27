//! This app as the one that draws the tabs of the server on this computer: upstream's desktop app
//! and its `DesktopBrowserChannel`. Agents then work in the tab the person sees.
//!
//! The app finds the server's socket itself, in the state directory it knows, and only a server
//! whose identity stands there is given the sign-in: that of another server stays with it. What
//! comes through it is for a tab that the app said it has, and a page's own words go no further
//! than [`Driver`].

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

use super::driver::Driver;
use super::stream::Seen;
use crate::keys::{Keys, Socket, Unopened};

#[cfg(test)]
mod tests;

const PATH: &str = "/api/preview/app";
const SOCKET: &str = "preview-app.sock";
const IDENTITY: &str = "environment-id";
/// Until it is tried again where another app has the tabs, or the connection broke: soon at first,
/// since the server may only not have seen yet that this app's connection before is over, and each
/// time twice as long up to the second one. An agent's page opens in the server's browser meanwhile.
const SOON: Duration = Duration::from_millis(200);
const AGAIN: Duration = Duration::from_secs(10);
/// So long after an agent's last word its page counts as looked at.
const LINGERS: Duration = Duration::from_secs(60);
/// What was said and the app has not taken yet.
const MOST_SAID: usize = 200;

/// The thread and the tab.
pub type Key = (String, String);

/// What the server says of a tab, beside what it does in its page.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// The size that somebody elsewhere looks at the tab in; none when nobody does.
    Size(Key, Option<(u32, u32)>),
    /// Where the agent's pointer is, and whether it presses.
    Pointer {
        key: Key,
        x: f64,
        y: f64,
        presses: bool,
    },
}

struct Page {
    driver: Driver,
    /// Its name, which another run of the server gives anew.
    of: Arc<Mutex<Key>>,
    messages: mpsc::UnboundedSender<String>,
    shown: Option<bool>,
    used: Option<Instant>,
}

impl Page {
    /// Who answers for it from now on. The one before ends.
    fn renews(&mut self) -> (Driver, mpsc::UnboundedReceiver<String>) {
        let (messages, inbox) = mpsc::unbounded_channel();
        self.messages = messages;
        (self.driver.clone(), inbox)
    }
}

#[derive(Default)]
struct State {
    pages: HashMap<Key, Page>,
    /// What answers for a page, until the connection's task takes it.
    new: Vec<(Driver, mpsc::UnboundedReceiver<String>)>,
    /// To the server, while there is a connection.
    out: Option<mpsc::UnboundedSender<String>>,
    /// Why there is none.
    why: Option<String>,
    said: Vec<Said>,
    /// The threads in which an agent works.
    working: HashSet<String>,
}

struct Shared {
    folder: PathBuf,
    wake: Box<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
    came: tokio::sync::Notify,
    /// Held by the run that serves. When the app signs in anew, the next one begins before the one
    /// before has ended.
    turn: tokio::sync::Mutex<()>,
}

/// While a run serves. The connection is over with it, before the next one may begin.
struct Turn<'a> {
    host: &'a Host,
    _turn: tokio::sync::MutexGuard<'a, ()>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.host.lock().out = None;
    }
}

/// In words, for who wonders why the server's own browser has the tabs.
fn in_words(why: Unopened) -> String {
    match why {
        // Without the code of a device that waits: this is written down.
        Unopened::Failed(why) | Unopened::Blocked(why, _) | Unopened::Unapproved(why) => why.words,
        Unopened::OtherServer => "the server in this computer's data folder is another one".into(),
        Unopened::SignIn(_) => "this app has no sign-in of its own to the server".into(),
        _ => "the server cannot be asked".into(),
    }
}

/// Its clones are the same one.
#[derive(Clone)]
pub struct Host(Arc<Shared>);

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host").finish_non_exhaustive()
    }
}

fn about(kind: &str, (thread, tab): &Key, more: &Value) -> String {
    let mut said = json!({ "type": kind, "threadId": thread, "tabId": tab });
    if let (Some(said), Some(more)) = (said.as_object_mut(), more.as_object()) {
        said.extend(more.clone());
    }
    said.to_string()
}

/// Whether an agent does something with this, for which the page has to be drawn: not what is only
/// asked to say how the page is.
fn is_work(message: &str) -> bool {
    let Ok(message) = serde_json::from_str::<Value>(message) else {
        return false;
    };
    let method = message["method"].as_str().unwrap_or_default();
    method.starts_with("Input.")
        || [
            "Page.captureScreenshot",
            "Page.navigate",
            "Page.reload",
            "Runtime.callFunctionOn",
        ]
        .contains(&method)
        // An agent's own script.
        || (method == "Runtime.evaluate" && message["params"].get("awaitPromise").is_some())
}

/// The server's identity as its directory has it.
fn identity(folder: &Path) -> Option<String> {
    let id = std::fs::read_to_string(folder.join(IDENTITY)).ok()?;
    Some(id.trim().to_owned()).filter(|id| !id.is_empty())
}

/// Whether the server `environment` is the one whose state is in this folder, and takes an app that
/// draws its tabs.
#[must_use]
pub fn is_here(folder: &Path, environment: &str) -> bool {
    identity(folder).as_deref() == Some(environment) && folder.join(SOCKET).exists()
}

impl Host {
    /// `folder` is the state directory of the server on this computer. `wake` has [`Host::said`] and
    /// the drivers' orders asked for.
    pub fn new(folder: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(Shared {
            folder,
            wake: Box::new(wake),
            state: Mutex::default(),
            came: tokio::sync::Notify::new(),
            turn: tokio::sync::Mutex::default(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, message: String) {
        if let Some(out) = &self.lock().out {
            // One that is over takes nothing.
            let _ = out.send(message);
        }
    }

    /// Whether the server knows this app as the one that draws its tabs.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.lock().out.is_some()
    }

    /// Why the server does not know this app so, once that was tried.
    #[must_use]
    pub fn why_not(&self) -> Option<String> {
        self.lock().why.clone()
    }

    /// The app has a page for this tab, which the server may drive from now on.
    pub fn attach(&self, key: &Key, wake: impl Fn() + Send + Sync + 'static) -> Driver {
        let of = Arc::new(Mutex::new(key.clone()));
        let (host, named) = (Arc::downgrade(&self.0), Arc::clone(&of));
        let to_server = move |message: String| {
            if let Some(host) = host.upgrade() {
                let key = named.lock().unwrap_or_else(PoisonError::into_inner).clone();
                Self(host).send(about("cdp", &key, &json!({ "message": message })));
            }
        };
        let driver = Driver::new(to_server, wake);
        let (messages, inbox) = mpsc::unbounded_channel();
        let page = Page {
            driver: driver.clone(),
            of,
            messages,
            shown: None,
            used: None,
        };
        {
            let mut state = self.lock();
            state.new.push((driver.clone(), inbox));
            state.pages.insert(key.clone(), page);
        }
        self.0.came.notify_one();
        self.send(about("attached", key, &Value::Null));
        driver
    }

    /// The page of this tab is gone, or ended by a fault.
    pub fn detach(&self, key: &Key) {
        if self.lock().pages.remove(key).is_some() {
            self.send(about("detached", key, &Value::Null));
        }
    }

    /// The page goes on as another tab.
    pub fn moves(&self, old: &Key, new: &Key) {
        let shown = {
            let mut state = self.lock();
            let Some(page) = state.pages.remove(old) else {
                return;
            };
            new.clone_into(&mut page.of.lock().unwrap_or_else(PoisonError::into_inner));
            let shown = page.shown;
            state.pages.insert(new.clone(), page);
            shown
        };
        self.send(about("detached", old, &Value::Null));
        self.send(about("attached", new, &Value::Null));
        if let Some(shown) = shown {
            self.send(about("shown", new, &json!({ "shown": shown })));
        }
    }

    /// Whether the person has the tab in front of them.
    pub fn shown(&self, key: &Key, is: bool) {
        let changed = {
            let mut state = self.lock();
            let page = state.pages.get_mut(key);
            page.is_some_and(|page| page.shown.replace(is) != Some(is))
        };
        if changed {
            self.send(about("shown", key, &json!({ "shown": is })));
        }
    }

    /// For a load that failed before the server drove the page.
    pub fn failed(&self, key: &Key, url: &str, code: i64, description: &str) {
        let why = json!({ "url": url, "code": code, "description": description });
        self.send(about("loadFailed", key, &why));
    }

    #[must_use]
    pub fn said(&self) -> Vec<Said> {
        std::mem::take(&mut self.lock().said)
    }

    /// Whether an agent works in the tab now, so that its page has to be drawn wherever the person
    /// looks.
    #[must_use]
    pub fn is_used(&self, key: &Key) -> bool {
        let state = self.lock();
        let Some(used) = state.pages.get(key).and_then(|page| page.used) else {
            return false;
        };
        state.working.contains(&key.0) || used.elapsed() < LINGERS
    }

    /// Whether this page is still the one of the tab.
    #[must_use]
    pub fn has(&self, key: &Key, driver: &Driver) -> bool {
        let state = self.lock();
        let page = state.pages.get(key);
        page.is_some_and(|page| page.driver.is(driver))
    }

    /// What the server says of a tab. Public for the app's tests.
    #[doc(hidden)]
    pub fn hears(&self, words: &str) {
        let Ok(said) = serde_json::from_str::<Value>(words) else {
            return;
        };
        let text = |name: &str| said[name].as_str().unwrap_or_default().to_owned();
        let key = (text("threadId"), text("tabId"));
        let mut state = self.lock();
        if said["type"] == "turn" {
            if said["active"] == true {
                state.working.insert(key.0);
            } else {
                state.working.remove(&key.0);
            }
            drop(state);
            (self.0.wake)();
            return;
        }
        // Nothing for a tab that the app does not have.
        let Some(page) = state.pages.get_mut(&key) else {
            return;
        };
        let news = match said["type"].as_str() {
            // The server lets go of the page, and counts from one when it takes it up again.
            Some("release") => {
                let new = page.renews();
                state.new.push(new);
                drop(state);
                self.0.came.notify_one();
                return;
            }
            Some("cdp") => {
                let message = text("message");
                if is_work(&message) {
                    page.used = Some(Instant::now());
                }
                let _ = page.messages.send(message);
                None
            }
            Some("viewerSize") => {
                let side = |name: &str| {
                    let side = said["size"][name].as_u64()?;
                    u32::try_from(side).ok().filter(|side| *side > 0)
                };
                Some(Said::Size(key, side("width").zip(side("height"))))
            }
            Some("pointer") => said["x"].as_f64().zip(said["y"].as_f64()).map(|(x, y)| {
                let presses = said["phase"] == "click";
                Said::Pointer { key, x, y, presses }
            }),
            _ => return,
        };
        if let Some(news) = news {
            if state.said.len() >= MOST_SAID {
                state.said.remove(0);
            }
            state.said.push(news);
        }
        drop(state);
        (self.0.wake)();
    }

    /// Serves until the sender of `inbox` is dropped or the session is over. It says [`Seen::Open`]
    /// when the server has taken this app in, and [`Seen::Lost`] when it does not know it any more or
    /// does not take it in: [`Host::why_not`].
    pub(crate) async fn run(
        self,
        keys: Keys,
        mut inbox: mpsc::UnboundedReceiver<String>,
        tell: Arc<dyn Fn(Seen) + Send + Sync>,
    ) {
        let session = keys.clone();
        let over = async {
            tokio::select! {
                () = async { while inbox.recv().await.is_some() {} } => {}
                () = session.over() => {}
            }
        };
        let serves = async {
            let _turn = Turn {
                host: &self,
                _turn: self.0.turn.lock().await,
            };
            tokio::select! {
                () = self.drivers() => {}
                () = self.connections(&keys, &tell) => {}
            }
        };
        tokio::select! {
            biased;
            () = over => {}
            () = serves => {}
        }
    }

    /// The pages have nobody yet who answers for them. What the connection before still waited for is
    /// given up with it: the server counts from one again, and would take it for the answer to another.
    fn begins_anew(&self) {
        {
            let mut state = self.lock();
            let mut new = Vec::new();
            for page in state.pages.values_mut() {
                new.push(page.renews());
            }
            state.new = new;
            state.said.clear();
            state.working.clear();
        }
        self.0.came.notify_one();
    }

    /// Answers for the pages, also while there is no connection: the engine speaks on. Public for the
    /// app's tests.
    #[doc(hidden)]
    pub async fn drivers(&self) {
        let mut all = JoinSet::new();
        loop {
            let new = std::mem::take(&mut self.lock().new);
            for (driver, inbox) in new {
                all.spawn(driver.run(inbox));
            }
            tokio::select! {
                () = self.0.came.notified() => {}
                Some(_) = all.join_next() => {}
            }
        }
    }

    async fn connections(&self, keys: &Keys, tell: &Arc<dyn Fn(Seen) + Send + Sync>) {
        let mut pause = SOON;
        while let Ok(number) = keys.connected().await {
            // The one that comes in its place has another sign-in, and this one's is over: it would
            // take the server's one place from it for a moment.
            if keys.client_is_gone() {
                return;
            }
            let opening = async {
                match identity(&self.0.folder) {
                    Some(id) if id == keys.environment_id() => {
                        keys.socket_in(&self.0.folder.join(SOCKET), PATH).await
                    }
                    _ => Err(Unopened::OtherServer),
                }
            };
            let opened = tokio::select! {
                opened = opening => opened,
                () = keys.lost_after(number) => {
                    pause = SOON;
                    continue;
                }
            };
            match opened {
                Ok(socket) => {
                    let since = Instant::now();
                    let carried = self.carry(socket, tell);
                    tokio::select! {
                        () = carried => {}
                        () = keys.lost_after(number) => {}
                    }
                    if since.elapsed() >= AGAIN {
                        pause = SOON;
                    }
                    {
                        let mut state = self.lock();
                        state.out = None;
                        state.why = Some("the connection to the server ended".into());
                    }
                    // The pages are the person's again, with their pickers and downloads.
                    self.begins_anew();
                    tell(Seen::Lost);
                }
                Err(why) => {
                    let why = Some(in_words(why));
                    let is_new = {
                        let mut state = self.lock();
                        let is_new = state.why != why;
                        state.why = why;
                        is_new
                    };
                    if is_new {
                        tell(Seen::Lost);
                    }
                }
            }
            // An older server has no such socket, and another app may have the tabs.
            tokio::select! {
                () = tokio::time::sleep(pause) => pause = (pause * 2).min(AGAIN),
                () = keys.lost_after(number) => pause = SOON,
            }
        }
    }

    async fn carry(&self, socket: Socket, tell: &Arc<dyn Fn(Seen) + Send + Sync>) {
        let (mut to_server, mut from_server) = socket.split();
        let (out, mut messages) = mpsc::unbounded_channel();
        self.begins_anew();
        {
            let mut state = self.lock();
            for (key, page) in &state.pages {
                let _ = out.send(about("attached", key, &Value::Null));
                if let Some(shown) = page.shown {
                    let _ = out.send(about("shown", key, &json!({ "shown": shown })));
                }
            }
            state.out = Some(out);
            state.why = None;
        }
        tell(Seen::Open);
        let up = async {
            while let Some(message) = messages.recv().await {
                if to_server.send(Message::text(message)).await.is_err() {
                    break;
                }
            }
        };
        let down = async {
            while let Some(Ok(message)) = from_server.next().await {
                match message {
                    Message::Text(words) => self.hears(&words),
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        };
        tokio::select! {
            () = up => {}
            () = down => {}
        }
    }
}
