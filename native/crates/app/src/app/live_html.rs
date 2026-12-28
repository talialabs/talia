//! An app of an MCP server that runs (`super::mcp_frame`): this computer's web engine has its page
//! ([`crate::web_engine`]), and tells what the app says.

use std::collections::HashMap;
use std::rc::Rc;

use talia_native_client::attached::{self, Source};
use talia_native_client::client::random_uuid;
use talia_native_client::html::Page;
use talia_native_client::media_relay::Played;

use super::html::{Place, Size, Spot};
use super::mcp_frame;
use super::notices::Notice;
use super::{Main, Millis, links::Followed};
use crate::web_engine::mcp::{Opened, Said, tells};
use crate::web_engine::tab::Tabs;
use crate::web_engine::{Lost, Web};

/// Where no app can run.
pub const NO_ENGINE: &str = if cfg!(target_os = "linux") {
    "Apps need WebKitGTK on this computer: the package libwebkit2gtk-4.1-0 (webkit2gtk4.1)."
} else {
    "Apps cannot run on this computer."
};
/// How many apps run at once.
pub const MOST: usize = 6;
/// When to look again for a page that waits for its place in the window: soon, and after some
/// looks later.
const SOON: Millis = 50;
const LATER: Millis = 1_000;
const SOON_LOOKS: u32 = 40;
/// How long after a press a link may open.
pub const PRESSED: Millis = 5_000;
/// One page that runs.
pub struct Live {
    pub spot: Spot,
    pub page: Page,
    pub size: Size,
    /// Its height in CSS pixels.
    pub height: u32,
    pub number: u64,
    /// Its page, once the server has said where the document is.
    pub web: Option<Rc<dyn Web>>,
    /// The document has started.
    pub ready: bool,
    looks: u32,
    used: u64,
    /// When a press went to the page, until a link was opened for it.
    pub(super) armed: Option<Millis>,
    /// When what runs is an MCP app: its host.
    pub app: Option<Box<mcp_frame::Run>>,
    /// Where its document is, whether it is dark and whether it copies, while it is found out whether there is a sandbox.
    due: Option<(String, bool, bool)>,
    /// It was started without a sandbox: what is known of that now.
    pub bare: Option<Tabs>,
}

impl Live {
    pub(super) fn new(
        spot: Spot,
        page: Page,
        size: Size,
        height: u32,
        number: u64,
        app: Option<Box<mcp_frame::Run>>,
    ) -> Self {
        Self {
            spot,
            page,
            size,
            height,
            number,
            web: None,
            ready: false,
            looks: 0,
            used: 0,
            armed: None,
            app,
            due: None,
            bare: None,
        }
    }
}

#[derive(Default)]
pub struct State {
    pages: Vec<Live>,
    /// Why a page was not run or was closed, until the pointer leaves it.
    refused: HashMap<(Spot, String), String>,
    /// Links pressed, for the window to open.
    links: Vec<(Spot, String, bool)>,
    /// Scrolls nothing in a page took.
    scrolls: Vec<(Spot, f64)>,
    copied: Option<String>,
    clock: u64,
    /// The time, for what has to have just been.
    now: Millis,
}

impl State {
    /// Whether a press is recent enough to open a link; it opens one.
    pub(super) fn pressed(&mut self, number: u64) -> bool {
        let now = self.now;
        let armed = self.number(number).and_then(|one| one.armed.take());
        armed.is_some_and(|at| now - at <= PRESSED)
    }

    #[must_use]
    pub fn all(&self) -> &[Live] {
        &self.pages
    }

    #[must_use]
    pub fn get(&self, spot: Spot, attachment: &str) -> Option<&Live> {
        self.pages
            .iter()
            .find(|one| one.spot == spot && one.page.attachment == attachment)
    }

    #[must_use]
    pub fn refused(&self, spot: Spot, attachment: &str) -> Option<&str> {
        let key = (spot, attachment.to_owned());
        self.refused.get(&key).map(String::as_str)
    }

    pub(super) fn refuse(&mut self, spot: Spot, attachment: &str, why: &str) {
        let key = (spot, attachment.to_owned());
        self.refused.insert(key, why.to_owned());
    }

    pub(super) fn push(&mut self, mut live: Live) {
        self.clock += 1;
        live.used = self.clock;
        self.pages.push(live);
    }

    pub(super) fn copy(&mut self, text: String) {
        self.copied = Some(text);
    }

    pub(super) fn open_link(&mut self, spot: Spot, url: String) {
        self.links.push((spot, url, false));
    }

    pub(super) fn number(&mut self, number: u64) -> Option<&mut Live> {
        self.pages.iter_mut().find(|one| one.number == number)
    }
}

impl Main {
    /// What the time is, told before anything that has to have just happened is looked at.
    pub fn page_time(&mut self, now: Millis) {
        self.html.live.now = now;
        self.sync_live_pages();
    }

