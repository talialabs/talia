//! The preview browser in the panel: the requests, and what their answers mean.
//!
//! The server draws the page in a headless browser of its own. [`stream`] is the socket that
//! brings its pictures and takes the pointer and the keys back, as the web app does in an ordinary
//! browser (`ServerBrowserSurface.tsx`, `serverBrowserStream.ts`). A tab that runs in this
//! computer's web engine is [`here`]: the server only knows where it is, as it does of the tabs of
//! upstream's desktop app (`runtime: "desktop"`).

pub mod door;
pub mod driver;
pub mod here;
pub mod history;
pub mod host;
pub mod marks;
pub mod rules;
pub mod stand_in;
pub mod stream;

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};

use crate::browser_extras::{self, Shown};
use crate::client::{Call, Follow};

pub use stream::{Paint, Seen, Watch};

/// Why a tab's page did not load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: i64,
    /// Chromium's name of it, such as `net::ERR_CONNECTION_REFUSED`.
    pub description: String,
}

/// One tab of a thread's browser, as the server keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tab {
    pub id: String,
    /// Empty while no address has been given to it.
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub failure: Option<Failure>,
    pub back: bool,
    pub forward: bool,
    /// An agent keeps some of its tabs to itself.
    pub hidden: bool,
    /// The last time somebody asked for this tab to be shown.
    pub reveal: Option<String>,
    /// Whether that asks to show it also over what is shown.
    pub forced: bool,
    /// Its size, colours and zoom, and the file it turned out to be.
    pub shown: Shown,
    /// It runs in this computer's web engine.
    pub here: bool,
    /// It did in this run of the server, or would have from its first look on.
    pub was_here: bool,
    /// The server says where its page is and has agents work in it, wherever it runs.
    pub is_servers: bool,
    /// An app on the server's computer may draw it ([`host`]): the server's browser never had it.
    for_app: bool,
    /// The tab whose page opened it.
    opener: Option<String>,
}

impl Tab {
    /// A tab of the server's browser, or one of `ours`. That of another computer has no page here.
    fn read(snapshot: &Value, ours: &HashSet<String>) -> Option<Self> {
        let here = snapshot["runtime"] == here::RUNTIME;
        let id = snapshot["tabId"].as_str()?;
        if !(snapshot["runtime"] == SERVER || here && ours.contains(id)) {
            return None;
        }
        let is_servers = snapshot["runtime"] == SERVER;
        // One that nobody is to see and no agent opened is a file's page.
        let is_of_a_file = snapshot["reveal"] == false && !snapshot["automationOwner"].is_string();
        let status = &snapshot["navStatus"];
        let words = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        Some(Self {
            id: id.to_owned(),
            here,
            was_here: here,
            is_servers,
            for_app: is_servers && snapshot["headless"] != true && !is_of_a_file,
            url: words(&status["url"]),
            title: words(&status["title"]),
            loading: status["_tag"] == "Loading",
            failure: (status["_tag"] == "LoadFailed").then(|| Failure {
                code: status["code"].as_i64().unwrap_or_default(),
                description: words(&status["description"]),
            }),
            back: snapshot["canGoBack"] == true,
            forward: snapshot["canGoForward"] == true,
            hidden: snapshot["reveal"] == false,
            reveal: snapshot["revealRequest"]["id"].as_str().map(str::to_owned),
            forced: snapshot["revealRequest"]["force"] == true,
            opener: snapshot["openerTabId"].as_str().map(str::to_owned),
            shown: Shown::read(snapshot),
        })
    }

    /// The server's own browser has its page, and what that is signed in to.
    #[must_use]
    pub fn is_of_servers_browser(&self) -> bool {
        self.is_servers && !self.for_app
    }

    /// What its tab in the panel says (`surfaceTabLabels.ts`).
    #[must_use]
    pub fn label(&self) -> String {
        if !self.title.trim().is_empty() {
            return self.title.clone();
        }
        host(&self.url).unwrap_or_else(|| "Browser".to_owned())
    }
}

