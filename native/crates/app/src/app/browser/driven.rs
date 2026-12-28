//! The server's own tabs that run in this computer's web engine, as in upstream's desktop app: the
//! server drives the page the person sees, and has agents work in it.
//!
//! That is so only with the server on this computer, for whose app this one then stands ([`Host`]).
//! It says which pages it has; what the server does in one comes as an [`Order`], for that page
//! alone, and what the engine says goes back.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{Value, json};
use talia_native_client::Action;
use talia_native_client::browser::driver::{Came, Driver, Heard, Order};
use talia_native_client::browser::here;
use talia_native_client::browser::host::{Host, Said};
use talia_native_client::browser::{Seen, Tab};
use talia_native_client::browser_settings;
use talia_native_client::time::Millis;

use super::here::{BLANK, Page, framed};
use crate::app::Main;
use crate::web_engine::tab::{Does, Fetched, News, Tabs};

type Key = (String, String);

/// The numbers of the hosts among all that is watched.
pub const HOSTS: u64 = 1 << 37;
/// A page that nobody has looked at yet is as large as one of the server's browser.
const UNSEEN: (u32, u32) = (1280, 800);
const LARGEST: f32 = 8000.0;
/// After that a tab that waits for this app to be the server's waits no more. It counts anew once the server's folder is
/// known, which after an update is some time after the start.
const AWAITED: Millis = 3_000;
/// The same once the server did not take this app: another one can have its tabs. But the server may only not have seen yet
/// that this app's connection before is over, so it is asked again a few times.
const REFUSED: Millis = 1_000;

#[derive(Default)]
pub(crate) struct Hosting {
    host: Option<Host>,
    /// The number of its watch, over this connection.
    number: Option<u64>,
    /// The server takes this app for the one that draws its tabs.
    is_open: bool,
    /// It soon will, as far as this app can see: the server's tabs that an app draws wait for that.
    is_awaited: bool,
    /// The server did not take this app when it last asked. That is told once, maybe long before a tab waits.
    is_refused: bool,
    /// One waits.
    waits: Option<Waits>,
    /// Those of this app that a restart of the server took, with their threads: opened now, the server would have
    /// them in its own browser from then on.
    held: Vec<(String, Tab)>,
    /// The state directory of the server on this computer.
    pub(super) state: Option<PathBuf>,
    /// The sizes that somebody elsewhere looks at tabs in.
    sizes: HashMap<Key, (u32, u32)>,
}

#[derive(Clone, Copy, Default)]
struct Waits {
    /// Known with the next look.
    until: Option<Millis>,
    /// The server's folder was known then.
    knows: bool,
    /// Not for long any more, since the server refused this app.
    is_short: bool,
}

impl Hosting {
    /// Such a tab keeps its place, and its page.
    pub(super) fn holds(&self, thread: &str, tab: &str) -> bool {
        self.held(thread, tab).is_some()
    }

    pub(super) fn held(&self, thread: &str, tab: &str) -> Option<&Tab> {
        let mut held = self.held.iter();
        let found = held.find(|(of, one)| of == thread && one.id == tab);
        found.map(|(_, one)| one)
    }

    /// The person closed it.
    pub(super) fn lets_go(&mut self, thread: &str, tab: &str) {
        self.held.retain(|(of, one)| of != thread || one.id != tab);
    }

    /// Over the next connection it is said anew which pages are here.
    pub(super) fn goes_on(&mut self) {
        self.is_awaited |= self.is_open;
        self.number = None;
        self.is_open = false;
    }

    /// The page goes on under another name, which is one of the server's tabs or not any more.
    pub(super) fn moves(&self, page: &mut Page, old: &Key, new: &Key, is_servers: bool) {
        page.is_servers &= is_servers;
        if let Some(host) = &self.host {
            if page.is_servers && page.driver.is_some() {
                host.moves(old, new);
            } else if page.driver.take().is_some() {
                page.film = None;
                host.detach(old);
            }
        }
    }
}

impl Main {
    /// New tabs are the server's own, which run here all the same.
    pub(in crate::app) fn draws_for_server(&self) -> bool {
        self.browser.here.hosting.is_open && self.why_not_here().is_none()
    }

