//! An engine that runs nothing, for pictures and tests: what a page would say is put into it, and what
//! it is told is kept.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rune::{El, Pixels, SurfaceFit, Waker, el};
use serde_json::Value;

use super::mcp::{Opened, Said};
use super::tab::{self, Clear, Does, News, Profile, Tab, Tabs};
use super::{Engine, Lost, Web};

/// One page of it.
#[derive(Debug, Default)]
pub struct Page {
    pub address: String,
    pub says: RefCell<Vec<Said>>,
    pub heard: RefCell<Vec<String>>,
    pub ends: RefCell<Option<Lost>>,
    pub ground: Cell<[u8; 3]>,
    pub is_quiet: Cell<bool>,
    pub picture: Pixels,
    pub is_boxed: bool,
}

impl Page {
    /// What an app was told since this was last asked.
    ///
    /// # Panics
    /// When that is no call of the script's.
    #[must_use]
    pub fn told(&self) -> Vec<Value> {
        let heard = self.heard.take().into_iter();
        heard
            .map(|script| {
                let inside = script.strip_prefix("taliaSays(");
                let words = inside.and_then(|rest| rest.strip_suffix(')'));
                let words: Option<String> = words.and_then(|one| serde_json::from_str(one).ok());
                let told = words.and_then(|words| serde_json::from_str(&words).ok());
                told.unwrap_or_else(|| panic!("{script}"))
            })
            .collect()
    }
}

/// One browser's tab of it.
#[derive(Debug)]
pub struct Browsed {
    pub opened: tab::Opened,
    /// What it was told, the oldest first.
    pub did: RefCell<Vec<Does>>,
    pub says: RefCell<Vec<News>>,
    pub ends: RefCell<Option<Lost>>,
    pub picture: Pixels,
    /// Whether it draws an agent's pointer itself, and the one it has.
    pub draws_mark: Cell<bool>,
    pub mark: Cell<Option<tab::Mark>>,
}

impl Browsed {
    #[must_use]
    pub fn new(opened: tab::Opened) -> Rc<Self> {
        Rc::new(Self {
            opened,
            did: RefCell::default(),
            says: RefCell::default(),
            ends: RefCell::default(),
            picture: Pixels::new(),
            draws_mark: Cell::default(),
            mark: Cell::default(),
        })
    }
}

/// All that were run, the oldest first: pages, and browser's tabs.
#[derive(Clone, Default)]
pub struct Scripted(
    pub Rc<RefCell<Vec<Rc<Page>>>>,
    pub Rc<RefCell<Vec<Rc<Browsed>>>>,
    /// What of which profile was thrown away.
    pub Rc<RefCell<Vec<(Profile, Clear)>>>,
    /// The folders of the servers that were removed.
    pub Rc<RefCell<Vec<PathBuf>>>,
    /// Whether it takes doors.
    pub Rc<Cell<bool>>,
    /// Whether its tabs run, and how often that was tried. They do unless a test says otherwise.
    pub Rc<RefCell<(Option<Tabs>, u32)>>,
    /// It is found out only with a tab that there is no engine.
    pub Rc<Cell<bool>>,
    /// The cookies that were brought from other browsers, which a test answers for.
    pub Rc<RefCell<Vec<tab::Import>>>,
);

impl Scripted {
    fn page(&self, address: &str, ground: [u8; 3], is_boxed: bool) -> Rc<dyn Web> {
        let page = Rc::new(Page {
            address: address.to_owned(),
            ground: Cell::new(ground),
            is_boxed,
            ..Page::default()
        });
        self.0.borrow_mut().push(Rc::clone(&page));
        Rc::new(page)
    }
}

impl Engine for Scripted {
    fn open(&self, address: &str, _: Option<Waker>) -> Rc<dyn Web> {
        self.page(address, [255; 3], true)
    }

    fn run(&self, app: Opened) -> Rc<dyn Web> {
        self.page(&app.address, app.ground, app.is_boxed)
    }

    fn tabs(&self) -> Tabs {
        self.5.borrow().0.clone().unwrap_or(Tabs::Run)
    }

    fn tries_tabs(&self, again: bool, _: Option<Waker>) {
        let mut tried = self.5.borrow_mut();
        let is_not = matches!(tried.0, Some(Tabs::Not(_)));
        if tried.0 == Some(Tabs::Untried) || again && is_not {
            *tried = (Some(Tabs::Trying), tried.1 + 1);
        }
    }

    fn browse(&self, opened: tab::Opened) -> Result<Rc<dyn Tab>, Lost> {
        if self.6.get() {
            return Err(Lost::Engine("It does not start.".to_owned()));
        }
        let tab = Browsed::new(opened);
        self.1.borrow_mut().push(Rc::clone(&tab));
        Ok(Rc::new(tab))
    }

    fn takes_door_to(&self, _address: &str) -> bool {
        self.4.get()
    }

    fn clear(&self, profile: &Profile, what: Clear) {
        self.2.borrow_mut().push((profile.clone(), what));
    }

    fn import(&self, import: tab::Import) {
        self.7.borrow_mut().push(import);
    }

    fn forget(&self, server: &Path) -> io::Result<()> {
        self.3.borrow_mut().push(server.to_owned());
        Ok(())
    }
}

impl Tab for Rc<Browsed> {
    fn does(&self, does: Does) {
        self.did.borrow_mut().push(does);
    }

    fn news(&self) -> Vec<News> {
        self.says.take()
    }

    fn below(&self, place: El) -> El {
        shows(place, &self.picture)
    }

    fn marks(&self, mark: Option<tab::Mark>) -> bool {
        self.mark.set(mark);
        self.draws_mark.get()
    }
}

impl Web for Rc<Browsed> {
    fn show(&self, address: &str) {
        self.does(Does::Go(address.to_owned()));
    }

    fn reload(&self) {
        self.does(Does::Reload);
    }

    fn tend(&self) -> Result<bool, Lost> {
        self.ends.borrow_mut().take().map_or(Ok(true), Err)
    }

    fn links(&self) -> Vec<String> {
        Vec::new()
    }

    fn draw(&self, place: El) -> El {
        drawn(place, &self.picture)
    }
}

fn drawn(place: El, picture: &Pixels) -> El {
    shows(place.focusable(true), picture)
}

fn shows(place: El, picture: &Pixels) -> El {
    place.child(
        el().absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .pixels_fit(picture, SurfaceFit::Fit),
    )
}

impl Web for Rc<Page> {
    fn show(&self, _: &str) {}
    fn reload(&self) {}

    fn tend(&self) -> Result<bool, Lost> {
        self.ends.borrow_mut().take().map_or(Ok(true), Err)
    }

    fn quiet(&self, is: bool) {
        self.is_quiet.set(is);
    }

    fn said(&self) -> Vec<Said> {
        self.says.take()
    }

    fn hears(&self, script: String) {
        self.heard.borrow_mut().push(script);
    }

    fn ground(&self, colour: [u8; 3]) {
        self.ground.set(colour);
    }

    fn links(&self) -> Vec<String> {
        Vec::new()
    }

    fn draw(&self, place: El) -> El {
        place.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(&self.picture, SurfaceFit::Fit),
        )
    }
}