/// The host of an address, with its port.
#[must_use]
pub fn host(address: &str) -> Option<String> {
    let url = url::Url::parse(address).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// Scheme, host and port, which a page cannot choose as it does its title. The address itself
/// where it has none, such as a `file:` one.
#[must_use]
pub fn origin(address: &str) -> String {
    match url::Url::parse(address) {
        Ok(url) if url.origin().is_tuple() => url.origin().ascii_serialization(),
        _ => address.to_owned(),
    }
}

/// The tabs of one thread: what `preview.list` said, kept by the events.
#[derive(Clone, Debug, Default)]
pub struct Tabs {
    /// In the order they were opened in.
    tabs: Vec<Tab>,
    /// Counts from the start of the server's run, which `epoch` names.
    epoch: String,
    revision: u64,
    /// The list has arrived: a tab that is missing from it is gone.
    pub listed: bool,
    /// The tabs of an earlier run of the server.
    lost: Vec<Tab>,
    /// What was known over the connection before a new sign-in, and of which run of the server: lost if that is over.
    before: Option<(String, Vec<Tab>)>,
    /// The tabs of this run of the server that this computer's web engine has.
    ours: HashSet<String>,
    /// This app draws the tabs of the server's that an app may draw.
    draws: bool,
    /// Where those that run are: what the server says of it is what they told it before.
    places: HashMap<String, here::Place>,
}

impl Tabs {
    /// What a new sign-in knows of the tabs that `old` had: none is there until the server lists it, but one that a restart
    /// took meanwhile is lost as over the same connection.
    #[must_use]
    pub fn signed_in_anew(old: Self) -> Self {
        let before = if old.epoch.is_empty() {
            old.before
        } else {
            Some((old.epoch, old.tabs))
        };
        Self {
            before,
            lost: old.lost,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn all(&self) -> &[Tab] {
        &self.tabs
    }

    #[must_use]
    pub fn get(&self, tab: &str) -> Option<&Tab> {
        self.tabs.iter().find(|one| one.id == tab)
    }

    /// A tab that a restart of the server took with it, once.
    pub fn take_lost(&mut self, tab: &str) -> Option<Tab> {
        let at = self.lost.iter().position(|one| one.id == tab)?;
        Some(self.lost.remove(at))
    }

    #[must_use]
    pub fn has_lost(&self, tab: &str) -> bool {
        self.lost.iter().any(|one| one.id == tab)
    }

    /// One that was taken out could not be opened again yet.
    pub fn stays_lost(&mut self, tab: Tab) {
        self.lost.push(tab);
    }

    /// Whether this app draws those of the server's tabs that an app may draw. One whose page runs
    /// here stays here.
    pub fn draws(&mut self, is: bool) {
        self.draws = is;
        self.settle();
    }

    fn settle(&mut self) {
        // What a page of the server's browser opens is there already, before the server says so.
        for at in 0..self.tabs.len() {
            let opener = self.tabs[at].opener.as_deref();
            let opener = opener.and_then(|id| self.get(id));
            if opener.is_some_and(Tab::is_of_servers_browser) {
                self.tabs[at].for_app = false;
            }
        }
        for tab in self.tabs.iter_mut().filter(|tab| tab.is_servers) {
            if !tab.for_app {
                self.places.remove(&tab.id);
            }
            tab.here = tab.for_app && (self.draws || self.places.contains_key(&tab.id));
            tab.was_here |= tab.here;
        }
    }

    /// The tabs from here on are those of the run `epoch` of the server. Each run counts the tabs
    /// of this computer from one again: those that are lost get names that no other has, which are
    /// given back behind the names they had.
    pub fn run_of(&mut self, epoch: &str) -> Vec<(String, String)> {
        if self.epoch == epoch || epoch.is_empty() {
            return Vec::new();
        }
        let before = std::mem::replace(&mut self.epoch, epoch.to_owned());
        // Nothing was said of the run yet: what was opened is of this one.
        if before.is_empty() {
            return match self.before.take() {
                Some((before, tabs)) if before != epoch => self.lose(&before, tabs),
                _ => Vec::new(),
            };
        }
        self.ours.clear();
        self.places.clear();
        self.revision = 0;
        let tabs = std::mem::take(&mut self.tabs);
        self.lose(&before, tabs)
    }

    fn lose(&mut self, epoch: &str, mut tabs: Vec<Tab>) -> Vec<(String, String)> {
        let mut names = Vec::new();
        for tab in &mut tabs {
            if tab.here {
                let name = format!("{}@{epoch}", tab.id);
                let had = std::mem::replace(&mut tab.id, name.clone());
                // A new tab can have that already, and what goes by it.
                if self.get(&had).is_none() {
                    names.push((had, name));
                }
            }
        }
        self.lost.append(&mut tabs);
        names
    }

    /// The run of the server that the tabs are of; empty while it has said nothing.
    #[must_use]
    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    /// The tab runs at `place`, or not any more.
    pub fn runs_at(&mut self, tab: &str, place: Option<here::Place>) {
        match place {
            Some(place) => self.places.insert(tab.to_owned(), place),
            None => self.places.remove(tab),
        };
        self.settle();
        self.place(tab);
    }

    fn place(&mut self, tab: &str) {
        if let Some(place) = self.places.get(tab)
            && let Some(tab) = self.tabs.iter_mut().find(|one| one.id == tab)
        {
            place.clone().put(tab);
        }
    }

    /// The answer of `preview.list`. `kept` are the tabs that this computer's web engine had in that
    /// run of the server when the app was last open.
    pub fn list(&mut self, answer: &Value, kept: impl IntoIterator<Item = String>) {
        let epoch = answer["serverEpoch"].as_str().unwrap_or_default();
        let revision = answer["revision"].as_u64().unwrap_or_default();
        // An event that came meanwhile is newer than this list.
        if self.epoch == epoch && self.revision > revision {
            self.listed = true;
            return;
        }
        let sessions = answer["sessions"].as_array().map_or(&[][..], Vec::as_slice);
        self.run_of(epoch);
        self.ours.extend(kept);
        let ours = &self.ours;
        self.tabs = { sessions.iter() }
            .filter_map(|one| Tab::read(one, ours))
            .collect();
        self.settle();
        for tab in self.places.keys().cloned().collect::<Vec<_>>() {
            self.place(&tab);
        }
        self.revision = revision;
        self.listed = true;
    }

    /// The answer of `preview.open`: the tab is there, whether or not its event has come.
    pub fn opened(&mut self, snapshot: &Value) {
        // Only this app gets the answer: the tab is its own.
        if snapshot["runtime"] == here::RUNTIME
            && let Some(tab) = snapshot["tabId"].as_str()
        {
            self.ours.insert(tab.to_owned());
        }
        if let Some(tab) = Tab::read(snapshot, &self.ours)
            && self.get(&tab.id).is_none()
        {
            self.tabs.push(tab);
            self.settle();
        }
    }

    /// One item of `subscribePreviewEvents` of this thread.
    pub fn apply(&mut self, event: &Value) {
        let epoch = event["serverEpoch"].as_str().unwrap_or_default();
        let revision = event["revision"].as_u64().unwrap_or_default();
        if self.epoch == epoch && revision <= self.revision {
            return;
        }
        self.run_of(epoch);
        self.revision = revision;
        let id = event["tabId"].as_str().unwrap_or_default();
        let at = self.tabs.iter().position(|one| one.id == id);
        match event["type"].as_str() {
            Some("closed") => {
                self.ours.remove(id);
                self.places.remove(id);
                if let Some(at) = at {
                    self.tabs.remove(at);
                }
            }
            Some("failed") => {
                if let Some(tab) = at.map(|at| &mut self.tabs[at]) {
                    let words = |name: &str| event[name].as_str().unwrap_or_default().to_owned();
                    tab.url = words("url");
                    tab.title = words("title");
                    tab.loading = false;
                    tab.failure = Some(Failure {
                        code: event["code"].as_i64().unwrap_or_default(),
                        description: words("description"),
                    });
                    tab.shown.download = browser_extras::file(&event["download"]);
                    tab.back = event["canGoBack"] == true;
                    tab.forward = event["canGoForward"] == true;
                }
            }
            _ => {
                if let Some(tab) = Tab::read(&event["snapshot"], &self.ours) {
                    match at {
                        Some(at) => self.tabs[at] = tab,
                        None => self.tabs.push(tab),
                    }
                    self.settle();
                }
            }
        }
        self.place(id);
    }
}

/// A server that listens on the machine of talia's server (`DiscoveredLocalServer`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalServer {
    pub host: String,
    pub port: u16,
    pub url: String,
    pub process: Option<String>,
    pub pid: Option<u32>,
    /// The thread whose terminal started it.
    pub terminal_thread: Option<String>,
    /// The thread whose agent started it.
    pub agent_thread: Option<String>,
}

impl LocalServer {
    #[must_use]
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// A terminal or the agent of this thread started it.
    #[must_use]
    pub fn of(&self, thread: &str) -> bool {
        let starters = [&self.terminal_thread, &self.agent_thread];
        starters.iter().any(|one| one.as_deref() == Some(thread))
    }
}

/// One item of `subscribeDiscoveredLocalServers`, lowest port first.
#[must_use]
pub fn local_servers(item: &Value) -> Vec<LocalServer> {
    let list = item["servers"].as_array().map_or(&[][..], Vec::as_slice);
    let mut servers: BTreeMap<(u16, String), LocalServer> = BTreeMap::new();
    for one in list {
        let (Some(host), Some(port), Some(url)) = (
            one["host"].as_str(),
            one["port"].as_u64().and_then(|port| port.try_into().ok()),
            one["url"].as_str(),
        ) else {
            continue;
        };
        let server = LocalServer {
            host: host.to_owned(),
            port,
            url: url.to_owned(),
            process: one["processName"].as_str().map(str::to_owned),
            pid: one["pid"].as_u64().and_then(|pid| pid.try_into().ok()),
            terminal_thread: one["terminal"]["threadId"].as_str().map(str::to_owned),
            agent_thread: one["agent"]["threadId"].as_str().map(str::to_owned),
        };
        servers.insert((port, host.to_owned()), server);
    }
    servers.into_values().collect()
}

/// Ends the server that the process `pid` runs on this port.
#[must_use]
pub fn stop_local_server(pid: u32, port: u16) -> Call {
    Call::change("preview.stopLocalServer", json!({"pid": pid, "port": port}))
}

/// Why a server was not stopped, in the web app's words; none for another failure.
#[must_use]
pub fn not_stopped(error: &str) -> Option<&'static str> {
    let error: Value = serde_json::from_str(error).ok()?;
    if error["_tag"] != "PreviewStopLocalServerError" {
        return None;
    }
    Some(match error["reason"].as_str()? {
        "not-found" => "This server is no longer running.",
        "shared-group" => {
            "This server shares a process group with talia, an agent, or a terminal shell, \
             so it can't be stopped on its own."
        }
        "unsupported" => "Stopping servers is not supported on this environment's platform.",
        "signal-failed" => "The server's processes could not be signaled.",
        _ => return None,
    })
}

/// The `runtime` of a tab whose page the server draws.
const SERVER: &str = "server";

/// A new tab of a thread's browser, on an address or blank.
#[must_use]
pub fn open(thread: &str, url: Option<&str>) -> Call {
    let mut payload = json!({
        "threadId": thread,
        "viewport": {"_tag": "fill"},
        "runtime": SERVER,
    });
    if let Some(url) = url {
        payload["url"] = url.into();
    }
    Call::change("preview.open", payload)
}

#[must_use]
pub fn close(thread: &str, tab: &str) -> Call {
    Call::change("preview.close", json!({"threadId": thread, "tabId": tab}))
}

#[must_use]
pub fn list(thread: &str) -> Call {
    Call::read("preview.list", json!({ "threadId": thread }))
}

#[must_use]
pub fn follow_events() -> Follow {
    Follow::retrying("subscribePreviewEvents", json!({}))
}

#[must_use]
pub fn follow_local_servers() -> Follow {
    Follow::always("subscribeDiscoveredLocalServers", json!({}))
}

/// The path of a tab's socket. `most` is the largest picture wanted, in device pixels.
#[must_use]
pub fn path(thread: &str, tab: &str, most: (u32, u32)) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("threadId", thread)
        .append_pair("tabId", tab)
        .append_pair("maxWidth", &most.0.to_string())
        .append_pair("maxHeight", &most.1.to_string())
        .finish();
    format!("/api/preview-stream/ws?{query}")
}

