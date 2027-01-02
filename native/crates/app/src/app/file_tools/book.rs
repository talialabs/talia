//! An EPUB book of the File tab: its bytes, the chapter that is shown, and where the reader is in
//! it. A chapter is drawn as an HTML file is ([`own_page`]), in the process that has no network, no
//! files and no session; what it names comes out of the book.
//!
//! [`own_page`]: super::super::own_page

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use talia_native_client::file_tools::epub::{Book, LARGE_BYTES, MAX_BYTES, Refused};
use talia_native_client::first_run::loopback;
use talia_native_page::{Chapter, Input};

use super::Key;
use super::bytes::Unread;
use crate::app::html::{Place, Spot};
use crate::app::notices::Notice;
use crate::app::{Main, PaneId, own_page, pull_sharing};
use crate::late::Told;

/// The sizes of the text in percent, and the step from one to the next (`EpubViewer.tsx`).
const SIZES: (u32, u32) = (50, 200);
const STEP: u32 = 25;

type Parsed = Arc<OnceLock<Result<Arc<Book>, Refused>>>;

enum Got {
    Loading,
    /// Empty while it is read.
    Read(Parsed),
    Unread(Unread),
}

struct Held {
    number: u64,
    got: Got,
    size: u64,
    /// A file over [`MAX_BYTES`] is read too.
    large: bool,
    /// The book is read, and the window has not looked at it since.
    waiting: bool,
    /// The pane in which the table of contents is open.
    picking: Option<PaneId>,
    /// The chapter that is drawn: how wide its pages are where they say so, or why there is none.
    drawn: Option<Result<Option<u32>, Refused>>,
    /// The place in the chapter that is looked for once it is laid out in this pane.
    wanted: Option<(PaneId, String)>,
    /// How far down each pane is to scroll, in points, under a number of its own.
    scroll: HashMap<PaneId, (u64, f32)>,
}

impl Held {
    fn new(number: u64, large: bool) -> Self {
        Self {
            number,
            got: Got::Loading,
            size: 0,
            large,
            waiting: false,
            picking: None,
            drawn: None,
            wanted: None,
            scroll: HashMap::new(),
        }
    }

    /// Its page's name among those that are drawn.
    fn page(&self) -> String {
        format!("book-{}", self.number)
    }

    fn book(&self) -> Option<&Arc<Book>> {
        match &self.got {
            Got::Read(parsed) => parsed.get()?.as_ref().ok(),
            _ => None,
        }
    }
}

/// Where the reader is.
#[derive(Clone, Copy)]
struct At {
    chapter: usize,
    /// The part of the chapter that is above the panel: another width moves everything else.
    down: f32,
    /// The size of the text in percent.
    size: u32,
}

/// What the view draws.
pub(crate) enum Shown<'a> {
    Loading,
    Failed(Told),
    /// It is a guest's, and its owner has yet to judge it: a page can hide what is in it.
    Guests,
    /// With `anyway` it is too large only until a person asks for it all the same.
    Refused {
        why: Refused,
        anyway: bool,
    },
    Open(Open<'a>),
}

pub(crate) struct Open<'a> {
    pub book: &'a Book,
    pub chapter: usize,
    pub bytes: u64,
    pub picking: bool,
    /// The size of the text in percent, and whether it can be another one.
    pub size: u32,
    pub smaller: bool,
    pub larger: bool,
    /// The page's name among those that are drawn, and its width where it has one of its own.
    pub page: Result<(String, Option<u32>), Refused>,
    pub scroll: Option<(u64, f32)>,
}

#[derive(Default)]
pub(super) struct State {
    held: HashMap<Key, Held>,
    /// Where the reader was in each book, for as long as the app runs.
    places: HashMap<Key, At>,
    /// Counts the readings and the scrolls.
    asked: u64,
}

impl State {
    /// See [`Unread::again`]; `opened` is the file that was opened again.
    pub(super) fn ask_again(&mut self, opened: Option<&Key>) {
        (self.held).retain(
            |key, held| !matches!(&held.got, Got::Unread(why) if why.again(opened == Some(key))),
        );
    }

    pub(super) fn size(&self, key: &Key) -> Option<u64> {
        self.held
            .get(key)
            .map(|held| held.size)
            .filter(|&size| size > 0)
    }

