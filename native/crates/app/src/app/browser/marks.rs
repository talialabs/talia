//! Marking a page that runs in this computer's web engine: [`Marker`] says what is done in it, the
//! engine does it, and the panel hears of it in the words of a server's tab
//! ([`crate::app::browser_mark`]).

use std::sync::Arc;

use rune::Pixels;
use serde_json::{Value, json};
use talia_native_client::browser::Input;
use talia_native_client::browser::marks::{Marker, Wants};
use talia_native_client::time::Millis;

use super::Live;
use crate::app::Main;
use crate::web_engine::tab::{Does, Frame};

type Key = (String, String);

impl Main {
    /// Now, also between two ticks.
    fn marks_at(&self) -> Millis {
        let here = &self.browser.here;
        here.films.map_or(here.now, |lent| (lent.clock)())
    }

    /// What the person does while the page is marked. False for what the page's marking has nothing
    /// to do with.
    pub(super) fn marks_input(&mut self, key: &Key, input: &Input) -> bool {
        let now = self.marks_at();
        match input {
            Input::Pick(true) => {
                // No two markings have scripts of the same numbers.
                self.browser.here.count += 1;
                let (marker, wants) = Marker::begins(self.browser.here.count << 32, now);
                self.marks_with(key, marker, wants);
            }
            Input::Pick(false) => self.unmarks(key),
            Input::Mouse(mouse) => {
                self.marks_page(key, |marker| marker.mouse(mouse, now));
            }
            Input::Wheel { at, by, .. } => {
                let zoom = { self.browser.here.pages.get(key) }.map_or(1.0, |page| page.zoom);
                let by = (by.0 / zoom, by.1 / zoom);
                self.marks_page(key, |marker| marker.wheel(*at, by, now));
            }
            _ => return false,
        }
        true
    }

    /// The same for the messages of the panel to the page.
    pub(super) fn marks_told(&mut self, message: &Value) {
        let now = self.marks_at();
        if let Some((key, _)) = self.watched_here() {
            self.marks_page(&key, |marker| marker.told(message, now));
        }
    }

    /// Asks the page whether what is marked is still there.
    pub(super) fn looks_at_marks(&mut self, key: &Key) {
        let now = self.marks_at();
        self.marks_page(key, |marker| {
            marker.told(&json!({"type": "pick", "op": "look"}), now)
        });
    }

    /// Without elements only the picture of the page is asked for, which comes as the elements do.
    pub(in crate::app) fn pictures_here(&mut self, attempt: u64) {
        let now = self.marks_at();
        if let Some((key, _)) = self.watched_here() {
            let (marker, wants) = Marker::of_picture(&attempt.into(), now);
            self.marks_with(&key, marker, wants);
        }
    }

    fn marks_with(&mut self, key: &Key, marker: Marker, wants: Vec<Wants>) {
        if let Some(page) = self.browser.here.pages.get_mut(key) {
            page.marker = Some(marker);
            self.marks_want(key, wants);
        }
    }

    /// True when something was said to the panel.
    fn marks_page(&mut self, key: &Key, does: impl FnOnce(&mut Marker) -> Vec<Wants>) -> bool {
        let page = self.browser.here.pages.get_mut(key);
        let Some(marker) = page.and_then(|page| page.marker.as_mut()) else {
            return false;
        };
        let wants = does(marker);
        self.marks_want(key, wants)
    }

    fn marks_want(&mut self, key: &Key, wants: Vec<Wants>) -> bool {
        let mut is_said = false;
        for one in wants {
            let Some(page) = self.browser.here.pages.get(key) else {
                return is_said;
            };
            match one {
                Wants::Run(script) => page.does(Does::Look(script)),
                Wants::Picture => page.does(Does::Shot),
                Wants::Says(mut said) => {
                    // The names that only the engine knows go nowhere.
                    if let Some(names) = page.web.as_ref().and_then(|web| web.names()) {
                        let elements = said["elements"].as_array_mut();
                        for one in elements.into_iter().flatten() {
                            let url = one["element"]["pageUrl"].as_str();
                            if let Some(url) = url.and_then(|url| names.shown(url)) {
                                one["element"]["pageUrl"] = url.into();
                            }
                        }
                    }
                    self.says_here(key, said);
                    is_said = true;
                }
            }
        }
        is_said
    }

