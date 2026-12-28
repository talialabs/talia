//! The tabs that run in this computer's web engine ([`crate::web_engine::tab`]).
//!
//! For the panel such a tab is as one the server draws: what its page asks and hands out is put into
//! the words of that tab's socket, and what the person does goes to the engine instead of the socket.
//! The server keeps the session and is told where the page is. A page runs from when its tab is
//! first shown until the tab is closed, also while something else is on the screen.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use rune::{TextEdit, Tx};
use serde_json::{Value, json};
use talia_native_client::browser::door::{Door, Why};
use talia_native_client::browser::driver::Driver;
use talia_native_client::browser::here::{self, Own, Place};
use talia_native_client::browser::marks::Marker;
use talia_native_client::browser::stand_in::StandIn;
use talia_native_client::browser::{self, Failure, Input, Seen, Tab as Known};
use talia_native_client::browser_extras::{Adjust, Download, Scheme};
use talia_native_client::browser_files::{self, Job, safe_name};
use talia_native_client::browser_record::Tap;
use talia_native_client::browser_settings;
use talia_native_client::details_card::may_forward;
use talia_native_client::time::Millis;
use talia_native_client::{Action, Store};

use super::driven::Hosting;
use super::films::{Camera, Filming, Lent};
use super::{Goes, Live, PAGE, refused};
use crate::app::browser_extras::{Offered, Saving};
use crate::app::notices::Notice;
use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::web_engine::tab::{
    self, Cannot, Clear, Does, Downloaded, Found, News, Opened, Profile, Tab, Tabs, Way,
};
use crate::web_engine::{Lost, is_web};

/// The code of a page that ran and ended.
pub const STOPPED: i64 = -1000;
/// The code of an address that a page went to and that is not this computer's.
pub const ELSEWHERE: i64 = -1001;
/// The code of a page on `localhost` of the server's computer that did not come from there, whose
/// words say why.
pub const NO_WAY: i64 = -1002;
pub(super) const BLANK: &str = "about:blank";
/// The numbers of the doors among all that is watched.
pub const DOORS: u64 = 1 << 36;
/// Where a page is, is told to the server no more often than this.
const REPORT_AFTER: Millis = 200;
/// How soon a page that waits for the window is asked again, and once it has waited long.
const SOON: Millis = 30;
const LATER: Millis = 250;
const SOON_LOOKS: u32 = 20;
/// So many tabs of one server's threads run, for a page that opens one after another.
const MOST_PAGES: usize = 60;
/// How long a new tab waits for the server's settings: as long as what a press asks for is held back without a connection.
const SETTINGS_AWAITED: Millis = 15_000;

type Key = (String, String);
/// Opens a tab.
type Opens = Box<dyn FnOnce(&mut Main)>;

/// A tab's page.
pub(super) struct Page {
    /// The run of the server that its tab's name is of; empty while that is not known.
    epoch: String,
    /// That run is over: the page has a name of its own until the server gave it another tab.
    waits: bool,
    /// None once it ended by itself.
    pub(super) web: Option<Rc<dyn Tab>>,
    /// Where it starts once it is known that the engine runs tabs.
    starts: Option<String>,
    /// The tab is the server's, which has agents work in it and says itself where the page is
    /// ([`super::driven`]).
    pub(super) is_servers: bool,
    /// By which the server drives it. None while the page is no more.
    pub(super) driver: Option<Driver>,
    /// Its end was asked for, and it comes back by itself.
    pub(super) is_killed: bool,
    /// Whether it is drawn while nobody looks, and how large it is then.
    pub(super) is_kept: bool,
    pub(super) was_seen: bool,
    pub(super) size: Option<(u16, u16)>,
    /// The number of the [`Live`] that shows it.
    pub(super) watcher: Option<u64>,
    pub(super) place: Place,
    /// The load that failed: what the engine says of where it is after it is of the page before.
    failed: Option<u32>,
    /// That page before, which is what "Back" goes to.
    pub(super) before: Option<Place>,
    /// What it asks and what a server asks for it, in the socket's words. Both can be at once.
    question: Value,
    sign_in: Value,
    chooser: Option<Value>,
    pub(super) zoom: f64,
    pub(super) scheme: Option<(Scheme, bool)>,
    /// What the server was told last, and when it is told again.
    told: Option<Place>,
    report: Option<Millis>,
    reporting: bool,
    looks: u32,
    /// Its recording for an agent, while there is one.
    pub(super) film: Option<Filming>,
    /// The person's own.
    pub(super) movie: Option<Tap>,
    pub(super) camera: Camera,
    /// While it is marked.
    pub(super) marker: Option<Marker>,
}

impl Page {
    fn new(web: Option<Rc<dyn Tab>>, place: Place) -> Self {
        Self {
            epoch: String::new(),
            waits: false,
            web,
            starts: None,
            is_servers: false,
            driver: None,
            is_killed: false,
            is_kept: false,
            was_seen: false,
            size: None,
            watcher: None,
            place,
            failed: None,
            before: None,
            question: Value::Null,
            sign_in: Value::Null,
            chooser: None,
            zoom: 1.0,
            scheme: None,
            told: None,
            report: None,
            reporting: false,
            looks: 0,
            film: None,
            movie: None,
            camera: Camera::default(),
            marker: None,
        }
    }

    pub(super) fn does(&self, does: Does) {
        if let Some(web) = &self.web {
            web.does(does);
        }
    }

    /// Whether it is drawn while nobody looks.
    pub(super) fn keeps(&mut self, is: bool) {
        if std::mem::replace(&mut self.is_kept, is) != is {
            self.does(Does::Kept(is));
        }
    }

    /// Also when only the last digits are others: a page's width depends on them.
    pub(super) fn zooms(&mut self, zoom: f64) {
        if self.zoom.to_bits() != zoom.to_bits() {
            self.zoom = zoom;
            self.does(Does::Zoom(zoom));
        }
    }

    /// What the person is asked now: one thing at a time.
    fn asks(&self) -> &Value {
        if self.question.is_null() {
            &self.sign_in
        } else {
            &self.question
        }
    }

    pub(super) fn goes(&mut self, url: String) {
        self.does(Does::Go(url.clone()));
        // The address is there at once; the engine says the rest.
        self.place.failure = None;
        self.place.loading = true;
        self.place.url = url;
    }

    /// The load `begun` of `url` came to nothing, or to nothing that is shown.
    fn fails(&mut self, begun: u32, url: String, code: i64, description: String) {
        self.failed = Some(begun);
        self.before = None;
        self.place = Place {
            url,
            title: String::new(),
            loading: false,
            failure: Some(Failure { code, description }),
            back: self.place.back,
            forward: self.place.forward,
        };
    }

    /// It is on another computer: what of it came from this one is not for the tab.
    fn is_elsewhere(&mut self, begun: u32, url: String) {
        self.does(Does::Stop);
        self.fails(
            begun,
            url,
            ELSEWHERE,
            "The address is on the server's computer.".to_owned(),
        );
    }

    fn told_anew(&mut self) {
        self.told = None;
        self.reporting = false;
        self.report = Some(0);
    }
}

/// A file that a page downloaded, where the engine put it.
struct Kept {
    of: Key,
    file: Rc<Downloaded>,
}

/// The way of a profile's tabs to `localhost` of the server's computer, while one of them is there.
#[derive(Debug)]
struct Doorway {
    /// The last wish that it is for.
    wish: u64,
    /// The number of its watch. None when that ended, or was another connection's.
    number: Option<u64>,
    door: Door,
    /// What the engine calls the server's `localhost`, where it has another name for it.
    names: Option<StandIn>,
    /// Why there is none, whatever the port.
    why: Option<Why>,
    /// It listened, and the engine has it.
    is_given: bool,
    /// It went with the connection before this one: the engine is given another.
    again: bool,
}

#[derive(Default)]
pub(crate) struct State {
    pub(super) pages: HashMap<Key, Page>,
    /// This app as the one that draws the server's tabs.
    pub(in crate::app) hosting: Hosting,
    /// What recordings of pages take from the app.
    pub(in crate::app) films: Option<Lent>,
    /// Counts what is said of agents' pointers.
    pub(super) pointed: u64,
    doors: HashMap<Profile, Doorway>,
    files: HashMap<String, Kept>,
    /// The run of the server that this connection is with; empty while it has not said it. Nothing
    /// is told it before: its tabs could have the names of ours.
    pub(super) epoch: String,
    /// Counts what pages ask and hand out.
    pub(super) count: u64,
    /// Why the engine does not run, once it was tried.
    gone: Option<String>,
    /// Tabs went back to the server, whose pictures the panes are to watch.
    has_given_back: bool,
    /// What was known of its tabs when it was looked at last.
    runs: Tabs,
    /// New tabs that wait until it is known where they open.
    opens: Vec<Opens>,
    /// How long they wait for the server's settings.
    opens_by: Option<Millis>,
    /// When the pages were heard last.
    pub(super) now: Millis,
    pub(super) downloads: Option<PathBuf>,
    /// The server is on this computer: its `localhost` is this one's.
    pub(super) with_server: bool,
    /// A question's field that takes the keyboard from its page, by the pane and its key.
    focus: Option<(String, String)>,
    /// The page whose question has the keyboard now, and its pane: it gets it back.
    lent: Option<(Key, String)>,
    /// The pane whose page gets the keyboard.
    returns: Option<String>,
    /// The pane that left a page with the keyboard: the next page there has it. And whether it was
    /// taken from the element of the two.
    pub(super) passes: Option<(String, bool)>,
    /// The system's colours are dark.
    pub(crate) dark: Cell<bool>,
}

