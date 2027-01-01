//! The preview browser: the state, and what changes it.
//!
//! The server draws the pages, or this computer's web engine runs them ([`here`]). Each of a thread's browser tabs has a tab beside its conversation,
//! and only those that are shown have a socket: it paints into [`Live::picture`] by itself, so that a
//! new picture draws the image again and nothing else.

use crate::app::notices::Notice;
use crate::web_engine::is_web;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rune::{Key, KeyEvent, Pixels, TextEdit};
use serde_json::Value;
use talia_native_client::browser::{
    self, Act, Button, Control, Controller, Input, LocalServer, Mouse, Paint, Said, Seen,
    SelectMenu, Tab, Tabs, Watch, modifiers,
};
use talia_native_client::browser_record::Tap;
use talia_native_client::browser_settings;
use talia_native_client::client::{Action, NOT_SENT_LATE};
use talia_native_client::time::Millis;
use talia_native_client::{NOT_REACHED, News, Refusal, STALLED};

use super::Main;
use super::right::Surface;

pub(super) mod driven;
pub(super) mod films;
pub mod here;
mod history;
mod marks;

/// The address field.
pub const ADDRESS: &str = "browser-address";
/// All of a browser's tab.
pub(crate) const VIEW: &str = "browser-view";
/// The page, when it has the keyboard.
pub const PAGE: &str = "browser-page";
/// The largest picture asked for, as the server caps it.
const MOST: (f32, f32) = (7680.0, 4320.0);
/// While the pane is dragged, the page is not sized more often than this.
const RESIZE_EVERY: Millis = 150;
/// `NO_FRAME_TIMEOUT_MS`.
const NO_PICTURE_AFTER_MS: Millis = 10_000;
/// A JPEG of this size is the largest that is read.
const DECODE: u32 = 8192;

/// Where a tab goes on that opens as another one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goes {
    Here,
    /// Which has the app draw it, or its own browser, as any new tab of its.
    ToTheServer,
    /// Its own browser in any case.
    ToTheServersBrowser,
}

/// The room for the page, in points, and the window's scale.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

/// What became of a key pressed on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    /// It is the app's.
    No,
    Done,
    /// Out of the page.
    Leave,
    /// The clipboard goes into the page.
    Paste,
}

/// The room for the page and the largest picture, as they were said, and when.
type SaidSize = ((u32, u32), (u32, u32), Millis);

/// The tab that is watched, and what its socket has said.
pub struct Live {
    pub thread: String,
    pub tab: String,
    number: u64,
    /// Its page runs in this computer's web engine: there is no socket and no picture.
    pub here: bool,
    /// Such a page has the keyboard.
    pub has_keys: bool,
    /// The bar that finds words in such a page.
    pub find: Option<here::Find>,
    /// Another for every tab, so that a late picture of the one before lands nowhere.
    pub picture: Pixels,
    pub connected: bool,
    /// The picture's size, once there is one.
    pub size: Option<(u32, u32)>,
    /// The page's size in its own points.
    pub page: Option<(f64, f64)>,
    pub control: Option<Control>,
    /// Why there is no picture and will be none.
    pub over: Option<(u16, String)>,
    /// Connected, without a picture, since when: the server answers a new viewer with one within
    /// seconds, so a silence means its Chromium is not painting.
    waiting_since: Option<Millis>,
    pub stalled: bool,
    /// Where the agent's pointer went last, and whether it pressed.
    pub pointer: Option<(f64, f64, bool)>,
    pub select: Option<SelectMenu>,
    /// Why the server has no browser, as it says it.
    pub unavailable: Option<String>,
    /// The answer typed into the page's question.
    pub answer: TextEdit,
    /// What the server calls the question that is open, to tell it from one in the same words.
    question_id: String,
    /// The room and the largest picture last said, and when.
    said: Option<SaidSize>,
    /// The mouse buttons held down on the page, as their bits, and where the pointer was last.
    held: u8,
    at: (f64, f64),
    /// The keys held down on the page, to be let go when it loses the keyboard.
    keys: Vec<(String, String, u32)>,
}

impl Live {
    fn new(thread: String, tab: String, number: u64) -> Self {
        Self {
            thread,
            tab,
            number,
            here: false,
            has_keys: false,
            find: None,
            picture: Pixels::new(),
            connected: false,
            size: None,
            page: None,
            control: None,
            over: None,
            waiting_since: None,
            stalled: false,
            pointer: None,
            select: None,
            unavailable: None,
            answer: TextEdit::new(""),
            question_id: String::new(),
            said: None,
            held: 0,
            at: (0.0, 0.0),
            keys: Vec::new(),
        }
    }

    fn here(thread: String, tab: String, number: u64) -> Self {
        Self {
            here: true,
            connected: true,
            ..Self::new(thread, tab, number)
        }
    }

    /// The socket's number.
    pub(super) fn number(&self) -> u64 {
        self.number
    }
}

#[derive(Default)]
pub struct State {
    /// The events of all threads' tabs are followed.
    following: bool,
    pub(super) threads: HashMap<String, Tabs>,
    /// Whose list was asked for.
    asked: HashSet<String>,
    /// The tabs that have had their place in the panel, with the last request to be shown.
    seen: HashMap<String, Option<String>>,
    /// Tabs lost to a restart of the server whose pages are being opened again.
    reopening: HashSet<String>,
    /// Closed here, and not yet by the server.
    closing: HashSet<String>,
    /// Tabs being opened here.
    opening: u32,
    servers: Vec<LocalServer>,
    /// The stream of local servers, while somebody looks at their list.
    servers_stream: Option<u64>,
    /// What the page copied, for the clipboard.
    pub(super) copied: Option<String>,
    pub(super) records: super::browser_record::State,
    /// What was half typed into a question of a page that is not watched now, by thread and tab.
    half: HashMap<(String, String), Half>,
    /// The pages that run in this computer's web engine.
    pub(crate) here: here::State,
}

impl State {
    /// What the screen that this one takes the place of knew: a restart of the server is often the reason for that, and its
    /// tabs are lost with it only now.
    pub(super) fn take_over(&mut self, old: Self) {
        let threads = old.threads.into_iter();
        self.threads = threads
            .map(|(thread, tabs)| (thread, Tabs::signed_in_anew(tabs)))
            .collect();
        self.here.take_over(old.here, |(thread, tab)| {
            let tabs = self.threads.get(thread);
            tabs.is_some_and(|tabs| tabs.has_lost(tab))
        });
        self.opening = self.here.waiting();
        self.records.take_over(old.records);
    }
}

/// Words for a page's question that was not answered when the page was left: a prompt's answer
/// or a sign-in's name, never its password.
struct Half {
    question: [String; 5],
    words: String,
}

