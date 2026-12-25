//! The Timeline tab of a pull request's page: its rows, their order, what is opened and what is
//! new since this device last looked.

use std::collections::{BTreeMap, BTreeSet};

use talia_native_client::pull_timeline::{self as timeline, Entry, Life};
use talia_native_client::time::Millis;

use super::pull_code::Tab;
use super::{App, Main};

#[derive(Default)]
pub struct State {
    pub oldest_first: bool,
    /// Rows a person opened or closed, by page and row.
    open: BTreeMap<String, bool>,
    /// When each address had been looked at before this run of the app first showed it.
    seen: BTreeMap<String, Option<Millis>>,
    /// The address whose timeline is on the screen.
    showing: Vec<String>,
    /// How far down each page's timeline was left.
    scrolled: BTreeMap<String, f32>,
    /// By pane and page: a timeline that came back and is not yet where it was left.
    returning: BTreeSet<(String, String)>,
}

impl Main {
    /// The rows in the order they are shown. None until the activity has been read.
    #[must_use]
    pub fn pull_timeline_rows(&self) -> Option<Vec<Entry>> {
        let detail = self.pull_page()?.detail.as_ref()?;
        let activity = self.pull_code.activity.get(&self.shown_pull()?.key)?;
        let life = Life {
            created_at: &detail.created_at,
            author: detail.author.as_ref().map(|author| author.login.as_str()),
            merged_at: detail.merged_at.as_deref(),
            closed_at: detail.closed_at.as_deref(),
        };
        let rail = timeline::rail(&life, activity);
        let talk = self.pull_page()?.talk.as_ref();
        let items = talk.map_or(&[][..], |talk| &talk.items);
        let oldest_first = self.pull_timeline.oldest_first;
        Some(timeline::with_talk(rail, items, oldest_first))
    }

    /// How many comments and commits there are, once the activity has been read.
    #[must_use]
    pub fn pull_timeline_counts(&self) -> Option<(u64, u64)> {
        let activity = self.pull_code.activity.get(&self.shown_pull()?.key)?;
        let held = |list: &str| {
            activity[list]
                .as_array()
                .map_or(0, |list| list.len() as u64)
        };
        let comments = activity["commentCount"].as_u64();
        Some((
            comments.unwrap_or_else(|| held("comments")),
            held("commits"),
        ))
    }

    /// Kept as it is scrolled, so that the way back to the tab ends where it was left.
    pub fn note_pull_timeline_scroll(&mut self, down: f32) {
        if let Some(shown) = self.shown_pull() {
            self.pull_timeline.scrolled.insert(shown.key, down);
        }
    }

    /// The timeline came back onto the page: how far down it was left.
    pub(crate) fn return_to_pull_timeline(&mut self) -> Option<f32> {
        let page = self.shown_pull()?.key;
        let down = self.pull_timeline.scrolled.get(&page).copied();
        let down = down.filter(|down| *down > 0.0)?;
        let place = (self.place().to_owned(), page);
        self.pull_timeline.returning.insert(place);
        Some(down)
    }

    /// Whether what is told of a timeline is still its way back, `down` of `most`, and nobody's
    /// scrolling: it stands at its top first, and then where it was left.
    pub(crate) fn pull_timeline_returns(&mut self, page: &str, down: f32, most: f32) -> bool {
        let place = (self.place().to_owned(), page.to_owned());
        if !self.pull_timeline.returning.contains(&place) {
            return false;
        }
        let waits = down <= 0.0 && most > 0.0;
        if !waits {
            self.pull_timeline.returning.remove(&place);
        }
        // With nothing to scroll there is no way back.
        most > 0.0
    }

    pub fn toggle_pull_timeline_order(&mut self) {
        self.pull_timeline.scrolled.clear();
        self.pull_timeline.oldest_first = !self.pull_timeline.oldest_first;
    }

    /// Whether the text of a row is shown; `by_default` where nobody has pressed it.
    #[must_use]
    pub fn pull_timeline_open(&self, row: &str, by_default: bool) -> bool {
        let key = self
            .shown_pull()
            .map(|shown| format!("{}\n{row}", shown.key));
        let chosen = key.and_then(|key| self.pull_timeline.open.get(&key).copied());
        chosen.unwrap_or(by_default)
    }

    pub fn set_pull_timeline_open(&mut self, row: &str, open: bool) {
        if let Some(shown) = self.shown_pull() {
            let key = format!("{}\n{row}", shown.key);
            self.pull_timeline.open.insert(key, open);
        }
    }

    /// When the address had last been looked at, for the line of what is new.
    #[must_use]
    pub fn pull_timeline_seen(&self) -> Option<Millis> {
        let url = &self.pull_page()?.detail.as_ref()?.url;
        self.pull_timeline.seen.get(url).copied().flatten()
    }

    fn shown_timeline(&self) -> Option<String> {
        let shown = self.shown_pull()?;
        if self.pull_code.tabs.get(&shown.key) != Some(&Tab::Timeline) {
            return None;
        }
        let url = &self.pull_page_of(&shown.key)?.detail.as_ref()?.url;
        (!url.is_empty()).then(|| url.clone())
    }

    /// A row's commit, read on the Code tab.
    pub fn open_pull_commit(&mut self, oid: String) {
        self.choose_pull_tab(Tab::Code);
        self.choose_pull_commit(Some(oid));
    }

    /// A review's lines, read on the Code tab.
    pub fn open_pull_path(&mut self, path: &str) {
        self.choose_pull_tab(Tab::Code);
        self.choose_pull_commit(None);
        self.show_pull_path(path);
    }
}

impl App {
    /// Says that a timeline was looked at, for a made-up state.
    pub(crate) fn looked_at_timeline(&mut self, url: &str, at: Millis) {
        let _ = self.store.keep_timeline_seen(url, at);
    }

    /// Keeps when a timeline was looked at, as it comes onto the screen and as it goes. True
    /// when what is drawn changed with it.
    pub(crate) fn follow_pull_timeline(&mut self, now: Millis) -> bool {
        let showing = self
            .main()
            .map(|main| main.of_all_panes(Main::shown_timeline))
            .unwrap_or_default();
        let showing: Vec<String> = showing.into_iter().flatten().collect();
        let Some(main) = self.main() else {
            return false;
        };
        if main.pull_timeline.showing == showing {
            return false;
        }
        let before = main.pull_timeline.showing.clone();
        let new = showing.iter().filter(|url| !before.contains(url));
        let new: Vec<_> = new
            .map(|url| (url.clone(), self.store.timeline_seen(url)))
            .collect();
        let gone = before.iter().filter(|url| !showing.contains(url));
        for url in gone.chain(new.iter().map(|(url, _)| url)) {
            // Where it cannot be written the line does not come back next time.
            let _ = self.store.keep_timeline_seen(url, now);
        }
        let Some(main) = self.main_mut() else {
            return false;
        };
        for (url, stored) in new {
            main.pull_timeline.seen.entry(url).or_insert(stored);
        }
        main.pull_timeline.showing = showing;
        true
    }
}
