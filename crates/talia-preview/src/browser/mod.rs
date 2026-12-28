//! The browser the server runs for its tabs (`preview/ServerBrowser.ts`). It
//! follows the sessions: a server tab that opens gets a page, one that closes
//! loses it. A browser runs only while a tab needs it.

mod act;
mod automation;
mod chooser;
mod clipboard;
pub mod control;
mod downloads;
mod engine;
mod frames;
mod keys;
mod masking;
mod motion;
pub mod pdf;
pub mod profiles;
mod recording;
pub mod reported;
mod sign_in;
mod snapshot;
pub mod tab;
mod text;
pub mod viewer;
mod wheel;
mod windows;

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use talia_agent_scope::AgentScopes;
use talia_prims::{Clock, DateTimeUtc, UuidSource, timeout};
use tokio::sync::{OnceCell, mpsc};

pub(crate) use self::chooser::Sent;
use self::downloads::Downloads;
pub use self::sign_in::SignIn;
use self::tab::{CLOSE_GRACE, CRASHED, Context, Place, Tab};
use self::viewer::Output;
use self::windows::Windows;
use crate::cdp::{self, BROWSER, CdpError};
use crate::chrome::install::{Archives, Installer, Release, WAIT};
use crate::chrome::launch::{Launch, LaunchError, Running, launch, sandbox_wanted};
use crate::chrome::{self, BrowserError};
use crate::desktop::{Change, Desktop};
use crate::model::{
    Adjustment, Clear, Event, EventBody, NavStatus, PreviewError, Runtime, Snapshot,
};
use crate::sessions::{Open, Sessions, Status};

/// Where the browser is found and where it keeps what it keeps.
#[derive(Clone, Debug)]
pub struct Config {
    pub base_dir: PathBuf,
    pub state_dir: PathBuf,
    /// The environment the browser starts with.
    pub environment: Vec<(OsString, OsString)>,
    pub scopes: AgentScopes,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum TabError {
    #[error("Unknown preview session: thread={thread_id}, tab={tab_id}")]
    NotFound { thread_id: String, tab_id: String },
    #[error(transparent)]
    Browser(#[from] BrowserError),
}

fn failed(error: impl std::fmt::Display) -> TabError {
    TabError::Browser(BrowserError::Failed(error.to_string()))
}

type Key = (String, String);

/// Upstream's words.
const DETACHED: &str = "The desktop tab detached before the server connected.";

/// The session of a tab that this server draws or has drawn.
fn server_session(sessions: &Sessions, key: &Key) -> Option<Snapshot> {
    let session = sessions.get(&key.0, &key.1);
    session.filter(|session| session.runtime == Some(Runtime::Server))
}

struct Held {
    browser: Arc<Running>,
    tabs: usize,
}

/// Draws a tab as its session says now, and does what was asked beside.
async fn apply(sessions: &Sessions, tab: &Arc<Tab>, request: Option<Adjustment>) {
    let applied = tab
        .control
        .system(async {
            // Read now: a later change may have been applied already.
            let Some(snapshot) = sessions.get(&tab.thread_id, &tab.tab_id) else {
                return Ok(());
            };
            tab.set_viewport(snapshot.viewport).await?;
            tab.apply_rendering(snapshot.color_scheme, snapshot.zoom_factor)
                .await?;
            let Some(request) = request else {
                return Ok(());
            };
            match request.clear {
                Some(Clear::Cookies) => {
                    tab.call("Network.clearBrowserCookies", json!({})).await?;
                }
                Some(Clear::Cache) => {
                    tab.call("Network.clearBrowserCache", json!({})).await?;
                }
                None => {}
            }
            if request.hard_reload {
                tab.reload(true).await?;
            }
            Ok::<(), CdpError>(())
        })
        .await;
    if let Ok(Err(error)) = applied {
        tracing::warn!(%error, "server preview could not apply a tab setting");
    }
}

/// Which browser a tab lives in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Home {
    Profile(String),
    /// Contexts of their own, which leave nothing behind.
    Scratch,
    /// The app on this computer, which draws the tab.
    App,
}

#[derive(Default)]
struct Slot {
    tab: OnceCell<(Arc<Tab>, Home)>,
    /// Why it got no page. Whoever waited for it is told so too: a second try in
    /// a slot that is in no map any more would leave its page behind.
    failed: OnceLock<TabError>,
    /// Set by whoever closes the page, so that it is closed once.
    ending: AtomicBool,
}

/// A page that a page opened, waiting for the tab of its session.
struct Adopted {
    browser: Arc<Running>,
    context: Option<Arc<Context>>,
    home: Home,
    target: String,
    missed: bool,
}

/// How long the app has to take a tab (`DESKTOP_ATTACH_TIMEOUT`), and how
/// often it is told of it meanwhile.
const ATTACH_LIMIT: Duration = Duration::from_secs(10);
const ANNOUNCE_EVERY: Duration = Duration::from_secs(1);
/// How long an app that left may take to come back before its tabs are drawn
/// here: with a new sign-in it leaves and comes at once.
const RETURN_LIMIT: Duration = Duration::from_secs(3);
/// How long the app has to show the page of a tab it took.
const PAGE_LIMIT: Duration = Duration::from_secs(15);

/// How long a browser just started has to answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// Upstream's `BADGE_STUB` (`preview/ServerBrowserContexts.ts`).
const BADGE_STUB: &str = r#"if (typeof WorkerNavigator === "function") for (const name of ["setAppBadge", "clearAppBadge"]) WorkerNavigator.prototype[name] = () => Promise.resolve();"#;

/// How many tabs one agent session, and the whole server, may have open
/// before an agent's next one, or a pop-up, is refused.
const AGENT_TAB_LIMIT: usize = 8;
const SERVER_TAB_LIMIT: usize = 32;
/// An agent's tab that nobody watches is closed this long after its last use.
const AGENT_TAB_IDLE_MS: i64 = 30 * 60_000;
const IDLE_SWEEP: Duration = Duration::from_secs(60);
/// How long a tab a person holds out of sight lives with nobody watching it.
const PRIVATE_TAB_IDLE_MS: i64 = 5 * 60_000;
/// How far up a chain of windows that are no tabs a download looks.
const OPENERS_FOLLOWED: usize = 8;

/// What a browser says of its pages; `None` when it has ended.
type Heard = (Weak<Running>, Option<cdp::Event>);

pub struct ServerBrowser {
    config: Config,
    profiles: reported::Reported,
    installer: Installer,
    sessions: Arc<Sessions>,
    desktop: Arc<Desktop>,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
    browsers: tokio::sync::Mutex<HashMap<Home, Held>>,
    tabs: Arc<Mutex<HashMap<Key, Arc<Slot>>>>,
    events: Mutex<Option<mpsc::UnboundedReceiver<Event>>>,
    pages: mpsc::UnboundedSender<Heard>,
    heard: Mutex<Option<mpsc::UnboundedReceiver<Heard>>>,
    adopted: Mutex<HashMap<Key, Adopted>>,
    /// Held from counting the tabs to opening one more.
    opening: Mutex<()>,
    /// No browser starts once the server stops.
    stopped: AtomicBool,
    me: Weak<Self>,
    tabs_made: AtomicU64,
    downloads: Downloads,
    /// The windows pages opened.
    windows: Windows,
    /// What sets this machine up for the browser.
    setup_command: String,
}

impl ServerBrowser {
    #[must_use]
    pub fn new(
        config: Config,
        sessions: Arc<Sessions>,
        desktop: Arc<Desktop>,
        clock: Arc<dyn Clock>,
        uuids: Arc<dyn UuidSource>,
        archives: Arc<dyn Archives>,
    ) -> Arc<Self> {
        // Subscribed now, so that no tab opens before the browser listens.
        let events = sessions.subscribe();
        let installer = Installer::new(
            config.base_dir.clone(),
            chrome::platform().and_then(Release::pinned),
            archives,
            Arc::clone(&clock),
            Arc::clone(&uuids),
        );
        let (pages, heard) = mpsc::unbounded_channel();
        let profiles = reported::Reported::load(&config.state_dir);
        let downloads = Downloads::new(&config.state_dir);
        let executable = std::env::current_exe().unwrap_or_else(|_| "talia".into());
        let setup_command =
            chrome::setup_command(&executable, &config.environment, &config.base_dir);
        Arc::new_cyclic(|me| Self {
            setup_command,
            profiles,
            downloads,
            windows: Windows::default(),
            me: me.clone(),
            pages,
            heard: Mutex::new(Some(heard)),
            adopted: Mutex::default(),
            opening: Mutex::default(),
            stopped: AtomicBool::new(false),
            installer,
            config,
            sessions,
            desktop,
            clock,
            uuids,
            browsers: tokio::sync::Mutex::default(),
            tabs: Arc::default(),
            events: Mutex::new(Some(events)),
            tabs_made: AtomicU64::new(0),
        })
    }