/// The page in a pane.
#[derive(Default)]
pub struct Shown {
    /// What stands in the address field.
    pub address: TextEdit,
    /// The address field has the keyboard.
    pub typing: bool,
    /// The pointer is on that field.
    pub(crate) address_pointed: bool,
    /// The keyboard is on that field or its button, and is seen there.
    pub(crate) address_reached: bool,
    pub area: Option<Area>,
    pub live: Option<Live>,
    /// An address for a tab whose page cannot be moved yet.
    waiting: Option<(String, String)>,
    /// When a size that was held back goes.
    due: Option<Millis>,
    /// When the page was last laid out.
    clock: Millis,
    /// The chat the floating browser is over.
    pub float: super::browser_float::Spot,
    /// The HTML file that the panel's file tab draws.
    pub(super) preview: Option<super::file_tools::Preview>,
}

/// The same, with every picture also going to the tab's recording.
fn recorded(paint: Paint, tap: Tap) -> Paint {
    Arc::new(move |jpeg: &[u8]| {
        tap.seen(jpeg);
        paint(jpeg)
    })
}

/// Reads a picture of the page and hands it to the image that shows it.
pub(super) fn painter(into: Pixels) -> Paint {
    Arc::new(move |jpeg: &[u8]| {
        let decoded = super::conversation::decode(jpeg, DECODE, DECODE)?;
        let (width, height) = decoded.size;
        into.set(width, height, decoded.rgba);
        Some((width, height))
    })
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "sizes of a window"
)]
fn whole(width: f32, height: f32) -> (u32, u32) {
    let side = |side: f32, most: f32| side.round().clamp(1.0, most) as u32;
    (side(width, MOST.0), side(height, MOST.1))
}

impl Main {
    /// There is a browser: the server's, which draws pages, or this computer's.
    #[must_use]
    pub fn browser_supported(&self) -> bool {
        self.server_draws_pages() || self.opens_here()
    }

    /// A tab of the open thread's browser.
    #[must_use]
    pub fn browser_tab(&self, tab: &str) -> Option<&Tab> {
        self.browser.threads.get(self.thread_id()?)?.get(tab)
    }

    #[must_use]
    pub fn browser_title(&self, thread: &str, tab: &str) -> String {
        let tab = { self.browser.threads.get(thread) }.and_then(|tabs| tabs.get(tab));
        tab.map_or_else(|| "Browser".to_owned(), Tab::label)
    }

    pub(super) fn browser_url(&self, thread: &str, tab: &str) -> String {
        let tab = { self.browser.threads.get(thread) }.and_then(|tabs| tabs.get(tab));
        tab.map(|tab| tab.url.clone()).unwrap_or_default()
    }

    /// Also one that waits to be opened again.
    pub(super) fn tab_or_held(&self, thread: &str, tab: &str) -> Option<&Tab> {
        let known = self.browser.threads.get(thread);
        let known = known.and_then(|tabs| tabs.get(tab));
        known.or_else(|| self.browser.here.hosting.held(thread, tab))
    }

    /// The id of the profile a tab is in.
    pub(super) fn browser_profile_of(&self, thread: &str, tab: &str) -> Option<String> {
        let shown = &self.tab_or_held(thread, tab)?.shown;
        let built_in = shown.profile.map(str::to_lowercase);
        shown.made_profile.clone().or(built_in)
    }

    /// The tab has no address yet.
    #[must_use]
    pub fn is_blank_page(&self, tab: &str) -> bool {
        self.browser_tab(tab).is_some_and(|tab| tab.url.is_empty())
    }

    #[must_use]
    pub fn local_servers(&self) -> &[LocalServer] {
        &self.browser.servers
    }

    /// The thread's page that is on the screen, else the first it has.
    pub(crate) fn browser_to_toggle(&self) -> Option<Surface> {
        let thread = self.thread_id()?;
        let of = |surface: &Surface| matches!(surface, Surface::Browser(_));
        let pages: Vec<_> = { self.surfaces_of(thread).into_iter() }
            .filter(of)
            .collect();
        let shown = |page: &&Surface| self.shows_beside(|surface| surface == *page);
        pages.iter().find(shown).or(pages.first()).cloned()
    }

    /// The tab of the server's browser whose page the pane shows.
    pub(super) fn shown_browser_tab(&self) -> Option<&str> {
        match self.surface() {
            Some(Surface::Browser(tab)) => Some(tab),
            _ => None,
        }
    }

    /// What is drawn has changed: a page nobody sees is let go, one that is seen again is
    /// watched, and a conversation comes back where it was read. Cheap when nothing changed.
    pub(super) fn follow_drawn_pages(&mut self) {
        self.note_width_followed();
        self.every_pane(|main| {
            main.follow_conversation();
            main.watch_shown_tab();
        });
    }

    /// Asks for and follows what the panes show now. Cheap when nothing changed.
    pub fn sync_browser(&mut self) {
        self.note_width_followed();
        self.follow_local_servers();
        if !self.browser_supported() {
            return;
        }
        if !self.browser.following {
            self.browser.following = true;
            self.follow(browser::follow_events(), |main, news| {
                main.browser_news(news)
            });
        }
        self.every_pane(|main| {
            main.settle_float();
            main.list_browser_tabs();
            main.watch_shown_tab();
        });
        self.settle_recordings();
        self.every_pane(Self::show_address);
        self.every_pane(Self::sync_browser_extras);
    }

    /// The open thread's tabs, once.
    fn list_browser_tabs(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        // A thread that is only begun has none.
        if self.thread_row().is_none() || !self.browser.asked.insert(thread.clone()) {
            return;
        }
        let call = browser::list(&thread);
        // A list that was refused is asked for again over the next connection, not with the next
        // change of the view.
        self.call(call, move |main, answer| {
            let answer = match answer {
                Ok(answer) => answer,
                Err(why) => {
                    if why.tag == NOT_REACHED {
                        main.browser.asked.remove(&thread);
                    }
                    return;
                }
            };
            main.runs_as(&thread, answer["serverEpoch"].as_str().unwrap_or_default());
            let own = main.own_tabs(&thread, &answer);
            let draws = main.draws_for_server();
            let tabs = main.browser.threads.entry(thread.clone()).or_default();
            let first = !tabs.listed;
            tabs.draws(draws);
            tabs.list(&answer, own);
            if first {
                // What is there when we first look is shown when it is asked for.
                for tab in tabs.all() {
                    main.browser
                        .seen
                        .entry(tab.id.clone())
                        .or_insert_with(|| tab.reveal.clone());
                }
            }
            main.place_here(&thread);
            main.place_browser_tabs(&thread);
            main.sync_browser();
        });
    }

