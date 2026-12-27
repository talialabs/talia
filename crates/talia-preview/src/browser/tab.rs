//! One tab of the server's browser: the page, what it reports to its session,
//! and what can be done to it.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::{Clock, UuidSource, timeout};
use tokio::sync::{Notify, OnceCell, mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

use super::act::Actions;
use super::chooser::Choosers;
use super::clipboard::Copying;
use super::control::Control;
use super::downloads::{self, Address, Kept, Saved};
use super::engine::Frames;
use super::profiles;
use super::recording::Recording;
use super::sign_in::{Paused, SignIn};
use super::snapshot::Refs;
use super::text;
use super::viewer::{Output, Viewer};
use crate::cdp::{BROWSER, CdpError, Event};
use crate::chrome;
use crate::chrome::launch::Running;
use crate::desktop::Drawn;
use crate::model::{ColorScheme, Download, NavStatus, Snapshot, Viewport};
use crate::sessions::{Sessions, Status};
use crate::tools::broker::HostError;

/// A fill viewport nobody has measured (`UNATTACHED_FILL_VIEWPORT`).
pub const UNATTACHED_SIZE: (u32, u32) = (1280, 800);
/// How long the size of a page the app draws is waited for.
const SIZE_READ: Duration = Duration::from_secs(1);
const SIZE_WORLD: &str = "talia-preview-viewport";
/// Physical pixels per CSS pixel (`RENDER_SCALE`).
const RENDER_SCALE: f64 = 2.0;
/// How many console and network entries a tab keeps.
const ENTRY_LIMIT: usize = 200;
/// How long a page may take to say its title.
const TITLE_TIMEOUT: Duration = Duration::from_secs(2);
const TITLE_WORLD: &str = "talia-preview-title";
const TITLE_BINDING: &str = "__taliaPreviewTitleChanged";
/// Upstream's `titleChange.raw.js`.
const TITLE_CHANGE: &str = include_str!("../../data/title_change.js");
/// How many steps of documents loading a tab remembers.
const MARK_LIMIT: usize = 256;
/// How long a page may take to answer before its script counts as stuck.
const PROBE: Duration = Duration::from_secs(1);
/// Upstream's `ABORTED_NAVIGATION_DOWNLOAD_WAIT_MS`.
const ABORTED_WAIT: Duration = Duration::from_secs(5);
/// How long a browser has to close a page (`PAGE_CLOSE_GRACE_MS`).
pub(crate) const CLOSE_GRACE: Duration = Duration::from_secs(5);
/// The longest result an agent's script may have.
const MAX_EVALUATION_BYTES: usize = 64_000;

/// What came of sending a page to an address.
#[derive(Clone, Debug, Default)]
pub struct Navigated {
    /// The document it asked for; none within one.
    pub loader: Option<String>,
    /// The browser's word for why there is no page.
    pub error: Option<String>,
    /// The address is a file, which was downloaded instead.
    pub download: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub id: String,
    pub kind: String,
    pub message: String,
    pub default_value: String,
    /// Set for an HTTP sign-in, which is no dialog of the page's script.
    pub auth: Option<SignIn>,
}

/// The dialog as a status says it, to agents and viewers.
pub(super) fn dialog_status(dialog: &Dialog) -> Value {
    let mut status = json!({
        "type": dialog.kind,
        "message": text::cut(&dialog.message, 4_000),
        "defaultValue": text::cut(&dialog.default_value, 4_000),
    });
    if let Some(auth) = &dialog.auth {
        status["authChallengeId"] = auth.challenge_id.clone().into();
    }
    status
}

#[derive(Clone, Debug)]
pub struct ConsoleEntry {
    pub level: String,
    pub text: String,
    pub at: i64,
}

#[derive(Clone, Debug)]
pub struct NetworkEntry {
    pub url: String,
    pub method: String,
    pub status: Option<i64>,
    pub failed: bool,
    pub error_text: Option<String>,
    pub at: i64,
}

/// What the reading of a page's events is given, in the order it came.
enum Unread {
    Event(Event),
    /// Asks to be told once what came before is read.
    Asked(oneshot::Sender<()>),
}

#[derive(Default)]
struct State {
    setting: Viewport,
    color_scheme: ColorScheme,
    zoom: f64,
    /// What a fill viewport takes: the newest size a viewer asked for.
    fill: Option<(u32, u32)>,
    /// The size of a page the app draws, as it was last read.
    drawn_size: Option<(u32, u32)>,
    main_frame: String,
    url: String,
    loading: bool,
    /// The title a watch waits to change from, and the context it runs in.
    title_watch: Option<(i64, String)>,
    /// The request of the navigation under way, and where it goes.
    navigation: Option<(String, String)>,
    /// Whether a person stopped that navigation.
    stopped: bool,
    /// Where a blank tab was going when the browser gave the load up, as it
    /// does for a download; with the number of that load.
    aborted: Option<(u64, String)>,
    /// How many downloads the tab had when the last load began.
    downloads_before: u64,
    generation: u64,
    /// A page of the app is there whose load was not heard to begin.
    arrived: bool,
    load_error: Option<NavStatus>,
    /// Why this page took over from one that crashed, until it goes anywhere.
    crash: Option<NavStatus>,
    last_report: Option<Status>,
    dialog: Option<Dialog>,
    viewers: Vec<Arc<Viewer>>,
    /// What a drag of the page carries, held until it is dropped.
    drag: Option<Value>,
    console: VecDeque<ConsoleEntry>,
    network: VecDeque<NetworkEntry>,
    /// Method and address of requests under way: a response can still be
    /// followed by a failure.
    requests: HashMap<String, (String, String)>,
    /// How far the main frame's documents got, by their loader.
    marks: VecDeque<(String, String)>,
}

/// A browser context of its own, disposed with the last of its pages.
pub struct Context {
    id: String,
    pages: AtomicUsize,
}

impl Context {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn new(id: &str) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_owned(),
            pages: AtomicUsize::new(1),
        })
    }
}

/// What a tab is made of, from the browser it lives in.
pub struct Place {
    pub browser: Arc<Running>,
    pub context: Option<Arc<Context>>,
    /// A page that is there already: a pop-up.
    pub target: Option<String>,
    /// Its place in the order tabs were made.
    pub created: u64,
    /// The app on this computer could have drawn it and did not.
    pub missed: bool,
}

pub struct Tab {
    pub thread_id: String,
    pub tab_id: String,
    pub profile_id: Option<String>,
    pub(crate) browser: Arc<Running>,
    context: Option<Arc<Context>>,
    pub(crate) target: String,
    /// The tab's own DevTools session.
    pub(crate) session: String,
    pub(crate) control: Control,
    sessions: Arc<Sessions>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) uuids: Arc<dyn UuidSource>,
    state: Mutex<State>,
    frames: Mutex<Frames>,
    refs: Mutex<Refs>,
    actions: Mutex<Actions>,
    recording: Mutex<Option<Recording>>,
    /// Held over a capture and what goes with it, so that a viewer's still, a
    /// snapshot and a recording's pictures are taken one at a time, as
    /// upstream's capture lock does.
    pub(crate) capture: tokio::sync::Mutex<()>,
    pub(crate) copying: Copying,
    /// What the page downloaded.
    pub(crate) kept: Kept,
    pub(super) choosers: Choosers,
    pub(super) paused: Paused,
    /// Cancelled when the tab closes.
    pub(crate) gone: CancellationToken,
    pub(crate) created: u64,
    pub(crate) missed: bool,
    /// Whether a page the app draws may have another size than was read, and
    /// whether somebody is about to read it.
    size_stale: AtomicBool,
    size_asked: AtomicBool,
    /// Held while the size is read, one read at a time.
    sizing: tokio::sync::Mutex<()>,
    private: bool,
    /// When an agent last used it, or a person last watched a private one, in
    /// milliseconds.
    used_at: AtomicI64,
    initial_url: Option<String>,
    initial: OnceCell<Result<Navigated, String>>,
    /// Told when a document gets further.
    changed: watch::Sender<()>,
    /// Whether the main frame was asked to go elsewhere and is not there yet.
    navigating: watch::Sender<bool>,
    /// Asks the events' reader to say when it has read what is there.
    hearing: mpsc::UnboundedSender<oneshot::Sender<()>>,
    viewer_came: Notify,
}