/// Who moves the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Controller {
    You,
    Agent,
    Another,
    Nobody,
}

/// A question of the page: `alert`, `confirm`, `prompt`, `beforeunload` or a sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub kind: String,
    pub message: String,
    pub default: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Control {
    /// This session may send input.
    pub operate: bool,
    pub controller: Controller,
    pub dialog: Option<Dialog>,
}

impl Control {
    /// `previewStreamControlLabel`.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self.controller {
            _ if !self.operate => "Read-only",
            Controller::You => "You have control",
            Controller::Agent => "Agent has control",
            Controller::Another => "Another viewer has control",
            Controller::Nobody => "Watching",
        }
    }

    #[must_use]
    pub fn yours(&self) -> bool {
        self.operate && self.controller == Controller::You
    }
}

/// A list the page asks a person to choose from, which the pictures do not show.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectMenu {
    pub id: String,
    /// Each with whether it cannot be chosen.
    pub options: Vec<(String, bool)>,
    pub selected: i64,
    /// Of the list's field, in the page's points.
    pub rect: [f64; 4],
}

/// What the socket says besides pictures.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// The page's size, in its points.
    Viewport(f64, f64),
    Control(Control),
    /// Where the agent's pointer went.
    Pointer {
        x: f64,
        y: f64,
        click: bool,
        sequence: u64,
    },
    /// The page opened another tab.
    Popup(String),
    /// What the page copied.
    Clipboard(String),
    Select(SelectMenu),
    SelectClosed,
    /// The page asks for files, which this app cannot give it yet.
    Files(bool),
    /// The server has begun picking, as asked; false for a server that picks one element only,
    /// which this app does not speak to. These are talia's own, not upstream's.
    Picking(bool),
    /// What is selected now, as the page tells of it.
    Selection(Value),
    /// All of the selection, to go with a message; none where picking cannot go on.
    Picked(Option<Value>),
    /// What a dragged box selected, or that it found no element.
    Boxed(Value),
    /// Whether a press of the eraser took an element away.
    Erased(Value),
    /// The server's browser cannot start, and why.
    Unavailable(String),
}