/// The bar that finds words in the page.
#[derive(Default)]
pub struct Find {
    pub text: TextEdit,
    /// Where they were found, once that is said.
    pub found: Option<Found>,
}

/// Where the page stands in the room for it, in points, and how large it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub width: f32,
    pub height: f32,
    pub zoom: f64,
}

/// The socket's message of who moves the page, who is always the person, and what the page asks.
fn control(dialog: &Value) -> Value {
    json!({"type": "control", "canOperate": true, "controller": "you", "dialog": dialog})
}

/// The page at its own size, made smaller where it has no room. The engine's view is whole points
/// large, and the page is exactly as wide as it was asked for, or a site's rules for that width would
/// not hold; its height can be some points less.
#[expect(clippy::cast_possible_truncation, reason = "points of a window")]
pub(super) fn framed(room: (f32, f32), size: Option<(u32, u32)>, zoom: f64) -> Frame {
    let Some((width, height)) = size else {
        return Frame {
            width: room.0,
            height: room.1,
            zoom,
        };
    };
    let (asked, tall) = (f64::from(width) as f32, f64::from(height));
    let (width, height) = (f64::from(width) * zoom, f64::from(height) * zoom);
    let fits = (f64::from(room.0) / width)
        .min(f64::from(room.1) / height)
        .min(1.0);
    // What is whole but for the last digits stays so.
    let whole = |points: f64| (points + 1e-6).floor().max(1.0) as f32;
    let drawn = whole(width * fits);
    // The engine divides so, and leaves out what is not whole.
    let mut zoom = drawn / asked;
    if drawn / zoom < asked {
        zoom = zoom.next_down();
    }
    Frame {
        width: drawn,
        // Never more than it was asked for either.
        height: whole((height * fits).min(tall * f64::from(zoom))),
        zoom: zoom.into(),
    }
}

/// The folder with what the web engine keeps of every server's profiles.
fn profiles_in(store: &Store) -> PathBuf {
    store.browser_folder().join("profiles")
}

impl App {
    /// [`Store::settle_browser`], before this app has an engine that could run a page.
    pub(crate) fn settle_browser(&self) {
        if let Err(error) = self.store.settle_browser() {
            eprintln!("talia: where pages open could not be settled: {error}");
        }
    }

    /// What could not go when its server was removed goes now.
    pub(crate) fn sweep_pages(&self) {
        if let Some(engine) = &self.web_engine {
            engine.sweep(&profiles_in(&self.store));
        }
    }

    /// A server was removed: what its pages kept on this computer goes too.
    pub(in crate::app) fn forgets_pages_of(&mut self, environment: &str) {
        let profiles = profiles_in(&self.store);
        for known in browser_settings::profiles::all(&self.store.device()) {
            Profile::new(&profiles, environment, &known.id).bring_over();
        }
        let folder = Profile::folder_of(&profiles, environment);
        let gone = match &self.web_engine {
            Some(engine) => engine.forget(&folder),
            None => tab::remove(&folder),
        };
        if let Err(error) = gone.and(self.store.forget_own_tabs(environment)) {
            self.say(format!(
                "What its pages kept here could not be removed: {error}"
            ));
        }
    }
}

impl Main {
    /// New tabs run in this computer's web engine. Those of another computer only where its
    /// `localhost` leads there too, as upstream has it (`previewRuntimeFor`).
    #[must_use]
    pub fn opens_here(&self) -> bool {
        browser_settings::on_this_computer(self.device())
            && self.leads_to_the_server()
            && self.why_not_here().is_none()
            && self.kept_store().is_some()
    }

    /// Whether the server is this computer's, or lets this app reach its ports.
    fn leads_to_the_server(&self) -> bool {
        let config = self.server_config().value();
        self.browser.here.with_server || !config.is_null() && may_forward(config)
    }

    /// Why no page runs in this computer's web engine.
    #[must_use]
    pub fn why_not_here(&self) -> Option<String> {
        let Some(engine) = self.web_engine().0 else {
            return Some("This computer has no web engine that talia can use.".to_owned());
        };
        let gone = self.browser.here.gone.clone();
        gone.or_else(|| match engine.tabs() {
            Tabs::Not(unfit) => Some(unfit.of_websites()),
            _ => None,
        })
    }

    /// What is known of whether this computer's web engine runs tabs.
    pub(crate) fn tabs_run_here(&self) -> Tabs {
        self.web_engine()
            .0
            .map_or(Tabs::Untried, |engine| engine.tabs())
    }

    /// Has that tried again, after the person installed something.
    pub fn tries_tabs_again(&mut self) {
        if let (Some(engine), waker) = self.web_engine() {
            engine.tries_tabs(true, waker);
        }
    }

    /// Whether it depends on the server's settings if new tabs run here, and they have not come yet.
    pub(super) fn waits_for_settings(&self) -> bool {
        browser_settings::on_this_computer(self.device())
            && !self.browser.here.with_server
            && self.server_config().value().is_null()
            && self.why_not_here().is_none()
            && self.kept_store().is_some()
    }

    /// Keeps a new tab until it is known whether it runs here, which takes a moment after the app has
    /// started or signed in. Gives it back where that is known, or not asked for.
    pub(super) fn waits_for_engine(&mut self, opens: Opens) -> Option<Opens> {
        let is_tried = !matches!(self.tabs_run_here(), Tabs::Untried | Tabs::Trying);
        let waits = self.waits_for_settings() || !is_tried && self.opens_here();
        if !waits {
            return Some(opens);
        }
        self.browser.opening += 1;
        self.browser.here.opens.push(opens);
        self.tries_engine();
        None
    }

    fn tries_engine(&self) {
        if let (Some(engine), waker) = self.web_engine() {
            engine.tries_tabs(false, waker);
        }
    }

    /// Finds out whether tabs run here, once that is needed, and goes on with what waited for it.
    /// Whether something is known now that was not.
    fn tend_engine(&mut self) -> bool {
        if browser_settings::on_this_computer(self.device()) {
            self.tries_engine();
        }
        let runs = self.tabs_run_here();
        let is_new = self.browser.here.runs != runs;
        self.browser.here.runs = runs.clone();
        if matches!(runs, Tabs::Untried | Tabs::Trying) {
            return is_new;
        }
        // Another server's screen can have had it tried again, with the same answer.
        if !is_new && self.browser.here.opens.is_empty() {
            return false;
        }
        let pages = self.browser.here.pages.iter();
        let starts = pages.filter(|_| runs == Tabs::Run);
        let starts = starts.filter_map(|(key, page)| Some((key.clone(), page.starts.clone()?)));
        for (key, url) in starts.collect::<Vec<_>>() {
            self.start_here(&key, &url);
        }
        if self.waits_for_settings() {
            let until = self.browser.here.now + SETTINGS_AWAITED;
            let until = *self.browser.here.opens_by.get_or_insert(until);
            if self.browser.here.now < until {
                return is_new;
            }
        }
        self.browser.here.opens_by = None;
        for opens in std::mem::take(&mut self.browser.here.opens) {
            self.browser.opening = self.browser.opening.saturating_sub(1);
            opens(self);
        }
        true
    }

    /// A new tab opens in the server's browser though the person chose this computer: they are told
    /// why, once for each reason.
    pub(super) fn tells_why_not_here(&mut self) {
        let Tabs::Not(unfit) = self.tabs_run_here() else {
            return;
        };
        let why = unfit.of_websites();
        if !browser_settings::on_this_computer(self.device())
            || self.device().value(browser_settings::TOLD_WHY_NOT) == why.as_str()
        {
            return;
        }
        self.keep_preference(browser_settings::TOLD_WHY_NOT, why.as_str().into());
        let more = if unfit.command.is_some() {
            " One command in a terminal changes that."
        } else {
            ""
        };
        self.notify(
            Notice::warning("New tabs open in the server's browser")
                .text(format!("{why}{more}"))
                .action_tx("Show", |main, tx| {
                    main.open_setting("browser-on-this-computer", tx);
                })
                .stays(),
        );
    }

    /// Whether a new tab at this address runs here. A server's own `localhost` is not this
    /// computer's.
    pub(super) fn opens_here_at(&self, url: Option<&str>) -> bool {
        self.opens_here() && !url.is_some_and(|url| self.is_of_the_server(url))
    }

    /// Whether the address is one of another computer that nothing leads to from here.
    pub(super) fn is_of_the_server(&self, url: &str) -> bool {
        if !self.is_far(url) {
            return false;
        }
        let whole = here::whole(url);
        let url = whole.as_deref().unwrap_or(url);
        let engine = self.web_engine().0;
        !engine.is_some_and(|engine| engine.takes_door_to(url))
    }

    /// Whether the address is `localhost` of a server on another computer.
    fn is_far(&self, url: &str) -> bool {
        !self.browser.here.with_server && here::is_loopback(url)
    }

    /// Whether the watched tab is one of these.
    pub(crate) fn watches_here(&self) -> bool {
        self.page.live.as_ref().is_some_and(|live| live.here)
    }