    fn browser_news(&mut self, news: News) {
        match news {
            // The new connection's events start from nothing: the lists are asked for again.
            News::Again => {
                self.browser.asked.clear();
                self.report_here_again();
                self.sync_browser();
            }
            News::Values(events) => {
                let mut changed = HashSet::new();
                for event in &events {
                    let Some(thread) = event["threadId"].as_str() else {
                        continue;
                    };
                    self.runs_as(thread, event["serverEpoch"].as_str().unwrap_or_default());
                    if event["type"] == "closed"
                        && let Some(tab) = event["tabId"].as_str()
                    {
                        self.ends_here(thread, tab);
                    }
                    let draws = self.draws_for_server();
                    let tabs = self.browser.threads.entry(thread.to_owned()).or_default();
                    tabs.draws(draws);
                    tabs.apply(event);
                    if let Some(tab) = event["tabId"].as_str().and_then(|tab| tabs.get(tab)) {
                        let tab = tab.clone();
                        self.record_title(thread, &tab);
                    }
                    self.server_said(thread, event);
                    if event["type"] == "closed"
                        && let Some(tab) = event["tabId"].as_str()
                    {
                        self.browser.closing.remove(tab);
                        self.browser.seen.remove(tab);
                    }
                    changed.insert(thread.to_owned());
                }
                for thread in changed {
                    self.place_browser_tabs(&thread);
                }
                self.sync_browser();
                self.marked_page_moved();
            }
            // The server failed it: the client asks again by itself, after longer and longer.
            News::Ended(Some(why)) if why.tag == STALLED => {}
            // Refused: not followed again over this connection.
            News::Ended(why) => {
                self.ended_with(why.as_ref(), |main| main.browser.following = false)
            }
        }
    }

    /// Gives the thread's tabs their places beside its conversation, and takes away those that are
    /// gone. A tab that somebody else opens, such as the agent, stands behind what is shown there,
    /// unless it asks to be looked at. It never takes the keyboard.
    fn place_browser_tabs(&mut self, thread: &str) {
        let Some(tabs) = self.browser.threads.get(thread) else {
            return;
        };
        let mut shown = None;
        let mut add = Vec::new();
        let listed = tabs.listed;
        for tab in tabs.all() {
            if tab.hidden || self.browser.closing.contains(&tab.id) {
                continue;
            }
            // One that opens a lost page again takes that tab's place, with the answer.
            if !self.browser.reopening.is_empty()
                && !self.browser.seen.contains_key(&tab.id)
                && self.browser.opening == 0
            {
                continue;
            }
            let before = self.browser.seen.insert(tab.id.clone(), tab.reveal.clone());
            let had = (self.surfaces_of(thread).iter())
                .any(|one| matches!(one, Surface::Browser(id) if *id == tab.id));
            add.push(tab.id.clone());
            // Ours are shown by the answer that opened them.
            if self.browser.opening > 0 {
                continue;
            }
            let asked = tab.reveal.is_some() && before.as_ref() != Some(&tab.reveal);
            if before.is_none() && listed || asked {
                shown = Some((tab.id.clone(), tab.forced, had));
            }
        }
        let is_gone = |surface: &Surface| match surface {
            Surface::Browser(tab) => {
                listed
                    && tabs.get(tab).is_none()
                    && !self.browser.reopening.contains(tab)
                    && !self.browser.here.hosting.holds(thread, tab)
            }
            _ => false,
        };
        let gone = self.surfaces_of(thread).into_iter();
        let gone: Vec<_> = gone.filter(is_gone).collect();
        for tab in add {
            self.add_surface(thread, &Surface::Browser(tab));
        }
        for surface in gone {
            let lost = match &surface {
                Surface::Browser(tab) => { self.browser.threads.get_mut(thread) }
                    .and_then(|tabs| tabs.take_lost(tab))
                    .filter(|tab| !tab.url.is_empty()),
                _ => None,
            };
            match lost {
                Some(lost) => self.reopen_lost(thread, lost),
                None => {
                    self.drop_surface(thread, &surface.id());
                    if let Surface::Browser(tab) = &surface {
                        self.ends_here(thread, tab);
                    }
                }
            }
        }
        if let Some((tab, forced, had)) = shown {
            self.reveal_browser(thread, tab, forced, had);
        }
    }

    /// The thread's tabs have been listed.
    pub(super) fn browser_listed(&self, thread: &str) -> bool {
        self.browser
            .threads
            .get(thread)
            .is_some_and(|tabs| tabs.listed)
    }