    fn count(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    fn at(&mut self, key: &Key) -> Option<&mut At> {
        let first = self.held.get(key)?.book()?.first();
        let at = self.places.entry(key.clone()).or_insert(At {
            chapter: first,
            down: 0.0,
            size: 100,
        });
        Some(at)
    }

    /// The book whose chapter has this name among the pages.
    fn paged(&self, page: &str) -> Option<Key> {
        let mut held = self.held.iter();
        let found = held.find(|(_, held)| held.page() == page);
        found.map(|(key, _)| key.clone())
    }
}

const fn largest(large: bool) -> usize {
    if large { LARGE_BYTES } else { MAX_BYTES }
}

impl Main {
    /// Lets go of the books that `shown` does not name, and of what is drawn of them. Where the
    /// reader was in them is kept.
    pub(super) fn keep_books(&mut self, shown: impl Fn(&Key) -> bool) {
        let held = self.file_tools.books.held.keys();
        let gone: Vec<Key> = held.filter(|key| !shown(key)).cloned().collect();
        for key in gone {
            if let Some(held) = self.file_tools.books.held.remove(&key) {
                self.drop_page_of_file(&held.page());
            }
        }
    }

    /// Those of the thread's folder that no pane shows are let go. A file of a message stays as
    /// long as its tab does.
    pub(super) fn keep_shown_books(&mut self) {
        let books = self.file_tools.books.held.keys();
        let gone = books.filter(|key| !key.0.is_empty() && !self.is_file_shown(key));
        let gone: Vec<Key> = gone.cloned().collect();
        if !gone.is_empty() {
            self.keep_books(|key| !gone.contains(key));
        }
    }

    /// Reads the book that is shown, as far as it is not here.
    pub(super) fn follow_book(&mut self, key: &Key, changed: bool) {
        // Read again each time it is shown, and on Refresh: it may have changed since.
        if changed || !self.file_tools.books.held.contains_key(key) {
            self.get_book(key);
        }
    }

    fn get_book(&mut self, key: &Key) {
        let before = self.file_tools.books.held.get(key);
        // As with a database: only one of another machine is asked about.
        let large = key.0.is_empty()
            || before.is_some_and(|held| held.large)
            || loopback(pull_sharing::address(self));
        if let Some(page) = before.map(Held::page) {
            self.drop_page_of_file(&page);
        }
        let books = &mut self.file_tools.books;
        let number = books.count();
        books.held.insert(key.clone(), Held::new(number, large));
        let of = key.clone();
        let asked = key.clone();
        let wanted = move |main: &Self| {
            let held = main.file_tools.books.held.get(&asked);
            held.is_some_and(|held| held.number == number)
        };
        self.get_bytes(key, Some(largest(large)), wanted, move |main, bytes| {
            let held = main.file_tools.books.held.get_mut(&of);
            let Some(held) = held.filter(|held| held.number == number) else {
                return;
            };
            match bytes {
                Ok(bytes) => main.read_book(&of, bytes.to_vec()),
                Err(why) => held.got = Got::Unread(why),
            }
        });
    }

    fn read_book(&mut self, key: &Key, bytes: Vec<u8>) {
        let waker = self.file_tools.waker.clone();
        let Some(held) = self.file_tools.books.held.get_mut(key) else {
            return;
        };
        held.size = bytes.len() as u64;
        held.waiting = true;
        let parsed = Parsed::default();
        held.got = Got::Read(Arc::clone(&parsed));
        let largest = largest(held.large);
        match waker {
            // However small the file is: it can hold lists of any length.
            Some(waker) => {
                std::thread::spawn(move || {
                    let _ = parsed.set(Book::read(bytes, largest).map(Arc::new));
                    waker();
                });
            }
            None => {
                let _ = parsed.set(Book::read(bytes, largest).map(Arc::new));
                self.books_arrived();
            }
        }
    }

    /// Draws a chapter of each book that was read since this was last asked. True when there is
    /// one.
    pub(super) fn books_arrived(&mut self) -> bool {
        let is_read = |held: &Held| matches!(&held.got, Got::Read(book) if book.get().is_some());
        let books = self.file_tools.books.held.iter_mut();
        let read = books.filter(|(_, held)| held.waiting && is_read(held));
        let read = read.map(|(key, held)| {
            held.waiting = false;
            key.clone()
        });
        let read: Vec<Key> = read.collect();
        for key in &read {
            self.draw_chapter(key);
        }
        !read.is_empty()
    }