    pub(super) fn watched_here(&self) -> Option<(Key, &Page)> {
        let live = self.page.live.as_ref().filter(|live| live.here)?;
        let key = (live.thread.clone(), live.tab.clone());
        let page = self.browser.here.pages.get(&key)?;
        (page.watcher == Some(live.number)).then_some((key, page))
    }

    /// The page to draw in this pane, and where.
    pub(crate) fn drawn_here(&self, tab: &Known) -> Option<(Rc<dyn Tab>, Frame)> {
        let ((_, id), page) = self.watched_here()?;
        let web = page.web.clone().filter(|_| id == tab.id)?;
        Some((web, self.frame_here(tab)?))
    }

    /// Whether the pane shows a page of this computer's of which a picture can be had.
    pub(crate) fn shows_page_here(&self) -> bool {
        let page = self.watched_here();
        page.is_some_and(|(_, page)| page.web.is_some() && page.place.failure.is_none())
    }

    pub(in crate::app) fn is_page_here(&self, key: &Key) -> bool {
        self.browser.here.pages.contains_key(key)
    }

    /// Whether the tab has a page, or had one that ended.
    pub(crate) fn runs_here(&self, tab: &Known) -> bool {
        self.watched_here().is_some_and(|((_, id), _)| id == tab.id)
    }

    /// Its page is there, whatever is known by now of new ones.
    pub(crate) fn has_page_here(&self, tab: &Known) -> bool {
        self.watched_here()
            .is_some_and(|((_, id), page)| id == tab.id && page.web.is_some())
    }

    pub(crate) fn reload_browser(&mut self) {
        self.tell_browser(&Input::Reload);
    }

    pub(super) fn frame_here(&self, tab: &Known) -> Option<Frame> {
        let area = self.page.area?;
        let room = (area.width, area.height);
        Some(framed(room, tab.shown.viewport.size(), tab.shown.zoom()))
    }

    /// Starts the page of a tab. What it cannot be started with is said over its place.
    pub(super) fn start_here(&mut self, key: &Key, url: &str) {
        let known = { self.browser.threads.get(&key.0) }.and_then(|tabs| tabs.get(&key.1));
        let (Some(known), Some(_)) = (known, self.kept_store()) else {
            return;
        };
        let (engine, waker) = self.web_engine();
        // One that did not start is not asked again in this run of the app.
        let engine = engine.filter(|_| self.browser.here.gone.is_none());
        let runs = { engine.as_ref() }.is_some_and(|engine| engine.tabs() == Tabs::Run);
        let epoch = self.run_of_thread(&key.0);
        let is_servers = known.is_servers;
        let place = Place {
            url: url.to_owned(),
            // One that waits goes on being told: not by the name of the page before.
            title: { Some(&known.title) }
                .filter(|_| runs || known.url == url)
                .cloned()
                .unwrap_or_default(),
            loading: runs && !url.is_empty(),
            ..Place::default()
        };
        // Where it does not run, that is said in its place, and the tab keeps its address.
        let Some(running) = { engine.as_ref() }.filter(|_| runs) else {
            let page = self.browser.here.pages.entry(key.clone());
            let page = page.or_insert_with(|| Page::new(None, Place::default()));
            page.starts = Some(url.to_owned());
            page.place = place;
            page.epoch = epoch;
            page.is_servers = is_servers;
            if let Some(engine) = engine {
                engine.tries_tabs(false, waker);
            }
            return self.is_at(key);
        };
        let profile = self.profile_here(key);
        let opened = self
            .downloads_here()
            .map_err(|error| Lost::Engine(error.to_string()))
            .and_then(|downloads| {
                // What a page made itself is gone with that page.
                let address = if is_web(url) { url } else { BLANK };
                running.browse(Opened {
                    address: address.to_owned(),
                    profile,
                    downloads,
                    with_server: self.browser.here.with_server,
                    drives: is_servers,
                    waker,
                })
            });
        match opened {
            Ok(web) => {
                let old = self.browser.here.pages.remove(key);
                let watcher = old.as_ref().and_then(|page| page.watcher);
                let mut page = Page::new(Some(web), place);
                page.watcher = watcher;
                // One that ended by itself is recorded on.
                page.movie = old.and_then(|page| page.movie);
                page.epoch = epoch;
                page.is_servers = is_servers;
                page.does(Does::Seen(watcher.is_some()));
                self.browser.here.pages.insert(key.clone(), page);
                self.gives_page(key);
                self.fit_here();
                self.is_at(key);
            }
            Err(Lost::Engine(why)) => {
                self.no_engine_here(why);
                // Its page waits as the others do, with the address it was to have.
                if !is_servers {
                    self.start_here(key, url);
                }
            }
            Err(Lost::Page(why)) => self.page_stopped(key, why),
        }
    }

    fn profile_here(&self, (thread, tab): &Key) -> Profile {
        let id = self.browser_profile_of(thread, tab);
        self.profile_named(&self.quotes.environment, id.as_deref().unwrap_or("default"))
    }

    /// The folder that downloads come into in this run of the app.
    ///
    /// # Errors
    /// When it cannot be made, or there is no place for it.
    pub(in crate::app) fn downloads_here(&mut self) -> std::io::Result<PathBuf> {
        if let Some(there) = &self.browser.here.downloads {
            return Ok(there.clone());
        }
        let store = self.kept_store().ok_or(std::io::ErrorKind::NotFound)?;
        let folder = store.browser_folder().join("downloads");
        let there = browser_files::downloads_of_this_run(&folder)?;
        self.browser.here.downloads = Some(there.clone());
        Ok(there)
    }

    pub(in crate::app) fn profile_named(&self, environment: &str, id: &str) -> Profile {
        let folder = self.kept_store().map(profiles_in);
        Profile::new(&folder.unwrap_or_default(), environment, id)
    }

    /// The profile's data goes on this computer too, for each of these servers.
    pub(in crate::app) fn clear_profile_here(&self, servers: &[String], id: &str) {
        let (Some(engine), Some(_)) = (self.web_engine().0, self.kept_store()) else {
            return;
        };
        for server in servers {
            engine.clear(&self.profile_named(server, id), Clear::All);
        }
    }

    /// The engine does not run on this computer: its tabs say so and keep their addresses, those of agents go back
    /// to the server, and new ones are the server's.
    fn no_engine_here(&mut self, why: String) {
        eprintln!("talia: no web engine for browser tabs: {why}");
        self.browser.here.gone = Some(why);
        self.browser.here.files.clear();
        self.tend_hosting();
        for (key, _) in self.servers_pages() {
            self.gives_back(&key);
        }
        self.browser.here.has_given_back = true;
        let keys: Vec<Key> = self.browser.here.pages.keys().cloned().collect();
        for key in keys {
            self.stop_page_recording(&key.0, &key.1);
            let Some(page) = self.browser.here.pages.get_mut(&key) else {
                continue;
            };
            let place = Place {
                url: page.place.url.clone(),
                title: page.place.title.clone(),
                ..Place::default()
            };
            let mut waits = Page::new(None, place);
            waits.starts = Some(page.place.url.clone());
            waits.watcher = page.watcher;
            waits.epoch = std::mem::take(&mut page.epoch);
            waits.waits = page.waits;
            waits.told = page.told.take();
            waits.reporting = page.reporting;
            waits.zoom = page.zoom;
            waits.scheme = page.scheme.take();
            let chooser = page.chooser.take();
            *page = waits;
            if let Some(chooser) = chooser {
                let gone = json!({"type": "fileChooserClosed", "id": chooser["id"]});
                self.says_here(&key, gone);
            }
            self.asks_here(&key);
            self.is_at(&key);
        }
    }

    /// The page ended by itself.
    fn page_stopped(&mut self, key: &Key, why: String) {
        let Some(page) = self.browser.here.pages.get_mut(key) else {
            return;
        };
        page.web = None;
        page.starts = None;
        self.stopped(key, why);
    }

    fn stopped(&mut self, key: &Key, why: String) {
        let Some(page) = self.browser.here.pages.get_mut(key) else {
            return;
        };
        page.place.loading = false;
        page.place.failure = Some(Failure {
            code: STOPPED,
            description: why,
        });
        page.before = None;
        page.question = Value::Null;
        page.sign_in = Value::Null;
        self.takes_page(key);
        self.asks_here(key);
        self.is_at(key);
    }

    /// Shows a tab of this computer in the pane: its page starts, or goes on where it was.
    pub(super) fn watch_here(&mut self, thread: String, tab: String) {
        let number = self.watch_number();
        let known = { self.browser.threads.get(&thread) }.and_then(|tabs| tabs.get(&tab));
        let url = known.map(|tab| tab.url.clone()).unwrap_or_default();
        let is_servers = known.is_some_and(|tab| tab.is_servers);
        let key = (thread, tab);
        self.page.live = Some(Live::here(key.0.clone(), key.1.clone(), number));
        let is_elsewhere = self.is_of_the_server(&url);
        let epoch = self.run_of_thread(&key.0);
        let pages = &mut self.browser.here.pages;
        match pages.get_mut(&key) {
            Some(page) => {
                page.watcher = Some(number);
                page.does(Does::Seen(true));
                self.fit_here();
            }
            None if url.is_empty() && !is_servers || is_elsewhere => {}
            None => {
                let mut page = Page::new(None, Place::default());
                page.watcher = Some(number);
                page.epoch = epoch;
                page.is_servers = is_servers;
                pages.insert(key.clone(), page);
                self.start_here(&key, &url);
            }
        }
        let page = self.browser.here.pages.get(&key);
        let asks = control(page.map_or(&Value::Null, Page::asks));
        let chooser = page.and_then(|page| page.chooser.clone());
        for message in [Some(asks), chooser].into_iter().flatten() {
            self.browser_seen(number, &Seen::Said(message));
        }
    }