    /// Keeps a tab of the server's that is to be opened again until the server knows this app over the new connection, also
    /// one whose page nobody has looked at yet. Gives it back where that is not to be waited for.
    pub(super) fn holds_lost(&mut self, thread: &str, mut lost: Tab) -> Option<Tab> {
        let is_ours = lost.is_servers && lost.was_here && !lost.is_of_servers_browser();
        let runs = self.why_not_here().is_none();
        let hosting = &mut self.browser.here.hosting;
        if !(is_ours && runs) || hosting.host.is_none() || hosting.is_open {
            return Some(lost);
        }
        // It did not count as that since the connection was lost, if it had no page.
        lost.here = true;
        hosting.is_awaited = true;
        hosting.waits.get_or_insert_default();
        hosting.held.push((thread.to_owned(), lost));
        None
    }

    /// Opens those, as the server's where that knows this app by now and else as this app's own: they stay here with their
    /// sign-ins either way.
    fn opens_held(&mut self) {
        for (thread, lost) in std::mem::take(&mut self.browser.here.hosting.held) {
            self.opens_lost(&thread, lost);
        }
    }

    /// The server is the one on this computer by its folder: this app will draw its tabs, once its web
    /// engine is tried and the server has heard of it.
    pub fn awaits_server_here(&mut self) {
        self.browser.here.hosting.is_awaited = true;
    }

    /// Whether the pictures of a tab are not asked for yet. The server would draw it in its own browser
    /// from then on for good, though its page and sign-ins were on this computer until the app ended.
    pub(super) fn waits_for_hosting(&mut self, tab: &Tab) -> bool {
        let waits = self.browser.here.hosting.is_awaited
            && !self.browser.here.hosting.is_open
            && tab.is_servers
            && !tab.here
            && !tab.is_of_servers_browser()
            && browser_settings::on_this_computer(self.device())
            && self.kept_store().is_some()
            && self.why_not_here().is_none();
        if waits {
            self.browser.here.hosting.waits.get_or_insert_default();
        }
        waits
    }

    /// Ends that waiting after a while. When to come again.
    pub(super) fn tend_waiting(&mut self) -> Option<Millis> {
        let now = self.browser.here.now;
        let hosting = &mut self.browser.here.hosting;
        let (knows, is_refused) = (hosting.state.is_some(), hosting.is_refused);
        let waits = hosting.waits.as_mut()?;
        if waits.until.is_none() || knows && !waits.knows {
            *waits = Waits {
                until: Some(now + AWAITED),
                knows,
                is_short: false,
            };
        }
        if is_refused && !waits.is_short {
            waits.is_short = true;
            waits.until = waits.until.map(|until| until.min(now + REFUSED));
        }
        let until = waits.until?;
        if hosting.is_open || !hosting.is_awaited {
            hosting.waits = None;
            return None;
        }
        // Or it is known meanwhile that no page runs here.
        if now < until && self.why_not_here().is_none() {
            return Some(until);
        }
        let hosting = &mut self.browser.here.hosting;
        (hosting.is_awaited, hosting.waits) = (false, None);
        self.opens_held();
        self.sync_browser();
        None
    }

    fn hosts(&self) -> bool {
        browser_settings::on_this_computer(self.device())
            && self.browser.here.with_server
            && self.browser.here.hosting.state.is_some()
            && self.has_tried_tabs()
            && self.why_not_here().is_none()
            && self.kept_store().is_some()
    }

    /// Not before that is known: the server would wait for this app with every tab. But where a sandbox failed after a trial
    /// that found one, that is tried anew, and the server's tabs that run go on meanwhile.
    fn has_tried_tabs(&self) -> bool {
        self.browser.here.hosting.host.is_some() || self.tabs_run_here() == Tabs::Run
    }

    /// For a trial: whether an agent's page comes here, and why not.
    pub(super) fn hosting_in_words(&self) -> String {
        let hosting = &self.browser.here.hosting;
        let why = match &hosting.host {
            Some(host) => host.why_not(),
            None if !browser_settings::on_this_computer(self.device()) => {
                Some("the setting is off".into())
            }
            None if hosting.state.is_none() => Some("the server is not on this computer".into()),
            None => self.why_not_here(),
        };
        format!("host open={} why={why:?}\n", hosting.is_open)
    }