/// The parameters of `Emulation.setEmulatedMedia` for a color scheme.
fn media(color_scheme: ColorScheme) -> Value {
    let value = match color_scheme {
        ColorScheme::System => "",
        ColorScheme::Light => "light",
        ColorScheme::Dark => "dark",
    };
    json!({ "features": [{ "name": "prefers-color-scheme", "value": value }] })
}

/// What a new session is to emulate, unless it is the browser's own.
pub(super) fn emulated_media(color_scheme: ColorScheme) -> Option<Value> {
    (color_scheme != ColorScheme::System).then(|| media(color_scheme))
}

fn push_bounded<T>(queue: &mut VecDeque<T>, entry: T) {
    if queue.len() == ENTRY_LIMIT {
        queue.pop_front();
    }
    queue.push_back(entry);
}

/// The number upstream gives a network error (`parseNetError`).
#[must_use]
pub fn net_error(error_text: &str) -> (i64, String) {
    let description = error_text
        .find("ERR_")
        .map(|at| {
            let rest = &error_text[at..];
            let end = rest
                .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
                .unwrap_or(rest.len());
            &rest[..end]
        })
        .unwrap_or(error_text);
    let code = match description {
        "ERR_TIMED_OUT" => -7,
        "ERR_CONNECTION_CLOSED" => -100,
        "ERR_CONNECTION_RESET" => -101,
        "ERR_CONNECTION_REFUSED" => -102,
        "ERR_NAME_NOT_RESOLVED" => -105,
        "ERR_INTERNET_DISCONNECTED" => -106,
        "ERR_ADDRESS_UNREACHABLE" => -109,
        "ERR_CERT_AUTHORITY_INVALID" => -202,
        "ERR_EMPTY_RESPONSE" => -324,
        _ => -2,
    };
    (code, description.to_owned())
}

fn shown_url(url: &str) -> String {
    text::cut(&text::without_data_payload(url), 2048).to_owned()
}

/// A blank tab whose load the browser gave up, with the file it saved instead.
fn aborted(url: &str, saved: Option<&Saved>) -> NavStatus {
    NavStatus::LoadFailed {
        url: shown_url(url),
        title: String::new(),
        code: -3,
        description: "ERR_ABORTED".to_owned(),
        download: saved.map(|saved| Download {
            id: saved.id.clone(),
            file_name: saved.file_name.clone(),
        }),
    }
}

/// What a crashed page's tab says went wrong.
pub(crate) const CRASHED: &str = "Page crashed";

fn crashed(status: &NavStatus) -> Option<NavStatus> {
    let was = matches!(status, NavStatus::LoadFailed { description, .. } if description == CRASHED);
    was.then(|| status.clone())
}

/// Whether an event goes into a snapshot's console or network entries.
fn recorded(method: &str) -> bool {
    matches!(
        method,
        "Network.requestWillBeSent"
            | "Network.responseReceived"
            | "Network.loadingFinished"
            | "Network.loadingFailed"
            | "Runtime.consoleAPICalled"
            | "Log.entryAdded"
    )
}

/// A console argument as the console writes it.
fn argument_text(argument: &Value) -> String {
    match argument.get("value") {
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
        None => argument["description"]
            .as_str()
            .or_else(|| argument["unserializableValue"].as_str())
            .or_else(|| argument["type"].as_str())
            .unwrap_or_default()
            .to_owned(),
    }
}

impl Tab {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Its place in the app, if the app on this computer draws it.
    pub(crate) fn drawn(&self) -> Option<&Drawn> {
        self.browser.drawn()
    }

    /// Sent at once; the answer says nothing, and may be that what it was
    /// about has been given up.
    pub(super) fn tell(&self, method: &str, params: Value) {
        drop(self.browser.connection.send(&self.session, method, params));
    }

    /// A call to the tab's page.
    pub(crate) async fn call(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.browser
            .connection
            .send(&self.session, method, params)
            .await
    }