    /// Opens a new tab of the open thread's browser, on an address or blank, and shows it.
    pub fn new_browser_tab(&mut self, url: Option<String>) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let said = |refusal: &Refusal| Notice::error(refused(refusal));
        self.new_browser_tab_in(thread, url, said);
    }

    /// [`Main::new_browser_tab`] in a chosen profile.
    pub fn new_browser_tab_in_profile(&mut self, profile: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let said = |refusal: &Refusal| Notice::error(refused(refusal));
        self.new_browser_tab_with(thread, None, Some(profile), false, said);
    }

    /// A new tab at the page another one shows, in its profile.
    pub(crate) fn duplicate_browser_tab(&mut self, thread: &str, tab: &str) {
        let Some(tab) = self.tab_or_held(thread, tab) else {
            return;
        };
        let (url, profile) = at_its_page(tab);
        self.reopen_browser_tab(thread.to_owned(), url, profile.as_deref());
    }

    /// A page lost to a restart of the server opens again, in its tab's place.
    fn reopen_lost(&mut self, thread: &str, lost: Tab) {
        if let Some(lost) = self.holds_lost(thread, lost) {
            self.opens_lost(thread, lost);
        }
    }

    pub(super) fn opens_lost(&mut self, thread: &str, lost: Tab) {
        let goes = if lost.here && self.why_not_here().is_none() {
            Goes::Here
        } else if lost.is_of_servers_browser() {
            // With its sign-ins, also when new tabs run here by now.
            Goes::ToTheServersBrowser
        } else {
            Goes::ToTheServer
        };
        self.open_as_another(thread, lost, goes);
    }

    /// The page of a tab opens as another one, in its place.
    fn open_as_another(&mut self, thread: &str, old: Tab, goes: Goes) {
        let here = goes == Goes::Here;
        if !self.browser.reopening.insert(old.id.clone()) {
            return;
        }
        let (url, profile) = at_its_page(&old);
        // The server refuses what a page made itself, and hears of it once the page has its tab.
        let url = url.filter(|url| !here || is_web(url));
        let mut call = browser::open(thread, url.as_deref());
        browser_settings::open_with(&mut call, self.device());
        if here && !(old.is_servers && self.draws_for_server()) {
            browser::here::runs(&mut call);
        }
        if goes == Goes::ToTheServersBrowser {
            call.payload["headless"] = true.into();
        }
        if let Some(profile) = profile {
            call.payload["profileId"] = profile.into();
        }
        let thread = thread.to_owned();
        let known = self.browser.threads.get(&thread);
        let asked_in = known.map(|tabs| tabs.epoch().to_owned());
        self.call(call, move |main, answer| {
            main.browser.reopening.remove(&old.id);
            let was = Surface::Browser(old.id.clone());
            // One that was lost is none of the server's any more.
            let known = main.browser.threads.get(&thread);
            let is_there = known.is_some_and(|tabs| tabs.get(&old.id).is_some());
            match answer {
                Ok(snapshot) => {
                    if let Some(tab) = main.knows_browser_tab(&thread, &snapshot) {
                        if here {
                            main.moves_here(&thread, &old.id, &tab);
                        }
                        main.put_surface(&thread, &Surface::Browser(tab), &was, false);
                        // Another run of the server can have another tab of that name.
                        let now = main.browser.threads.get(&thread);
                        if now.map(|tabs| tabs.epoch().to_owned()) == asked_in {
                            main.closed_browser(&thread, &old.id);
                        }
                    }
                }
                // Its page runs on: the next connection asks again.
                Err(refusal) if here && !is_there && refusal.tag == NOT_REACHED => {
                    // The thread may not have been listed yet since a new sign-in.
                    let tabs = main.browser.threads.entry(thread.clone()).or_default();
                    tabs.stays_lost(old);
                }
                Err(refusal) => {
                    if !is_there {
                        main.drop_surface(&thread, &was.id());
                        main.ends_here(&thread, &old.id);
                    }
                    main.notify(Notice::error(refused(&refusal)));
                }
            }
            main.sync_browser();
        });
    }

    /// A page that was closed opens again, as a new tab in the profile it had: never with other
    /// sign-ins. None is kept of tabs closed by an earlier version.
    pub(super) fn reopen_browser_tab(
        &mut self,
        thread: String,
        url: Option<String>,
        profile: Option<&str>,
    ) {
        let said = |refusal: &Refusal| Notice::error(refused(refusal));
        self.new_browser_tab_with(thread, url, profile, false, said);
    }

    /// A link of a page opens in a tab of its own, in the page's profile: `behind` what is shown, or
    /// before the person.
    pub(super) fn new_tab_beside(
        &mut self,
        thread: String,
        url: String,
        profile: Option<&str>,
        behind: bool,
    ) {
        let said = |refusal: &Refusal| Notice::error(refused(refusal));
        self.new_browser_tab_with(thread, Some(url), profile, behind, said);
    }

    /// [`Main::new_browser_tab`] for a thread that need not be the open one, saying `failed` where
    /// it cannot be done.
    pub(crate) fn new_browser_tab_in(
        &mut self,
        thread: String,
        url: Option<String>,
        failed: fn(&Refusal) -> Notice,
    ) {
        self.new_browser_tab_with(thread, url, None, false, failed);
    }

    /// The same, in a profile that need not be the default one.
    fn new_browser_tab_with(
        &mut self,
        thread: String,
        url: Option<String>,
        profile: Option<&str>,
        behind: bool,
        failed: fn(&Refusal) -> Notice,
    ) {
        let launcher = self.right.launcher.clone();
        let profile = profile.map(str::to_owned);
        let opens = move |main: &mut Self| {
            main.opens_browser_tab(thread, url, profile.as_deref(), behind, failed, launcher);
        };
        if let Some(opens) = self.waits_for_engine(Box::new(opens)) {
            opens(self);
        }
    }

    fn opens_browser_tab(
        &mut self,
        thread: String,
        url: Option<String>,
        profile: Option<&str>,
        behind: bool,
        failed: fn(&Refusal) -> Notice,
        launcher: Option<String>,
    ) {
        // It waited for them long enough. Without them it would be in the server's browser, and that for good.
        if self.waits_for_settings() {
            let late = Refusal {
                tag: NOT_REACHED.to_owned(),
                text: NOT_SENT_LATE.to_owned(),
            };
            self.notify(failed(&late));
            return;
        }
        self.tells_why_not_here();
        self.browser.opening += 1;
        let mut call = browser::open(&thread, url.as_deref());
        browser_settings::open_with(&mut call, self.device());
        if self.opens_here_at(url.as_deref()) && !self.draws_for_server() {
            browser::here::runs(&mut call);
        }
        if let Some(profile) = profile {
            call.payload["profileId"] = profile.into();
        }
        self.call(call, move |main, answer| {
            main.browser.opening = main.browser.opening.saturating_sub(1);
            match answer {
                Ok(snapshot) if behind => {
                    if let Some(tab) = main.knows_browser_tab(&thread, &snapshot) {
                        main.add_surface(&thread, &Surface::Browser(tab.clone()));
                        main.starts_behind(&(thread, tab));
                    }
                }
                Ok(snapshot) => main.browser_opened(&thread, &snapshot, launcher.as_deref()),
                Err(refusal) => {
                    main.notify(failed(&refusal));
                }
            }
        });
    }

    fn browser_opened(&mut self, thread: &str, snapshot: &Value, launcher: Option<&str>) {
        if let Some(tab) = self.knows_browser_tab(thread, snapshot) {
            self.surface_made(thread, &Surface::Browser(tab), launcher);
        }
    }

    /// The tab that the server opened for this app, by its answer.
    fn knows_browser_tab(&mut self, thread: &str, snapshot: &Value) -> Option<String> {
        let tab = snapshot["tabId"].as_str()?.to_owned();
        // The thread may have been heard of last before the server started again.
        let epoch = self.browser.here.epoch.clone();
        self.runs_as(thread, &epoch);
        let draws = self.draws_for_server();
        let tabs = self.browser.threads.entry(thread.to_owned()).or_default();
        tabs.draws(draws);
        tabs.opened(snapshot);
        if tabs.get(&tab).is_some_and(|tab| tab.here) {
            self.keep_own_tab(&(thread.to_owned(), tab.clone()), true);
        }
        let reveal = snapshot["revealRequest"]["id"].as_str().map(str::to_owned);
        self.browser.seen.insert(tab.clone(), reveal);
        Some(tab)
    }

    /// The tab was closed: the server's tab goes with it.
    pub(super) fn closed_browser(&mut self, thread: &str, tab: &str) {
        self.ends_here(thread, tab);
        let known = self.browser.threads.get(thread);
        if known.and_then(|tabs| tabs.get(tab)).is_none()
            || !self.browser.closing.insert(tab.into())
        {
            return;
        }
        let call = browser::close(thread, tab);
        let (thread, tab) = (thread.to_owned(), tab.to_owned());
        self.call(call, move |main, answer| {
            if let Err(refusal) = answer {
                main.notify(Notice::error(refusal.text));
                main.browser.closing.remove(&tab);
                main.place_browser_tabs(&thread);
                main.sync_browser();
            }
        });
    }

    /// A number for an [`Action::Watch`]: one count for all who watch a socket, of every server.
    /// A page that runs has its number in its key, and two servers can be on the window.
    pub fn watch_number(&mut self) -> u64 {
        static WATCHES: AtomicU64 = AtomicU64::new(0);
        WATCHES.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Opens the socket of the tab that is shown, and closes the one before.
    pub(super) fn watch_shown_tab(&mut self) {
        let wanted = self.watched_tab().and_then(|tab| {
            let thread = self.thread_id()?;
            let known = self.browser.threads.get(thread)?.get(tab)?;
            Some((thread.to_owned(), known.clone()))
        });
        let wanted = wanted
            .filter(|(_, tab)| !self.waits_for_hosting(tab))
            .map(|(thread, tab)| (thread, tab.id, tab.here));
        let watched = self.page.live.as_ref();
        let watched = watched.map(|live| (live.thread.clone(), live.tab.clone(), live.here));
        if wanted == watched {
            return;
        }
        if let Some(said) = self.leave_watched_page() {
            self.notify(Notice::error(said));
        }
        let (Some((thread, tab, _)), Some(area)) = (wanted, self.page.area) else {
            return;
        };
        self.watch_tab(thread, tab, area);
    }

    /// The watched page is left: put back, over its socket while that is still this pane's, and
    /// the socket closed. What there is to say about it comes back.
    pub(super) fn leave_watched_page(&mut self) -> Option<String> {
        self.record_left();
        let said = self.leave_marking();
        self.keep_half_answer();
        let watched = self.page.live.as_ref();
        let is_here = watched.is_some_and(|live| live.here);
        let watched = watched.map(|live| (live.thread.clone(), live.tab.clone(), live.number));
        if let Some((thread, tab, number)) = watched {
            if is_here {
                self.close_page_find();
                self.leave_here(&thread, &tab, number);
            } else if self.browser.records.keeps(&thread, &tab, number) {
                // A recorded tab keeps its socket for the movie, not for the person's control:
                // our server never ends that by itself.
                self.tell_browser(&Input::ReleaseControl);
            } else {
                self.act(Action::Unwatch { number });
            }
        }
        self.page.live = None;
        said
    }

    fn watch_tab(&mut self, thread: String, tab: String, area: Area) {
        let known = { self.browser.threads.get(&thread) }.and_then(|tabs| tabs.get(&tab));
        if known.is_some_and(|tab| tab.here) {
            return self.watch_here(thread, tab);
        }
        let number = self.watch_number();
        self.browser.records.watches(number, &thread, &tab);
        let live = Live::new(thread, tab, number);
        let most = whole(area.width * area.scale, area.height * area.scale);
        let watch = Watch {
            path: browser::path(&live.thread, &live.tab, most),
            paint: recorded(
                painter(live.picture.clone()),
                self.browser.records.tap(&live.thread, &live.tab),
            ),
        };
        self.page.live = Some(live);
        self.act(Action::Watch { number, watch });
    }

    /// "Try again" and "Reconnect": a socket from the start.
    pub fn reconnect_browser(&mut self) {
        if let Some(live) = self.page.live.take()
            && !live.here
        {
            self.act(Action::Unwatch {
                number: live.number,
            });
        }
        self.sync_browser();
    }

    /// The list of servers is followed while a blank tab offers them, and while the action on the
    /// card serves at an address that one of them can be listening on.
    fn follow_local_servers(&mut self) {
        let supported = self.browser_supported();
        let wanted = self.of_all_panes(|main| {
            let tab = main.watched_tab().and_then(|tab| main.browser_tab(tab));
            let blank = tab.is_some_and(|tab| tab.url.is_empty());
            (supported && blank) || main.action_port().is_some() || main.wants_servers()
        });
        match (wanted.contains(&true), self.browser.servers_stream) {
            (true, None) => {
                let number = self.follow(browser::follow_local_servers(), |main, news| {
                    match news {
                        News::Values(items) => {
                            if let Some(last) = items.last() {
                                main.browser.servers = browser::local_servers(last);
                                main.check_again();
                                main.sync_details_card();
                            }
                        }
                        // What was listed may be gone by now.
                        News::Again | News::Ended(_) => main.browser.servers.clear(),
                    }
                });
                self.browser.servers_stream = Some(number);
            }
            (false, Some(number)) => {
                self.browser.servers_stream = None;
                self.browser.servers.clear();
                self.unfollow(number);
            }
            _ => {}
        }
    }

    /// The field says where the shown tab is, unless somebody is writing in it.
    fn show_address(&mut self) {
        if self.page.typing {
            return;
        }
        let url = self
            .shown_browser_tab()
            .and_then(|tab| self.browser_tab(tab));
        let url = url.map(|tab| tab.url.clone()).unwrap_or_default();
        if *self.page.address.text != *url {
            self.page.address.replace_text(url);
        }
    }

    /// The address field got or lost the keyboard.
    pub fn typing_address(&mut self, typing: bool) {
        self.page.typing = typing;
        if !typing {
            self.show_address();
        }
    }

    /// Return in the address field.
    pub fn submit_address(&mut self) {
        let typed = self.page.address.text.to_string();
        if typed.trim().is_empty() {
            return;
        }
        let template = browser_settings::search_template(self.device());
        match browser_settings::address_for(&typed, &template) {
            Some(url) => self.browse_to(url),
            None => {
                self.notify(Notice::warning(INVALID));
            }
        }
    }

    /// Goes to an address in the tab that is shown.
    pub fn browse_to(&mut self, url: String) {
        self.record_visit(&url);
        let Some(tab) = self.watched_tab().map(str::to_owned) else {
            self.new_browser_tab(Some(url));
            return;
        };
        let control = self
            .page
            .live
            .as_ref()
            .and_then(|live| (live.tab == tab).then_some(live.control.as_ref()).flatten());
        if control.is_some_and(Control::yours) {
            self.tell_browser(&Input::Navigate(url));
            return;
        }
        if control.is_some_and(|control| control.operate) {
            self.tell_browser(&Input::TakeControl);
        }
        self.page.waiting = Some((tab, url));
    }

    /// Sends input to the watched tab. What the page's holder alone may send is dropped while
    /// somebody else moves it.
    pub fn tell_browser(&mut self, input: &Input) {
        if self.watches_here() {
            return self.does_here(input);
        }
        let Some(live) = &self.page.live else {
            return;
        };
        let yours = live.control.as_ref().is_some_and(Control::yours);
        let operates = live.control.as_ref().is_some_and(|control| control.operate);
        if !live.connected || !(yours || operates && input.without_control()) {
            return;
        }
        let number = live.number;
        self.record_sent(input);
        self.act(Action::Tell {
            number,
            message: input.message().into(),
        });
    }

    /// The pointer went off the page. While a button is held the page goes on hearing it.
    pub(crate) fn browser_pointer_left(&self) {
        if self.page.live.as_ref().is_some_and(|live| live.held == 0) {
            self.record_left();
        }
    }

    /// Whether what is done to the watched page reaches it.
    pub(super) fn browser_holds(&self) -> bool {
        let live = self.page.live.as_ref();
        live.is_some_and(|live| live.connected && live.control.as_ref().is_some_and(Control::yours))
    }

    /// The room for the page was laid out.
    pub fn browser_area(&mut self, area: Area, now: Millis) {
        self.page.clock = now;
        if self.page.area == Some(area) || area.width < 1.0 || area.height < 1.0 {
            return;
        }
        self.page.area = Some(area);
        if self.page.live.is_none() {
            self.sync_browser();
        }
        self.size_page(now);
    }

    /// Says how large the page is to be, and how large its pictures.
    fn size_page(&mut self, now: Millis) {
        self.page.due = None;
        let (Some(area), Some(live)) = (self.page.area, &self.page.live) else {
            return;
        };
        if !live.connected {
            return;
        }
        let room = whole(area.width, area.height);
        let most = whole(area.width * area.scale, area.height * area.scale);
        if let Some((said_room, said_most, at)) = live.said {
            if (said_room, said_most) == (room, most) {
                return;
            }
            if now - at < RESIZE_EVERY {
                self.page.due = Some(at + RESIZE_EVERY);
                return;
            }
        }
        let yours = live.control.as_ref().is_some_and(Control::yours);
        let operates = live.control.as_ref().is_some_and(|control| control.operate);
        if !operates {
            return;
        }
        // The floating player shows the page as it is, and does not size it.
        let sizes = yours && self.shown_browser_tab().is_some();
        self.tell_browser(&Input::FrameCap(most.0, most.1));
        // The page takes its size from whoever moves it.
        if sizes {
            self.tell_browser(&Input::Resize(room.0, room.1));
        }
        if let Some(live) = &mut self.page.live {
            live.said = yours.then_some((room, most, now));
        }
    }

    /// The watched socket, its thread and its tab.
    pub(super) fn browser_watched(&self) -> Option<(u64, &str, &str)> {
        let live = self.page.live.as_ref()?;
        Some((live.number, &live.thread, &live.tab))
    }

    /// Sends a message of another part of the browser. `false` when the page is not yours.
    pub(super) fn tell_browser_raw(&mut self, message: String) -> bool {
        let Some(live) = &self.page.live else {
            return false;
        };
        if live.here || !live.connected || !live.control.as_ref().is_some_and(Control::yours) {
            return false;
        }
        let number = live.number;
        self.act(Action::Tell {
            number,
            message: message.into(),
        });
        true
    }

    /// When a size that was held back is to go, or the agent's pointer is to fade.
    pub(super) fn browser_due(&self) -> Option<Millis> {
        let drawn = (self.page.live.as_ref())
            .filter(|live| !live.stalled && !live.here)
            .and_then(|live| live.waiting_since)
            .map(|since| since + NO_PICTURE_AFTER_MS);
        let due = [
            self.page.due,
            drawn,
            self.browser_extras_due(),
            self.pick_due(),
        ];
        due.into_iter().flatten().min()
    }

    pub(super) fn send_due_size(&mut self, now: Millis) {
        self.fade_browser_pointer(now);
        self.give_up_pick(now);
        if self.page.due.is_some_and(|due| due <= now) {
            self.size_page(now);
        }
        if let Some(live) = &mut self.page.live {
            if !live.connected || live.here || live.size.is_some() {
                live.waiting_since = None;
                live.stalled = false;
            } else if now - *live.waiting_since.get_or_insert(now) >= NO_PICTURE_AFTER_MS {
                live.stalled = true;
            }
        }
    }

    /// What the page copied since the last call.
    pub(super) fn take_browser_copy(&mut self) -> Option<String> {
        self.browser.copied.take()
    }

    /// What the watched socket says.
    pub(super) fn browser_seen(&mut self, number: u64, seen: &Seen) {
        let Some(live) = &mut self.page.live else {
            return;
        };
        if live.number != number {
            return;
        }
        match seen {
            Seen::Open => {
                live.connected = true;
                live.over = None;
                live.said = None;
            }
            Seen::Lost => {
                live.connected = false;
                live.control = None;
                live.select = None;
                live.held = 0;
                self.browser_extras_lost();
                self.marking_lost("The connection to the page was lost.");
            }
            Seen::Size(width, height) => live.size = Some((*width, *height)),
            Seen::Over { code, reason } => {
                live.connected = false;
                live.control = None;
                live.over = Some((*code, reason.clone()));
                self.browser_extras_lost();
                self.marking_lost("The page is gone.");
            }
            Seen::Said(value) => {
                if value["type"] == "control" {
                    let id = value["dialog"]["dialogId"].as_str();
                    id.unwrap_or_default().clone_into(&mut live.question_id);
                }
                self.browser_extras_said(value);
                if let Some(said) = browser::said(value) {
                    self.browser_said(said);
                }
            }
        }
    }

    fn browser_said(&mut self, said: Said) {
        let Some(live) = &mut self.page.live else {
            return;
        };
        match said {
            Said::Viewport(width, height) => live.page = Some((width, height)),
            Said::Control(control) => {
                let was = live.control.as_ref().is_some_and(Control::yours);
                let asked = live.control.as_ref().and_then(|old| old.dialog.as_ref());
                if control.dialog.is_some() && asked != control.dialog.as_ref() {
                    let default = control.dialog.as_ref().map(|one| one.default.clone());
                    live.answer = TextEdit::new(default.unwrap_or_default());
                }
                if !control.yours() {
                    live.held = 0;
                }
                if control.controller == Controller::You {
                    live.pointer = None;
                }
                let yours = control.yours();
                live.control = Some(control);
                if yours && !was {
                    live.said = None;
                    self.size_page(self.page.clock);
                }
                if yours
                    && let Some((tab, url)) = self.page.waiting.clone()
                    && self.page.live.as_ref().is_some_and(|live| live.tab == tab)
                {
                    self.page.waiting = None;
                    self.tell_browser(&Input::Navigate(url));
                }
                self.marking_needs_control();
                self.bring_back_half_answer();
            }
            Said::Pointer { x, y, click, .. } => live.pointer = Some((x, y, click)),
            Said::Popup(tab) => {
                let thread = live.thread.clone();
                let known = self.browser.threads.get(&thread);
                if self.thread_id() == Some(thread.as_str())
                    && known.is_some_and(|tabs| tabs.get(&tab).is_some())
                {
                    // A page opened from the player floats in its place.
                    if self.floating_tab().is_some() {
                        self.float_browser(&tab);
                    } else {
                        self.open_surface(Surface::Browser(tab));
                    }
                }
            }
            Said::Clipboard(text) => self.browser.copied = Some(text),
            Said::Select(menu) => live.select = Some(menu),
            Said::SelectClosed => live.select = None,
            // The page's file picker is `browser_extras`'s, which hears the same messages.
            Said::Files(_) => {}
            Said::Picking(many) => self.element_picking(many),
            Said::Selection(message) => self.element_selection(&message),
            Said::Picked(message) => self.element_picked(message.as_ref()),
            Said::Boxed(message) => self.element_boxed(&message),
            Said::Erased(message) => self.element_erased(&message),
            Said::Unavailable(why) => live.unavailable = Some(why),
        }
    }

    /// The pointer on the page, at a point of the room for it. `None` outside the picture.
    #[must_use]
    pub fn browser_point(&self, x: f32, y: f32) -> Option<(f64, f64)> {
        let (area, (width, height), scale) = self.page_in_room()?;
        if scale <= 0.0 {
            return None;
        }
        let left = (f64::from(area.width) - width * scale) / 2.0;
        let top = (f64::from(area.height) - height * scale) / 2.0;
        let at = ((f64::from(x) - left) / scale, (f64::from(y) - top) / scale);
        let inside = |value: f64, most: f64| value.clamp(0.0, most - 1.0).max(0.0);
        Some((inside(at.0, width), inside(at.1, height)))
    }

    /// The room for the page, the page's size in its own points, and how large one of them is drawn.
    fn page_in_room(&self) -> Option<(Area, (f64, f64), f64)> {
        let area = self.page.area?;
        let live = self.page.live.as_ref()?;
        if live.here {
            let tabs = self.browser.threads.get(&live.thread)?;
            let frame = self.frame_here(tabs.get(&live.tab)?)?;
            let points = |side: f32| f64::from(side) / frame.zoom;
            // It is not made larger than it was asked for, as a picture is.
            let page = (points(frame.width), points(frame.height));
            return Some((area, page, frame.zoom));
        }
        let (width, height) = live.page?;
        let scale = (f64::from(area.width) / width).min(f64::from(area.height) / height);
        Some((area, (width, height), scale))
    }

    /// Where a point of the page is in the room for it.
    #[must_use]
    pub fn browser_place(&self, x: f64, y: f64) -> Option<(f32, f32)> {
        let (area, (width, height), scale) = self.page_in_room()?;
        #[expect(clippy::cast_possible_truncation, reason = "points of a window")]
        let place = |value: f64, room: f32, side: f64| {
            ((f64::from(room) - side * scale) / 2.0 + value * scale) as f32
        };
        Some((place(x, area.width, width), place(y, area.height, height)))
    }

    /// A mouse button went down or up, or the pointer moved, at a point of the room for the page.
    pub fn browser_mouse(
        &mut self,
        act: Act,
        (x, y): (f32, f32),
        button: Button,
        clicks: u32,
        modifiers: u8,
    ) {
        let Some(at) = self.browser_point(x, y) else {
            return;
        };
        // While a box or a line is being marked, the page hears nothing of the pointer.
        if self.mark_pointer(act, at, button) {
            return;
        }
        // Asked to pick and not yet answered, a press belongs to neither: a server that does not
        // know the mark it would carry would hand it to the page, and press what is there.
        if act != Act::Move && self.asked_to_pick() && !self.mark_selects() {
            return;
        }
        let picking = self.mark_sent(act);
        let Some(live) = &mut self.page.live else {
            return;
        };
        match act {
            Act::Down => live.held |= button.bit(),
            Act::Up => live.held &= !button.bit(),
            Act::Move => {}
        }
        live.at = at;
        let held = live.held;
        let button = match act {
            Act::Move if held & 1 != 0 => Button::Left,
            Act::Move if held & 2 != 0 => Button::Right,
            Act::Move if held & 4 != 0 => Button::Middle,
            Act::Move => Button::None,
            _ => button,
        };
        self.tell_browser(&Input::Mouse(Mouse {
            act,
            at,
            button,
            held,
            clicks,
            modifiers,
            picking,
        }));
    }

    /// The wheel or two fingers moved over the page, down and right for positive numbers.
    pub fn browser_wheel(&mut self, (x, y): (f32, f32), by: (f32, f32), modifiers: u8) {
        let Some(at) = self.browser_point(x, y) else {
            return;
        };
        let by = (f64::from(by.0), f64::from(by.1));
        self.tell_browser(&Input::Wheel { at, by, modifiers });
    }

    /// Two fingers were moved apart or together over the page: for it that is the wheel with Control.
    pub fn browser_pinch(&mut self, at: (f32, f32), by: f32, modifiers: u8) {
        // Over a page of this computer's own only the marking is asked here, which would scroll.
        if by != 0.0 && !self.page.live.as_ref().is_some_and(|live| live.here) {
            self.browser_wheel(at, (0.0, by), modifiers);
        }
    }

    /// The page lost the keyboard: what is still held down is let go.
    pub fn leave_browser_page(&mut self) {
        let picking = self.mark_sent(Act::Up);
        let Some(live) = &mut self.page.live else {
            return;
        };
        let held = std::mem::take(&mut live.held);
        let keys = std::mem::take(&mut live.keys);
        let at = live.at;
        for (key, code, key_code) in keys {
            self.tell_browser(&Input::Key {
                down: false,
                key,
                code,
                key_code,
                text: None,
                modifiers: 0,
            });
        }
        for button in [Button::Left, Button::Right, Button::Middle] {
            if held & button.bit() != 0 {
                self.tell_browser(&Input::Mouse(Mouse {
                    act: Act::Up,
                    at,
                    button,
                    held: 0,
                    clicks: 1,
                    modifiers: 0,
                    picking,
                }));
            }
        }
        self.record_left();
    }

    /// Any message of the protocol, for the parts of the pane that have their own.
    pub fn send_browser(&mut self, message: &Value) {
        let Some(live) = &self.page.live else {
            return;
        };
        let number = live.number;
        if live.here {
            self.marks_told(message);
        } else if live.connected {
            self.act(Action::Tell {
                number,
                message: message.to_string().into(),
            });
        }
    }

    /// Text that is put into the page, such as what was pasted.
    pub fn browser_type(&mut self, text: String) {
        if !text.is_empty() {
            self.tell_browser(&Input::Text(text));
        }
    }

    /// A key went down or up on the page.
    pub fn browser_key(&mut self, down: bool, event: &KeyEvent) -> Pressed {
        // The keys of marking the page are not the page's.
        if self.marking_key(down, event) {
            return Pressed::Done;
        }
        // Escape is for the open list of a `<select>`, and the page gets nothing of it.
        if event.key == Key::Escape
            && !event.mods.shift
            && let Some(live) = &mut self.page.live
        {
            let held = live.keys.iter().any(|(name, ..)| name == "Escape");
            if (down && live.select.take().is_some()) || (!down && !held) {
                return Pressed::Done;
            }
        }
        let (input, (key, code, key_code)) = match page_key(down, event) {
            Ok(sent) => sent,
            Err(pressed) => {
                if matches!(pressed, Pressed::Paste) {
                    let mods = event.mods;
                    self.record_paste(modifiers(mods.alt, mods.ctrl, mods.logo, mods.shift));
                }
                return pressed;
            }
        };
        if let Some(live) = &mut self.page.live {
            live.keys
                .retain(|(name, at, _)| *name != key || *at != code);
            if down {
                live.keys.push((key, code, key_code));
            }
        }
        self.tell_browser(&input);
        Pressed::Done
    }

    /// What tells the open question of the watched tab from any other: its kind, the server's
    /// name for it, its words, what it offers and the page that asks.
    fn open_question(&self) -> Option<[String; 5]> {
        let live = self.page.live.as_ref()?;
        let dialog = live.control.as_ref()?.dialog.as_ref()?;
        let tabs = self.browser.threads.get(&live.thread);
        let tab = tabs.and_then(|tabs| tabs.get(&live.tab));
        Some([
            dialog.kind.clone(),
            live.question_id.clone(),
            dialog.message.clone(),
            dialog.default.clone(),
            tab.map(|tab| tab.url.clone()).unwrap_or_default(),
        ])
    }

    /// The page is left: what is half typed into its question waits for that question, in memory
    /// alone.
    fn keep_half_answer(&mut self) {
        // With nothing heard of the page since it was watched, what waits, waits on.
        let Some(live) = self
            .page
            .live
            .as_ref()
            .filter(|live| live.control.is_some())
        else {
            return;
        };
        let key = (live.thread.clone(), live.tab.clone());
        let half = self.open_question().and_then(|question| {
            let words = match question[0].as_str() {
                "prompt" if self.answers_page() => self.page.live.as_ref()?.answer.text.to_string(),
                "auth" => self.browser_sign_in()?.username.text.to_string(),
                _ => return None,
            };
            (!words.is_empty() || question[0] == "prompt").then_some(Half { question, words })
        });
        match half {
            Some(half) => self.browser.half.insert(key, half),
            None => self.browser.half.remove(&key),
        };
    }

    /// The page has said what it asks: words that waited for this very question come back, and
    /// anything else drops them.
    fn bring_back_half_answer(&mut self) {
        let Some(live) = &self.page.live else {
            return;
        };
        let key = (live.thread.clone(), live.tab.clone());
        let Some(half) = self.browser.half.remove(&key) else {
            return;
        };
        if self.open_question().as_ref() != Some(&half.question) {
            return;
        }
        let words = TextEdit::new(half.words);
        if half.question[0] == "auth" {
            if let Some(asked) = self.extras.sign_in_mut() {
                asked.username = words;
            }
        } else if let Some(live) = &mut self.page.live {
            live.answer = words;
        }
    }

    /// Whether the answer to the page's prompt was written over.
    pub(super) fn answers_page(&self) -> bool {
        self.page.live.as_ref().is_some_and(|live| {
            let dialog = live.control.as_ref().and_then(|one| one.dialog.as_ref());
            dialog.is_some_and(|one| one.kind == "prompt" && *live.answer.text != *one.default)
        })
    }

    /// Puts the page's own words back.
    pub(super) fn wipe_page_answer(&mut self) {
        if let Some(live) = &mut self.page.live {
            let dialog = live.control.as_ref().and_then(|one| one.dialog.as_ref());
            let default = dialog.map(|one| one.default.clone()).unwrap_or_default();
            live.answer = TextEdit::new(default);
        }
    }

    /// Answers the page's question.
    pub fn answer_browser_dialog(&mut self, accept: bool) {
        let text = self.page.live.as_ref().and_then(|live| {
            let prompt = live.control.as_ref()?.dialog.as_ref()?.kind == "prompt";
            (accept && prompt).then(|| live.answer.text.to_string())
        });
        self.tell_browser(&Input::Dialog { accept, text });
    }

    /// Chooses an entry of the page's list.
    pub fn browser_choose(&mut self, index: usize) {
        let Some(live) = &mut self.page.live else {
            return;
        };
        let Some(menu) = live.select.take() else {
            return;
        };
        self.tell_browser(&Input::Select { id: menu.id, index });
    }

    /// Nothing was chosen in it.
    pub(crate) fn close_browser_choices(&mut self) {
        if let Some(live) = &mut self.page.live {
            live.select = None;
        }
    }
}