#[must_use]
pub fn said(message: &Value) -> Option<Said> {
    let words = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let number = |name: &str| message[name].as_f64();
    Some(match message["type"].as_str()? {
        "viewport" => Said::Viewport(number("width")?, number("height")?),
        "control" => {
            let dialog = &message["dialog"];
            Said::Control(Control {
                operate: message["canOperate"] == true,
                controller: match message["controller"].as_str()? {
                    "you" => Controller::You,
                    "agent" => Controller::Agent,
                    "another-viewer" => Controller::Another,
                    _ => Controller::Nobody,
                },
                dialog: dialog["type"].as_str().map(|kind| Dialog {
                    kind: kind.to_owned(),
                    message: words(&dialog["message"]),
                    default: words(&dialog["defaultValue"]),
                }),
            })
        }
        "pointer" => Said::Pointer {
            x: number("x")?,
            y: number("y")?,
            click: message["phase"] == "click",
            sequence: message["sequence"].as_u64().unwrap_or_default(),
        },
        "popup" => Said::Popup(words(&message["tabId"])),
        "clipboard" => Said::Clipboard(words(&message["text"])),
        "selectMenu" => Said::Select(SelectMenu {
            id: words(&message["id"]),
            options: message["options"]
                .as_array()?
                .iter()
                .map(|one| (words(&one["label"]), one["disabled"] == true))
                .collect(),
            selected: message["selectedIndex"].as_i64()?,
            rect: [
                number("x")?,
                number("y")?,
                number("width")?,
                number("height")?,
            ],
        }),
        "picking" => Said::Picking(message["many"] == true),
        "selection" => Said::Selection(message.clone()),
        "picked" => Said::Picked(message["elements"].is_array().then(|| message.clone())),
        "boxed" => Said::Boxed(message.clone()),
        "erased" => Said::Erased(message.clone()),
        "selectMenuClosed" => Said::SelectClosed,
        "fileChooser" => Said::Files(true),
        "fileChooserClosed" => Said::Files(false),
        "unavailable" => {
            let why = words(&message["message"]);
            Said::Unavailable(crate::own_words::said(&why).into_owned())
        }
        _ => return None,
    })
}