    /// Makes the page for a session and starts loading its address.
    pub(crate) async fn create(
        place: Place,
        snapshot: &Snapshot,
        sessions: Arc<Sessions>,
        clock: Arc<dyn Clock>,
        uuids: Arc<dyn UuidSource>,
    ) -> Result<Arc<Self>, CdpError> {
        let connection = &place.browser.connection;
        let popup = place.target.is_some();
        let target = if let Some(target) = place.target {
            target
        } else {
            let mut target = json!({ "url": "about:blank", "newWindow": true });
            if let Some(context) = &place.context {
                target["browserContextId"] = context.id.as_str().into();
            }
            connection
                .send(BROWSER, "Target.createTarget", target)
                .await?["targetId"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        let session = connection
            .send(
                BROWSER,
                "Target.attachToTarget",
                json!({ "targetId": target, "flatten": true }),
            )
            .await?["sessionId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let events = connection.events(&session);
        let (hearing, asked) = mpsc::unbounded_channel();
        let now = clock.now_millis();
        let tab = Arc::new(Self {
            thread_id: snapshot.thread_id.clone(),
            tab_id: snapshot.tab_id.clone(),
            profile_id: snapshot.profile_id.clone(),
            browser: place.browser,
            context: place.context,
            target,
            session,
            control: Control::new(snapshot.automation_owner.clone()),
            sessions,
            clock,
            uuids,
            state: Mutex::new(State {
                setting: snapshot.viewport.clone(),
                zoom: 1.0,
                crash: crashed(&snapshot.nav_status),
                ..State::default()
            }),
            frames: Mutex::default(),
            refs: Mutex::default(),
            actions: Mutex::default(),
            recording: Mutex::default(),
            capture: tokio::sync::Mutex::default(),
            copying: Copying::default(),
            kept: Kept::default(),
            choosers: Choosers::default(),
            paused: Paused::default(),
            gone: CancellationToken::new(),
            created: place.created,
            missed: place.missed,
            size_stale: AtomicBool::new(true),
            size_asked: AtomicBool::new(false),
            sizing: tokio::sync::Mutex::default(),
            private: snapshot.reveal == Some(false) && snapshot.automation_owner.is_none(),
            used_at: AtomicI64::new(now),
            initial_url: match &snapshot.nav_status {
                NavStatus::Loading { url, .. } if !popup => Some(url.clone()),
                _ => None,
            },
            initial: OnceCell::new(),
            changed: watch::Sender::new(()),
            navigating: watch::Sender::new(false),
            hearing,
            viewer_came: Notify::new(),
        });
        if let Err(error) = tab.set_up(snapshot).await {
            tab.close().await;
            return Err(error);
        }
        let (read, unread) = mpsc::unbounded_channel();
        tokio::spawn(Arc::clone(&tab).hear(events, asked, read));
        tokio::spawn(Arc::clone(&tab).follow(unread));
        if popup {
            // It loads on its own, and may have done so before it was heard.
            tab.catch_up().await;
        } else {
            let loading = Arc::clone(&tab);
            tokio::spawn(async move {
                if let Err(error) = loading.initial_load().await {
                    tracing::debug!(%error, "a preview tab could not be sent to its address");
                }
            });
        }
        Ok(tab)
    }

    async fn catch_up(self: &Arc<Self>) {
        let ready = json!({ "expression": "document.readyState", "returnByValue": true });
        let loaded = self
            .call("Runtime.evaluate", ready)
            .await
            .is_ok_and(|answer| answer["result"]["value"] == "complete");
        if loaded {
            self.lock().arrived = true;
            self.changed.send_replace(());
            self.report_loaded().await;
        }
    }

    /// The id of the tab's own context, if it has one.
    pub(crate) fn own_context(&self) -> Option<String> {
        self.context.as_ref().map(|context| context.id.clone())
    }

    pub(crate) fn color_scheme(&self) -> ColorScheme {
        self.lock().color_scheme
    }

    /// The tab's context, for one more page in it.
    pub(crate) fn context(&self) -> Option<Arc<Context>> {
        self.context.as_ref().map(|context| {
            context.pages.fetch_add(1, Ordering::SeqCst);
            Arc::clone(context)
        })
    }

    async fn set_up(&self, snapshot: &Snapshot) -> Result<(), CdpError> {
        // A frame in a process of its own has a session of its own.
        self.follow_apart(&self.session);
        // Which frames are the tab's, for what names only a frame.
        self.browser.connection.follow_frames(&self.session);
        for domain in [
            "Page.enable",
            "Network.enable",
            "Runtime.enable",
            "Log.enable",
        ] {
            self.call(domain, json!({})).await?;
        }
        self.call("Page.setLifecycleEventsEnabled", json!({ "enabled": true }))
            .await?;
        if self.drawn().is_none() {
            self.record_copies().await?;
        }
        // For picking an element: it has to be there before the page's React.
        let hook = json!({ "source": super::viewer::REACT_GRAB, "runImmediately": true });
        self.call("Page.addScriptToEvaluateOnNewDocument", hook)
            .await?;
        let pdfs = self.pdf_pattern().await?;
        self.hear_sign_in(pdfs).await?;
        if self.drawn().is_some() {
            self.intercept_when_asked();
        } else {
            // Its own picker would be on the server's screen.
            let intercept = json!({ "enabled": true });
            self.call("Page.setInterceptFileChooserDialog", intercept)
                .await?;
        }
        let tree = self.call("Page.getFrameTree", json!({})).await?;
        let mut nodes = vec![&tree["frameTree"]];
        while let Some(node) = nodes.pop() {
            if let Some(frame) = node["frame"]["id"].as_str() {
                self.browser.connection.saw_frame(frame, &self.session);
            }
            if let Some(children) = node["childFrames"].as_array() {
                nodes.extend(children);
            }
        }
        let frame = &tree["frameTree"]["frame"];
        {
            let mut state = self.lock();
            state.main_frame = frame["id"].as_str().unwrap_or_default().to_owned();
            if let Some(url) = frame["url"].as_str()
                && url != "about:blank"
            {
                url.clone_into(&mut state.url);
            }
        }
        // Keys reach a tab that is not the frontmost one.
        self.call(
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        )
        .await?;
        if self.drawn().is_some() {
            return self.set_up_drawn(snapshot).await;
        }
        let grant = self.browser.connection.send(
            BROWSER,
            "Browser.grantPermissions",
            profiles::permissions(self.context.as_ref().map(|context| context.id.as_str())),
        );
        if let Err(error) = grant.await {
            tracing::warn!(%error, "the preview's permissions were not granted");
        }
        if let Some(identity) = chrome::identity(&self.browser.product, &self.browser.user_agent) {
            self.call("Emulation.setUserAgentOverride", identity)
                .await?;
        }
        self.apply_viewport().await?;
        self.apply_rendering(snapshot.color_scheme, snapshot.zoom_factor)
            .await
    }

    /// What is left of [`Tab::set_up`] for a page the app draws: it has a size,
    /// a zoom, permissions and a name of its own.
    async fn set_up_drawn(&self, snapshot: &Snapshot) -> Result<(), CdpError> {
        self.apply_rendering(snapshot.color_scheme, None).await?;
        self.read_size().await;
        Ok(())
    }

    /// The page the app draws may have got another size.
    fn resized(self: &Arc<Self>) {
        if self.drawn().is_none() {
            return;
        }
        self.size_stale.store(true, Ordering::SeqCst);
        // One that waits its turn reads what is there then.
        if self.size_asked.swap(true, Ordering::SeqCst) {
            return;
        }
        let tab = Arc::clone(self);
        tokio::spawn(async move {
            tab.read_size().await;
            if tab.lock().drawn_size.is_some() {
                tab.broadcast(&tab.viewport_message());
            }
        });
    }

    /// Reads the size of a page the app draws, if it may have changed. In a
    /// world of its own, so that no script of the page says another.
    pub(crate) async fn read_size(&self) {
        let _turn = self.sizing.lock().await;
        self.size_asked.store(false, Ordering::SeqCst);
        // A dialog holds the page's scripts; its end asks again.
        if self.lock().dialog.is_some() || !self.size_stale.swap(false, Ordering::SeqCst) {
            return;
        }
        let read = async {
            let tree = self.call("Page.getFrameTree", json!({})).await?;
            let world = json!({
                "frameId": tree["frameTree"]["frame"]["id"],
                "worldName": SIZE_WORLD,
            });
            let world = self.call("Page.createIsolatedWorld", world).await?;
            let ask = json!({
                "expression": "({ width: innerWidth, height: innerHeight })",
                "contextId": world["executionContextId"],
                "returnByValue": true,
            });
            self.call("Runtime.evaluate", ask).await
        };
        let answer = timeout(&*self.clock, SIZE_READ, read).await;
        let size = answer.and_then(Result::ok).and_then(|answer| {
            let size = &answer["result"]["value"];
            let side = |name: &str| {
                let side = size[name]
                    .as_u64()
                    .and_then(|side| u32::try_from(side).ok());
                side.filter(|side| *side > 0)
            };
            Some((side("width")?, side("height")?))
        });
        match size {
            Some(size) => self.lock().drawn_size = Some(size),
            // Asked again when it is needed next.
            None => self.size_stale.store(true, Ordering::SeqCst),
        }
    }

    /// The size a status tells: none for a page of the app that never said.
    pub(crate) fn known_size(&self) -> Option<(u32, u32)> {
        match self.drawn() {
            Some(_) => self.lock().drawn_size,
            None => Some(self.layout_size()),
        }
    }

    /// The size pages lay out in: the viewport over the zoom.
    pub(crate) fn layout_size(&self) -> (u32, u32) {
        let state = self.lock();
        if self.drawn().is_some() {
            return state.drawn_size.unwrap_or(UNATTACHED_SIZE);
        }
        let (width, height) = state
            .setting
            .size()
            .or(state.fill)
            .unwrap_or(UNATTACHED_SIZE);
        let zoom = state.zoom;
        let scaled = |side: u32| {
            // Both are small and positive.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let side = (f64::from(side) / zoom).round() as u32;
            side.max(1)
        };
        (scaled(width), scaled(height))
    }

    pub(crate) fn device_scale(&self) -> f64 {
        RENDER_SCALE * self.lock().zoom
    }

    async fn apply_viewport(&self) -> Result<(), CdpError> {
        if let Some(drawn) = self.drawn() {
            // The app sizes its page itself.
            let state = self.lock();
            drawn.viewer_size(state.fill.filter(|_| state.setting == Viewport::Fill));
            return Ok(());
        }
        let (width, height) = self.layout_size();
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": width,
                "height": height,
                "deviceScaleFactor": self.device_scale(),
                "mobile": false,
                "screenWidth": width,
                "screenHeight": height,
            }),
        )
        .await?;
        self.broadcast(&self.viewport_message());
        Ok(())
    }