    /// Stands for the app of the server on this computer as long as that is wanted.
    pub(super) fn tend_hosting(&mut self) {
        if !self.hosts() {
            if self.browser.here.hosting.host.is_some() {
                self.stops_hosting();
            }
            return;
        }
        if self.browser.here.hosting.number.is_some() {
            return;
        }
        let number = HOSTS + self.watch_number();
        let waker = self.web_engine().1;
        let hosting = &mut self.browser.here.hosting;
        let Some(folder) = hosting.state.clone() else {
            return;
        };
        let host = hosting.host.get_or_insert_with(|| {
            Host::new(folder, move || {
                if let Some(waker) = &waker {
                    waker();
                }
            })
        });
        let host = host.clone();
        hosting.number = Some(number);
        self.act(Action::Host { number, host });
    }

    fn stops_hosting(&mut self) {
        let state = self.browser.here.hosting.state.take();
        let old = std::mem::take(&mut self.browser.here.hosting);
        self.browser.here.hosting.state = state;
        if let Some(number) = old.number {
            self.act(Action::Unwatch { number });
        }
        self.draws_tabs(false);
        for (key, _) in self.servers_pages() {
            self.gives_back(&key);
        }
        for (thread, lost) in old.held {
            self.opens_lost(&thread, lost);
        }
    }

    /// The pages of the server's tabs, and whether each is driven now.
    pub(super) fn servers_pages(&self) -> Vec<(Key, bool)> {
        let pages = self.browser.here.pages.iter();
        let pages = pages.filter(|(_, page)| page.is_servers);
        pages
            .map(|(key, page)| (key.clone(), page.driver.is_some()))
            .collect()
    }

    fn draws_tabs(&mut self, is: bool) {
        for tabs in self.browser.threads.values_mut() {
            tabs.draws(is);
        }
    }

    /// What the server says of this app as a whole.
    pub(in crate::app) fn host_seen(&mut self, number: u64, seen: &Seen) {
        let hosting = &mut self.browser.here.hosting;
        if hosting.number != Some(number) {
            return;
        }
        let was_open = std::mem::replace(&mut hosting.is_open, matches!(seen, Seen::Open));
        match seen {
            Seen::Open => (hosting.is_refused, hosting.waits) = (false, None),
            // The end of a connection is no refusal, and the next one mostly comes at once: a tab whose page has not begun
            // waits for it as at the start, and no longer.
            Seen::Lost => {
                hosting.is_refused = !was_open;
                hosting.is_awaited |= was_open;
            }
            _ => {}
        }
        if matches!(seen, Seen::Over { .. }) {
            hosting.number = None;
        }
        let is_open = hosting.is_open;
        if is_open {
            hosting.is_awaited = false;
            eprintln!("talia: agents work in this app's browser tabs");
        } else if let Some(why) = { hosting.host.as_ref() }.and_then(Host::why_not) {
            eprintln!("talia: agents do not work in this app's browser tabs now: {why}");
        }
        self.draws_tabs(is_open);
        if is_open {
            self.opens_held();
        }
        self.sync_browser();
    }

    /// The tab runs in the server's browser from here on.
    pub(super) fn gives_back(&mut self, key: &Key) {
        self.takes_page(key);
        // The server's browser has another page.
        self.stop_page_recording(&key.0, &key.1);
        self.browser.here.pages.remove(key);
        if let Some(tabs) = self.browser.threads.get_mut(&key.0) {
            tabs.runs_at(&key.1, None);
        }
        self.every_pane(|main| {
            let live = main.page.live.as_ref();
            if live.is_some_and(|live| live.here && live.thread == key.0 && live.tab == key.1) {
                let _ = main.leave_watched_page();
            }
        });
    }