/// The keys held, as the DevTools protocol counts them.
#[must_use]
pub fn modifiers(alt: bool, ctrl: bool, meta: bool, shift: bool) -> u8 {
    u8::from(alt) | u8::from(ctrl) << 1 | u8::from(meta) << 2 | u8::from(shift) << 3
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    None,
    Left,
    Middle,
    Right,
}

impl Button {
    fn word(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }

    /// Its bit among the buttons held down.
    #[must_use]
    pub fn bit(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Move,
    Down,
    Up,
}

/// A pointer event, at a point of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mouse {
    pub act: Act,
    pub at: (f64, f64),
    pub button: Button,
    /// The bits of the buttons held down.
    pub held: u8,
    pub clicks: u32,
    pub modifiers: u8,
    /// Sent while an element is being picked: the server never hands it to the page.
    pub picking: bool,
}

/// What goes to the socket.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Mouse(Mouse),
    /// The page is moved by this much, down and right for positive numbers.
    Wheel {
        at: (f64, f64),
        by: (f64, f64),
        modifiers: u8,
    },
    Key {
        down: bool,
        key: String,
        code: String,
        key_code: u32,
        /// What it types.
        text: Option<String>,
        modifiers: u8,
    },
    Text(String),
    /// The room the page has, in points: it takes this size.
    Resize(u32, u32),
    /// The largest picture wanted, in device pixels.
    FrameCap(u32, u32),
    Navigate(String),
    Back,
    Forward,
    Reload,
    Stop,
    TakeControl,
    ReleaseControl,
    /// Starts or ends picking an element of the page.
    Pick(bool),
    /// The answer to a [`Dialog`].
    Dialog {
        accept: bool,
        text: Option<String>,
    },
    Select {
        id: String,
        index: usize,
    },
}