    /// The pointer left a page: a refusal is not held against the next time.
    pub fn left_page(&mut self, spot: Spot, attachment: &str) {
        let key = (spot, attachment.to_owned());
        if self.html.live.refused.remove(&key).is_some() {
            self.html.version += 1;
        }
    }

    /// Closes what was looked at longest ago until there is room for one more. An app that is
    /// not done with what it asked for stays; false when that leaves no room.
    pub(super) fn room_for_live(&mut self) -> bool {
        while self.html.live.pages.len() >= MOST {
            let free = |one: &&Live| !one.app.as_ref().is_some_and(|run| run.busy());
            let pages = self.html.live.pages.iter().filter(free);
            let Some(number) = pages.min_by_key(|one| one.used).map(|one| one.number) else {
                return false;
            };
            self.close_live(number);
        }
        true
    }

    /// Every place is held by an app that is not done.
    pub(super) fn say_no_room(&mut self, what: &str) {
        let why = "Answer what the other apps are waiting for first.";
        self.notify(Notice::error(what).text(why));
    }

    pub(super) fn close_live(&mut self, number: u64) {
        let pages = &mut self.html.live.pages;
        let Some(at) = pages.iter().position(|one| one.number == number) else {
            return;
        };
        pages.remove(at);
        self.mcp_frame.closed(number);
        self.html.version += 1;
    }

    /// Closes the apps whose pane is gone. Else one stays for as long as its row is there.
    fn sync_live_pages(&mut self) {
        let live = self.html.live.pages.iter();
        let gone = live.filter(|live| self.pane_ref(live.spot.pane).is_none());
        let gone: Vec<u64> = gone.map(|live| live.number).collect();
        for number in gone {
            self.close_live(number);
        }
    }

    /// Nothing runs on a server that is put aside or left.
    pub(super) fn close_live_pages(&mut self) {
        while let Some(number) = self.html.live.pages.first().map(|one| one.number) {
            self.close_live(number);
        }
        self.html.live.links.clear();
        self.html.live.scrolls.clear();
    }