    fn draw_chapter(&mut self, key: &Key) {
        let books = &mut self.file_tools.books;
        let Some(at) = books.at(key).copied() else {
            return;
        };
        let Some(held) = books.held.get_mut(key) else {
            return;
        };
        let Some(book) = held.book().cloned() else {
            return;
        };
        let name = held.page();
        // The file may have fewer chapters than when it was last read.
        let chapter = at.chapter.min(book.chapters.len() - 1);
        match book.page(chapter) {
            Ok(page) => {
                held.drawn = Some(Ok(page.width));
                let chapter = Chapter {
                    address: page.address,
                    is_xml: page.is_xml,
                    is_plain: page.is_plain,
                    is_fixed: page.width.is_some(),
                };
                self.show_page_of_book(&name, page.html, chapter, book);
            }
            Err(why) => {
                held.drawn = Some(Err(why));
                self.drop_page_of_file(&name);
            }
        }
        if let Some(at) = self.file_tools.books.at(key) {
            at.chapter = chapter;
        }
    }

    pub(crate) fn book_shown(&self, key: &Key) -> Shown<'_> {
        if self.judges_file(key) {
            return Shown::Guests;
        }
        let books = &self.file_tools.books;
        let Some(held) = books.held.get(key) else {
            return Shown::Loading;
        };
        let book = match &held.got {
            Got::Loading => return Shown::Loading,
            Got::Unread(Unread::TooLarge) => {
                return Shown::Refused {
                    why: Refused::TooLarge,
                    anyway: !held.large,
                };
            }
            Got::Unread(why) => {
                let told = self.unread_told("book", why);
                return told.map_or(Shown::Loading, Shown::Failed);
            }
            Got::Read(parsed) => match parsed.get() {
                None => return Shown::Loading,
                Some(Err(why)) => {
                    return Shown::Refused {
                        why: *why,
                        anyway: false,
                    };
                }
                Some(Ok(book)) => book,
            },
        };
        let (Some(at), Some(drawn)) = (books.places.get(key), &held.drawn) else {
            return Shown::Loading;
        };
        let pane = self.pane();
        // A page of a size of its own is as wide as the panel.
        let is_free = matches!(drawn, Ok(None));
        Shown::Open(Open {
            book,
            chapter: at.chapter,
            bytes: held.size,
            picking: held.picking == Some(pane),
            size: at.size,
            smaller: is_free && at.size > SIZES.0,
            larger: is_free && at.size < SIZES.1,
            page: drawn.map(|width| (held.page(), width)),
            scroll: held.scroll.get(&pane).copied(),
        })
    }

    /// Reads it anew, after it could not be loaded.
    pub(crate) fn book_again(&mut self, key: &Key) {
        self.get_book(key);
    }

    /// Reads a file that is over the limit all the same.
    pub(crate) fn book_anyway(&mut self, key: &Key) {
        if let Some(held) = self.file_tools.books.held.get_mut(key) {
            held.large = true;
            self.get_book(key);
        }
    }

    /// Draws the chapter anew, after it could not be drawn.
    pub(crate) fn chapter_again(&mut self, key: &Key) {
        self.draw_chapter(key);
    }

    pub(crate) fn pick_chapter(&mut self, key: &Key, open: bool) {
        let pane = self.pane();
        if let Some(held) = self.file_tools.books.held.get_mut(key) {
            if open {
                held.picking = Some(pane);
            } else if held.picking == Some(pane) {
                held.picking = None;
            }
        }
    }

    /// Goes to a chapter, and to the place in it that has this name.
    pub(crate) fn turn_book(&mut self, key: &Key, chapter: usize, anchor: Option<String>) {
        let spot = Spot {
            pane: self.pane(),
            place: Place::File,
        };
        let books = &mut self.file_tools.books;
        let number = books.count();
        let Some(at) = books.at(key) else {
            return;
        };
        let is_here = at.chapter == chapter;
        if !is_here {
            (at.chapter, at.down) = (chapter, 0.0);
        }
        let Some(held) = books.held.get_mut(key) else {
            return;
        };
        held.picking = None;
        if is_here && matches!(held.drawn, Some(Ok(_))) {
            held.scroll.remove(&spot.pane);
            let page = (spot, held.page());
            match anchor {
                Some(anchor) => self.tell_own_page(&page, Input::Find(anchor)),
                None => {
                    held.scroll.insert(spot.pane, (number, 0.0));
                }
            }
            return;
        }
        held.scroll.clear();
        held.wanted = anchor.map(|anchor| (spot.pane, anchor));
        self.draw_chapter(key);
    }

