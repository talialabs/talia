//! "Search community themes" of the dialog "Add a theme" (`ThemeSearchSection.tsx`): what is
//! typed, asked and answered. The asking runs on a thread of its own, which tells what came of it
//! and wakes the window. Closing the dialog drops the receiver, so a late answer goes nowhere, and
//! ends the download of an install.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use rune::{TextEdit, Waker};
use talia_native_client::themes::open_vsx::{self, Extension, Failure, Sort};
use talia_native_client::themes::{self, Theme};

use super::{App, Main};
use crate::app::Screen;

/// Typing waits this long before it is searched for.
const SETTLE: Duration = Duration::from_millis(350);

enum Heard {
    /// The typing of this turn settled.
    Settled(u64),
    Found(u64, Result<Vec<Extension>, Failure>),
    Imported(Box<Extension>, Result<Vec<Theme>, Failure>),
}

pub struct Search {
    pub query: TextEdit,
    /// The query the shown results, or the search under way, are for.
    pub asked: String,
    pub sort: Sort,
    pub results: Option<Vec<Extension>>,
    pub searching: bool,
    /// Why the search has no results.
    pub failure: Option<Failure>,
    /// Why an install added nothing.
    pub error: Option<String>,
    /// The extension that is downloaded.
    pub installing: Option<String>,
    /// Dropped with the dialog, which ends the download.
    download: Option<open_vsx::Waits>,
    /// Installed already: whether its themes are to be replaced is asked.
    pub updating: Option<Extension>,
    /// The collection as it was when the download began.
    held: Vec<Theme>,
    turn: u64,
    tell: Sender<Heard>,
    heard: Receiver<Heard>,
}

impl Default for Search {
    fn default() -> Self {
        let (tell, heard) = mpsc::channel();
        Self {
            query: TextEdit::default(),
            asked: String::new(),
            sort: Sort::default(),
            results: None,
            searching: false,
            failure: None,
            error: None,
            installing: None,
            download: None,
            updating: None,
            held: Vec::new(),
            turn: 0,
            tell,
            heard,
        }
    }
}

impl Search {
    fn clear(&mut self) {
        self.turn += 1;
        self.asked.clear();
        self.results = None;
        self.searching = false;
        self.failure = None;
        self.error = None;
    }

    fn work(&mut self, waker: Option<Waker>, work: impl FnOnce() -> Heard + Send + 'static) {
        let tell = self.tell.clone();
        let started = std::thread::Builder::new()
            .name("theme-search".to_owned())
            .spawn(move || {
                if tell.send(work()).is_ok()
                    && let Some(waker) = &waker
                {
                    waker();
                }
            });
        if let Err(error) = started {
            self.searching = false;
            self.installing = None;
            self.error = Some(error.to_string());
        }
    }

    /// Asks the registry for what the field holds.
    fn ask(&mut self, waker: Option<Waker>) {
        let query = self.query.text.trim().to_owned();
        if query.is_empty() || self.installing.is_some() {
            return;
        }
        self.turn += 1;
        self.asked.clone_from(&query);
        self.searching = true;
        self.failure = None;
        self.error = None;
        let (turn, sort) = (self.turn, self.sort);
        self.work(waker, move || {
            Heard::Found(turn, open_vsx::search_now(&query, sort))
        });
    }
}

impl App {
    fn theme_search(&mut self) -> Option<&mut Search> {
        let adding = self.main_mut()?.appearance.imports.adding.as_mut()?;
        adding.search.as_mut()
    }

    /// "Search community themes".
    pub fn open_theme_search(&mut self) {
        if let Some(adding) = self
            .main_mut()
            .and_then(|main| main.appearance.imports.adding.as_mut())
        {
            adding.search = Some(Search::default());
        }
    }

    /// Back to the file and the text.
    pub fn close_theme_search(&mut self) {
        if let Some(adding) = self
            .main_mut()
            .and_then(|main| main.appearance.imports.adding.as_mut())
        {
            adding.search = None;
        }
    }

    pub fn theme_query_field(&mut self) -> &mut TextEdit {
        let search = match &mut self.screen {
            Screen::Main(main) => main
                .appearance
                .imports
                .adding
                .as_mut()
                .and_then(|adding| adding.search.as_mut()),
            Screen::Pairing(_) => None,
        };
        match search {
            Some(search) => &mut search.query,
            None => &mut self.nowhere,
        }
    }

    pub fn theme_query_typed(&mut self) {
        let waker = self.waker.clone();
        let Some(search) = self.theme_search() else {
            return;
        };
        let query = search.query.text.trim();
        if query.is_empty() {
            search.clear();
        } else if query != search.asked {
            search.turn += 1;
            let turn = search.turn;
            search.work(waker, move || {
                std::thread::sleep(SETTLE);
                Heard::Settled(turn)
            });
        }
    }