/// What a key pressed on a page shown here sends to it, with the key's name, code and number. `Err`
/// for one that stays in the app.
pub(super) fn page_key(
    down: bool,
    event: &KeyEvent,
) -> Result<(Input, (String, String, u32)), Pressed> {
    let mods = event.mods;
    let shortcut = mods.cmd && !mods.shift;
    let sent = match &event.key {
        Key::Command(c) => {
            let c = c.to_ascii_lowercase();
            match c {
                // The app's own.
                'w' | 'n' | 'j' if shortcut => return Err(Pressed::No),
                'b' if mods.alt => return Err(Pressed::No),
                'v' if shortcut => return Err(if down { Pressed::Paste } else { Pressed::Done }),
                _ => typed(&c.to_string(), false),
            }
        }
        Key::Escape if mods.shift => {
            return Err(if down { Pressed::Leave } else { Pressed::Done });
        }
        Key::Text(text) => typed(text, !mods.cmd),
        Key::Enter => named("Enter", 13, Some("\r")),
        Key::Backspace => named("Backspace", 8, None),
        Key::Delete => named("Delete", 46, None),
        Key::Tab => named("Tab", 9, None),
        Key::Escape => named("Escape", 27, None),
        Key::Left => named("ArrowLeft", 37, None),
        Key::Up => named("ArrowUp", 38, None),
        Key::Right => named("ArrowRight", 39, None),
        Key::Down => named("ArrowDown", 40, None),
        Key::Home => named("Home", 36, None),
        Key::End => named("End", 35, None),
        Key::PageUp => named("PageUp", 33, None),
        Key::PageDown => named("PageDown", 34, None),
        _ => return Err(Pressed::No),
    };
    let Typed {
        key,
        code,
        key_code,
        text,
    } = sent;
    let input = Input::Key {
        down,
        key: key.clone(),
        code: code.clone(),
        key_code,
        text: text.filter(|_| down),
        modifiers: modifiers(mods.alt, mods.ctrl, mods.logo, mods.shift),
    };
    Ok((input, (key, code, key_code)))
}