impl Input {
    /// Whether it is taken while somebody else moves the page.
    #[must_use]
    pub fn without_control(&self) -> bool {
        // Ending one's own picking puts the page back, whoever holds it by then.
        matches!(
            self,
            Self::TakeControl | Self::FrameCap(..) | Self::Pick(false)
        )
    }

    #[must_use]
    pub fn message(&self) -> String {
        let mut value = match self {
            Self::Mouse(mouse) => json!({
                "type": "mouse",
                "action": match mouse.act { Act::Move => "move", Act::Down => "down", Act::Up => "up" },
                "x": mouse.at.0, "y": mouse.at.1,
                "button": mouse.button.word(),
                "buttons": mouse.held,
                "clickCount": mouse.clicks,
                "modifiers": mouse.modifiers,
            }),
            Self::Wheel { at, by, modifiers } => json!({
                "type": "wheel", "x": at.0, "y": at.1,
                "deltaX": by.0, "deltaY": by.1, "modifiers": modifiers,
            }),
            Self::Key {
                down,
                key,
                code,
                key_code,
                text,
                modifiers,
            } => {
                let mut value = json!({
                    "type": "key",
                    "action": if *down { "down" } else { "up" },
                    "key": key, "code": code, "keyCode": key_code,
                    "modifiers": modifiers,
                });
                if let Some(text) = text {
                    value["text"] = text.as_str().into();
                }
                value
            }
            Self::Text(text) => json!({"type": "text", "text": text}),
            Self::Resize(width, height) => {
                json!({"type": "resize", "width": width, "height": height})
            }
            Self::FrameCap(width, height) => {
                json!({"type": "frameCap", "maxWidth": width, "maxHeight": height})
            }
            Self::Navigate(url) => json!({"type": "navigate", "url": url}),
            Self::Back => json!({"type": "history", "delta": -1}),
            Self::Forward => json!({"type": "history", "delta": 1}),
            Self::Reload => json!({"type": "reload"}),
            Self::Stop => json!({"type": "stopLoading"}),
            Self::TakeControl => json!({"type": "takeControl"}),
            Self::ReleaseControl => json!({"type": "releaseControl"}),
            Self::Pick(on) => json!({"type": "pick", "on": on}),
            Self::Dialog { accept, text } => {
                let mut value = json!({"type": "dialog", "accept": accept});
                if let Some(text) = text {
                    value["promptText"] = text.as_str().into();
                }
                value
            }
            Self::Select { id, index } => {
                json!({"type": "selectMenu", "id": id, "index": index})
            }
        };
        // talia's own field, only where it says something.
        if matches!(self, Self::Mouse(mouse) if mouse.picking) {
            value["picking"] = true.into();
        }
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(id: &str, status: Value) -> Value {
        json!({
            "threadId": "one", "tabId": id, "runtime": "server", "navStatus": status,
            "canGoBack": false, "canGoForward": false,
        })
    }

    fn event(kind: &str, id: &str, revision: u64, snapshot: Value) -> Value {
        json!({
            "type": kind, "threadId": "one", "tabId": id, "serverEpoch": "run",
            "revision": revision, "snapshot": snapshot,
        })
    }

    #[test]
    fn tabs_follow_the_events_and_skip_what_the_list_already_had() {
        let idle = json!({"_tag": "Idle"});
        let mut tabs = Tabs::default();
        let answer = json!({
            "serverEpoch": "run", "revision": 5,
            "sessions": [
                snapshot("tab_1", idle.clone()),
                {"tabId": "desktop", "runtime": "desktop", "navStatus": idle},
            ],
        });
        tabs.list(&answer, []);
        assert_eq!(
            tabs.all().len(),
            1,
            "a tab of another computer has no page here"
        );
        assert_eq!(tabs.all()[0].label(), "Browser");

        let loaded = json!({"_tag": "Success", "url": "http://localhost:5173/", "title": ""});
        tabs.apply(&event(
            "navigated",
            "tab_1",
            4,
            snapshot("tab_1", loaded.clone()),
        ));
        assert_eq!(tabs.all()[0].url, "", "older than the list");
        tabs.apply(&event("navigated", "tab_1", 6, snapshot("tab_1", loaded)));
        assert_eq!(tabs.all()[0].label(), "localhost:5173");

        tabs.apply(&json!({
            "type": "failed", "threadId": "one", "tabId": "tab_1", "serverEpoch": "run",
            "revision": 7, "url": "http://localhost:1/", "title": "", "code": -102,
            "description": "net::ERR_CONNECTION_REFUSED",
        }));
        let failed = tabs.all()[0].failure.clone().expect("it failed");
        assert_eq!(failed.code, -102);

        tabs.apply(&event(
            "opened",
            "tab_2",
            8,
            snapshot("tab_2", json!({"_tag": "Idle"})),
        ));
        tabs.apply(&event("closed", "tab_1", 9, Value::Null));
        assert_eq!(
            tabs.all().iter().map(|tab| &tab.id).collect::<Vec<_>>(),
            ["tab_2"]
        );

        // The server started again.
        tabs.apply(&json!({
            "type": "opened", "tabId": "tab_9", "serverEpoch": "next", "revision": 1,
            "snapshot": snapshot("tab_9", json!({"_tag": "Idle"})),
        }));
        assert_eq!(
            tabs.all().iter().map(|tab| &tab.id).collect::<Vec<_>>(),
            ["tab_9"]
        );
    }

    #[test]
    fn local_servers_are_listed_by_port() {
        let item = json!({"servers": [
            {"host": "localhost", "port": 8080, "url": "http://localhost:8080",
             "processName": "node", "pid": 4, "terminal": null},
            {"host": "localhost", "port": 3000, "url": "http://localhost:3000",
             "processName": null, "pid": null, "terminal": null},
        ]});
        let servers = local_servers(&item);
        assert_eq!(servers[0].address(), "localhost:3000");
        assert_eq!(servers[1].process.as_deref(), Some("node"));
    }

    #[test]
    fn what_the_socket_says_is_read_and_what_it_takes_is_written_as_upstream_reads_it() {
        let control = said(&json!({
            "type": "control", "canOperate": true, "controller": "agent", "generation": 2,
            "dialog": {"type": "prompt", "message": "Name?", "defaultValue": "lamp"},
        }));
        let Some(Said::Control(control)) = control else {
            panic!("{control:?}");
        };
        assert_eq!(control.label(), "Agent has control");
        assert!(!control.yours());
        assert_eq!(control.dialog.expect("a dialog").default, "lamp");
        assert_eq!(said(&json!({"type": "frameCapSupported"})), None);

        let down = Input::Mouse(Mouse {
            act: Act::Down,
            at: (10.0, 20.5),
            button: Button::Left,
            held: 1,
            clicks: 2,
            modifiers: modifiers(false, true, false, true),
            picking: false,
        });
        let written: Value = serde_json::from_str(&down.message()).expect("JSON");
        assert_eq!(
            written,
            json!({
                "type": "mouse", "action": "down", "x": 10.0, "y": 20.5, "button": "left",
                "buttons": 1, "clickCount": 2, "modifiers": 10,
            })
        );
        assert_eq!(Input::Back.message(), r#"{"type":"history","delta":-1}"#);
        assert_eq!(
            path("thread 1", "tab_1", (800, 600)),
            "/api/preview-stream/ws?threadId=thread+1&tabId=tab_1&maxWidth=800&maxHeight=600"
        );
    }
}