    /// Enter, "Try again" and a suggestion.
    pub fn search_themes_now(&mut self) {
        let waker = self.waker.clone();
        if let Some(search) = self.theme_search() {
            search.ask(waker);
        }
    }

    pub fn search_themes_for(&mut self, query: &str) {
        if let Some(search) = self.theme_search() {
            search.query.replace_text(query.to_owned());
        }
        self.search_themes_now();
    }

    pub fn sort_themes(&mut self, sort: Sort) {
        let waker = self.waker.clone();
        if let Some(search) = self.theme_search()
            && search.sort != sort
        {
            search.sort = sort;
            search.ask(waker);
        }
    }

    pub fn forget_theme_update(&mut self) {
        if let Some(search) = self.theme_search() {
            search.updating = None;
        }
    }

    /// "Install" or "Update" of a result. An update is asked about first.
    pub fn install_theme_extension(&mut self, extension: &Extension, replace: bool) {
        let waker = self.waker.clone();
        let Some(main) = self.main_mut() else {
            return;
        };
        let installed = themes::installed(main.device());
        let held = open_vsx::collection(&installed, &extension.collection_id);
        let Some(search) = self.theme_search() else {
            return;
        };
        if search.installing.is_some() {
            return;
        }
        search.error = None;
        search.failure = None;
        if !held.is_empty() && !replace {
            search.updating = Some(extension.clone());
            return;
        }
        search.updating = None;
        search.held = held;
        // A search under way is dropped, as the web app does.
        search.turn += 1;
        search.searching = false;
        search.installing = Some(extension.id.clone());
        let (waits, left) = open_vsx::waiting();
        search.download = Some(waits);
        let extension = Box::new(extension.clone());
        search.work(waker, move || {
            let themes = open_vsx::import_now(&extension, left);
            Heard::Imported(extension, themes)
        });
    }

    /// What the threads told. True when there is something new to draw.
    pub(crate) fn theme_search_tick(&mut self) -> bool {
        let waker = self.waker.clone();
        let Some(search) = self.theme_search() else {
            return false;
        };
        let said: Vec<Heard> = search.heard.try_iter().collect();
        let changed = !said.is_empty();
        for heard in said {
            let Some(search) = self.theme_search() else {
                break;
            };
            match heard {
                Heard::Settled(turn) if turn == search.turn => search.ask(waker.clone()),
                Heard::Found(turn, found) if turn == search.turn => {
                    search.searching = false;
                    match found {
                        Ok(found) => {
                            search.results = Some(found);
                            search.failure = None;
                        }
                        Err(failure) => {
                            search.results = None;
                            search.failure = Some(failure);
                        }
                    }
                }
                Heard::Settled(_) | Heard::Found(..) => {}
                Heard::Imported(extension, themes) => {
                    search.installing = None;
                    search.download = None;
                    let held = std::mem::take(&mut search.held);
                    let done = themes
                        .map_err(|failure| failure.words)
                        .and_then(|themes| self.keep_theme_collection(&extension, &held, &themes));
                    if let Err(words) = done
                        && let Some(search) = self.theme_search()
                    {
                        search.error = Some(words);
                    }
                }
            }
        }
        changed
    }

    fn keep_theme_collection(
        &mut self,
        extension: &Extension,
        held: &[Theme],
        themes: &[Theme],
    ) -> Result<(), String> {
        let Some(main) = self.main_mut() else {
            return Ok(());
        };
        main.replace_theme_collection(&extension.collection_id, held, themes)?;
        self.wear();
        Ok(())
    }
}

impl Main {
    /// Installs the themes of a package in place of the ones it installed before, says so and
    /// closes the dialog.
    fn replace_theme_collection(
        &mut self,
        collection: &str,
        held: &[Theme],
        themes: &[Theme],
    ) -> Result<(), String> {
        let now = open_vsx::collection(&themes::installed(self.device()), collection);
        if now != held {
            let words = "Your installed themes changed while this package was downloading. \
                         Try again.";
            return Err(words.to_owned());
        }
        let library = open_vsx::replaced(&self.library(), collection, themes);
        self.keep_library(library.map_err(|refused| refused.0)?);
        let labels: Vec<String> = themes.iter().map(|one| one.label.clone()).collect();
        self.say_themes(&labels, !held.is_empty());
        self.appearance.imports.adding = None;
        Ok(())
    }

    /// Results without a registry, for a scene or a test.
    pub fn show_theme_results(&mut self, query: &str, results: Vec<Extension>) {
        if let Some(adding) = self.appearance.imports.adding.as_mut() {
            let search = adding.search.get_or_insert_default();
            search.query.replace_text(query.to_owned());
            query.clone_into(&mut search.asked);
            search.results = Some(results);
        }
    }
}