    /// Draws the text larger or smaller by a step, or at its own size again.
    pub(crate) fn size_book(&mut self, key: &Key, larger: Option<bool>) {
        if let Some(at) = self.file_tools.books.at(key) {
            let size = match larger {
                Some(true) => at.size + STEP,
                Some(false) => at.size.saturating_sub(STEP),
                None => 100,
            };
            at.size = size.clamp(SIZES.0, SIZES.1);
        }
    }

    /// A link of a chapter was pressed that leads to something in the book.
    pub(in crate::app) fn follow_book_link(&mut self, page: &own_page::Key, address: &str) {
        let books = &self.file_tools.books;
        let Some(key) = books.paged(&page.1) else {
            return;
        };
        let book = books.held.get(&key).and_then(Held::book);
        match book.and_then(|book| book.leads_to(address)) {
            Some((chapter, anchor)) => {
                self.in_pane(page.0.pane, |main| main.turn_book(&key, chapter, anchor));
            }
            None => {
                let what = "The book has no such chapter.";
                self.notify(Notice::error("Unable to open link").text(what));
            }
        }
    }

    /// A chapter is laid out, at first or for another width: the reader is put where they were, or
    /// where they want to go. `tall` is how tall it is.
    pub(in crate::app) fn chapter_laid(&mut self, page: &own_page::Key, tall: f32) {
        let books = &mut self.file_tools.books;
        let Some(key) = books.paged(&page.1) else {
            return;
        };
        let number = books.count();
        let down = books.at(&key).map_or(0.0, |at| at.down);
        let Some(held) = books.held.get_mut(&key) else {
            return;
        };
        match held.wanted.take_if(|(pane, _)| *pane == page.0.pane) {
            Some((_, anchor)) => self.tell_own_page(page, Input::Find(anchor)),
            None => {
                held.scroll.insert(page.0.pane, (number, down * tall));
                self.html.version += 1;
            }
        }
    }

    /// Where the place is that was looked for, in points from the chapter's top.
    pub(in crate::app) fn chapter_found(&mut self, page: &own_page::Key, down: Option<f32>) {
        let books = &mut self.file_tools.books;
        let number = books.count();
        let Some(key) = books.paged(&page.1) else {
            return;
        };
        if let Some(held) = books.held.get_mut(&key) {
            // A name the chapter does not have leads to its top, as a chapter's own line does.
            held.scroll
                .insert(page.0.pane, (number, down.unwrap_or(0.0)));
            self.html.version += 1;
        }
    }

    /// The pane has scrolled as it was told to.
    pub(crate) fn book_scrolled(&mut self, key: &Key, number: u64) {
        let pane = self.pane();
        if let Some(held) = self.file_tools.books.held.get_mut(key) {
            held.scroll
                .retain(|of, (asked, _)| *of != pane || *asked != number);
        }
    }

    /// The pane shows something else now. Shown again, the chapter begins at its top, and is taken
    /// back to where the reader was; one that is laid out anew by then is so anyway.
    pub(crate) fn book_left(&mut self, key: &Key) {
        let spot = Spot {
            pane: self.pane(),
            place: Place::File,
        };
        let books = &mut self.file_tools.books;
        let number = books.count();
        let down = books.at(key).map_or(0.0, |at| at.down);
        let Some(held) = books.held.get_mut(key) else {
            return;
        };
        let page = self.html.own.get(spot, &held.page());
        if let Some((_, tall)) = page.and_then(own_page::Shown::size) {
            // Where it was on its way to counts more.
            held.scroll
                .entry(spot.pane)
                .or_insert((number, down * tall));
        }
    }

    /// The reader scrolled: this much of the chapter is above the panel now.
    pub(crate) fn book_moved(&mut self, key: &Key, down: f32) {
        let spot = Spot {
            pane: self.pane(),
            place: Place::File,
        };
        let held = self.file_tools.books.held.get(key);
        let rests = |held: &&Held| {
            let is_other = |(pane, _): &(PaneId, String)| *pane != spot.pane;
            held.wanted.as_ref().is_none_or(is_other) && !held.scroll.contains_key(&spot.pane)
        };
        let Some(held) = held.filter(rests) else {
            return;
        };
        // While it is laid out anew the panel may move by itself.
        let page = self.html.own.get(spot, &held.page());
        if page.is_some_and(own_page::Shown::is_laid)
            && let Some(at) = self.file_tools.books.at(key)
        {
            at.down = down.clamp(0.0, 1.0);
        }
    }
}