    /// The pane shows something else. The page runs on.
    pub(super) fn leave_here(&mut self, thread: &str, tab: &str, number: u64) {
        if self.page.live.as_ref().is_some_and(|live| live.has_keys) {
            self.browser.here.passes = Some((self.pane_key(), false));
        }
        let key = (thread.to_owned(), tab.to_owned());
        if let Some(page) = self.browser.here.pages.get_mut(&key)
            && page.watcher == Some(number)
        {
            page.watcher = None;
            page.does(Does::Seen(false));
        }
    }

    /// The tab is closed: its page ends, and what it downloaded and nobody saved goes.
    pub(super) fn ends_here(&mut self, thread: &str, tab: &str) {
        let key = (thread.to_owned(), tab.to_owned());
        self.keep_own_tab(&key, false);
        self.takes_page(&key);
        // Before another tab can have its name.
        self.stop_page_recording(thread, tab);
        self.browser.here.pages.remove(&key);
        self.browser.here.hosting.lets_go(thread, tab);
        let saving = |id: &str| {
            let mut offered = self.browser_extras.offered.iter();
            offered.any(|one| one.download.id == id && one.state == Saving::Saving)
        };
        // One that is being saved goes when that is done.
        let gone = { self.browser.here.files.iter() }
            .filter(|(id, one)| one.of == key && !saving(id))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in gone {
            self.browser.here.files.remove(&id);
            let offered = &mut self.browser_extras.offered;
            offered.retain(|one| one.download.id != id || matches!(one.state, Saving::Saved(_)));
        }
    }

    fn run_of_thread(&self, thread: &str) -> String {
        let tabs = self.browser.threads.get(thread);
        tabs.map_or_else(String::new, |tabs| tabs.epoch().to_owned())
    }

    /// The server speaks of the thread's tabs in this run of it. Those of a run before are lost, and
    /// it gives their names to other tabs: what runs in them goes on under a name of its own until
    /// the server gave it another tab.
    pub(super) fn runs_as(&mut self, thread: &str, epoch: &str) {
        if epoch.is_empty() {
            return;
        }
        epoch.clone_into(&mut self.browser.here.epoch);
        let tabs = self.browser.threads.entry(thread.to_owned()).or_default();
        if tabs.epoch() == epoch {
            return;
        }
        let is_first = tabs.epoch().is_empty();
        let names = tabs.run_of(epoch);
        if is_first {
            let own: Vec<_> = { tabs.all().iter() }
                .filter(|tab| tab.here)
                .map(|tab| (thread.to_owned(), tab.id.clone()))
                .collect();
            for key in own {
                if let Some(page) = self.browser.here.pages.get_mut(&key) {
                    epoch.clone_into(&mut page.epoch);
                }
                self.keep_own_tab(&key, true);
            }
        }
        let surfaces = self.surfaces_of(thread);
        for (old, new) in names {
            // The names count for all threads: another's new tab can have this one already.
            let is_anothers = { self.browser.threads.iter() }.any(|(of, tabs)| {
                of != thread && tabs.epoch() == epoch && tabs.get(&old).is_some()
            });
            if !is_anothers {
                self.browser.closing.remove(&old);
                self.browser.seen.remove(&old);
            }
            let was = Surface::Browser(old.clone());
            if !surfaces.contains(&was) {
                continue;
            }
            self.moves_here(thread, &old, &new);
            let key = (thread.to_owned(), new);
            if let Some(page) = self.browser.here.pages.get_mut(&key) {
                page.waits = true;
                page.does(Does::Seen(false));
            }
            self.put_surface(thread, &Surface::Browser(key.1), &was, false);
        }
        // What is left has no place any more. A page of another thread that has one goes on until that thread is listed; one
        // that only an agent worked in has none.
        let is_laid_out = self.layout().is_some();
        let has_place = |(of, tab): &Key| {
            let mut surfaces = self.surfaces_of(of).into_iter();
            surfaces.any(|one| matches!(one, Surface::Browser(id) if id == *tab))
        };
        let lost: Vec<Key> = { self.browser.here.pages.iter() }
            .filter(|(_, page)| !page.waits && page.epoch != epoch)
            .map(|(key, _)| key)
            .filter(|key| key.0 == thread || is_laid_out && !has_place(key))
            .cloned()
            .collect();
        for key in lost {
            self.ends_here(&key.0, &key.1);
            if let Some(tabs) = self.browser.threads.get_mut(&key.0) {
                tabs.runs_at(&key.1, None);
            }
        }
    }

    /// The tab has another name.
    pub(super) fn moves_here(&mut self, thread: &str, old: &str, new: &str) {
        let epoch = self.run_of_thread(thread);
        let (old, new) = (
            (thread.to_owned(), old.to_owned()),
            (thread.to_owned(), new.to_owned()),
        );
        for file in self.browser.here.files.values_mut() {
            if file.of == old {
                file.of.clone_from(&new);
            }
        }
        for one in &mut self.browser_extras.offered {
            if one.thread == old.0 && one.tab == old.1 {
                one.tab.clone_from(&new.1);
            }
        }
        if let Some(mut page) = self.browser.here.pages.remove(&old) {
            self.browser.records.moves(&old, &new);
            let known = self
                .browser
                .threads
                .get(thread)
                .and_then(|tabs| tabs.get(&new.1));
            // Its name of its own is no tab of the server's.
            let is_servers = known.is_none_or(|tab| tab.is_servers);
            self.browser
                .here
                .hosting
                .moves(&mut page, &old, &new, is_servers);
            page.watcher = None;
            page.waits = false;
            page.epoch = epoch;
            page.told_anew();
            let starts = page.starts.clone();
            self.browser.here.pages.insert(new.clone(), page);
            self.is_at(&new);
            // It became known that it runs while the tab had no name of the server's.
            if let Some(url) = starts {
                self.start_here(&new, &url);
            }
        }
    }

    /// Writes down that a tab is this device's, to know it when the app is opened again.
    pub(super) fn keep_own_tab(&self, (thread, tab): &Key, is_there: bool) {
        let Some(tabs) = self.browser.threads.get(thread) else {
            return;
        };
        let known = tabs.get(tab);
        // The server knows its own.
        let is_servers = known.is_some_and(|tab| tab.is_servers);
        if tabs.epoch().is_empty() || is_servers || !is_there && !known.is_some_and(|tab| tab.here)
        {
            return;
        }
        let own = Own {
            environment: &self.quotes.environment,
            epoch: tabs.epoch(),
            tab,
        };
        if let Some(Err(error)) = self
            .kept_store()
            .map(|store| store.keep_own_tab(own, is_there))
        {
            eprintln!("talia: the browser's tab is not written down: {error}");
        }
    }

    /// The tabs of this device in the run of the server that `answer` lists.
    pub(super) fn own_tabs(&self, thread: &str, answer: &Value) -> Vec<String> {
        let epoch = answer["serverEpoch"].as_str().unwrap_or_default();
        let kept = self.kept_store();
        let kept = kept.map(|store| store.own_tabs(&self.quotes.environment, epoch));
        let mut own: Vec<_> = kept.unwrap_or_default().into_iter().collect();
        // Those that run while the connection was replaced: another run of the server has others.
        let pages = self.browser.here.pages.iter();
        let pages = pages.filter(|(key, page)| key.0 == thread && page.epoch == epoch);
        own.extend(pages.map(|(key, _)| key.1.clone()));
        own
    }

    /// The thread's tabs were listed anew: those that run are where their pages are.
    pub(super) fn place_here(&mut self, thread: &str) {
        let keys: Vec<Key> = { self.browser.here.pages.keys() }
            .filter(|key| key.0 == thread)
            .cloned()
            .collect();
        for key in keys {
            self.is_at(&key);
        }
    }

    /// The connection is another: the server is told again where the pages are.
    pub(super) fn report_here_again(&mut self) {
        self.browser.here.epoch.clear();
        for page in self.browser.here.pages.values_mut() {
            page.told_anew();
        }
    }

    /// A page is somewhere else than it was.
    pub(super) fn is_at(&mut self, key: &Key) {
        let due = self.browser.here.now + REPORT_AFTER;
        let Some(page) = self.browser.here.pages.get_mut(key) else {
            return;
        };
        page.report.get_or_insert(due);
        if page.waits {
            return;
        }
        let place = page.place.clone();
        let Some(tabs) = self.browser.threads.get_mut(&key.0) else {
            return;
        };
        tabs.runs_at(&key.1, Some(place));
        self.every_pane(|main| {
            main.show_address();
            if main.watches_here() {
                main.marked_page_moved();
            }
        });
    }