    /// Asks for the document of an app that was just put among those that run, and runs it.
    pub(super) fn open_live(&mut self, number: u64, dark: bool, copies: bool) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let call = attached::ask_app(&live.page.attachment, &random_uuid());
        self.call(call, move |main, answer| {
            if answer.as_ref().is_ok_and(|answer| !attached::proof(answer)) {
                main.end_live(number, |server| {
                    format!(
                        "The {server} app needs a newer talia server on this environment. Update \
                         the server to use it."
                    )
                });
                return;
            }
            let path = answer.ok().and_then(|answer| {
                let own = |path: &&str| path.starts_with('/') && !path.starts_with("//");
                attached::address(&answer).filter(own).map(str::to_owned)
            });
            let Some(path) = path else {
                main.live_unloaded(number);
                return;
            };
            main.get_file(
                Source::App(path),
                |_| None,
                move |main, file| match file.ok().and_then(|file| Played::read(&file.bytes)) {
                    Some(played) => main.run_live(number, &played.address, dark, copies),
                    None => main.live_unloaded(number),
                },
            );
        });
    }

    pub(crate) fn run_live(&mut self, number: u64, address: &str, dark: bool, copies: bool) {
        let (engine, waker) = self.web_engine();
        let (Some(engine), Some(live)) = (engine, self.html.live.number(number)) else {
            return;
        };
        let tabs = engine.tabs();
        if matches!(tabs, Tabs::Untried | Tabs::Trying) {
            engine.tries_tabs(false, waker);
            live.due = Some((address.to_owned(), dark, copies));
            return;
        }
        // An app has no other place to run, so it runs all the same, and the person is told.
        live.bare = matches!(&tabs, Tabs::Not(unfit) if unfit.is_boxless).then_some(tabs);
        let scheme = if dark { "dark" } else { "light" };
        live.web = Some(engine.run(Opened {
            is_boxed: live.bare.is_none(),
            // It is drawn before it hears from its host, so it reads the first theme there.
            address: format!("{address}?t3-color-scheme={scheme}"),
            copies,
            ground: live.size.ground(),
            key: crate::live_html_view::key_of(number),
            waker,
        }));
        self.html.version += 1;
    }

    /// Runs what waited until it was known whether there is a sandbox, and follows that for those that have none.
    fn tend_boxes(&mut self) {
        let Some(engine) = self.web_engine().0 else {
            return;
        };
        let tabs = engine.tabs();
        let live = &mut self.html.live;
        for bare in live.pages.iter_mut().filter_map(|one| one.bare.as_mut()) {
            if *bare != tabs {
                *bare = tabs.clone();
                self.html.version += 1;
            }
        }
        if matches!(tabs, Tabs::Untried | Tabs::Trying) {
            return;
        }
        let due = live.pages.iter_mut();
        let due = due.filter_map(|one| Some((one.number, one.due.take()?)));
        for (number, (address, dark, copies)) in due.collect::<Vec<_>>() {
            self.run_live(number, &address, dark, copies);
        }
    }

    fn live_unloaded(&mut self, number: u64) {
        self.end_live(number, |server| format!("Unable to load the {server} app"));
    }

    /// Closes an app and says why, where it stood.
    fn end_live(&mut self, number: u64, why: impl FnOnce(&str) -> String) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let key = (live.spot, live.page.attachment.clone());
        let why = why(&live.page.title);
        self.close_live(number);
        self.html.live.refused.insert(key, why);
    }

    pub(super) fn tell_live(&mut self, number: u64, script: String) {
        let live = self.html.live.number(number);
        if let Some(web) = live.and_then(|live| live.web.as_ref()) {
            web.hears(script);
        }
    }

    /// Has an app hear what its host says.
    pub(super) fn post_live(&mut self, number: u64, data: &serde_json::Value) {
        self.tell_live(number, tells(data));
    }

    /// Hears the apps that run. Whether something is to be drawn anew, and when to look again.
    pub fn tick_live(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let before = self.html.version;
        self.tend_boxes();
        let mut due = None;
        let pages = self.html.live.pages.iter();
        let pages: Vec<_> = pages
            .filter_map(|live| Some((live.number, Rc::clone(live.web.as_ref()?))))
            .collect();
        let mut turned = false;
        for (number, web) in pages {
            match web.tend() {
                Ok(true) => {}
                Ok(false) => {
                    if let Some(live) = self.html.live.number(number) {
                        live.looks = live.looks.saturating_add(1);
                        let next = if live.looks > SOON_LOOKS { LATER } else { SOON };
                        let next = now + next;
                        due = Some(due.map_or(next, |due: Millis| due.min(next)));
                    }
                }
                Err(Lost::Engine(why)) => {
                    eprintln!("talia: no web engine for MCP apps: {why}");
                    self.end_live(number, |_| NO_ENGINE.to_owned());
                    continue;
                }
                Err(Lost::Page(why)) => {
                    self.end_live(number, |_| why);
                    continue;
                }
            }
            for said in web.said() {
                self.live_said(number, said, now);
            }
            if let Some(text) = web.copied() {
                self.html.live.copied = Some(text);
            }
            turned |= web.turned();
        }
        // A cursor is of the row, which is drawn anew only with another version.
        self.html.version += u64::from(turned);
        (self.html.version != before, due)
    }

    fn live_said(&mut self, number: u64, said: Said, now: Millis) {
        self.html.live.now = now;
        self.html.live.clock += 1;
        let used = self.html.live.clock;
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let left = |server: &str| format!("The {server} app left its page and was stopped");
        match said {
            Said::Born if live.ready => self.end_live(number, left),
            Said::Born => {
                live.ready = true;
                self.html.version += 1;
            }
            Said::Closed => self.end_live(number, left),
            Said::Pressed => {
                live.armed = Some(now);
                live.used = used;
            }
            Said::Escape => {
                if self.mcp_frame.is_full(number) {
                    self.leave_full();
                }
            }
            Said::Chain(by) => {
                let spot = live.spot;
                self.html.live.scrolls.push((spot, by));
            }
            Said::Copy { id, text } => self.app_copy(number, id, &text),
            Said::App(data) => self.app_said(number, &data),
        }
    }

    /// The links a person pressed in a page, opened as a link of a message is. What is given back
    /// is for the system's browser.
    pub fn open_page_links(&mut self) -> Vec<String> {
        let mut outside = Vec::new();
        for (spot, url, held) in std::mem::take(&mut self.html.live.links) {
            let followed = self.in_pane(spot.pane, |main| main.follow_link(&url, held));
            match followed {
                Some(Followed::Browser(url)) => outside.push(url),
                Some(Followed::Nothing) => {
                    self.notify(Notice::error("Unable to open link").text(url));
                }
                Some(Followed::Done) | None => {}
            }
        }
        outside
    }

    /// The scrolls pages did not take, each with the key of what is to scroll.
    pub fn take_page_scrolls(&mut self) -> Vec<(String, f64)> {
        let scrolls = std::mem::take(&mut self.html.live.scrolls);
        scrolls
            .into_iter()
            .filter_map(|(spot, by)| {
                let key = match spot.place {
                    Place::Conversation => self.with_pane(spot.pane, Self::scroll_key)?,
                    Place::Dialog => crate::live_html_view::LARGE_SCROLL.to_owned(),
                    Place::Side | Place::File => return None,
                };
                Some((key, by))
            })
            .collect()
    }

    pub fn take_page_copy(&mut self) -> Option<String> {
        self.html.live.copied.take()
    }
}