    pub(crate) fn viewport_message(&self) -> Value {
        let (width, height) = self.layout_size();
        json!({ "type": "viewport", "width": width, "height": height })
    }

    /// The viewport of the session, or the size a viewer asked for when it
    /// fills the panel.
    pub(crate) async fn set_viewport(&self, setting: Viewport) -> Result<(), CdpError> {
        self.lock().setting = setting;
        self.apply_viewport().await
    }

    /// A viewer's panel has this size.
    pub(crate) async fn set_fill_size(&self, width: u32, height: u32) -> Result<(), CdpError> {
        {
            let mut state = self.lock();
            let changed = state.fill != Some((width, height));
            state.fill = Some((width, height));
            if !changed || state.setting != Viewport::Fill {
                return Ok(());
            }
        }
        self.apply_viewport().await
    }

    pub(crate) async fn apply_rendering(
        &self,
        color_scheme: Option<ColorScheme>,
        zoom: Option<f64>,
    ) -> Result<(), CdpError> {
        let color_scheme = color_scheme.unwrap_or_default();
        // The app zooms its page itself.
        let zoom = zoom.filter(|_| self.drawn().is_none()).unwrap_or(1.0);
        let (scheme_changed, zoom_changed) = {
            let mut state = self.lock();
            let changed = (state.color_scheme != color_scheme, state.zoom != zoom);
            state.color_scheme = color_scheme;
            state.zoom = zoom;
            changed
        };
        if scheme_changed {
            let media = media(color_scheme);
            for apart in self.frames_apart() {
                self.tell_in(&apart.session, "Emulation.setEmulatedMedia", media.clone());
            }
            self.call("Emulation.setEmulatedMedia", media).await?;
        }
        if zoom_changed {
            self.apply_viewport().await?;
        }
        Ok(())
    }