    /// The profiles the clients told of.
    #[must_use]
    pub fn profiles(&self) -> &reported::Reported {
        &self.profiles
    }

    #[must_use]
    pub fn sessions(&self) -> &Arc<Sessions> {
        &self.sessions
    }

    fn tabs(&self) -> MutexGuard<'_, HashMap<Key, Arc<Slot>>> {
        self.tabs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The command that sets this machine up for the browser.
    #[must_use]
    pub fn setup_command(&self) -> &str {
        &self.setup_command
    }

    /// Says at the start what a person has to run before any tab can open.
    pub fn warn_of_a_blocked_sandbox(&self) {
        if cfg!(target_os = "linux")
            && sandbox_wanted(&self.config.environment)
            && chrome::sandbox_blocked(Path::new("/"))
        {
            tracing::warn!(
                "This host blocks the sandbox talia's browser runs in, so browser tabs and HTML previews will not start. Run `{}` once to allow it.",
                self.setup_command
            );
        }
    }

    /// Follows the sessions until the server stops.
    pub fn start(self: &Arc<Self>) {
        self.sweep();
        // What an earlier run left of downloads goes now, not with the first
        // browser, which may never start.
        let server = Arc::clone(self);
        tokio::spawn(async move { server.downloads.swept().await });
        let events = self
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut events) = events else { return };
        let browser = Arc::clone(self);
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                browser.follow(event).await;
            }
        });
        self.follow_the_app();
        let heard = self
            .heard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut heard) = heard else { return };
        let server = Arc::clone(self);
        tokio::spawn(async move {
            while let Some((browser, event)) = heard.recv().await {
                // A browser nobody holds any more was closed on purpose.
                if let Some(browser) = browser.upgrade() {
                    server.hear(browser, event).await;
                }
            }
        });
    }

    /// Takes over the tabs the app comes with, and lets go of those it loses,
    /// whose sessions stay.
    fn follow_the_app(&self) {
        let (server, mut changes) = (self.me.clone(), self.desktop.changes());
        tokio::spawn(async move {
            while let Some(Change { key, attached }) = changes.recv().await {
                let Some(server) = server.upgrade() else {
                    return;
                };
                if attached {
                    let session = self::server_session(&server.sessions, &key);
                    if let Some(snapshot) = session.filter(|_| !server.tabs().contains_key(&key)) {
                        // Not waited for: the app may lose it meanwhile.
                        tokio::spawn(async move {
                            if let Err(error) = server.ensure(&snapshot).await {
                                tracing::debug!(%error, "a tab of the app could not be reached");
                            }
                        });
                    }
                } else {
                    server.lost_by_the_app(&key).await;
                }
            }
        });
    }

    async fn lost_by_the_app(&self, key: &Key) {
        let slot = self.tabs().get(key).cloned();
        let Some(slot) = slot else { return };
        let Some(tab) = slot.tab.get().map(|(tab, _)| Arc::clone(tab)) else {
            // It is being made, and whoever makes it finds out.
            return;
        };
        if tab.drawn().is_some() {
            tab.hand_over();
            self.end(key, &slot).await;
        }
    }

    /// Closes idle tabs, every minute, until the server stops.
    fn sweep(&self) {
        let (server, clock) = (self.me.clone(), Arc::clone(&self.clock));
        tokio::spawn(async move {
            loop {
                clock.sleep(IDLE_SWEEP).await;
                let Some(server) = server.upgrade() else {
                    return;
                };
                if server.stopped.load(Ordering::SeqCst) {
                    return;
                }
                server.close_idle(server.clock.now_millis()).await;
            }
        });
    }

    /// Closes the agents' tabs, and those a person holds out of sight, that
    /// nobody watches and that were last used too long before `now`.
    pub async fn close_idle(&self, now: i64) {
        let idle: Vec<Key> = self
            .tabs()
            .iter()
            .filter(|(_, slot)| {
                slot.tab.get().is_some_and(|(tab, _)| {
                    // What a person does in the app is not seen here.
                    if tab.drawn().is_some() {
                        return false;
                    }
                    let limit = if tab.private() {
                        PRIVATE_TAB_IDLE_MS
                    } else if tab.control.agent_id().is_some() {
                        AGENT_TAB_IDLE_MS
                    } else {
                        return false;
                    };
                    if !tab.viewers().is_empty() {
                        // Its time runs from when it was last watched.
                        if tab.private() {
                            tab.mark_used();
                        }
                        return false;
                    }
                    tab.used_at() < now - limit
                })
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in idle {
            self.sessions.close(&key.0, Some(&key.1));
            self.drop_tab(&key).await;
        }
    }

    /// Opens a session for one more page, unless there are too many; then
    /// `None`.
    fn open_one_more(
        &self,
        open: Open,
        made: impl FnOnce(&Snapshot),
    ) -> Option<Result<Snapshot, PreviewError>> {
        let _turn = self.opening.lock().unwrap_or_else(PoisonError::into_inner);
        let (server_full, agent_full) = self.full(open.automation_owner.as_deref());
        if server_full || agent_full {
            return None;
        }
        Some(self.sessions.open_with(open, |snapshot| {
            // Its place is taken from now on.
            let key = (snapshot.thread_id.clone(), snapshot.tab_id.clone());
            self.tabs().entry(key).or_default();
            made(snapshot);
        }))
    }

    /// Whether the server has as many tabs as it may, and whether the agent
    /// has. A tab counts that has a page or is getting one, and one of the
    /// server's own browser whose page crashed; not one the app has lost.
    fn full(&self, agent: Option<&str>) -> (bool, bool) {
        let mut open = self.sessions.server_tabs();
        {
            let tabs = self.tabs();
            open.retain(|tab| {
                let key = (tab.thread_id.clone(), tab.tab_id.clone());
                tab.headless == Some(true) || tabs.contains_key(&key)
            });
        }
        let own = open.iter().filter(|tab| tab.automation_owner.is_some());
        let own = own.filter(|tab| tab.automation_owner.as_deref() == agent);
        (
            open.len() >= SERVER_TAB_LIMIT,
            own.count() >= AGENT_TAB_LIMIT,
        )
    }

    async fn hear(self: &Arc<Self>, browser: Arc<Running>, event: Option<cdp::Event>) {
        let Some(event) = event else {
            self.browser_gone(&browser).await;
            return;
        };
        match event.method.as_str() {
            "Target.targetCreated" if event.params["targetInfo"]["type"] == "page" => {
                self.window_opened(&browser, &event.params["targetInfo"]);
            }
            "Target.targetInfoChanged" => {
                self.window_shows(&browser, &event.params["targetInfo"]);
            }
            "Browser.downloadWillBegin" => self.download_begins(&browser, &event.params),
            "Browser.downloadProgress" => {
                if let Some(ended) = self.downloads.progress(&event.params) {
                    let server = Arc::clone(self);
                    tokio::spawn(async move { server.download_ended(ended).await });
                }
            }
            "Target.targetCrashed" => {
                if let Some(target) = event.params["targetId"].as_str() {
                    self.page_crashed(&browser, target).await;
                }
            }
            "Target.targetDestroyed" => {
                if let Some(target) = event.params["targetId"].as_str() {
                    self.windows.gone(target);
                    self.page_gone(&browser, target);
                }
            }
            _ => {}
        }
    }

    /// A page of `browser` opened another, which waits for a page of its own.
    fn window_opened(self: &Arc<Self>, browser: &Arc<Running>, info: &Value) {
        if let Some(closing) = self.windows.opened(browser, info) {
            tokio::spawn(Self::close_window(closing));
        }
        self.window_shows(browser, info);
    }

    async fn close_window((browser, target): windows::Closing<Running>) {
        if let Some(browser) = browser.upgrade() {
            Self::close_target(&browser, &target).await;
        }
    }

    /// Makes a tab of a waiting window once it has an address.
    fn window_shows(self: &Arc<Self>, browser: &Arc<Running>, info: &Value) {
        let (Some(target), Some(url)) = (info["targetId"].as_str(), info["url"].as_str()) else {
            return;
        };
        if url.is_empty() {
            return;
        }
        // The rest is as it was opened: its opener may have closed since.
        let Some(mut opened) = self.windows.shows(target) else {
            return;
        };
        opened["url"] = url.into();
        self.make_tab_of(browser, opened);
    }

    fn make_tab_of(self: &Arc<Self>, browser: &Arc<Running>, window: Value) {
        let server = Arc::clone(self);
        let browser = Arc::clone(browser);
        tokio::spawn(async move { server.popup(browser, window).await });
    }

    /// Decides whose a download is while its frame is there (Playwright's
    /// `_onDownloadWillBegin`): the tab of the frame, or of who opened the
    /// window, which is not a tab yet.
    fn download_begins(self: &Arc<Self>, browser: &Arc<Running>, event: &Value) {
        let frame = event["frameId"].as_str().unwrap_or_default();
        let owner = self.owner_of(browser, frame);
        self.downloads.begin(browser, event, owner.as_ref());
        // A window whose first page is a file is a tab all the same, an empty
        // one.
        if let Some(window) = self.windows.shows(frame) {
            self.make_tab_of(browser, window);
        }
    }

    fn owner_of(&self, browser: &Arc<Running>, frame: &str) -> Option<Arc<Tab>> {
        let session = browser.connection.session_of(frame);
        let asked = self.tabs().values().find_map(|slot| {
            let (tab, _) = slot.tab.get()?;
            let its = tab.target == frame || session.as_deref() == Some(tab.session.as_str());
            (its && Arc::ptr_eq(&tab.browser, browser)).then(|| Arc::clone(tab))
        });
        if asked.is_some() {
            return asked;
        }
        let mut window = frame.to_owned();
        for _ in 0..OPENERS_FOLLOWED {
            window = self.windows.opener_of(&window)?;
            if let Some((tab, _)) = self.tab_of(browser, &window) {
                return Some(tab);
            }
        }
        None
    }

    async fn download_ended(&self, ended: downloads::Ended) {
        match (ended.tab.upgrade(), ended.finished) {
            (Some(tab), Some(finished)) => self.downloaded(&tab, finished).await,
            (Some(tab), None) => tab.download_failed(ended.address).await,
            (None, Some(finished)) => downloads::discard(finished.file),
            (None, None) => {}
        }
    }

    /// Without it a page's downloads fail, which is no reason to have no page.
    async fn accept_downloads(&self, browser: &Running, context: Option<&str>) {
        let accepting = self.downloads.accept(browser, context);
        match timeout(&*self.clock, ANSWER_LIMIT, accepting).await {
            Some(Ok(())) => {}
            Some(Err(error)) => tracing::warn!(%error, "the preview takes no downloads"),
            None => tracing::warn!("the preview takes no downloads: the browser does not answer"),
        }
    }

    /// Has the app give what its page downloads and hears of it, until the app has
    /// the page no more. Its session stays then, unlike those of a browser that
    /// ends. The tab does not wait for the folder to be there.
    fn follow_downloads(&self, browser: &Arc<Running>) {
        let mut events = browser.connection.events(BROWSER);
        let (server, browser) = (self.me.clone(), Arc::downgrade(browser));
        tokio::spawn(async move {
            if let (Some(server), Some(browser)) = (server.upgrade(), browser.upgrade()) {
                server.accept_downloads(&browser, None).await;
            }
            while let Some(event) = events.recv().await {
                let (Some(server), Some(browser)) = (server.upgrade(), browser.upgrade()) else {
                    break;
                };
                if event.method.starts_with("Browser.download") {
                    server.hear(browser, Some(event)).await;
                }
            }
            if let Some(server) = server.upgrade() {
                server.downloads.lose(&browser);
            }
        });
    }

    async fn downloaded(&self, tab: &Tab, finished: downloads::Finished) {
        let stamp = (self.uuids.v4(), DateTimeUtc::now(&*self.clock).format_iso());
        match self.downloads.keep(&finished, tab, stamp).await {
            Ok(Some(saved)) => tab.offer_download(&saved).await,
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "server preview download failed");
                downloads::discard(finished.file);
            }
        }
    }

    async fn follow(self: &Arc<Self>, event: Event) {
        match event.body {
            // Waited for, as upstream does: tabs opened together are made
            // one after another, so they are listed in the order they were
            // asked for, and what happens to one next finds its page.
            EventBody::Opened { snapshot } => {
                let key = (snapshot.thread_id.clone(), snapshot.tab_id.clone());
                // An agent's tab is made by the call that opens it.
                let made_here =
                    snapshot.automation_owner.is_none() || self.tabs().contains_key(&key);
                if snapshot.runtime == Some(Runtime::Server)
                    && made_here
                    && let Err(error) = self.ensure(&snapshot).await
                {
                    tracing::warn!(%error, "server preview tab failed to start");
                }
            }
            EventBody::Closed => self.drop_tab(&(event.thread_id, event.tab_id)).await,
            EventBody::Resized { request, .. } => {
                let Some(tab) = self.existing(&event.thread_id, &event.tab_id) else {
                    return;
                };
                // Behind whatever the tab is doing, without holding up the
                // events of other tabs.
                let sessions = Arc::clone(&self.sessions);
                tokio::spawn(async move { apply(&sessions, &tab, request).await });
            }
            EventBody::Navigated { .. } | EventBody::Failed { .. } => {}
        }
    }

    /// The page of a tab, if it has one.
    #[must_use]
    pub fn existing(&self, thread_id: &str, tab_id: &str) -> Option<Arc<Tab>> {
        let slot = self
            .tabs()
            .get(&(thread_id.to_owned(), tab_id.to_owned()))
            .cloned()?;
        slot.tab.get().map(|(tab, _)| Arc::clone(tab))
    }

    /// The page of a server session, made if it has none yet.
    pub async fn find(&self, thread_id: &str, tab_id: &str) -> Result<Arc<Tab>, TabError> {
        if let Some(tab) = self.existing(thread_id, tab_id) {
            return Ok(tab);
        }
        match self.sessions.get(thread_id, tab_id) {
            Some(snapshot) if snapshot.runtime == Some(Runtime::Server) => {
                self.ensure(&snapshot).await
            }
            _ => Err(TabError::NotFound {
                thread_id: thread_id.to_owned(),
                tab_id: tab_id.to_owned(),
            }),
        }
    }

    /// The page of a server session. It is made in a task of its own: a
    /// caller that gives up leaves nothing half made.
    pub async fn ensure(&self, snapshot: &Snapshot) -> Result<Arc<Tab>, TabError> {
        let me = self.me.upgrade().ok_or_else(|| failed("stopped"))?;
        let snapshot = snapshot.clone();
        tokio::spawn(async move { me.make_tab(&snapshot).await })
            .await
            .map_err(failed)?
    }

    async fn make_tab(&self, snapshot: &Snapshot) -> Result<Arc<Tab>, TabError> {
        let key = (snapshot.thread_id.clone(), snapshot.tab_id.clone());
        let slot = Arc::clone(self.tabs().entry(key.clone()).or_default());
        let make = || async {
            if let Some(error) = slot.failed.get() {
                return Err(error.clone());
            }
            let made = self.create(snapshot).await;
            if let Err(error) = &made {
                let _ = slot.failed.set(error.clone());
            }
            made
        };
        let made = slot.tab.get_or_try_init(make).await;
        let tab = match made {
            Ok((tab, _)) => Arc::clone(tab),
            Err(error) => {
                self.forget(&key, &slot);
                return Err(error);
            }
        };
        // The app lost it while it was being made; its session stays. The
        // connection closes only when what the page said is read.
        if tab.drawn().is_some_and(|drawn| !drawn.is_held()) {
            self.end(&key, &slot).await;
            return Err(failed(DETACHED));
        }
        // Closed while the page was being made, or its browser died meanwhile.
        if tab.browser.connection.is_closed() {
            self.sessions.close(&key.0, Some(&key.1));
        }
        if self.sessions.get(&key.0, &key.1).is_none() {
            self.end(&key, &slot).await;
            return Err(TabError::NotFound {
                thread_id: key.0,
                tab_id: key.1,
            });
        }
        Ok(tab)
    }

    async fn create(&self, snapshot: &Snapshot) -> Result<(Arc<Tab>, Home), TabError> {
        let key = (snapshot.thread_id.clone(), snapshot.tab_id.clone());
        let adopted = self.adopted().remove(&key);
        if adopted.is_none() && self.app_draws(snapshot, &key).await {
            return self.of_the_app(snapshot, &key).await;
        }
        // Closed while the app was waited for: no browser starts for it. A
        // pop-up has its page, which is closed once it is a tab.
        if adopted.is_none() && self.sessions.get(&key.0, &key.1).is_none() {
            return Err(TabError::NotFound {
                thread_id: key.0,
                tab_id: key.1,
            });
        }
        // Else an app that comes late would draw a page of its own.
        let _ = self.sessions.mark_headless(&key.0, &key.1);
        if let Some(adopted) = adopted {
            return self.adopt(adopted, snapshot).await;
        }
        let profile = snapshot
            .profile_id
            .clone()
            .unwrap_or_else(|| profiles::DEFAULT.to_owned());
        // An agent's tab without a profile of its own, and an incognito tab,
        // share nothing with anybody.
        let isolated = (snapshot.automation_owner.is_some() && snapshot.profile_id.is_none())
            || profile == profiles::INCOGNITO;
        let home = if isolated {
            Home::Scratch
        } else {
            Home::Profile(profile)
        };
        let browser = self.hold(&home).await?;
        let made = self.page(&browser, isolated, snapshot).await;
        match made {
            Ok(tab) => Ok((tab, home)),
            Err(error) => {
                self.let_go(&home, &browser).await;
                Err(failed(error))
            }
        }
    }

    /// Whether the app on this computer takes the tab (`desktopRenders`).
    async fn app_draws(&self, snapshot: &Snapshot, key: &Key) -> bool {
        // One that no person is to see and no agent asked for is read by the server alone.
        let is_hidden = snapshot.reveal == Some(false) && snapshot.automation_owner.is_none();
        if is_hidden || snapshot.headless == Some(true) {
            return false;
        }
        if !self.desktop.await_app(RETURN_LIMIT).await {
            if self.desktop.expected() {
                tracing::info!(
                    "a browser tab opens in the server's own browser: the app is not here"
                );
            }
            return false;
        }
        // An app that has just started may have missed the tab: it is told of
        // it until it takes it.
        let announcing = async {
            if !self.desktop.is_attached(key) {
                while self.sessions.announce(&key.0, &key.1).is_ok() {
                    self.clock.sleep(ANNOUNCE_EVERY).await;
                }
                // The tab was closed.
                return;
            }
            std::future::pending::<()>().await;
        };
        // Else the tab would be in the server's own browser for good because
        // of a moment without the app.
        let waiting = async {
            while !self.desktop.await_attached(key, ATTACH_LIMIT).await {
                if !self.desktop.await_app(RETURN_LIMIT).await {
                    return false;
                }
            }
            true
        };
        tokio::select! {
            biased;
            attached = timeout(&*self.clock, ATTACH_LIMIT, waiting) => {
                let attached = attached == Some(true);
                if !attached {
                    tracing::info!("a browser tab opens in the server's own browser: the app did not take it");
                }
                attached
            }
            () = announcing => false,
        }
    }

    /// The tab of a page the app draws. The app has begun its first load.
    async fn of_the_app(
        &self,
        snapshot: &Snapshot,
        key: &Key,
    ) -> Result<(Arc<Tab>, Home), TabError> {
        let (connection, drawn) = self.desktop.page(key).ok_or_else(|| failed(DETACHED))?;
        let browser = Arc::new(Running::of_the_app(connection, drawn));
        let making = async {
            let asked = browser
                .connection
                .send(BROWSER, "Target.getTargets", json!({}));
            let targets = asked.await.map_err(failed)?;
            let mut targets = targets["targetInfos"].as_array().into_iter().flatten();
            let target = targets
                .find(|target| target["type"] == "page")
                .and_then(|target| target["targetId"].as_str())
                .ok_or_else(|| failed("The desktop tab has no page."))?;
            self.follow_downloads(&browser);
            let place = Place {
                browser: Arc::clone(&browser),
                context: None,
                target: Some(target.to_owned()),
                created: self.tabs_made.fetch_add(1, Ordering::Relaxed),
                missed: false,
            };
            Tab::create(
                place,
                snapshot,
                Arc::clone(&self.sessions),
                Arc::clone(&self.clock),
                Arc::clone(&self.uuids),
            )
            .await
            .map_err(failed)
        };
        let made = timeout(&*self.clock, PAGE_LIMIT, making).await;
        match made.unwrap_or_else(|| Err(failed("The desktop tab does not answer."))) {
            Ok(tab) => Ok((tab, Home::App)),
            Err(error) => {
                browser.close().await;
                Err(error)
            }
        }
    }

    async fn page(
        &self,
        browser: &Arc<Running>,
        isolated: bool,
        snapshot: &Snapshot,
    ) -> Result<Arc<Tab>, CdpError> {
        let context = if isolated {
            let made = browser
                .connection
                .send(BROWSER, "Target.createBrowserContext", json!({}))
                .await?;
            made["browserContextId"].as_str().map(Context::new)
        } else {
            None
        };
        // Said for every tab: one that the browser did not hear is said again.
        let own = context.as_ref().map(|context| context.id());
        self.accept_downloads(browser, own).await;
        Tab::create(
            Place {
                browser: Arc::clone(browser),
                context,
                target: None,
                created: self.tabs_made.fetch_add(1, Ordering::Relaxed),
                missed: self.desktop.expected(),
            },
            snapshot,
            Arc::clone(&self.sessions),
            Arc::clone(&self.clock),
            Arc::clone(&self.uuids),
        )
        .await
    }

    /// The browser of a home if it runs, counted as used by one more tab.
    fn join(browsers: &mut HashMap<Home, Held>, home: &Home) -> Option<Arc<Running>> {
        let held = browsers.get_mut(home)?;
        if held.browser.connection.is_closed() {
            return None;
        }
        held.tabs += 1;
        Some(Arc::clone(&held.browser))
    }

    /// What an agent's page is drawn with: the same install and environment,
    /// none of the profiles.
    pub(crate) fn installer(&self) -> &Installer {
        &self.installer
    }

    pub(crate) fn environment(&self) -> &[(std::ffi::OsString, std::ffi::OsString)] {
        &self.config.environment
    }

    /// The running browser of a home, started if need be, counted as used by
    /// one more tab.
    async fn hold(&self, home: &Home) -> Result<Arc<Running>, TabError> {
        if let Some(running) = Self::join(&mut *self.browsers.lock().await, home) {
            return Ok(running);
        }
        // Not under the lock: the first use downloads it.
        let executable = self.installer.executable(WAIT).await?;
        let mut browsers = self.browsers.lock().await;
        if let Some(running) = Self::join(&mut browsers, home) {
            return Ok(running);
        }
        if self.stopped.load(Ordering::SeqCst) {
            return Err(failed("the server is stopping"));
        }
        let user_data_dir = match home {
            Home::Profile(profile) => profiles::directory(&self.config.state_dir, profile),
            Home::App => return Err(failed("the app starts no browser")),
            Home::Scratch => {
                let directory = profiles::scratch_directory(&self.config.state_dir);
                // Nothing in it outlives the browser that wrote it.
                let _ = tokio::fs::remove_dir_all(&directory).await;
                directory
            }
        };
        tokio::fs::create_dir_all(&user_data_dir)
            .await
            .map_err(failed)?;
        let asked = Launch {
            executable: executable.clone(),
            user_data_dir,
            sandbox: sandbox_wanted(&self.config.environment),
            environment: self.config.environment.clone(),
            user_agent: chrome::user_agent(),
            scopes: self.config.scopes.clone(),
        };
        let browser = match launch(&asked).await {
            Ok(browser) => Arc::new(browser),
            Err(LaunchError::Died { output }) => {
                return Err(TabError::Browser(
                    chrome::diagnose(&executable, &output, &self.setup_command).await,
                ));
            }
            Err(error) => return Err(failed(error)),
        };
        // Told of every page from here on, so that none opens unseen.
        let events = browser.connection.events(BROWSER);
        let discovering = browser.connection.send(
            BROWSER,
            "Target.setDiscoverTargets",
            json!({ "discover": true }),
        );
        // The lock is held: a browser that says nothing must not keep it.
        timeout(&*self.clock, ANSWER_LIMIT, discovering)
            .await
            .ok_or_else(|| failed("the browser does not answer"))?
            .map_err(failed)?;
        // Service workers wait until they are told to go on, to be made safe
        // first: see `hear`.
        let attaching = browser.connection.send(
            BROWSER,
            "Target.setAutoAttach",
            json!({
                "autoAttach": true,
                "waitForDebuggerOnStart": true,
                "flatten": true,
                "filter": [{ "type": "service_worker" }, { "type": "page" }],
            }),
        );
        timeout(&*self.clock, ANSWER_LIMIT, attaching)
            .await
            .ok_or_else(|| failed("the browser does not answer"))?
            .map_err(failed)?;
        tokio::spawn(forward(
            self.pages.clone(),
            Arc::downgrade(&browser),
            events,
        ));
        browsers.insert(
            home.clone(),
            Held {
                browser: Arc::clone(&browser),
                tabs: 1,
            },
        );
        Ok(browser)
    }

    /// One tab fewer in `browser`. The scratch browser closes with its last; a
    /// profile's stays until the server stops, as upstream's context does, so
    /// that cookies that last a session outlive the tabs.
    async fn let_go(&self, home: &Home, browser: &Arc<Running>) {
        let mut browsers = self.browsers.lock().await;
        let Some(held) = browsers.get_mut(home) else {
            return;
        };
        // Another browser has taken the place of a dead one.
        if !Arc::ptr_eq(&held.browser, browser) {
            return;
        }
        held.tabs = held.tabs.saturating_sub(1);
        if held.tabs > 0 || matches!(home, Home::Profile(_)) {
            return;
        }
        if let Some(held) = browsers.remove(home) {
            held.browser.close().await;
            self.downloads.lose(&Arc::downgrade(&held.browser));
            self.windows.lose(&held.browser);
            let directory = profiles::scratch_directory(&self.config.state_dir);
            let _ = tokio::fs::remove_dir_all(directory).await;
        }
    }

    /// Takes a slot out of the map, if it is still the one there.
    fn forget(&self, key: &Key, slot: &Arc<Slot>) {
        let mut tabs = self.tabs();
        if tabs.get(key).is_some_and(|held| Arc::ptr_eq(held, slot)) {
            tabs.remove(key);
        }
    }

    /// Closes the page of a slot, if it has one and nobody else does. A page
    /// that is still being made is closed by whoever makes it.
    async fn end(&self, key: &Key, slot: &Arc<Slot>) {
        self.forget(key, slot);
        let Some((tab, home)) = slot.tab.get().cloned() else {
            return;
        };
        if slot.ending.swap(true, Ordering::SeqCst) {
            return;
        }
        // Before the page goes: a profile's browser would download on.
        self.downloads.cancel_of(&tab);
        for window in self.windows.unseen_of(&tab.target) {
            tokio::spawn(Self::close_window(window));
        }
        tab.close().await;
        self.downloads.forget(&tab).await;
        self.let_go(&home, &tab.browser).await;
    }

    async fn drop_tab(&self, key: &Key) {
        let slot = self.tabs().get(key).cloned();
        if let Some(slot) = slot {
            self.end(key, &slot).await;
        }
    }

    fn adopted(&self) -> MutexGuard<'_, HashMap<Key, Adopted>> {
        self.adopted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The tab of a page of `browser`.
    fn tab_of(&self, browser: &Arc<Running>, target: &str) -> Option<(Arc<Tab>, Home)> {
        self.tabs().values().find_map(|slot| {
            let (tab, home) = slot.tab.get()?;
            (tab.target == target && Arc::ptr_eq(&tab.browser, browser))
                .then(|| (Arc::clone(tab), home.clone()))
        })
    }

    async fn close_target(browser: &Arc<Running>, target: &str) {
        let closing =
            browser
                .connection
                .send(BROWSER, "Target.closeTarget", json!({ "targetId": target }));
        let _ = closing.await;
    }

    /// The tab of a pop-up, which keeps its page and so its `window.opener`.
    async fn adopt(
        &self,
        adopted: Adopted,
        snapshot: &Snapshot,
    ) -> Result<(Arc<Tab>, Home), TabError> {
        let joined = {
            let mut browsers = self.browsers.lock().await;
            Self::join(&mut browsers, &adopted.home)
        };
        let Some(browser) = joined else {
            return Err(failed("the popup's browser has closed"));
        };
        if !Arc::ptr_eq(&browser, &adopted.browser) {
            self.let_go(&adopted.home, &browser).await;
            return Err(failed("the popup's browser has closed"));
        }
        let place = Place {
            browser: Arc::clone(&browser),
            context: adopted.context,
            target: Some(adopted.target.clone()),
            created: self.tabs_made.fetch_add(1, Ordering::Relaxed),
            missed: adopted.missed,
        };
        let made = Tab::create(
            place,
            snapshot,
            Arc::clone(&self.sessions),
            Arc::clone(&self.clock),
            Arc::clone(&self.uuids),
        )
        .await;
        match made {
            Ok(tab) => Ok((tab, adopted.home)),
            Err(error) => {
                Self::close_target(&browser, &adopted.target).await;
                self.let_go(&adopted.home, &browser).await;
                Err(failed(error))
            }
        }
    }

    /// A page of `browser` opened another: it becomes a tab of the same
    /// thread, or is closed (`adoptPopup`).
    async fn popup(&self, browser: Arc<Running>, info: Value) {
        let (Some(opener), Some(target)) = (
            info["openerId"].as_str().filter(|id| !id.is_empty()),
            info["targetId"].as_str(),
        ) else {
            return;
        };
        // A page held out of sight opens nothing: a tab of it would be listed,
        // and live on after it.
        let opener = self.tab_of(&browser, opener);
        let Some((opener, home)) = opener.filter(|(opener, _)| !opener.private()) else {
            Self::close_target(&browser, target).await;
            return;
        };
        let url = info["url"]
            .as_str()
            .filter(|url| url.starts_with("http://") || url.starts_with("https://"));
        let agent = opener.control.agent_id().map(str::to_owned);
        let asked = Open {
            thread_id: opener.thread_id.clone(),
            url: url.map(str::to_owned),
            viewport: None,
            profile_id: opener.profile_id.clone(),
            runtime: Some(Runtime::Server),
            color_scheme: Some(opener.color_scheme()),
            zoom_factor: None,
            reveal: agent.is_some().then_some(false),
            headless: false,
            automation_owner: agent.clone(),
            opener_tab_id: Some(opener.tab_id.clone()),
        };
        let waiting = Adopted {
            browser: Arc::clone(&browser),
            context: opener.context(),
            home,
            target: target.to_owned(),
            missed: opener.missed,
        };
        let opened = self.open_one_more(asked, |snapshot| {
            let key = (snapshot.thread_id.clone(), snapshot.tab_id.clone());
            self.adopted().insert(key, waiting);
        });
        let Some(Ok(snapshot)) = opened else {
            Self::close_target(&browser, target).await;
            return;
        };
        if let Err(error) = self.ensure(&snapshot).await {
            tracing::debug!(%error, "a pop-up could not become a tab");
            self.sessions
                .close(&snapshot.thread_id, Some(&snapshot.tab_id));
            return;
        }
        // Whoever holds the opener is taken to the new tab.
        if agent.is_none() {
            let holder = opener.control.viewer();
            for viewer in opener.viewers() {
                if Some(&viewer.id) == holder.as_ref() {
                    let message = json!({ "type": "popup", "tabId": snapshot.tab_id });
                    viewer.push(Output::Message(message));
                }
            }
        }
    }

    /// A page closed, by its own script or with its context.
    fn page_gone(&self, browser: &Arc<Running>, target: &str) {
        if let Some((tab, _)) = self.tab_of(browser, target) {
            self.sessions.close(&tab.thread_id, Some(&tab.tab_id));
        }
    }

    /// A page crashed: its tab says so and gets a new one, which whoever looks
    /// next makes. The address is not loaded again by itself.
    async fn page_crashed(&self, browser: &Arc<Running>, target: &str) {
        let Some((tab, _)) = self.tab_of(browser, target) else {
            return;
        };
        let key = (tab.thread_id.clone(), tab.tab_id.clone());
        let status = Status {
            nav_status: NavStatus::LoadFailed {
                url: tab.address(),
                title: String::new(),
                code: -2,
                description: CRASHED.to_owned(),
                download: None,
            },
            can_go_back: false,
            can_go_forward: false,
        };
        let _ = self.sessions.report_status(&key.0, &key.1, status, true);
        tab.hand_over();
        let slot = self.tabs().get(&key).cloned();
        if let Some(slot) = slot {
            self.end(&key, &slot).await;
        }
    }

    /// `browser` died: its processes are ended and its tabs closed, so that
    /// none stays blank.
    async fn browser_gone(&self, browser: &Arc<Running>) {
        {
            // Under the lock, so that no browser starts on the directory
            // before what is left of this one has ended.
            let mut browsers = self.browsers.lock().await;
            let home = browsers
                .iter()
                .find(|(_, held)| Arc::ptr_eq(&held.browser, browser))
                .map(|(home, _)| home.clone());
            if let Some(home) = home
                && let Some(held) = browsers.remove(&home)
            {
                held.browser.close().await;
                // Its last tab, which would remove it, no longer finds it.
                if home == Home::Scratch {
                    let directory = profiles::scratch_directory(&self.config.state_dir);
                    let _ = tokio::fs::remove_dir_all(directory).await;
                }
            }
        }
        // Ended, it writes no more.
        self.downloads.lose(&Arc::downgrade(browser));
        self.windows.lose(browser);
        let gone: Vec<(Key, Arc<Slot>)> = self
            .tabs()
            .iter()
            .filter(|(_, slot)| {
                slot.tab
                    .get()
                    .is_some_and(|(tab, _)| Arc::ptr_eq(&tab.browser, browser))
            })
            .map(|(key, slot)| (key.clone(), Arc::clone(slot)))
            .collect();
        for (key, slot) in gone {
            self.sessions.close(&key.0, Some(&key.1));
            self.end(&key, &slot).await;
        }
    }

    /// Deletes what a profile keeps. Its tabs close with it, as upstream's do
    /// with their context; agents' own tabs are not of a profile. It runs in
    /// a task of its own, to its end: a caller that goes away must not leave
    /// the directory half deleted, or a browser still writing into it.
    pub async fn clear_profile(&self, profile: &str) -> io::Result<()> {
        if profile == profiles::INCOGNITO {
            return Ok(());
        }
        let me = self
            .me
            .upgrade()
            .ok_or_else(|| io::Error::other("stopped"))?;
        let profile = profile.to_owned();
        tokio::spawn(async move { me.delete_profile(&profile).await })
            .await
            .map_err(io::Error::other)?
    }

    async fn delete_profile(&self, profile: &str) -> io::Result<()> {
        // Held until the directory is gone, so that no browser starts on it.
        let mut browsers = self.browsers.lock().await;
        let held = browsers.remove(&Home::Profile(profile.to_owned()));
        if let Some(held) = &held {
            held.browser.close().await;
        }
        let directory = profiles::directory(&self.config.state_dir, profile);
        let removed = match tokio::fs::remove_dir_all(directory).await {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
        drop(browsers);
        if let Some(held) = held {
            self.browser_gone(&held.browser).await;
        }
        removed
    }

    /// Ends every page and every browser.
    pub async fn shutdown(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let keys: Vec<Key> = self.tabs().keys().cloned().collect();
        let dropped = async {
            for key in keys {
                self.drop_tab(&key).await;
            }
        };
        // However many there are: the browsers are ended next.
        let _ = timeout(&*self.clock, CLOSE_GRACE, dropped).await;
        let mut browsers = self.browsers.lock().await;
        // Side by side: each may take its time to save its profile.
        let closing = browsers
            .drain()
            .map(|(_, held)| async move { held.browser.close().await });
        futures_util::future::join_all(closing).await;
    }

    /// How many frames of the tabs run in a process of their own, for tests.
    #[doc(hidden)]
    pub async fn frames_apart(&self) -> usize {
        let tabs = self.tabs();
        let tabs = tabs.values().filter_map(|slot| slot.tab.get());
        tabs.map(|(tab, _)| tab.frames_apart().len()).sum()
    }

    /// Whether no browser runs.
    pub async fn is_idle(&self) -> bool {
        self.browsers.lock().await.is_empty()
    }
}