    /// Puts the page back.
    fn unmarks(&mut self, key: &Key) {
        if let Some(page) = self.browser.here.pages.get_mut(key)
            && let Some(marker) = page.marker.take()
            && !marker.is_over()
        {
            page.does(Does::Look(marker.ends()));
        }
    }

    /// The page that this pane shows, where it runs here, is not marked any more.
    pub(in crate::app) fn unmarks_watched_by(&mut self, number: u64) -> bool {
        let mut pages = self.browser.here.pages.iter();
        let found = pages.find(|(_, page)| page.watcher == Some(number));
        let Some(key) = found.map(|(key, _)| key.clone()) else {
            return false;
        };
        self.unmarks(&key);
        true
    }

    /// The keyboard is on the page and stays there, but another element has it now: one of the app's
    /// over the page, or the page itself again. For Rune both are the same.
    pub(in crate::app) fn page_keys_anew(&mut self) {
        let live = self.page.live.as_mut().filter(|live| live.here);
        if let Some(live) = live
            && std::mem::take(&mut live.has_keys)
        {
            self.browser.here.passes = Some((self.pane_key(), false));
        }
    }

    pub(super) fn is_looked(
        &mut self,
        key: &Key,
        number: u64,
        came: Result<String, String>,
        now: Millis,
    ) -> bool {
        self.marks_page(key, |marker| marker.answered(number, came, now))
    }

    /// The picture goes where a server's tab has its own, for as long as the message takes it.
    pub(super) fn is_shot(&mut self, key: &Key, shot: Option<Frame>) -> bool {
        let Some(page) = self.browser.here.pages.get(key) else {
            return false;
        };
        let (watcher, zoom) = (page.watcher, page.zoom);
        let is_there = shot.is_some();
        let mut shot = shot;
        self.with_watcher(watcher, |live| {
            if let Some(Frame { rgba, size, points }) = shot.take() {
                live.picture.set(size.0, size.1, Arc::unwrap_or_clone(rgba));
                live.page = Some((points.0 / zoom, points.1 / zoom));
            }
        });
        let is_said = self.marks_page(key, |marker| marker.pictured(is_there));
        self.with_watcher(watcher, |live| {
            live.picture = Pixels::new();
            live.page = None;
        });
        is_said
    }

    fn with_watcher(&mut self, watcher: Option<u64>, mut does: impl FnMut(&mut Live)) {
        self.every_pane(|main| {
            if let Some(live) = &mut main.page.live
                && Some(live.number) == watcher
            {
                does(live);
            }
        });
    }

    /// Gives up what no page answers, and ends the marking of a page that is not there to be marked.
    /// Whether the panel heard of it, and when to come again.
    pub(super) fn tend_marks(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let mut said = false;
        let keys: Vec<Key> = self.browser.here.pages.keys().cloned().collect();
        for key in keys {
            let Some(page) = self.browser.here.pages.get(&key) else {
                continue;
            };
            let is_there = page.web.is_some() && page.place.failure.is_none();
            match page.watcher {
                None => self.unmarks(&key),
                Some(_) if is_there => said |= self.marks_page(&key, |marker| marker.tend(now)),
                Some(number) => self.every_pane(|main| {
                    let live = main.page.live.as_ref();
                    if live.is_some_and(|live| live.number == number) {
                        main.marking_lost("The page is gone.");
                    }
                }),
            }
        }
        let markers = { self.browser.here.pages.values() }.filter_map(|page| page.marker.as_ref());
        (said, markers.filter_map(Marker::due).min())
    }
}