/// A key as the web names it.
struct Typed {
    key: String,
    code: String,
    key_code: u32,
    text: Option<String>,
}

fn named(name: &str, key_code: u32, text: Option<&str>) -> Typed {
    Typed {
        key: name.to_owned(),
        code: name.to_owned(),
        key_code,
        text: text.map(str::to_owned),
    }
}

/// A key that types `text`. Only letters, digits and the space have a place on the keyboard that
/// is known from what they type.
fn typed(text: &str, writes: bool) -> Typed {
    let mut chars = text.chars();
    let one = chars.next().filter(|_| chars.next().is_none());
    let (code, key_code) = match one {
        Some(c) if c.is_ascii_alphabetic() => {
            let upper = c.to_ascii_uppercase();
            (format!("Key{upper}"), u32::from(upper))
        }
        Some(c) if c.is_ascii_digit() => (format!("Digit{c}"), u32::from(c)),
        Some(' ') => ("Space".to_owned(), 32),
        _ => (String::new(), 0),
    };
    Typed {
        key: text.to_owned(),
        code,
        key_code,
        text: writes.then(|| text.to_owned()),
    }
}

/// `Could not open this address`, as the web app says it.
const INVALID: &str = "Could not open this address. Enter an http or https URL.";

fn refused(refusal: &Refusal) -> String {
    if refusal.tag == "PreviewInvalidUrlError" {
        INVALID.to_owned()
    } else {
        format!("Unable to open browser. {}", refusal.text)
    }
}

/// What opens another tab at this one's page: the address and the profile.
fn at_its_page(tab: &Tab) -> (Option<String>, Option<String>) {
    let url = Some(tab.url.clone()).filter(|url| !url.is_empty());
    let profile = match tab.shown.profile {
        Some("Incognito") => Some("incognito".to_owned()),
        Some(_) => None,
        None => tab.shown.made_profile.clone(),
    };
    (url, profile)
}