    /// What a person does to a tab, which the socket would be told.
    pub(super) fn does_here(&mut self, input: &Input) {
        let Some(live) = self.page.live.as_ref().filter(|live| live.here) else {
            return;
        };
        let key = (live.thread.clone(), live.tab.clone());
        if self.marks_input(&key, input) {
            return;
        }
        let page = self.browser.here.pages.get(&key);
        let runs = page.is_some_and(|page| page.web.is_some());
        let failed = page
            .filter(|page| page.place.failure.is_some())
            .map(|page| page.place.url.clone());
        let does = match input {
            Input::Navigate(url) if self.is_of_the_server(url) => {
                return self.goes_to_the_server(Some(url.clone()));
            }
            Input::Navigate(url) => return self.goes_here(&key, url),
            // The engine is still at the page before the one that failed.
            Input::Reload if let Some(url) = failed => return self.goes_here(&key, &url),
            // Where none can run, that is tried anew first.
            Input::Reload if !runs => {
                self.tries_tabs_again();
                return self.reconnect_browser();
            }
            Input::Reload => Does::Reload,
            Input::Back if self.back_from_failure(&key) => return,
            Input::Back => Does::Back,
            Input::Forward => Does::Forward,
            Input::Stop => Does::Stop,
            Input::Dialog { accept, text } => {
                Does::Answer(*accept, text.clone().unwrap_or_default())
            }
            _ => return,
        };
        let is_answer = matches!(does, Does::Answer(..));
        if let Some(page) = self.browser.here.pages.get(&key) {
            page.does(does);
        }
        if is_answer {
            self.page_answered();
        }
    }

    fn goes_here(&mut self, key: &Key, url: &str) {
        // The address field and the recent pages give it as it was typed.
        let Some(url) = here::whole(url) else {
            return;
        };
        let number = self.page.live.as_ref().map(|live| live.number);
        let known = { self.browser.threads.get(&key.0) }.and_then(|tabs| tabs.get(&key.1));
        let is_servers = known.is_some_and(|tab| tab.is_servers);
        let pages = &mut self.browser.here.pages;
        let page = pages.entry(key.clone());
        let page = page.or_insert_with(|| Page::new(None, Place::default()));
        page.watcher = number;
        if page.web.is_none() {
            page.is_servers = is_servers;
            self.start_here(key, &url);
            // It went back to the server, which is to go there.
            if !self.is_page_here(key) {
                self.page.waiting = Some((key.1.clone(), url));
            }
            return;
        }
        page.goes(url);
        // One that ended by itself was taken from the server.
        self.gives_page(key);
        self.is_at(key);
    }

    /// From a page that did not load, the way back is to the one before, which is still there.
    fn back_from_failure(&mut self, key: &Key) -> bool {
        let page = self.browser.here.pages.get_mut(key);
        let Some(page) = page.filter(|page| page.place.failure.is_some()) else {
            return false;
        };
        let Some(before) = page.before.take() else {
            return false;
        };
        page.place = before;
        page.failed = None;
        self.is_at(key);
        true
    }

    /// The shown tab goes on in the server's browser, at `url` or where it is.
    pub fn goes_to_the_server(&mut self, url: Option<String>) {
        let Some((thread, tab)) = { self.page.live.as_ref() }
            .filter(|live| live.here)
            .map(|live| (live.thread.clone(), live.tab.clone()))
        else {
            return;
        };
        let known = { self.browser.threads.get(&thread) }.and_then(|tabs| tabs.get(&tab));
        let Some(mut old) = known.cloned() else {
            return;
        };
        if let Some(url) = url {
            old.url = url;
        }
        self.open_as_another(&thread, old, Goes::ToTheServersBrowser);
    }

    /// Whether the server could draw the page instead.
    #[must_use]
    pub fn server_draws_pages(&self) -> bool {
        self.server_config().value()["environment"]["capabilities"]["serverBrowser"] == true
    }

    /// Zoom, colours and size, as they are chosen for the tab that this pane shows.
    fn fit_here(&mut self) {
        let Some((key, _)) = self.watched_here() else {
            return;
        };
        let known = { self.browser.threads.get(&key.0) }.and_then(|tabs| tabs.get(&key.1));
        let Some((scheme, frame)) =
            known.and_then(|tab| Some((tab.shown.scheme, self.frame_here(tab)?)))
        else {
            return;
        };
        let scheme = (scheme, self.browser.here.dark.get());
        let Some(page) = self.browser.here.pages.get_mut(&key) else {
            return;
        };
        if page.web.is_none() {
            return;
        }
        page.zooms(frame.zoom);
        if page.scheme != Some(scheme) {
            page.scheme = Some(scheme);
            page.does(Does::Scheme(scheme.0, scheme.1));
        }
    }

    /// A tab of the profile goes to `localhost` of the server's computer and waits.
    fn wishes_door(&mut self, key: &Key, wish: u64, cannot: Option<Cannot>) {
        let profile = self.profile_here(key);
        // The engine goes there by itself.
        if self.browser.here.with_server {
            return;
        }
        let known = self.browser.here.doors.get(&profile);
        if known.is_some_and(|known| known.wish >= wish) {
            return;
        }
        self.shuts_door(&profile);
        let why = cannot.map(|cannot| match cannot {
            Cannot::Proxy => Why::Proxy,
            Cannot::Guard => Why::Shut,
        });
        let web = { self.browser.here.pages.get(key) }.and_then(|page| page.web.clone());
        let doorway = Doorway {
            wish,
            number: None,
            door: Door::default(),
            names: web.and_then(|web| web.names()),
            why,
            is_given: false,
            again: false,
        };
        self.browser.here.doors.insert(profile.clone(), doorway);
        if why.is_some() {
            self.gives_door(&profile);
        } else {
            self.opens_door(&profile);
        }
    }

    fn opens_door(&mut self, profile: &Profile) {
        let number = DOORS + self.watch_number();
        let Some(doorway) = self.browser.here.doors.get_mut(profile) else {
            return;
        };
        doorway.number = Some(number);
        let names = doorway.names.clone();
        doorway.door = names.map_or_else(Door::default, Door::standing_in);
        doorway.why = None;
        doorway.is_given = false;
        doorway.again = false;
        let door = doorway.door.clone();
        self.act(Action::Door { number, door });
    }

    fn shuts_door(&mut self, profile: &Profile) {
        let doorway = self.browser.here.doors.remove(profile);
        if let Some(number) = doorway.and_then(|doorway| doorway.number) {
            self.act(Action::Unwatch { number });
        }
    }

    /// Tells the engine where the door is, or that there is none.
    fn gives_door(&self, profile: &Profile) {
        let here = &self.browser.here;
        let Some(doorway) = here.doors.get(profile) else {
            return;
        };
        let way = Way {
            wish: doorway.wish,
            proxy: doorway.door.address(),
        };
        // One tab hears it for all.
        let mut tabs = here.pages.iter().filter(|(_, page)| page.web.is_some());
        if let Some((_, page)) = tabs.find(|(key, _)| self.profile_here(key) == *profile) {
            page.does(Does::Door(way));
        }
    }

    /// What a door says: that it listens, or that it ended by itself.
    pub(in crate::app) fn door_seen(&mut self, number: u64, seen: &Seen) {
        let mut all = self.browser.here.doors.iter_mut();
        let Some((profile, doorway)) = all.find(|(_, one)| one.number == Some(number)) else {
            return;
        };
        if matches!(seen, Seen::Over { .. }) {
            doorway.number = None;
            // It was there until the session was over.
            let was_there = doorway.why.is_none() && doorway.is_given;
            doorway.why = Some(if was_there {
                Why::Unreachable
            } else {
                Why::Shut
            });
        } else {
            doorway.is_given = true;
        }
        let profile = profile.clone();
        self.gives_door(&profile);
    }

    /// Shuts the doors that no tab uses, and opens those anew that went with the last connection.
    fn tend_doors(&mut self) {
        if self.browser.here.doors.is_empty() {
            return;
        }
        // Those of an engine that ended need none.
        let pages = self.browser.here.pages.iter();
        let runs = pages.filter(|(_, page)| page.web.is_some());
        let used: Vec<Profile> = runs.map(|(key, _)| self.profile_here(key)).collect();
        let doors: Vec<_> = { self.browser.here.doors.iter() }
            .map(|(profile, doorway)| (profile.clone(), doorway.again, doorway.is_given))
            .collect();
        for (profile, again, was_given) in doors {
            if !used.contains(&profile) {
                self.shuts_door(&profile);
            } else if again {
                self.opens_door(&profile);
                // Until it listens nothing is sent to where the last one was. A page that waits for
                // its first one waits on.
                if was_given {
                    self.gives_door(&profile);
                }
            }
        }
    }

    /// Why this address of the server's computer was not reached, where that is known.
    fn why_no_way(&self, key: &Key, url: &str) -> Option<String> {
        if !self.is_far(url) {
            return None;
        }
        let port = here::port(url)?;
        let doorway = self.browser.here.doors.get(&self.profile_here(key))?;
        let why = doorway.why.or_else(|| doorway.door.why(port))?;
        Some(why.words(port))
    }