/// Passes on what one browser says of its pages, until it ends.
/// Lets go of a target the browser holds for us. Only service workers are
/// wanted, but the browser holds new windows back whether or not the filter
/// attaches them, so pages are attached too, to be let go.
fn release(browser: &Running, params: &Value) {
    let send = |session: &str, method: &str, params: Value| {
        drop(browser.connection.send(session, method, params));
    };
    let session = params["sessionId"].as_str().unwrap_or_default();
    match params["targetInfo"]["type"].as_str() {
        Some("service_worker") => {
            // The headless shell serves no badges to service workers and
            // kills one that asks for one (upstream's `stubWorkerBadges`).
            send(
                session,
                "Runtime.evaluate",
                json!({ "expression": BADGE_STUB }),
            );
            send(session, "Runtime.runIfWaitingForDebugger", json!({}));
        }
        // Not held: one of the sessions we attach to pages ourselves.
        Some("page") if params["waitingForDebugger"] == true => {
            send(session, "Runtime.runIfWaitingForDebugger", json!({}));
            send(
                BROWSER,
                "Target.detachFromTarget",
                json!({ "sessionId": session }),
            );
        }
        _ => {}
    }
}

async fn forward(
    pages: mpsc::UnboundedSender<Heard>,
    browser: Weak<Running>,
    mut events: mpsc::UnboundedReceiver<cdp::Event>,
) {
    while let Some(event) = events.recv().await {
        // Here and not in `hear`, which may itself be waiting on the page
        // that is held.
        if event.method == "Target.attachedToTarget"
            && let Some(browser) = browser.upgrade()
        {
            release(&browser, &event.params);
        }
        let _ = pages.send((browser.clone(), Some(event)));
    }
    let _ = pages.send((browser, None));
}