    pub(crate) async fn navigate(&self, url: &str) -> Result<Navigated, CdpError> {
        self.lock().stopped = false;
        let answer = self.call("Page.navigate", json!({ "url": url })).await?;
        let text = |key: &str| {
            answer[key]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        Ok(Navigated {
            loader: text("loaderId"),
            error: text("errorText"),
            download: answer["isDownload"] == true,
        })
    }

    /// The load of the address the session opened with, which is begun once.
    pub(crate) async fn initial_load(&self) -> Result<Navigated, String> {
        let load = || async {
            match &self.initial_url {
                Some(url) => self.navigate(url).await.map_err(|error| error.to_string()),
                None => Ok(Navigated::default()),
            }
        };
        self.initial.get_or_init(load).await.clone()
    }

    /// Waits until the document of `loader`, or one that replaced it, got to
    /// `stage` (`DOMContentLoaded` or `load`). No longer than `limit`.
    pub(crate) async fn wait_for(&self, loader: Option<&str>, stage: &str, limit: Duration) {
        let Some(loader) = loader else { return };
        let mut changes = self.changed.subscribe();
        let reached = async {
            loop {
                {
                    let state = self.lock();
                    let from = state.marks.iter().position(|(seen, _)| seen == loader);
                    if let Some(from) = from
                        && (state.load_error.is_some()
                            || state.marks.iter().skip(from).any(|(_, name)| name == stage))
                    {
                        return;
                    }
                }
                if changes.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            _ = timeout(&*self.clock, limit, reached) => {}
            () = self.gone.cancelled() => {}
        }
    }

    /// Waits until the load that the app has begun itself is over, for a new
    /// tab. No longer than `limit`.
    pub(crate) async fn wait_for_the_apps(&self, limit: Duration) {
        let mut changes = self.changed.subscribe();
        let over = async {
            loop {
                {
                    let state = self.lock();
                    // A failure is told before its page is there. What began before this
                    // listened is known by its end alone.
                    let has_failed = state.url.starts_with("chrome-error://");
                    let is_whole = state.load_error.is_none() || has_failed;
                    let has_begun = state.generation > 0 || state.arrived || has_failed;
                    if has_begun && !state.loading && is_whole {
                        return;
                    }
                }
                if changes.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            _ = timeout(&*self.clock, limit, over) => {}
            () = self.gone.cancelled() => {}
        }
    }

    /// Waits until the browser's error page is up, after a failed navigation.
    pub(crate) async fn wait_for_error_page(&self, limit: Duration) {
        let mut changes = self.changed.subscribe();
        let up = async {
            while !self.url().starts_with("chrome-error://") {
                if changes.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            _ = timeout(&*self.clock, limit, up) => {}
            () = self.gone.cancelled() => {}
        }
    }

    fn terminate_script(&self) {
        // On its way before anything that follows: the browser holds a
        // terminate back once a navigation is under way.
        let answer =
            self.browser
                .connection
                .send(&self.session, "Runtime.terminateExecution", json!({}));
        // Not waited for: a renderer held by something else may never answer.
        tokio::spawn(answer);
    }

    /// Stops a script that holds the page, before the page is sent elsewhere.
    pub(crate) async fn leave_busy_page(self: &Arc<Self>, budget: Duration) {
        if self.lock().dialog.is_some() {
            return;
        }
        let probe = self.call("Runtime.evaluate", json!({ "expression": "0" }));
        if timeout(&*self.clock, budget.min(PROBE), probe)
            .await
            .is_none()
        {
            self.terminate_script();
        }
    }

    /// Runs a script of an agent's.
    pub(crate) async fn evaluate(
        self: &Arc<Self>,
        expression: &str,
        await_promise: bool,
        limit_ms: u64,
    ) -> Result<Value, HostError> {
        let params = json!({
            "expression": expression,
            "awaitPromise": await_promise,
            "returnByValue": true,
        });
        let run = async {
            let classic = self.call("Runtime.evaluate", params.clone()).await?;
            let failure = &classic["exceptionDetails"];
            // What the parser rejects ran nothing. The console's mode allows
            // `await` at the top level.
            let unparsed = failure["exception"]["className"] == "SyntaxError"
                && failure.get("scriptId").is_some()
                && failure.get("stackTrace").is_none();
            if unparsed && expression.contains("await") {
                let mut again = params.clone();
                again["replMode"] = true.into();
                self.call("Runtime.evaluate", again).await
            } else {
                Ok(classic)
            }
        };
        let answered = timeout(&*self.clock, Duration::from_millis(limit_ms), run).await;
        let Some(answered) = answered else {
            self.terminate_script();
            return Err(HostError {
                tag: "PreviewAutomationTimeoutError".to_owned(),
                message: format!("Evaluation did not finish within {limit_ms}ms and was stopped."),
                detail: None,
            });
        };
        let answered = answered.map_err(HostError::execution)?;
        if let Some(failure) = answered.get("exceptionDetails") {
            let described = failure["exception"]["description"]
                .as_str()
                .or_else(|| failure["text"].as_str());
            return Err(HostError::execution(described.unwrap_or_default()));
        }
        let result = &answered["result"];
        let value = match result.get("value") {
            Some(value) => value.clone(),
            None => result.get("description").cloned().unwrap_or(Value::Null),
        };
        let size = talia_json::stringify(&value).len();
        if size > MAX_EVALUATION_BYTES {
            return Err(HostError::too_large(
                format!("Evaluation result is {size} bytes; the limit is {MAX_EVALUATION_BYTES}."),
                MAX_EVALUATION_BYTES,
            ));
        }
        Ok(value)
    }

    /// The address of the main frame.
    pub(crate) fn url(&self) -> String {
        self.lock().url.clone()
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.lock().loading
    }

    /// Why the tab shows the browser's error page, if it does.
    pub(crate) fn load_error(&self) -> Option<NavStatus> {
        let state = self.lock();
        if state.crash.is_some() {
            return state.crash.clone();
        }
        if !state.url.starts_with("chrome-error://") {
            return None;
        }
        // What the app saw before it was asked, until the page goes anywhere.
        let before = || {
            let failure = self.drawn()?.load_failure()?;
            Some(NavStatus::LoadFailed {
                url: text::without_data_payload(&failure.url),
                title: String::new(),
                code: failure.code,
                description: failure.description,
                download: None,
            })
        };
        match &state.load_error {
            None if state.generation == 0 => before(),
            known => known.clone(),
        }
    }

    /// Whether the last load of a tab in the app failed. Chromium has a page of
    /// its own then. The app has the page before, below what it says of the
    /// failure, and nothing is to be read or done there.
    pub(crate) fn has_failed(&self) -> bool {
        self.drawn().is_some() && self.lock().url.starts_with("chrome-error://")
    }

    pub(crate) fn setting(&self) -> Viewport {
        self.lock().setting.clone()
    }

    /// A tab a person opened not to be shown, such as the page of a file. It
    /// is nobody's but its viewer's: no agent's, it opens no tab, and it ends
    /// when nobody watches.
    pub(crate) fn private(&self) -> bool {
        self.private
    }

    pub(crate) fn used_at(&self) -> i64 {
        self.used_at.load(Ordering::Relaxed)
    }

    pub(crate) fn mark_used(&self) {
        self.used_at
            .store(self.clock.now_millis(), Ordering::Relaxed);
    }

    /// Waits for somebody to watch the tab, no longer than `limit`.
    pub(crate) async fn await_viewer(&self, limit: Duration) {
        let came = self.viewer_came.notified();
        if self.viewers().is_empty() {
            let _ = timeout(&*self.clock, limit, came).await;
        }
    }

    /// Back or forward one step, if there is one.
    pub(crate) async fn history(self: &Arc<Self>, delta: i64) -> Result<(), CdpError> {
        let history = self.call("Page.getNavigationHistory", json!({})).await?;
        let current = history["currentIndex"].as_i64().unwrap_or(0);
        if delta < 0 && !can_go_back(&history) {
            return Ok(());
        }
        let entry = usize::try_from(current + delta.signum())
            .ok()
            .and_then(|at| history["entries"].get(at))
            .and_then(|entry| entry["id"].as_i64());
        match entry {
            Some(entry) => {
                self.leave_busy_page(PROBE).await;
                self.call("Page.navigateToHistoryEntry", json!({ "entryId": entry }))
                    .await
                    .map(drop)
            }
            None => Ok(()),
        }
    }

    pub(crate) async fn reload(self: &Arc<Self>, ignore_cache: bool) -> Result<(), CdpError> {
        // The page that took over from a crashed one has nothing to reload.
        let crashed = match &self.lock().crash {
            Some(NavStatus::LoadFailed { url, .. }) => Some(url.clone()),
            _ => None,
        };
        if let Some(url) = crashed {
            // A sign-in holds the load until somebody answers.
            let loaded = self.unless_signing_in(self.navigate(&url)).await;
            return loaded.map_or(Ok(()), |loaded| loaded.map(drop));
        }
        self.leave_busy_page(PROBE).await;
        self.call("Page.reload", json!({ "ignoreCache": ignore_cache }))
            .await
            .map(drop)
    }

    pub(crate) async fn stop_loading(self: &Arc<Self>) -> Result<(), CdpError> {
        // Before the call: its failed request may be read before its answer.
        self.lock().stopped = true;
        self.call("Page.stopLoading", json!({})).await?;
        {
            let mut state = self.lock();
            if !state.loading {
                return Ok(());
            }
            state.loading = false;
            state.navigation = None;
            state.aborted = None;
        }
        self.settle().await;
        Ok(())
    }

    /// The page's title, or none while it cannot be asked.
    pub(crate) async fn page_title(&self) -> String {
        if self.lock().dialog.is_some() {
            return String::new();
        }
        let ask = self.call(
            "Runtime.evaluate",
            json!({ "expression": "document.title", "returnByValue": true }),
        );
        match timeout(&*self.clock, TITLE_TIMEOUT, ask).await {
            Some(Ok(answer)) => answer["result"]["value"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            _ => String::new(),
        }
    }

    /// Tells the session, unless it was told the same before.
    async fn report(&self, nav_status: NavStatus) {
        let generation = self.lock().generation;
        let history = self.call("Page.getNavigationHistory", json!({})).await.ok();
        let status = {
            let mut state = self.lock();
            if matches!(nav_status, NavStatus::Success { .. }) && state.generation != generation {
                return;
            }
            let (back, forward) = history.as_ref().map_or((false, false), |history| {
                let current = history["currentIndex"].as_i64().unwrap_or(0);
                let count = history["entries"].as_array().map_or(0, Vec::len);
                let count = i64::try_from(count).unwrap_or(0);
                (can_go_back(history), current < count - 1)
            });
            let status = Status {
                nav_status,
                can_go_back: back,
                can_go_forward: forward,
            };
            if state.last_report.as_ref() == Some(&status) {
                return;
            }
            state.last_report = Some(status.clone());
            status
        };
        // A closed session has nothing to be told.
        let _ = self
            .sessions
            .report_status(&self.thread_id, &self.tab_id, status, true);
    }

    async fn report_loaded(self: &Arc<Self>) {
        let (url, generation) = {
            let state = self.lock();
            (state.url.clone(), state.generation)
        };
        // Chromium's error page loads after the failure and must not clear it.
        if url.is_empty() || url == "about:blank" || url.starts_with("chrome-error://") {
            return;
        }
        let title = self.page_title().await;
        {
            let state = self.lock();
            if state.generation != generation
                || state.load_error.is_some()
                || state.loading
                || state.url != url
            {
                return;
            }
        }
        let title = text::title(&title).to_owned();
        self.report(NavStatus::Success {
            url: shown_url(&url),
            title: title.clone(),
        })
        .await;
        // Not waited for: the events of the page are read meanwhile.
        let tab = Arc::clone(self);
        tokio::spawn(async move { tab.watch_title(&title).await });
    }

    /// A title change fires no page event, so one watch in each document, in a
    /// world the page cannot reach, reports the next one.
    async fn watch_title(&self, title: &str) {
        if self.lock().dialog.is_some() {
            return;
        }
        let Ok(tree) = self.call("Page.getFrameTree", json!({})).await else {
            return;
        };
        let world = json!({
            "frameId": tree["frameTree"]["frame"]["id"],
            "worldName": TITLE_WORLD,
        });
        let Ok(world) = self.call("Page.createIsolatedWorld", world).await else {
            return;
        };
        let Some(context) = world["executionContextId"].as_i64() else {
            return;
        };
        let binding = json!({ "name": TITLE_BINDING, "executionContextName": TITLE_WORLD });
        if self.call("Runtime.addBinding", binding).await.is_err() {
            return;
        }
        let watch = (context, title.to_owned());
        {
            let mut state = self.lock();
            if state.title_watch.as_ref() == Some(&watch) {
                return;
            }
            state.title_watch = Some(watch.clone());
        }
        let expression = TITLE_CHANGE
            .replace("__limit__", &text::TITLE_MOST.to_string())
            .replace("__binding__", TITLE_BINDING)
            .replace("__reported__", &Value::from(title).to_string());
        let watching = self
            .call(
                "Runtime.evaluate",
                json!({ "contextId": context, "expression": expression }),
            )
            .await;
        if watching.map_or(true, |answer| answer.get("exceptionDetails").is_some()) {
            let mut state = self.lock();
            if state.title_watch.as_ref() == Some(&watch) {
                state.title_watch = None;
            }
        }
    }

    /// After a navigation that ended without a page.
    async fn settle(self: &Arc<Self>) {
        let url = self.lock().url.clone();
        if url.is_empty() || url == "about:blank" {
            self.report(NavStatus::Idle).await;
        } else {
            self.report_loaded().await;
        }
    }

    /// The page renamed itself, says the watch in its document `context`.
    async fn title_changed(self: &Arc<Self>, context: i64) {
        let settled = {
            let mut state = self.lock();
            if state.title_watch.as_ref().map(|watch| watch.0) != Some(context) {
                return;
            }
            state.title_watch = None;
            state.load_error.is_none()
        };
        if settled {
            self.report_loaded().await;
        }
    }

    /// Takes the page's events as they arrive. Reading some asks the page
    /// something, which a busy one is long to answer, so what must not wait
    /// for that is answered here and the rest is read in turn.
    async fn hear(
        self: Arc<Self>,
        mut events: mpsc::UnboundedReceiver<Event>,
        mut asked: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
        read: mpsc::UnboundedSender<Unread>,
    ) {
        loop {
            let unread = tokio::select! {
                biased;
                () = self.gone.cancelled() => return,
                event = events.recv() => match event {
                    Some(event) if event.method.starts_with("Target.") => {
                        self.heard_apart(&event);
                        continue;
                    }
                    // What a frame apart logs and asks for is recorded in its
                    // turn with the page's.
                    Some(event) if event.session != self.session => {
                        if !recorded(&event.method) {
                            self.heard_apart(&event);
                            continue;
                        }
                        Unread::Event(event)
                    }
                    Some(event) if self.at_once(&event.method, &event.params) => {
                        if event.method == "Page.javascriptDialogClosed" {
                            self.resized();
                        }
                        continue;
                    }
                    Some(event) => Unread::Event(event),
                    None => return,
                },
                // Only once nothing is left to take.
                Some(told) = asked.recv() => Unread::Asked(told),
            };
            if read.send(unread).is_err() {
                return;
            }
        }
    }

    /// What is done with an event without asking the page anything; false
    /// for one that is left to be read. A document's request is held until it
    /// is answered here. A sign-in is for one navigation and gives way to a
    /// dialog of the page, so those are heard here too, in their order.
    fn at_once(&self, method: &str, params: &Value) -> bool {
        match method {
            "Fetch.requestPaused" => {
                if !self.response_paused(params) {
                    self.request_paused(params);
                }
            }
            "Fetch.authRequired" => self.sign_in_asked(params),
            "Page.javascriptDialogOpening" => {
                self.abandon_sign_in(None);
                let dialog = Dialog {
                    id: self.uuids.v4(),
                    kind: params["type"].as_str().unwrap_or_default().to_owned(),
                    message: params["message"].as_str().unwrap_or_default().to_owned(),
                    default_value: params["defaultPrompt"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    auth: None,
                };
                self.lock().dialog = Some(dialog);
                self.broadcast_control();
            }
            "Page.javascriptDialogClosed" => {
                if self.dialog_closed() {
                    self.broadcast_control();
                }
            }
            "Network.requestWillBeSent" => {
                if let Some(navigation) = self.navigation_of(params) {
                    self.abandon_sign_in(Some(navigation));
                }
                return false;
            }
            _ => return false,
        }
        true
    }

    /// The navigation a `Network.requestWillBeSent` begins, if it is one of
    /// the tab's own document.
    fn navigation_of<'a>(&self, params: &'a Value) -> Option<&'a str> {
        let request = params["requestId"].as_str()?;
        let main = params["type"] == "Document"
            && self.is_main(&params["frameId"])
            && params["loaderId"].as_str() == Some(request);
        main.then_some(request)
    }

    async fn follow(self: Arc<Self>, mut unread: mpsc::UnboundedReceiver<Unread>) {
        loop {
            let next = tokio::select! {
                biased;
                () = self.gone.cancelled() => return,
                next = unread.recv() => next,
            };
            match next {
                Some(Unread::Event(event)) => self.receive(&event.method, &event.params).await,
                Some(Unread::Asked(told)) => {
                    let _ = told.send(());
                }
                None => return,
            }
        }
    }

    async fn receive(self: &Arc<Self>, method: &str, params: &Value) {
        let now = self.clock.now_millis();
        match method {
            "Runtime.bindingCalled" => {
                if params["name"] == TITLE_BINDING
                    && let Some(context) = params["executionContextId"].as_i64()
                {
                    self.title_changed(context).await;
                }
            }
            "Page.frameNavigated" => {
                let frame = &params["frame"];
                self.document_changed(&frame["id"]);
                if frame["parentId"].is_string() {
                    return;
                }
                self.navigating.send_replace(false);
                self.close_chooser(None);
                // The handle of an offered select died with its document.
                for viewer in self.viewers() {
                    viewer.withdraw_select_menu(self);
                }
                let loading = {
                    let mut state = self.lock();
                    state.main_frame = frame["id"].as_str().unwrap_or_default().to_owned();
                    let mut url = frame["url"].as_str().unwrap_or_default().to_owned();
                    url.push_str(frame["urlFragment"].as_str().unwrap_or_default());
                    state.url = url;
                    state.loading
                };
                if !loading {
                    self.report_loaded().await;
                }
            }
            "Page.frameDetached" => self.document_changed(&params["frameId"]),
            "Page.fileChooserOpened" => self.chooser_opened(params),
            "Input.dragIntercepted" => self.lock().drag = Some(params["data"].clone()),
            "Page.frameRequestedNavigation" => {
                if params["disposition"] == "currentTab" && self.is_main(&params["frameId"]) {
                    self.navigating.send_replace(true);
                }
            }
            // Also of a navigation that came to nothing.
            "Page.frameStoppedLoading" => {
                if self.is_main(&params["frameId"]) {
                    self.navigating.send_replace(false);
                }
            }
            "Page.navigatedWithinDocument" => {
                if self.is_main(&params["frameId"]) {
                    self.navigating.send_replace(false);
                }
                self.refs().end();
                let loading = {
                    let mut state = self.lock();
                    if params["frameId"].as_str() != Some(state.main_frame.as_str()) {
                        return;
                    }
                    state.url = params["url"].as_str().unwrap_or_default().to_owned();
                    state.loading
                };
                if !loading {
                    self.report_loaded().await;
                }
            }
            "Page.frameResized" => self.resized(),
            "Page.loadEventFired" => {
                self.resized();
                {
                    let mut state = self.lock();
                    (state.loading, state.arrived) = (false, true);
                }
                self.changed.send_replace(());
                self.report_loaded().await;
            }
            "Network.requestWillBeSent" => self.request_sent(params).await,
            "Network.responseReceived" => {
                let mut state = self.lock();
                let request = params["requestId"].as_str().unwrap_or_default();
                let method = state
                    .requests
                    .get(request)
                    .map_or_else(|| "GET".to_owned(), |(method, _)| method.clone());
                let entry = NetworkEntry {
                    url: text::without_data_payload(
                        params["response"]["url"].as_str().unwrap_or_default(),
                    ),
                    method,
                    status: params["response"]["status"].as_i64(),
                    failed: false,
                    error_text: None,
                    at: now,
                };
                push_bounded(&mut state.network, entry);
            }
            "Page.lifecycleEvent" => {
                {
                    let mut state = self.lock();
                    if params["frameId"].as_str() != Some(state.main_frame.as_str()) {
                        return;
                    }
                    if state.marks.len() == MARK_LIMIT {
                        state.marks.pop_front();
                    }
                    let text = |key: &str| params[key].as_str().unwrap_or_default().to_owned();
                    state.marks.push_back((text("loaderId"), text("name")));
                }
                self.changed.send_replace(());
            }
            "Network.loadingFailed" => {
                self.request_failed(params).await;
                self.changed.send_replace(());
            }
            "Network.loadingFinished" => {
                let request = params["requestId"].as_str().unwrap_or_default();
                self.lock().requests.remove(request);
            }
            "Runtime.consoleAPICalled" => {
                let words: Vec<String> = params["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(argument_text)
                    .collect();
                let level = match params["type"].as_str().unwrap_or_default() {
                    "warning" => "warn",
                    level => level,
                };
                let entry = ConsoleEntry {
                    level: level.to_owned(),
                    text: text::cut(&words.join(" "), 2_000).to_owned(),
                    at: now,
                };
                push_bounded(&mut self.lock().console, entry);
            }
            "Log.entryAdded" => {
                let logged = &params["entry"];
                let entry = ConsoleEntry {
                    level: logged["level"].as_str().unwrap_or_default().to_owned(),
                    text: text::cut(
                        &text::without_data_in(logged["text"].as_str().unwrap_or_default()),
                        2_000,
                    )
                    .to_owned(),
                    at: now,
                };
                push_bounded(&mut self.lock().console, entry);
            }
            _ => {}
        }
    }

    /// A frame has another document, or none: what was read of it is over.
    pub(super) fn document_changed(&self, frame: &Value) {
        self.refs().end();
        let frame = frame.as_str().unwrap_or_default();
        self.close_chooser(Some(frame));
        self.frames().forget(frame);
    }

    pub(crate) fn frames(&self) -> MutexGuard<'_, Frames> {
        self.frames.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn refs(&self) -> MutexGuard<'_, Refs> {
        self.refs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn actions(&self) -> MutexGuard<'_, Actions> {
        self.actions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The main frame's id, once a document was seen in it.
    pub(crate) fn main_frame(&self) -> Option<String> {
        let main = self.lock().main_frame.clone();
        (!main.is_empty()).then_some(main)
    }

    fn is_main(&self, frame: &Value) -> bool {
        frame.as_str() == Some(self.lock().main_frame.as_str())
    }

    /// Returns once the events that have arrived are read.
    pub(crate) async fn heard(&self) {
        let (told, answer) = oneshot::channel();
        if self.hearing.send(told).is_ok() {
            // Dropped when the tab closes.
            let _ = answer.await;
        }
    }

    /// Forgets what was asked for before an action that may ask the page to go
    /// elsewhere.
    pub(crate) fn expect_navigation(&self) {
        self.navigating.send_replace(false);
    }

    pub(crate) async fn until_still(&self) {
        let mut navigating = self.navigating.subscribe();
        // The sender is the tab's own.
        let _ = navigating.wait_for(|navigating| !*navigating).await;
    }

    pub(crate) fn recording(&self) -> MutexGuard<'_, Option<Recording>> {
        self.recording
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn take_drag(&self) -> Option<Value> {
        self.lock().drag.take()
    }

    async fn request_sent(&self, params: &Value) {
        let request = params["requestId"].as_str().unwrap_or_default();
        let url = format!(
            "{}{}",
            params["request"]["url"].as_str().unwrap_or_default(),
            params["request"]["urlFragment"]
                .as_str()
                .unwrap_or_default(),
        );
        let method = params["request"]["method"].as_str().unwrap_or("GET");
        let main = self.navigation_of(params).is_some();
        {
            let mut state = self.lock();
            // One whose end is never told would be held for good.
            if state.requests.len() >= 10 * ENTRY_LIMIT {
                state.requests.clear();
            }
            state
                .requests
                .insert(request.to_owned(), (method.to_owned(), url.clone()));
            if main {
                state.generation += 1;
                state.navigation = Some((request.to_owned(), url.clone()));
                state.aborted = None;
                state.downloads_before = self.kept.count();
                // A stop can be read before the first request it was for.
                state.stopped &= state.generation == 1;
                state.loading = true;
                state.load_error = None;
                state.crash = None;
            }
        }
        if main {
            self.report(NavStatus::Loading {
                url: shown_url(&url),
                title: String::new(),
            })
            .await;
        }
    }

    async fn request_failed(self: &Arc<Self>, params: &Value) {
        let request = params["requestId"].as_str().unwrap_or_default();
        let error_text = params["errorText"].as_str().unwrap_or_default();
        let outcome = {
            let mut state = self.lock();
            // Nothing is known of one that was never told of.
            if let Some((method, url)) = state.requests.remove(request) {
                let entry = NetworkEntry {
                    url: text::without_data_payload(&url),
                    method,
                    status: None,
                    failed: true,
                    error_text: Some(error_text.to_owned()),
                    at: self.clock.now_millis(),
                };
                push_bounded(&mut state.network, entry);
            }
            let navigation = state.navigation.as_ref();
            if navigation.is_none_or(|(id, _)| id != request) {
                return;
            }
            let url = state
                .navigation
                .take()
                .map(|(_, url)| url)
                .unwrap_or_default();
            state.loading = false;
            // An aborted navigation is a download or a stop. It leaves the page
            // that was there; a tab that had none says that it failed.
            let blank = state.url.is_empty() || state.url == "about:blank";
            if error_text.contains("ERR_ABORTED") && (state.stopped || !blank) {
                None
            } else if error_text.contains("ERR_ABORTED") {
                // A file saved from there since the load began is offered
                // with the failure.
                let asked = downloads::address(&url);
                if let Some(saved) = self.kept.newest_since(asked, state.downloads_before) {
                    Some(aborted(&url, Some(&saved)))
                } else {
                    // Most likely a download: the load waits for it.
                    state.loading = true;
                    let generation = state.generation;
                    state.aborted = Some((generation, url));
                    drop(state);
                    self.await_download(generation);
                    return;
                }
            } else {
                let (code, description) = net_error(error_text);
                let failed = NavStatus::LoadFailed {
                    url: shown_url(&url),
                    title: String::new(),
                    code,
                    description,
                    download: None,
                };
                state.load_error = Some(failed.clone());
                Some(failed)
            }
        };
        match outcome {
            Some(failed) => self.report(failed).await,
            None => self.settle().await,
        }
    }

    /// Gives the download a blank tab's load waits for `ABORTED_WAIT`.
    fn await_download(self: &Arc<Self>, generation: u64) {
        let tab = Arc::clone(self);
        tokio::spawn(async move {
            tokio::select! {
                () = tab.gone.cancelled() => {}
                () = tab.clock.sleep(ABORTED_WAIT) => tab.settle_aborted(generation, None).await,
            }
        });
    }

    /// Says that a blank tab's load failed, if it still waits, with the file
    /// that came instead.
    async fn settle_aborted(&self, generation: u64, saved: Option<&Saved>) {
        let url = {
            let mut state = self.lock();
            let waits = state.aborted.as_ref().map(|(waiting, _)| *waiting);
            if waits != Some(generation) || state.generation != generation {
                return;
            }
            state.loading = false;
            state.aborted.take().map(|(_, url)| url)
        };
        if let Some(url) = url {
            self.report(aborted(&url, saved)).await;
            self.changed.send_replace(());
        }
    }

    /// The load of a blank tab that waits for a download from `address`.
    fn waiting_for(&self, address: Address) -> Option<u64> {
        let state = self.lock();
        let (generation, url) = state.aborted.as_ref()?;
        (downloads::address(url) == address).then_some(*generation)
    }

    /// A download the tab began failed or was stopped.
    pub(crate) async fn download_failed(&self, address: Address) {
        if let Some(generation) = self.waiting_for(address) {
            self.settle_aborted(generation, None).await;
        }
    }

    /// Whether the address the tab was opened on turned out to be a file.
    pub(crate) fn opened_a_file(&self) -> bool {
        matches!(self.initial.get(), Some(Ok(loaded)) if loaded.download)
    }

    /// Whether what is at `url` is saved as a file, beside the `before` that the
    /// tab had, within `ABORTED_WAIT` and `limit`.
    pub(crate) async fn saves(&self, url: &str, before: u64, limit: Duration) -> bool {
        let mut changes = self.changed.subscribe();
        let asked = downloads::address(url);
        let comes = async {
            while self.kept.newest_since(asked, before).is_none() {
                if changes.changed().await.is_err() {
                    return false;
                }
            }
            true
        };
        tokio::select! {
            comes = timeout(&*self.clock, limit.min(ABORTED_WAIT), comes) => comes.unwrap_or(false),
            () = self.gone.cancelled() => false,
        }
    }

    /// Tells of a saved download: a blank tab that was sent to it shows it in
    /// place of a page, and otherwise whoever holds the tab is offered it.
    pub(crate) async fn offer_download(&self, saved: &Saved) {
        self.changed.send_replace(());
        if let Some(generation) = self.waiting_for(saved.address) {
            self.settle_aborted(generation, Some(saved)).await;
            return;
        }
        let opening = {
            let state = self.lock();
            let blank = state.url.is_empty() || state.url == "about:blank";
            let going = state.navigation.as_ref();
            blank && going.is_some_and(|(_, url)| downloads::address(url) == saved.address)
        };
        // Its failure, not read yet, finds the file itself.
        if opening {
            return;
        }
        let Some(holder) = self.control.viewer() else {
            return;
        };
        let message = json!({
            "type": "download",
            "id": saved.id,
            "fileName": saved.file_name,
            "sizeBytes": saved.size_bytes,
        });
        for viewer in self.viewers() {
            if viewer.id == holder {
                viewer.push(Output::Message(message.clone()));
            }
        }
    }

    pub(crate) fn dialog(&self) -> Option<Dialog> {
        self.lock().dialog.clone()
    }

    /// Shows a dialog, unless one is showing or the tab is closing.
    pub(super) fn show_dialog(&self, dialog: Dialog) -> bool {
        {
            let mut state = self.lock();
            if state.dialog.is_some() || self.gone.is_cancelled() {
                return false;
            }
            state.dialog = Some(dialog);
        }
        self.broadcast_control();
        self.changed.send_replace(());
        true
    }

    /// The page's dialog is gone; true if one was showing.
    pub(super) fn dialog_closed(&self) -> bool {
        let mut state = self.lock();
        let of_the_page = state
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.auth.is_none());
        if of_the_page {
            state.dialog = None;
        }
        of_the_page
    }

    /// Takes down the page's dialog `id`, which was answered.
    pub(super) fn dialog_answered(&self, id: &str) {
        let mut state = self.lock();
        if state.dialog.as_ref().is_some_and(|dialog| dialog.id == id) {
            state.dialog = None;
        }
    }

    /// Takes down the sign-in prompt, if one shows and is as `wanted`.
    pub(super) fn take_dialog_if(&self, wanted: impl Fn(&SignIn) -> bool) -> Option<SignIn> {
        let mut state = self.lock();
        let found = state
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.auth.as_ref())
            .is_some_and(wanted);
        if found {
            state.dialog.take()?.auth
        } else {
            None
        }
    }

    /// Told of each thing that may have changed where the page is.
    pub(super) fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub(crate) fn add_viewer(&self, viewer: Arc<Viewer>) {
        self.lock().viewers.push(viewer);
        self.viewer_came.notify_waiters();
    }

    pub(crate) fn remove_viewer(&self, id: &str) {
        let mut state = self.lock();
        state.viewers.retain(|viewer| viewer.id != id);
        // The page the app draws goes back to the app's size.
        if let Some(drawn) = self.drawn()
            && state.viewers.is_empty()
            && state.fill.take().is_some()
        {
            drawn.viewer_size(None);
        }
    }

    pub(crate) fn viewers(&self) -> Vec<Arc<Viewer>> {
        self.lock().viewers.clone()
    }

    pub(crate) fn broadcast(&self, message: &Value) {
        for viewer in self.viewers() {
            viewer.push(Output::Message(message.clone()));
        }
    }

    pub(crate) fn control_message(&self, viewer: &Viewer) -> Value {
        let holder = self.control.viewer();
        let controller = match holder {
            Some(id) if id == viewer.id => "you",
            Some(_) => "another-viewer",
            None if self.control.agent_id().is_some() => "agent",
            None => "unclaimed",
        };
        let dialog = self.dialog().map(|dialog| {
            let mut shown = dialog_status(&dialog);
            shown["dialogId"] = dialog.id.into();
            shown
        });
        json!({
            "type": "control",
            "canOperate": viewer.can_operate,
            "controller": controller,
            "generation": self.control.generation(),
            "dialog": dialog,
        })
    }

    pub(crate) fn broadcast_control(&self) {
        self.intercept_when_asked();
        for viewer in self.viewers() {
            viewer.push(Output::Message(self.control_message(&viewer)));
        }
    }

    /// The page's address, as a status gives it.
    pub(crate) fn address(&self) -> String {
        shown_url(&self.lock().url)
    }

    /// Has the viewers leave, to join the page that takes this one's place.
    pub(crate) fn hand_over(&self) {
        for viewer in self.viewers() {
            viewer.push(Output::Reconnect);
        }
    }

    /// Ends the page and tells its viewers.
    pub(crate) async fn close(&self) {
        self.control.close();
        self.gone.cancel();
        for viewer in self.viewers() {
            viewer.push(Output::Gone);
        }
        let recording = self.recording().take();
        let connection = &self.browser.connection;
        connection.forget(&self.session);
        self.forget_apart();
        let discarded = async {
            if let Some(recording) = recording {
                self.discard(recording).await;
            }
        };
        let closed = async {
            if self.drawn().is_some() {
                // The app closes its page when the session ends.
                self.browser.close().await;
                return;
            }
            let closing = connection.send(
                BROWSER,
                "Target.closeTarget",
                json!({ "targetId": self.target }),
            );
            let _ = closing.await;
            if let Some(context) = &self.context
                && context.pages.fetch_sub(1, Ordering::SeqCst) == 1
            {
                let disposing = connection.send(
                    BROWSER,
                    "Target.disposeBrowserContext",
                    json!({ "browserContextId": context.id }),
                );
                let _ = disposing.await;
            }
        };
        // Side by side: a recorder that hangs must not keep the page running.
        let closed = async { tokio::join!(discarded, closed) };
        // A browser that does not answer must not hold whoever closes the tab.
        let _ = timeout(&*self.clock, CLOSE_GRACE, closed).await;
    }

    pub(crate) fn console_entries(&self) -> Vec<ConsoleEntry> {
        self.lock().console.iter().cloned().collect()
    }

    pub(crate) fn network_entries(&self) -> Vec<NetworkEntry> {
        self.lock().network.iter().cloned().collect()
    }
}

/// A tab starts on `about:blank`; going back there would show a blank page
/// under the old address.
fn can_go_back(history: &Value) -> bool {
    let current = history["currentIndex"].as_i64().unwrap_or(0);
    current > 0 && !(current == 1 && history["entries"][0]["url"] == "about:blank")
}