    /// Hears what the pages said. Whether there is something to draw, and when to come again.
    pub(in crate::app) fn tick_here(&mut self, now: Millis) -> (bool, Option<Millis>) {
        self.browser.here.now = now;
        if std::mem::take(&mut self.browser.here.has_given_back) {
            self.sync_browser();
        }
        let is_known = self.tend_engine();
        self.tend_doors();
        self.tend_hosting();
        let waits = self.tend_waiting().into_iter();
        let waits = waits.chain(self.browser.here.opens_by).min();
        if self.browser.here.pages.is_empty() {
            return (is_known, waits);
        }
        self.every_pane(Self::fit_here);
        let (mut changed, mut due) = (self.tend_driven() || is_known, waits);
        let mut again = |at: Millis| due = Some(due.map_or(at, |due| due.min(at)));
        if let Some(at) = self.tend_films(now) {
            again(at);
        }
        let keys: Vec<Key> = self.browser.here.pages.keys().cloned().collect();
        for key in keys {
            let Some(page) = self.browser.here.pages.get_mut(&key) else {
                continue;
            };
            let Some(web) = page.web.clone() else {
                continue;
            };
            match web.tend() {
                Ok(true) => changed |= web.turned(),
                // It waits for the window, where nobody sees it.
                Ok(false) if page.watcher.is_none() => {}
                Ok(false) => {
                    page.looks = page.looks.saturating_add(1);
                    let is_long = page.looks > SOON_LOOKS;
                    again(now + if is_long { LATER } else { SOON });
                }
                Err(Lost::Engine(why)) => {
                    self.no_engine_here(why);
                    return (true, None);
                }
                Err(Lost::Page(why)) => {
                    self.page_stopped(&key, why);
                    changed = true;
                    continue;
                }
            }
            let is_seen = page.watcher.is_some();
            // What one tab does not take is there for another of its profile.
            if is_seen && let Some(text) = web.copied() {
                self.browser.copied = Some(text);
            }
            let mut broken = None;
            for news in web.news() {
                // It is for a recording or for marking, and nothing of the app's own looks different.
                changed |= !matches!(
                    news,
                    News::Frame(_) | News::Hand(_) | News::Looked(..) | News::Shot(_)
                );
                match news {
                    News::Frame(frame) => self.is_filmed(&key, frame),
                    News::Hand(hand) => self.is_handled(&key, hand, now),
                    News::Looked(number, came) => {
                        changed |= self.is_looked(&key, number, came, now);
                    }
                    News::Shot(shot) => changed |= self.is_shot(&key, shot),
                    News::Broken(what) => {
                        let driver = self.browser.here.pages.get(&key);
                        let driver = driver.and_then(|page| page.driver.clone());
                        let news = News::Broken(what.clone());
                        let is_agents =
                            driver.is_some_and(|driver| self.tells_driver(&key, &driver, &news));
                        if !is_agents {
                            broken = Some(what.name);
                        }
                    }
                    news => self.hears_here(&key, news),
                }
            }
            // One line, however many there were.
            if let Some(name) = broken.filter(|_| is_seen) {
                let words = format!("The download of {} broke off.", safe_name(&name));
                self.notify(Notice::error(words));
            }
        }
        let (is_said, at) = self.tend_marks(now);
        changed |= is_said;
        for at in at.into_iter().chain(self.report_here(now)) {
            again(at);
        }
        // What was just heard is often answered at once.
        changed |= self.tend_driven();
        if let Some(at) = self.tend_films(now) {
            again(at);
        }
        if self.browser.here.pages.values().any(|page| page.is_kept) {
            again(now + LATER);
        }
        (changed, due)
    }

    fn hears_here(&mut self, key: &Key, mut news: News) {
        // A link, a redirect or a script leads there as well as what is typed.
        let is_elsewhere = match &news {
            News::At(at) => self.is_of_the_server(&at.url),
            News::Failed(failed) => self.is_of_the_server(&failed.url),
            _ => false,
        };
        let no_way = match &news {
            News::Failed(failed) => self.why_no_way(key, &failed.url),
            _ => None,
        };
        if let Some(driver) =
            { self.browser.here.pages.get(key) }.and_then(|page| page.driver.clone())
            && self.tells_driver(key, &driver, &news)
        {
            if !matches!(news, News::Files(..)) {
                return;
            }
            // The person is not asked for that, and the engine has ended what they were asked before.
            news = News::Filed;
        }
        let Some(page) = self.browser.here.pages.get_mut(key) else {
            return;
        };
        match news {
            News::At(at) => {
                let is_new = page.failed.is_none_or(|failed| at.begun > failed);
                let was_loading = page.place.loading;
                // WebKit does not say that it goes to no such port: it shows an empty page.
                let blocked = here::blocked_port(&page.place.url).filter(|_| at.url == BLANK);
                if is_new && let Some(port) = blocked.filter(|_| page.place.loading) {
                    let words = format!(
                        "Browsers don't open pages on port {port}, which is kept for other programs."
                    );
                    page.fails(at.begun, page.place.url.clone(), NO_WAY, words);
                } else if is_new && is_elsewhere {
                    page.is_elsewhere(at.begun, at.url);
                } else if is_new {
                    page.failed = None;
                    page.before = None;
                    page.place.failure = None;
                    page.place.loading = at.loading;
                    page.place.title = at.title;
                    // A tab that nobody gave an address yet is at none.
                    if !(at.url.is_empty() || at.url == BLANK && page.place.url.is_empty()) {
                        page.place.url = at.url;
                    }
                } else if !is_elsewhere
                    && blocked.is_none()
                    && { page.place.failure.as_ref() }.is_some_and(|why| why.code != STOPPED)
                    && !at.url.is_empty()
                    && at.url != page.place.url
                {
                    // A load that failed leaves the engine at the page before.
                    page.before = Some(Place {
                        url: at.url,
                        title: at.title,
                        loading: false,
                        failure: None,
                        back: at.back,
                        forward: at.forward,
                    });
                }
                page.place.back = at.back || page.before.is_some();
                page.place.forward = at.forward;
                let is_there = was_loading && !page.place.loading;
                self.is_at(key);
                // It may be another page, or the same one anew.
                if is_there {
                    self.looks_at_marks(key);
                }
            }
            News::Failed(failed) if is_elsewhere => {
                page.is_elsewhere(failed.begun, failed.url);
                self.is_at(key);
            }
            News::Failed(failed) => {
                let (code, description) = no_way.map_or_else(
                    || (failed.code, failed.description),
                    |words| (NO_WAY, words),
                );
                page.fails(failed.begun, failed.url, code, description);
                self.is_at(key);
            }
            News::Local { wish, cannot } => {
                self.wishes_door(key, wish, cannot);
            }
            News::Free(wish) => {
                let profile = self.profile_here(key);
                let known = self.browser.here.doors.get(&profile);
                if known.is_some_and(|known| known.wish <= wish) {
                    self.shuts_door(&profile);
                }
            }
            News::Driven(_) | News::Frame(_) | News::Hand(_) | News::Shot(_) | News::Looked(..) => {
            }
            News::Crashed(_) if page.is_killed => {
                page.is_killed = false;
            }
            News::Crashed(begun) => {
                page.failed = Some(begun);
                // Pages that opened one another share a process, and the engine does not say which of them it was.
                let why =
                    "It crashed or used up its memory, or a page that it is connected with did.";
                self.stopped(key, why.into());
            }
            News::Popup {
                tab,
                is_window,
                by_agent,
            } => self.opened_by_page(key, tab, is_window, by_agent),
            News::Opens { url, by_agent } => self.opened_from(key, url, by_agent),
            News::Closed => {
                let id = Surface::Browser(key.1.clone()).id();
                self.close_surface_of(&key.0, &id);
            }
            News::Asks(question) => {
                let dialog = json!({"type": question.kind, "message": question.message,
                    "defaultValue": question.default, "dialogId": self.counted()});
                if let Some(page) = self.browser.here.pages.get_mut(key) {
                    page.question = dialog;
                }
                self.asks_here(key);
            }
            News::SignIn { host, realm, again } => {
                let mut message = format!("{host} asks you to sign in.");
                if !realm.is_empty() {
                    message.push_str(" It says: ");
                    message.push_str(&realm);
                }
                if again {
                    message.push_str(" The last name or password was not accepted.");
                }
                let id = self.counted();
                let dialog = json!({"type": "auth", "message": message, "defaultValue": "",
                    "dialogId": id, "authChallengeId": id});
                if let Some(page) = self.browser.here.pages.get_mut(key) {
                    page.sign_in = dialog;
                }
                self.asks_here(key);
            }
            News::Asked => {
                page.question = Value::Null;
                self.asks_here(key);
            }
            News::SignedIn => {
                page.sign_in = Value::Null;
                self.asks_here(key);
            }
            News::Files(multiple, accept) => {
                let id = self.counted();
                let message = json!({"type": "fileChooser", "id": id, "multiple": multiple,
                    "accept": accept});
                if let Some(page) = self.browser.here.pages.get_mut(key) {
                    page.chooser = Some(message.clone());
                }
                self.says_here(key, message);
            }
            News::Filed => {
                if let Some(chooser) = page.chooser.take() {
                    let gone = json!({"type": "fileChooserClosed", "id": chooser["id"]});
                    self.says_here(key, gone);
                }
            }
            News::Downloaded { what, size, file } => {
                let id = self.counted();
                let kept = Kept {
                    of: key.clone(),
                    file,
                };
                self.browser.here.files.insert(id.clone(), kept);
                self.offer_browser_download(Offered {
                    thread: key.0.clone(),
                    tab: key.1.clone(),
                    download: Download {
                        id,
                        name: safe_name(&what.name),
                        size,
                    },
                    state: Saving::Offered,
                    seen: false,
                });
            }
            News::Found(found) => {
                let watcher = page.watcher;
                self.every_pane(|main| {
                    if let Some(live) = &mut main.page.live
                        && Some(live.number) == watcher
                        && let Some(find) = &mut live.find
                    {
                        find.found = Some(found);
                    }
                });
            }
            News::Broken(_) => {}
        }
    }