    /// The server said something of a tab. One that it wants drawn is started, whoever opened it and
    /// whatever is on the screen: an agent works in it.
    pub(super) fn server_said(&mut self, thread: &str, event: &Value) {
        let Some(id) = event["tabId"].as_str() else {
            return;
        };
        let key = (thread.to_owned(), id.to_owned());
        let known = { self.browser.threads.get(thread) }.and_then(|tabs| tabs.get(id));
        let Some((is_ours, url)) = known
            .filter(|tab| tab.is_servers)
            .map(|tab| (tab.here, tab.url.clone()))
        else {
            return;
        };
        let page = self.browser.here.pages.get(&key);
        if !is_ours {
            if page.is_some() {
                self.gives_back(&key);
            }
            return;
        }
        // So it says every second that it wants the tab.
        let is_wanted =
            event["type"] == "opened" || event["type"] == "resized" && event["request"].is_null();
        if !is_wanted || !self.browser.here.hosting.is_open {
            return;
        }
        match page {
            Some(page) if page.driver.is_some() => {}
            // It ended by itself.
            Some(page) if page.web.is_some() => self.loads_again(&key),
            Some(_) => self.start_here(&key, &url),
            // One that this app asked for gets its page with the answer.
            None if self.browser.opening > 0 || !self.browser.reopening.is_empty() => {}
            None => self.start_here(&key, &url),
        }
    }

    /// A tab that this app had opened and nobody looks at yet.
    pub(super) fn starts_behind(&mut self, key: &Key) {
        let known = { self.browser.threads.get(&key.0) }.and_then(|tabs| tabs.get(&key.1));
        let url = { known.filter(|tab| tab.is_servers && tab.here) }.map(|tab| tab.url.clone());
        if let Some(url) = url.filter(|_| !self.browser.here.pages.contains_key(key)) {
            self.start_here(key, &url);
        }
    }

    fn loads_again(&mut self, key: &Key) {
        if let Some(page) = self.browser.here.pages.get_mut(key) {
            let url = page.place.url.clone();
            if url.is_empty() {
                page.does(Does::Go(BLANK.to_owned()));
            } else {
                page.goes(url);
            }
        }
        self.gives_page(key);
    }

    /// The page is there: the server may drive it, if the tab is one of its own.
    pub(super) fn gives_page(&mut self, key: &Key) {
        let waker = self.web_engine().1;
        let here = &mut self.browser.here;
        let page = { here.pages.get_mut(key) }
            .filter(|page| page.is_servers && page.driver.is_none() && page.web.is_some());
        let (Some(page), Some(host)) = (page, &here.hosting.host) else {
            return;
        };
        let driver = host.attach(key, move || {
            if let Some(waker) = &waker {
                waker();
            }
        });
        host.shown(key, page.watcher.is_some());
        page.driver = Some(driver);
    }

    /// The page is no more, or is not the server's to drive.
    pub(super) fn takes_page(&mut self, key: &Key) {
        let here = &mut self.browser.here;
        here.hosting.sizes.remove(key);
        let driver = { here.pages.get_mut(key) }.and_then(|page| {
            page.film = None;
            page.driver.take()
        });
        if let (Some(_), Some(host)) = (driver, &here.hosting.host) {
            host.detach(key);
        }
    }

    /// Does what the server wants done. True when there is something to draw.
    pub(super) fn tend_driven(&mut self) -> bool {
        let Some(host) = self.browser.here.hosting.host.clone() else {
            return false;
        };
        let mut changed = false;
        for said in host.said() {
            match said {
                Said::Pointer { key, x, y, presses } => {
                    let phase = if presses { "click" } else { "move" };
                    self.points_in_film(&key, (x, y), presses);
                    self.browser.here.pointed += 1;
                    let sequence = self.browser.here.pointed;
                    let at = json!({"type": "pointer", "phase": phase, "x": x, "y": y, "sequence": sequence});
                    self.says_here(&key, at);
                    changed = true;
                }
                Said::Size(key, Some(size)) => {
                    self.browser.here.hosting.sizes.insert(key, size);
                }
                Said::Size(key, None) => {
                    self.browser.here.hosting.sizes.remove(&key);
                }
            }
        }
        for (key, is_driven) in self.servers_pages() {
            let Some(page) = self.browser.here.pages.get_mut(&key).filter(|_| is_driven) else {
                continue;
            };
            let Some(driver) = page.driver.clone() else {
                continue;
            };
            let is_seen = page.watcher.is_some();
            host.shown(&key, is_seen);
            // Before what is done in it: a page that is not drawn takes no press.
            page.keeps(host.is_used(&key) || page.is_recorded());
            if is_seen {
                page.was_seen = true;
                page.size = None;
            } else {
                self.fit_unseen(&key);
            }
            for order in driver.orders() {
                self.obeys(&key, order);
                changed = true;
            }
        }
        changed
    }