    /// A name that no question or file of the server's has.
    fn counted(&mut self) -> String {
        self.browser.here.count += 1;
        format!("here-{}", self.browser.here.count)
    }

    /// The page asks something else than before, or nothing any more.
    fn asks_here(&mut self, key: &Key) {
        let Some(page) = self.browser.here.pages.get(key) else {
            return;
        };
        let asks = page.asks().clone();
        self.says_here(key, control(&asks));
        if asks.is_null() {
            let lent = &mut self.browser.here.lent;
            if let Some((_, pane)) = lent.take_if(|(of, _)| of == key) {
                self.browser.here.returns = Some(pane);
            }
            return;
        }
        if let Some(challenge) = asks["authChallengeId"].as_str() {
            self.asks_for_keys(key, Some(&format!("browser-username:{challenge}")));
        } else {
            let field = (asks["type"] == "prompt").then_some("browser-dialog-answer");
            self.asks_for_keys(key, field);
        }
    }

    /// A question that is typed in takes the keyboard where its page has it, and only there.
    fn asks_for_keys(&mut self, key: &Key, field: Option<&str>) {
        let watcher = { self.browser.here.pages.get(key) }.and_then(|page| page.watcher);
        self.every_pane(|main| {
            let live = main.page.live.as_ref();
            if live.is_some_and(|live| live.has_keys && Some(live.number) == watcher) {
                let pane = main.pane_key();
                let field = field.map(|field| (pane.clone(), field.to_owned()));
                main.browser.here.focus = field;
                main.browser.here.lent = Some((key.clone(), pane));
            }
        });
    }

    /// The person answered: the keyboard goes to the page once its question is gone.
    fn page_answered(&mut self) {
        if let Some((key, _)) = self.watched_here() {
            self.browser.here.lent = Some((key, self.pane_key()));
        }
    }

    /// Moves the keyboard between a page and what it asks. True when it is to be called again soon.
    pub(in crate::app) fn keyboard_here(&mut self, tx: &mut Tx) -> bool {
        if let Some((pane, field)) = self.browser.here.focus.take() {
            tx.focus_in(pane, field, false);
            return false;
        }
        if let Some(pane) = self.browser.here.returns.take() {
            // Not from another field that the person went to meanwhile.
            let asked = ["browser-dialog", "browser-sign-in"];
            if tx.focused_path().is_none() || asked.iter().any(|key| tx.focus_within(key)) {
                tx.focus_in(pane, PAGE, false);
            }
            return false;
        }
        // Another tab came in the place of the one with the keyboard. For Rune that is the same field,
        // so neither the page nor the engine hears of it: the keyboard is taken away and given anew.
        let Some((pane, is_taken)) = self.browser.here.passes.clone() else {
            return false;
        };
        let (mut is_shown, mut runs, mut has_keys) = (false, false, false);
        self.every_pane(|main| {
            if main.pane_key() == pane {
                is_shown = main.shown_browser_tab().is_some();
                runs = { main.watched_here() }.is_some_and(|(_, page)| page.web.is_some());
                has_keys = { main.page.live.as_ref() }.is_some_and(|live| live.has_keys);
            }
        });
        if is_shown && !runs {
            return false;
        }
        let is_nowhere = tx.focused_path().is_none();
        if is_shown && !has_keys && !is_nowhere && tx.focus_within(PAGE) {
            // It is gone with the next frame.
            if !is_taken {
                tx.blur();
                self.browser.here.passes = Some((pane, true));
            }
            return true;
        }
        self.browser.here.passes = None;
        if is_shown && is_nowhere {
            tx.focus_in(pane, PAGE, false);
        }
        false
    }

    /// Says it as the page's socket would, where the page is on the screen.
    pub(super) fn says_here(&mut self, key: &Key, message: Value) {
        let page = self.browser.here.pages.get(key);
        if let Some(number) = page.and_then(|page| page.watcher) {
            let seen = Seen::Said(message);
            self.every_pane(|main| main.browser_seen(number, &seen));
        }
    }

    /// A link was opened in a tab of its own: before the person, if they did it.
    fn opened_from(&mut self, key: &Key, url: String, by_agent: bool) {
        if self.is_full_here() {
            return;
        }
        let profile = self.browser_profile_of(&key.0, &key.1);
        self.new_tab_beside(key.0.clone(), url, profile.as_deref(), by_agent);
    }

    /// With those the server was asked for and has not named yet.
    fn is_full_here(&self) -> bool {
        self.browser.here.pages.len() + self.browser.opening as usize >= MOST_PAGES
    }

    /// A page opened a tab, which runs already: the server gives it a name, in the profile of the
    /// page. As in upstream's desktop app a tab that a page of the server's opens is one of the
    /// server's too, of no agent, in which any can work; it stays behind if an agent had it opened.
    /// A window of its own, as one to sign in is, stays the person's.
    fn opened_by_page(&mut self, key: &Key, web: Rc<dyn Tab>, is_window: bool, by_agent: bool) {
        if self.is_full_here() {
            return;
        }
        let page = self.browser.here.pages.get(key);
        let is_driven = page.is_some_and(|page| page.driver.is_some());
        let is_servers = is_driven && !is_window && self.draws_for_server();
        let profile = self.browser_profile_of(&key.0, &key.1);
        let profile = profile.unwrap_or_else(|| "default".to_owned());
        let stays_behind = is_servers && by_agent;
        self.names_opened(key.clone(), web, profile, is_servers, stays_behind);
    }

    fn names_opened(
        &mut self,
        opener: Key,
        web: Rc<dyn Tab>,
        profile: String,
        is_servers: bool,
        stays_behind: bool,
    ) {
        let mut call = browser::open(&opener.0, None);
        browser_settings::open_with(&mut call, self.device());
        if !is_servers {
            here::runs(&mut call);
        }
        call.payload["profileId"] = profile.as_str().into();
        self.browser.opening += 1;
        self.call(call, move |main, answer| {
            main.browser.opening = main.browser.opening.saturating_sub(1);
            let snapshot = match answer {
                Ok(snapshot) => snapshot,
                Err(refusal) => {
                    main.notify(Notice::error(refused(&refusal)));
                    return;
                }
            };
            let Some(tab) = main.knows_browser_tab(&opener.0, &snapshot) else {
                return;
            };
            let key = (opener.0.clone(), tab.clone());
            let known = { main.browser.threads.get(&key.0) }.and_then(|tabs| tabs.get(&tab));
            if is_servers && !known.is_some_and(|tab| tab.here) {
                // The server's tabs are not here any more: the page goes on as one of the person's.
                main.drop_surface(&key.0, &Surface::Browser(tab).id());
                main.closed_browser(&key.0, &key.1);
                main.names_opened(opener, web, profile, false, stays_behind);
                return;
            }
            let mut page = Page::new(Some(web), Place::default());
            page.epoch = main.run_of_thread(&opener.0);
            page.is_servers = is_servers;
            page.does(Does::Seen(false));
            main.browser.here.pages.insert(key.clone(), page);
            main.gives_page(&key);
            main.add_surface(&opener.0, &Surface::Browser(tab.clone()));
            if !stays_behind {
                main.says_here(&opener, json!({"type": "popup", "tabId": tab}));
            }
            main.sync_browser();
        });
    }

    /// Tells the server where the pages are that went on since. When to come again.
    fn report_here(&mut self, now: Millis) -> Option<Millis> {
        let mut next = None::<Millis>;
        let mut calls = Vec::new();
        let here = &mut self.browser.here;
        if here.epoch.is_empty() {
            return None;
        }
        for (key, page) in &mut here.pages {
            // Of its own tabs the server hears from their pages.
            if page.waits || page.is_servers || page.epoch != here.epoch {
                continue;
            }
            let Some(at) = page.report.filter(|_| !page.reporting) else {
                continue;
            };
            // From another clock, as at the first look.
            let at = at.min(now + REPORT_AFTER);
            page.report = Some(at);
            if at > now {
                next = Some(next.map_or(at, |next| next.min(at)));
                continue;
            }
            page.report = None;
            if page.told.as_ref() == Some(&page.place) {
                continue;
            }
            if let Some(call) = here::report(&key.0, &key.1, &page.place) {
                page.told = Some(page.place.clone());
                page.reporting = true;
                calls.push((key.clone(), call));
            }
        }
        for (key, call) in calls {
            // No sooner than this: a page can change its title without an end.
            let tab = { self.browser.threads.get(&key.0) }.and_then(|tabs| tabs.get(&key.1));
            if let Some(tab) = tab.cloned() {
                self.record_title(&key.0, &tab);
            }
            // What is not taken is told again over the next connection, with all others.
            self.call(call, move |main, _| {
                if let Some(page) = main.browser.here.pages.get_mut(&key) {
                    page.reporting = false;
                }
            });
        }
        next
    }

    /// Answers the page's picker from this computer.
    pub(in crate::app) fn gives_files_here(&mut self, files: Vec<PathBuf>) {
        if let Some((key, page)) = self.watched_here() {
            page.does(Does::Give(files));
            self.hears_here(&key, News::Filed);
        }
    }

    /// What the pages said until this moment.
    pub(in crate::app) fn hears_pages(&mut self) {
        self.tick_here(self.browser.here.now);
    }

    pub(in crate::app) fn signs_in_here(&mut self, with: Option<(String, String)>) {
        if let Some((_, page)) = self.watched_here() {
            page.does(Does::SignIn(with));
            self.page_answered();
        }
    }

    /// Saves what a page of this computer downloaded. False for one of the server's.
    pub(in crate::app) fn job_here(&self, id: &str, folder: PathBuf, name: String) -> Option<Job> {
        let file = self.browser.here.files.get(id)?.file.path.clone();
        Some(Job::Keep { file, folder, name })
    }

    /// The person is done with this download: the engine's own copy goes.
    pub(in crate::app) fn drops_here(&mut self, id: &str) {
        self.browser.here.files.remove(id);
    }

    /// What the server cannot do to a page that is not its own. False for all else.
    pub(in crate::app) fn adjusts_here(&mut self, tab: &str, change: Adjust) -> bool {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        if !self.browser_tab(tab).is_some_and(|tab| tab.here) {
            return false;
        }
        let key = (thread, tab.to_owned());
        let clear = match change {
            Adjust::HardReload => {
                if let Some(page) = self.browser.here.pages.get(&key) {
                    page.does(Does::HardReload);
                }
                self.tries_tabs_again();
                return true;
            }
            Adjust::ClearCookies => Clear::Cookies,
            Adjust::ClearCache => Clear::Cache,
            Adjust::Scheme(_) | Adjust::Zoom(_) => return false,
        };
        if let Some(engine) = self.web_engine().0 {
            engine.clear(&self.profile_here(&key), clear);
        }
        true
    }

    /// Opens the bar that finds words in the page. False where the page has none.
    pub(crate) fn find_in_page(&mut self) -> bool {
        if self
            .watched_here()
            .is_none_or(|(_, page)| page.web.is_none())
        {
            return false;
        }
        let Some(live) = &mut self.page.live else {
            return false;
        };
        let find = live.find.get_or_insert_default();
        let end = find.text.text.len();
        find.text.set_selection(0, end);
        true
    }

    /// The words in the bar are others.
    pub(crate) fn finds_in_page(&mut self) {
        let Some(find) = { self.page.live.as_mut() }.and_then(|live| live.find.as_mut()) else {
            return;
        };
        find.found = None;
        let words = find.text.text.to_string();
        if let Some((_, page)) = self.watched_here() {
            page.does(Does::Find(words));
        }
    }

    pub(crate) fn finds_on(&mut self, on: bool) {
        if let Some((_, page)) = self.watched_here() {
            page.does(Does::FindOn(on));
        }
    }

    pub(crate) fn close_page_find(&mut self) -> bool {
        let live = self.page.live.as_mut();
        let was = live.and_then(|live| live.find.take()).is_some();
        if was && let Some((_, page)) = self.watched_here() {
            page.does(Does::Find(String::new()));
        }
        was
    }

    /// Each page in a line, for the trial on a Mac. Of every pane, whichever has the keyboard.
    pub(in crate::app) fn pages_in_words(&self) -> String {
        let seen = self.of_all_panes(|main| main.watched_here().map(|(key, _)| key));
        let mut lines: Vec<String> = { self.browser.here.pages.iter() }
            .map(|(key, page)| {
                let at = &page.place;
                let failure = at.failure.as_ref().map(|failure| failure.code);
                let asks = page.asks()["type"].as_str().unwrap_or("nothing");
                let (is_seen, waits) = (seen.contains(&Some(key.clone())), page.chooser.is_some());
                format!(
                    "tab {} {} {:?} loading={} back={} failure={failure:?} asks={asks} files={waits} \
                     seen={is_seen} recorded={} driven={}\n",
                    key.1,
                    at.url,
                    at.title,
                    at.loading,
                    at.back,
                    page.is_recorded(),
                    page.driver.is_some()
                )
            })
            .collect();
        // As the server lists them, wherever their pages are.
        let listed = { self.browser.threads.values() }.flat_map(|tabs| tabs.all());
        lines.extend(listed.map(|tab| format!("listed {} here={}\n", tab.id, tab.here)));
        lines.sort();
        lines.push(self.hosting_in_words());
        for doorway in self.browser.here.doors.values() {
            lines.push(format!(
                "door {} listens={} given={} why={:?}\n",
                doorway.wish,
                doorway.door.address().is_some(),
                doorway.is_given,
                doorway.why
            ));
        }
        for offered in &self.browser_extras.offered {
            let (name, size) = (&offered.download.name, offered.download.size);
            lines.push(format!("download {name:?} {size}\n"));
        }
        let rooms = self.of_all_panes(|main| {
            let live = main.page.live.as_ref()?;
            let area = main.page.area.map(|area| (area.width, area.height));
            let found = live.find.as_ref().map(|find| find.found);
            Some(format!(
                "room {area:?} keys={} find={found:?} marks={:?}\n",
                live.has_keys,
                main.mark_tool().map(|tool| (main.marked(), tool))
            ))
        });
        lines.extend(rooms.into_iter().flatten());
        if let Some(float) = self.floating_tab().and_then(|_| self.float_frame()) {
            let (x, y, width) = (float.x, float.y, float.width);
            lines.push(format!("float {x:.0} {y:.0} {width:.0}\n"));
        }
        lines.concat()
    }

    /// This server is the one on this computer, as [`App::is_this_computer`] said last.
    pub(in crate::app) fn is_server_here(&self) -> bool {
        self.browser.here.with_server
    }

    /// The state directory of the server when that is on this computer, which is known only some time
    /// after the start.
    pub fn note_server_here(&mut self, state: Option<PathBuf>) {
        let is = state.is_some();
        self.browser.here.hosting.state = state;
        if std::mem::replace(&mut self.browser.here.with_server, is) == is {
            return;
        }
        for page in self.browser.here.pages.values() {
            page.does(Does::WithServer(is));
        }
        if !is {
            return;
        }
        // What was taken for another machine's is this one's after all.
        let mut there = Vec::new();
        for (key, page) in &mut self.browser.here.pages {
            let failure = page.place.failure.as_ref();
            if failure.is_some_and(|failure| failure.code == ELSEWHERE) {
                page.goes(page.place.url.clone());
                there.push(key.clone());
            }
        }
        for key in there {
            self.is_at(&key);
        }
        self.every_pane(|main| {
            if main.watches_here() && main.watched_here().is_none() {
                main.reconnect_browser();
            }
        });
    }
}

impl State {
    /// How many new tabs wait until it is known where they open.
    pub(super) fn waiting(&self) -> u32 {
        u32::try_from(self.opens.len()).unwrap_or(u32::MAX)
    }

    /// Those of the screen this one takes the place of: they run on.
    pub(super) fn take_over(&mut self, old: State, is_lost: impl Fn(&Key) -> bool) {
        *self = old;
        self.epoch.clear();
        // One that waited for its new tab will not hear of it, unless it is still to be asked for.
        let hosting = &self.hosting;
        let is_held = |(thread, tab): &Key| hosting.holds(thread, tab);
        self.pages
            .retain(|key, page| !page.waits || is_held(key) || is_lost(key));
        for page in self.pages.values_mut() {
            page.watcher = None;
            page.told_anew();
        }
        self.hosting.goes_on();
        // They ended with the connection. One that never came to be has its reason still.
        for doorway in self.doors.values_mut() {
            doorway.again = doorway.number.take().is_some() || doorway.is_given;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_of_a_devices_size_fits_its_room() {
        let room = (400.0, 600.0);
        let all = framed(room, None, 1.25);
        assert_eq!((all.width, all.height, all.zoom), (400.0, 600.0, 1.25));
        let small = framed(room, Some((300, 500)), 1.0);
        assert_eq!((small.width, small.height, small.zoom), (300.0, 500.0, 1.0));
        // Twice as wide as the room: half as large, and the page is still 800 of its own points.
        let wide = framed(room, Some((800, 600)), 1.0);
        assert_eq!((wide.width, wide.height, wide.zoom), (400.0, 300.0, 0.5));
        let zoomed = framed(room, Some((400, 300)), 2.0);
        assert_eq!((zoomed.width, zoomed.zoom), (400.0, 1.0));
        // In the small view over a conversation.
        for asked in 320..2000_u16 {
            let small = framed((320.0, 200.0), Some((asked.into(), 700)), 1.0);
            #[expect(clippy::cast_possible_truncation, reason = "as the engine has it")]
            let has = small.width / small.zoom as f32;
            assert!(
                (0.0..0.01).contains(&(has - f32::from(asked))),
                "{asked}: {has}"
            );
            assert_eq!((small.width.fract(), small.height.fract()), (0.0, 0.0));
            assert!(
                f64::from(small.height) / small.zoom <= 700.0 + 1e-3,
                "{asked}"
            );
        }
        // Where nobody looks.
        let unseen = framed((8000.0, 8000.0), Some((1024, 768)), 0.8);
        #[expect(clippy::cast_possible_truncation, reason = "as the engine has it")]
        let has = unseen.width / unseen.zoom as f32;
        assert!((1024.0..1024.01).contains(&has), "{has}");
    }
}