    /// Zoom, colours and size of a page that nobody looks at.
    fn fit_unseen(&mut self, key: &Key) {
        let known = { self.browser.threads.get(&key.0) }.and_then(|tabs| tabs.get(&key.1));
        let Some(shown) = known.map(|tab| &tab.shown) else {
            return;
        };
        let (zoom, scheme) = (shown.zoom(), (shown.scheme, self.browser.here.dark.get()));
        let wanted =
            { shown.viewport.size() }.or_else(|| self.browser.here.hosting.sizes.get(key).copied());
        let Some(page) = self.browser.here.pages.get_mut(key) else {
            return;
        };
        // One that was seen stays as large as it was.
        let size = wanted.or((!page.was_seen).then_some(UNSEEN));
        let frame = framed((LARGEST, LARGEST), size, zoom);
        page.zooms(frame.zoom);
        if page.scheme != Some(scheme) {
            page.scheme = Some(scheme);
            page.does(Does::Scheme(scheme.0, scheme.1));
        }
        if size.is_none() {
            return;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "whole and within the bounds"
        )]
        let size = (frame.width as u16, frame.height as u16);
        if page.size.replace(size) != Some(size) {
            page.does(Does::Size(size.0, size.1));
        }
    }

    /// Does one thing in the page.
    fn obeys(&mut self, key: &Key, order: Order) {
        let Some(page) = self.browser.here.pages.get_mut(key) else {
            return;
        };
        match order {
            Order::Film(number, film) => return self.films(key, number, film),
            // The engine may still be at the page before one that failed.
            Order::Go(url) => page.goes(url),
            Order::Reload { .. } if page.place.failure.is_some() => {
                let url = page.place.url.clone();
                page.goes(url);
            }
            Order::Back if let Some(before) = page.before.take() => page.goes(before.url),
            Order::Kill => {
                page.is_killed = true;
                page.does(Does::from(order));
                return;
            }
            order => return page.does(Does::from(order)),
        }
        self.is_at(key);
    }

    /// What the engine says of the page, for the server. True when it is not for the person as well.
    pub(super) fn tells_driver(&mut self, key: &Key, driver: &Driver, news: &News) -> bool {
        let here = &self.browser.here;
        let Some(page) = here.pages.get(key) else {
            return false;
        };
        let came = |what: &'_ Fetched, path| {
            driver.downloaded(&Came {
                url: &what.url,
                name: &what.name,
                path,
                took: what.took,
            })
        };
        driver.hears(match news {
            News::Downloaded { what, file, .. } => return came(what, Some(&file.path)),
            News::Broken(what) => return came(what, None),
            News::Driven(heard) => heard.clone(),
            News::At(at) => {
                let is_blocked = at.url == BLANK && here::blocked_port(&page.place.url).is_some();
                if is_blocked && page.place.loading {
                    Heard::Failed {
                        begun: at.begun,
                        description: "ERR_UNSAFE_PORT".to_owned(),
                    }
                } else {
                    Heard::At {
                        begun: at.begun,
                        url: at.url.clone(),
                        loading: at.loading,
                        back: at.back || page.before.is_some(),
                        forward: at.forward,
                    }
                }
            }
            News::Failed(failed) => {
                // For a server that was not there yet.
                if let Some(host) = &here.hosting.host {
                    host.failed(key, &failed.url, failed.code, &failed.description);
                }
                Heard::Failed {
                    begun: failed.begun,
                    description: failed.description.clone(),
                }
            }
            News::Crashed(_) => Heard::Crashed,
            News::Asks(question) => Heard::Asks {
                kind: question.kind.to_owned(),
                message: question.message.clone(),
                default: question.default.clone(),
            },
            News::Asked => Heard::Asked,
            News::Files(several, _) => return driver.wants_files(*several),
            _ => return false,
        });
        false
    }
}
