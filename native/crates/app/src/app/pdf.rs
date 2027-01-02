//! The PDF, the presentation or the document the file view shows: its worker, its pages or slides,
//! what is searched for and what is marked.
//! A worker is asked one thing at a time, so what is asked next is chosen when the last answer is
//! in, from what is on the screen then.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;

use rune::{Pixels, ScrollSource, TextEdit, WakeKey, Waker};
use talia_native_client::approval_text;
use talia_native_client::attached::{self, Source};
use talia_native_client::file_tools;
use talia_native_client::first_run::loopback;
use talia_native_client::pdf;
use talia_native_client::time::Millis;
use talia_native_office::Refused;
use talia_native_office::document::Document;
use talia_native_office::slides::{Deck, Slide};

use crate::app::file_tools::bytes::Unread;
use crate::app::file_tools::sheets::largest;
use crate::app::{Main, Pane, Server, pull_sharing};
use crate::documents::{self, Documents};
use crate::pdf::host::{self, Heard, Lost, Patience, Stamp, Worker};
use crate::pdf::wire::{Ask, Run, Said};
use crate::slides::{self, Slides};

/// The pixels of a page to one of the window.
const DENSITY: f32 = 2.0;
/// Where each document was, for as many as this.
const KEPT: usize = 40;
/// The wake of the wait before what is typed is searched for.
pub(crate) const WAKE: WakeKey = WakeKey::new(72);
/// How long the typing rests before the pages are searched, as in the web app.
const PAUSE: Millis = 250;
/// A document that has lost this many workers is given up.
const MOST_LOST: u32 = 8;

/// A file, as the file view knows it: the thread's folder and the path.
type Key = (String, String);

/// What kind of file a document is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Slides,
    /// Of Word.
    Document,
}

/// What a person reads about a document of one kind.
pub(crate) struct Words {
    /// What such a file is.
    pub name: &'static str,
    pub loading: &'static str,
    unread: &'static str,
    slow_to_load: &'static str,
    slow_to_show: &'static str,
    changed: &'static str,
    pub too_large: &'static str,
    /// Its parts, one and more of them.
    pub parts: [&'static str; 2],
    pub part: &'static str,
    pub previous: &'static str,
    pub next: &'static str,
    pub find: &'static str,
    pub unsearchable: &'static str,
    pub undrawn: &'static str,
}

impl Kind {
    /// It is an Office file. Such a view keeps its place as a page and how far into it.
    pub(crate) fn is_office(self) -> bool {
        self != Self::Pdf
    }

    pub(crate) const fn words(self) -> &'static Words {
        match self {
            Self::Pdf => &Words {
                name: "PDF",
                loading: "Loading PDF\u{2026}",
                unread: "Unable to open PDF.",
                slow_to_load: "This PDF took too long to load. Try again.",
                slow_to_show: "This PDF took too long to show.",
                changed: "The app was changed on disk. Restart it to show PDFs.",
                too_large: "This PDF is too large to show here. Save it to read it in another app.",
                parts: ["page", "pages"],
                part: "Page",
                previous: "Previous page",
                next: "Next page",
                find: "Find in PDF",
                unsearchable: "This PDF has too much text to search. Save it to search in another \
                               app.",
                undrawn: "This PDF page could not render.",
            },
            Self::Slides => &Words {
                name: "presentation",
                loading: "Loading...",
                unread: "This presentation could not be loaded.",
                slow_to_load: "This presentation took too long to load.",
                slow_to_show: "This presentation took too long to show.",
                changed: "The app was changed on disk. Restart it to show presentations.",
                too_large: "This presentation is too large to preview.",
                parts: ["slide", "slides"],
                part: "Slide",
                previous: "Previous slide",
                next: "Next slide",
                find: "Find in slides",
                unsearchable: "This presentation has too much text to search. Save it to search in \
                               another app.",
                undrawn: "This slide could not be drawn.",
            },
            Self::Document => &Words {
                name: "document",
                loading: "Loading...",
                unread: "This document could not be loaded.",
                slow_to_load: "This document took too long to load.",
                slow_to_show: "This document took too long to show.",
                changed: "The app was changed on disk. Restart it to show documents.",
                too_large: "This document is too large to preview.",
                parts: ["page", "pages"],
                part: "Page",
                previous: "Previous page",
                next: "Next page",
                find: "Find in document",
                unsearchable: "This document has too much text to search. Save it to search in \
                               another app.",
                undrawn: "This page could not be drawn.",
            },
        }
    }
}

pub struct State {
    /// The program that is the worker; None: this one.
    pub program: Option<PathBuf>,
    pub patience: Patience,
    /// Zoom and place of the documents left behind.
    places: HashMap<Key, Place>,
    heard: (mpsc::Sender<Heard>, mpsc::Receiver<Heard>),
    /// Told apart from the documents before it.
    number: u64,
    waker: Option<Waker>,
    /// This program's file when the app began.
    began: Stamp,
    /// The Office files that are read though they are large, as a person asked for.
    large: HashSet<Key>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            program: None,
            patience: Patience::default(),
            places: HashMap::new(),
            heard: mpsc::channel(),
            number: 0,
            waker: None,
            began: host::own_stamp(),
            large: HashSet::new(),
        }
    }
}

/// How a document was left: its zoom, how far it was scrolled, and which slide that was.
type Place = (Option<f64>, f32, Held);

/// The place of the view among the slides. The words under them take another height when their width
/// changes, which moves the slides after them: this stays.
#[derive(Clone, Copy, Debug, Default)]
struct Held {
    slide: usize,
    /// How far into the slide the top of the view is, in widths of the slide, and how far beyond it.
    within: f64,
    beyond: f64,
    /// It was gone to. Near the end a slide does not come to the top, and is the current one all the
    /// same.
    is_chosen: bool,
}

/// The process that reads a document.
enum Reader {
    Pdf(Worker),
    Slides(Worker<Slides>),
    Document(Worker<Documents>),
}

/// An Office file that is read in the app itself.
enum Office {
    Slides(Box<Deck>),
    Document(Box<Document>),
}

impl Office {
    /// None when it is asked for another file.
    fn answer(&self, ask: &Ask) -> Option<Said> {
        match self {
            Self::Slides(deck) => slides::answer(deck, ask),
            Self::Document(document) => documents::answer_alone(document, ask),
        }
    }
}

impl Reader {
    fn ask(&self, ask: Ask) {
        match self {
            Self::Pdf(worker) => worker.ask(ask),
            Self::Slides(worker) => worker.ask(ask),
            Self::Document(worker) => worker.ask(ask),
        }
    }

    fn id(&self) -> u32 {
        match self {
            Self::Pdf(worker) => worker.id(),
            Self::Slides(worker) => worker.id(),
            Self::Document(worker) => worker.id(),
        }
    }
}

/// The document a pane shows, with the worker that reads it.
pub(super) struct Doc {
    key: Key,
    kind: Kind,
    number: u64,
    /// The file and its password, for a worker started in a lost one's place.
    file: Arc<Vec<u8>>,
    password: String,
    worker: Option<Reader>,
    /// A scene has no worker for an Office file.
    office: Option<Office>,
    status: Status,
    /// What was asked and is not answered.
    waiting: Option<Asked>,
    /// How many workers it has lost.
    lost: u32,
}

impl Doc {
    fn new(key: Key, kind: Kind, number: u64) -> Self {
        Self {
            key,
            kind,
            number,
            file: Arc::default(),
            password: String::new(),
            worker: None,
            office: None,
            status: Status::Loading,
            waiting: None,
            lost: 0,
        }
    }
}

#[derive(Clone, Copy)]
enum Asked {
    Open,
    Draw(usize),
    Text(usize),
}

pub enum Status {
    Loading,
    /// A password is wanted; `wrong` once one did not do.
    Locked {
        wrong: bool,
        input: Box<TextEdit>,
        sent: bool,
    },
    Open(Box<Open>),
    /// Why it cannot be shown, and whether trying again may help.
    Failed {
        why: &'static str,
        again: bool,
        /// Its file did not come, and why.
        unread: Option<Unread>,
    },
    /// With `anyway` only until a person asks for it all the same.
    TooLarge {
        anyway: bool,
    },
    Refused(Refused),
}

pub struct Page {
    /// The scale it was asked for with.
    pub scale: f32,
    pub pixels: Pixels,
}

/// A place in the text: a run of a page, and how many of its characters are before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub page: usize,
    pub run: usize,
    pub at: usize,
}

pub struct Find {
    pub input: TextEdit,
    pub query: String,
    /// When what is typed is searched for.
    due: Option<Millis>,
    /// The pages that hold it, in order.
    pub pages: Vec<usize>,
    /// Which runs of each of those pages are lit.
    pub hits: HashMap<usize, Vec<bool>>,
    /// The pages before this one have been looked through.
    pub scanned: usize,
    /// Which of `pages` was gone to last.
    pub current: usize,
    /// Set when the view should go to the current one.
    jump: bool,
}

pub struct Open {
    /// In points, of the first pages.
    pub sizes: Vec<(f32, f32)>,
    /// Height to width, for where the pages are.
    pub ratios: Vec<f64>,
    pub total: usize,
    /// None fills the width.
    pub zoom: Option<f64>,
    /// The width and height of the view, once laid out.
    pub view: (f32, f32),
    pub top: f32,
    pub pages: HashMap<usize, Page>,
    /// The pages that could not be drawn.
    pub failed: HashSet<usize>,
    /// The pages whose text could not be read.
    pub unread: HashSet<usize>,
    pub texts: HashMap<usize, Arc<[Run]>>,
    /// Characters read so far: with too many, the rest is not searched.
    read: usize,
    pub find: Option<Find>,
    /// From where the drag began to where it is.
    pub marked: Option<(Spot, Spot)>,
    pub(crate) kind: Kind,
    /// The end of the document was left out: it is too long.
    pub(crate) is_cut: bool,
    /// What else there is about each slide; empty for what has none.
    pub slides: Vec<Slide>,
    /// How much room the words under each slide take, once they are laid out.
    below: Vec<f64>,
    held: Held,
    /// How far the view said last that it is scrolled.
    seen: f32,
    /// The app told it to scroll elsewhere, and it has not said yet that it did.
    is_sent: bool,
}

impl Open {
    /// A document as it was left, or at its top.
    fn new(kind: Kind, sizes: Vec<(f32, f32)>, total: usize, place: Option<Place>) -> Self {
        let ratios = (sizes.iter())
            .map(|(width, height)| f64::from(*height) / f64::from(*width))
            .collect();
        let (zoom, top, held) = place.unwrap_or_default();
        Self {
            sizes,
            ratios,
            total,
            zoom,
            view: (0.0, 0.0),
            top,
            pages: HashMap::new(),
            failed: HashSet::new(),
            unread: HashSet::new(),
            texts: HashMap::new(),
            read: 0,
            find: None,
            marked: None,
            kind,
            is_cut: false,
            below: Vec::new(),
            slides: Vec::new(),
            held,
            seen: 0.0,
            is_sent: false,
        }
    }

    /// The scale the pages are shown with and the width of each, which the first page's decides.
    #[must_use]
    pub fn width(&self) -> (f64, f64) {
        let natural = self.sizes.first().map_or(612.0, |size| size.0);
        pdf::page_width(f64::from(self.view.0), f64::from(natural), self.zoom)
    }

    #[must_use]
    pub fn offsets(&self) -> Vec<f64> {
        pdf::page_offsets(&self.ratios, &self.below, self.width().1)
    }

    /// The page at the top, counted from 0.
    #[must_use]
    pub fn current(&self) -> usize {
        let offsets = self.offsets();
        if self.kind.is_office() {
            if self.held.is_chosen {
                return self.held.slide;
            }
            let end = furthest(&offsets, self.view.1);
            if end > 0.0 && f64::from(self.top) >= end - 1.0 {
                return self.sizes.len().saturating_sub(1);
            }
        }
        pdf::current_page(&offsets, f64::from(self.top))
    }

    /// Whether a whole slide is seen at once, across and down.
    pub(crate) fn fits(&self) -> [bool; 2] {
        let (_, width) = self.width();
        let high = width * self.ratios.iter().copied().fold(0.0, f64::max);
        let gaps = 2.0 * pdf::PAGE_GAP - 1.0;
        [
            width + gaps <= f64::from(self.view.0),
            high + gaps <= f64::from(self.view.1),
        ]
    }

    /// The slides were scrolled to `top` by hand.
    fn hold(&mut self, top: f32) {
        // A scroll to the side.
        if (top - self.top).abs() <= 0.5 {
            return;
        }
        self.top = top;
        let offsets = self.offsets();
        let width = self.width().1;
        let slide = pdf::current_page(&offsets, f64::from(top));
        let into = f64::from(top) - (offsets[slide] - pdf::PAGE_GAP);
        let within = into.min(width * self.ratios[slide]);
        self.held = Held {
            slide,
            within: within / width,
            beyond: into - within,
            is_chosen: false,
        };
    }

    /// Goes to where the place is with the widths and heights of now, and gives how far that is.
    fn go_to_held(&mut self) -> f32 {
        let offsets = self.offsets();
        let held = self.held;
        let slide = held.slide.min(self.sizes.len().saturating_sub(1));
        let mut top = offsets[slide] - pdf::PAGE_GAP + held.within * self.width().1 + held.beyond;
        if self.view.1 > 0.0 {
            top = top.min(furthest(&offsets, self.view.1));
        }
        #[expect(clippy::cast_possible_truncation, reason = "a place in a view")]
        let top = top.max(0.0) as f32;
        self.top = top;
        self.is_sent = (top - self.seen).abs() > 0.5;
        top
    }

    pub(crate) fn shown(&self) -> std::ops::Range<usize> {
        if self.view.1 <= 0.0 {
            return 0..0;
        }
        pdf::visible_pages(&self.offsets(), f64::from(self.top), f64::from(self.view.1))
    }

    /// The scale a page's pixels are wanted at.
    fn wanted(&self, page: usize) -> f32 {
        let (width, height) = self.sizes[page];
        #[expect(clippy::cast_possible_truncation, reason = "a scale of a page")]
        let scale = self.width().1 as f32 / width * DENSITY;
        crate::pdf::worker::bounded(width, height, scale).min(scale)
    }

    fn too_much_to_search(&self) -> bool {
        self.read > pdf::MAX_FIND_TEXT
    }

    /// Whether every page has been looked through.
    #[must_use]
    pub fn searched(&self) -> bool {
        self.find
            .as_ref()
            .is_none_or(|find| find.query.is_empty() || find.scanned >= self.sizes.len())
    }

    #[must_use]
    pub fn search_is_refused(&self) -> bool {
        self.too_much_to_search()
    }

    /// Takes the pages whose text is here into what was found, and says which page to read next.
    fn scan(&mut self) -> Option<usize> {
        let refused = self.too_much_to_search();
        let find = self.find.as_mut()?;
        if find.query.is_empty() || refused {
            return None;
        }
        while find.scanned < self.sizes.len() {
            let page = find.scanned;
            let Some(runs) = self.texts.get(&page) else {
                if self.unread.contains(&page) {
                    find.scanned += 1;
                    continue;
                }
                return Some(page);
            };
            let text: String = runs.iter().map(|run| run.text.as_str()).collect();
            if pdf::includes(&text, &find.query) {
                // The first page that holds the words is gone to.
                if find.pages.is_empty() {
                    find.jump = true;
                }
                find.pages.push(page);
                let words: Vec<&str> = runs.iter().map(|run| run.text.as_str()).collect();
                find.hits.insert(page, pdf::match_runs(&words, &find.query));
            }
            find.scanned += 1;
        }
        None
    }

    /// What is to be asked next, if anything; `unread` is the page a search waits for.
    fn next(&mut self, unread: Option<usize>) -> Option<Ask> {
        let shown = self.shown();
        let current = if shown.is_empty() { 0 } else { self.current() };
        // The page at the top first, then the others in view and around it.
        let order = std::iter::once(current)
            .filter(|page| shown.contains(page))
            .chain(shown.clone().filter(|page| *page != current));
        let order: Vec<usize> = order.collect();
        for &page in &order {
            let wanted = self.wanted(page);
            let have = self.pages.get(&page).map(|page| page.scale);
            let stale = have.is_none_or(|have| (have - wanted).abs() > wanted * 0.01);
            if stale && !self.failed.contains(&page) {
                return Some(Ask::Draw {
                    page,
                    scale: wanted,
                });
            }
        }
        for &page in &order {
            if !self.texts.contains_key(&page) && !self.unread.contains(&page) {
                return Some(Ask::Text { page });
            }
        }
        unread.map(|page| Ask::Text { page })
    }

    /// Drops the pixels of the pages that are far from the view.
    fn forget(&mut self) {
        // Before the view is laid out nothing is known to be far.
        if self.view.1 <= 0.0 {
            return;
        }
        let shown = self.shown();
        self.pages.retain(|page, _| shown.contains(page));
    }

    /// The words between the two places, as they are copied.
    #[must_use]
    pub fn marked_words(&self) -> Option<String> {
        let (from, to) = self.marked?;
        let (from, to) = if from <= to { (from, to) } else { (to, from) };
        let mut words = String::new();
        for page in from.page..=to.page {
            let Some(runs) = self.texts.get(&page) else {
                continue;
            };
            for (index, run) in runs.iter().enumerate() {
                let here = Spot {
                    page,
                    run: index,
                    at: 0,
                };
                let end = Spot {
                    page,
                    run: index + 1,
                    at: 0,
                };
                if end <= from || here > to {
                    continue;
                }
                let skip = if (page, index) == (from.page, from.run) {
                    from.at
                } else {
                    0
                };
                let until = if (page, index) == (to.page, to.run) {
                    to.at
                } else {
                    usize::MAX
                };
                words.extend(run.text.chars().take(until).skip(skip));
            }
        }
        (!words.is_empty()).then_some(words)
    }

    /// The place nearest to a point of a page, given in points of the page.
    #[must_use]
    pub fn spot(&self, page: usize, x: f32, y: f32) -> Option<Spot> {
        let runs = self.texts.get(&page)?;
        let far = |run: &Run| {
            let down = (run.top - y).max(y - run.bottom).max(0.0);
            let first = run.xs.first().copied().unwrap_or_default();
            let last = run.xs.last().copied().unwrap_or_default();
            let across = (first.min(last) - x).max(x - first.max(last)).max(0.0);
            // A line comes before a nearer word of another line.
            down * 1000.0 + across
        };
        let (index, run) = runs
            .iter()
            .enumerate()
            .min_by(|a, b| far(a.1).total_cmp(&far(b.1)))?;
        // How many characters have their middle before the point, seen the way they are read.
        let is_leftward = run.xs.first() > run.xs.last();
        let at = (run.xs.windows(2))
            .map(|pair| f32::midpoint(pair[0], pair[1]))
            .take_while(|middle| (*middle < x) != is_leftward)
            .count();
        Some(Spot {
            page,
            run: index,
            at,
        })
    }
}

/// How far a view so high can be scrolled.
fn furthest(offsets: &[f64], height: f32) -> f64 {
    let end = offsets.last().copied().unwrap_or_default();
    (end - f64::from(height)).max(0.0)
}

/// What is read and pressed in the pane's own document.
impl Pane {
    fn pdf_open_mut(&mut self) -> Option<&mut Open> {
        match &mut self.doc.as_mut()?.status {
            Status::Open(open) => Some(open),
            _ => None,
        }
    }

    pub(crate) fn pdf_find_input(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.pdf_open_mut()?.find.as_mut()?.input)
    }

    pub(crate) fn pdf_password_input(&mut self) -> Option<&mut TextEdit> {
        match &mut self.doc.as_mut()?.status {
            Status::Locked { input, .. } => Some(input),
            _ => None,
        }
    }
}

impl Main {
    #[must_use]
    pub fn pdf(&self, path: &str) -> Option<&Status> {
        let doc = self.doc.as_ref().filter(|doc| doc.key.1 == path)?;
        Some(&doc.status)
    }

    #[must_use]
    pub fn pdf_open(&self, path: &str) -> Option<&Open> {
        match self.pdf(path)? {
            Status::Open(open) => Some(open),
            _ => None,
        }
    }

    pub(crate) fn pdf_shown(&self) -> Option<&Open> {
        self.pdf_open(&self.doc.as_ref()?.key.1)
    }

    /// The words marked in the shown document.
    pub(crate) fn pdf_marked_words(&self) -> Option<String> {
        match &self.doc.as_ref()?.status {
            Status::Open(open) => {
                let words = open.marked_words()?;
                // In what a person decides about, nothing stays unseen.
                Some(if self.judges_shown_office() {
                    approval_text::named(&words)
                } else {
                    words
                })
            }
            _ => None,
        }
    }

    /// The Office file is of a guest whose message waits: a person decides about what they see.
    pub(crate) fn judges_shown_office(&self) -> bool {
        let doc = self.doc.as_ref().filter(|doc| doc.kind.is_office());
        doc.is_some_and(|doc| self.judges_file(&doc.key))
    }

    /// The kind of the shown document.
    pub(crate) fn pdf_kind(&self) -> Kind {
        self.doc.as_ref().map_or(Kind::Pdf, |doc| doc.kind)
    }

    /// How large the shown Office file is, once it is open.
    pub(in crate::app) fn office_size(&self, key: &Key) -> Option<u64> {
        let doc = self.doc.as_ref()?;
        let is_open = doc.kind.is_office() && matches!(doc.status, Status::Open(_));
        (is_open && doc.key == *key).then_some(doc.file.len() as u64)
    }

    pub(crate) fn set_pdf_waker(&mut self, waker: Option<Waker>) {
        self.pdf.waker = waker;
    }

    /// Whether the worker was asked something it has not answered, for a test.
    #[must_use]
    pub fn pdf_busy(&self) -> bool {
        let doc = self.doc.as_ref();
        doc.is_some_and(|doc| doc.waiting.is_some())
    }

    /// The process that reads the shown document, for a test.
    #[must_use]
    pub fn pdf_worker(&self) -> Option<u32> {
        let doc = self.doc.as_ref()?;
        Some(doc.worker.as_ref()?.id())
    }

    /// Which program reads what is shown in pages and how long it may take, for tests.
    pub fn set_pdf_program(&mut self, program: PathBuf, patience: Patience) {
        self.pdf.program = Some(program);
        self.pdf.patience = patience;
    }

    /// Keeps up with what the file view shows: None when it shows nothing with pages.
    /// The one left is closed, and its worker ends.
    pub(super) fn follow_pdf(&mut self, shown: Option<(&Key, Kind)>) {
        if self.doc.as_ref().map(|doc| (&doc.key, doc.kind)) == shown {
            return;
        }
        self.close_pdf();
        let Some((key, kind)) = shown else {
            return;
        };
        if kind.is_office() {
            self.get_office(key, kind);
            return;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.pdf.number += 1;
        let (number, over) = (self.pdf.number, self.connection_number());
        self.doc = Some(Doc::new(key.clone(), kind, number));
        let call = pdf::address(&thread, &file_tools::absolute(&key.0, &key.1));
        self.call(call, move |main, answer| {
            let address = match &answer {
                Ok(value) => attached::address(value)
                    .map(str::to_owned)
                    .ok_or_else(|| Unread::nowhere(over)),
                Err(refusal) => Err(Unread::of(refusal, over)),
            };
            main.in_pdf(number, |main| {
                let address = match address {
                    Ok(address) => address,
                    Err(why) => return main.pdf_unread(number, Kind::Pdf, why),
                };
                main.get_file(
                    Source::Path(address),
                    |_| None,
                    move |main, file| {
                        main.in_pdf(number, |main| match file {
                            Ok(file) => main.pdf_bytes(number, &file.bytes),
                            Err(refusal) => {
                                main.pdf_unread(number, Kind::Pdf, Unread::of(&refusal, over))
                            }
                        });
                    },
                );
            });
        });
    }

    fn get_office(&mut self, key: &Key, kind: Kind) {
        self.pdf.number += 1;
        let number = self.pdf.number;
        self.doc = Some(Doc::new(key.clone(), kind, number));
        // As for a workbook: a file of a message and one of this computer's have no limit to ask
        // about.
        let near = key.0.is_empty() || loopback(pull_sharing::address(self));
        let is_large = near || self.pdf.large.contains(key);
        let most = largest(is_large);
        let wanted = move |main: &Self| main.pane_of_pdf(number).is_some();
        self.get_bytes(key, Some(most), wanted, move |main, bytes| {
            main.in_pdf(number, |main| {
                let status = match bytes {
                    Ok(bytes) if bytes.is_empty() => Status::Refused(Refused::Damaged),
                    Ok(bytes) if bytes.len() <= most => {
                        if let Some(doc) = main.doc_of(number) {
                            doc.file = Arc::new(bytes.to_vec());
                            main.pdf_start(number);
                            main.pdf_next();
                        }
                        return;
                    }
                    Ok(_) | Err(Unread::TooLarge) => Status::TooLarge { anyway: !is_large },
                    Err(why) => {
                        main.pdf_unread(number, kind, why);
                        return;
                    }
                };
                if let Some(doc) = main.doc_of(number) {
                    doc.status = status;
                }
            });
        });
    }

    /// Reads an Office file that is over the limit all the same.
    pub(crate) fn office_anyway(&mut self) {
        if let Some(doc) = &self.doc {
            self.pdf.large.insert(doc.key.clone());
            self.pdf_retry();
        }
    }

    /// The server is back: a PDF or an Office file that this pane did not get is asked for again.
    pub(in crate::app) fn office_reconnected(&mut self) {
        let lost = self.doc.as_ref().and_then(|doc| match &doc.status {
            Status::Failed { unread, .. } => unread.as_ref()?.lost(),
            _ => None,
        });
        if lost.is_some_and(|lost| self.asks_anew(lost)) {
            self.pdf_retry();
        }
    }

    /// A file of a message is opened again: one that failed is read again when it is shown.
    pub(in crate::app) fn office_opened_again(&mut self, key: &Key) {
        self.every_pane(|main| {
            let failed = |doc: &mut Doc| {
                doc.kind.is_office()
                    && doc.key == *key
                    && matches!(doc.status, Status::Failed { .. })
            };
            main.doc.take_if(failed);
        });
    }

    /// Runs something in the pane that holds the document of this number, whichever pane is
    /// worked for. Nothing runs when the document was left.
    fn in_pdf(&mut self, number: u64, run: impl FnOnce(&mut Self)) {
        if let Some(pane) = self.pane_of_pdf(number) {
            self.in_pane(pane, run);
        }
    }

    fn pane_of_pdf(&self, number: u64) -> Option<super::PaneId> {
        let holds = |main: &Self| {
            let held = main.doc.as_ref().is_some_and(|doc| doc.number == number);
            held.then(|| main.pane())
        };
        self.of_all_panes(holds).into_iter().flatten().next()
    }

    fn close_pdf(&mut self) {
        self.keep_pdf_place();
        self.doc = None;
    }

    fn keep_pdf_place(&mut self) {
        let Some(doc) = &self.doc else {
            return;
        };
        let Status::Open(open) = &doc.status else {
            return;
        };
        let (key, place) = (doc.key.clone(), (open.zoom, open.top, open.held));
        if self.pdf.places.len() >= KEPT {
            self.pdf.places.clear();
        }
        self.pdf.places.insert(key, place);
    }

    /// Whether the shown document cannot be shown.
    pub(crate) fn is_pdf_failed(&self) -> bool {
        { self.doc.as_ref() }.is_some_and(|doc| matches!(doc.status, Status::Failed { .. }))
    }

    /// Loads the shown document from the start, after it failed.
    pub(crate) fn pdf_retry(&mut self) {
        if let Some(doc) = self.doc.take() {
            self.follow_pdf(Some((&doc.key, doc.kind)));
        }
    }

    fn doc_of(&mut self, number: u64) -> Option<&mut Doc> {
        self.doc.as_mut().filter(|doc| doc.number == number)
    }

    fn pdf_failed(&mut self, number: u64, why: &'static str) {
        self.pdf_give_up(number, why, true);
    }

    fn pdf_give_up(&mut self, number: u64, why: &'static str, again: bool) {
        if self.doc_of(number).is_none() {
            return;
        }
        self.keep_pdf_place();
        if let Some(doc) = self.doc_of(number) {
            doc.status = Status::Failed {
                why,
                again,
                unread: None,
            };
            doc.worker = None;
            doc.office = None;
            doc.file = Arc::default();
            doc.waiting = None;
        }
    }

    fn pdf_too_large(&mut self, number: u64) {
        self.pdf_give_up(number, Kind::Pdf.words().too_large, false);
    }

    /// The file of a document did not come.
    fn pdf_unread(&mut self, number: u64, kind: Kind, why: Unread) {
        if why == Unread::TooLarge {
            self.pdf_too_large(number);
            return;
        }
        self.pdf_failed(number, kind.words().unread);
        if let Some(Status::Failed { unread, .. }) = self.doc_of(number).map(|doc| &mut doc.status)
        {
            *unread = Some(why);
        }
        // The line broke while it was on its way, and is there again by now.
        self.office_reconnected();
    }

    fn pdf_bytes(&mut self, number: u64, bytes: &[u8]) {
        if bytes.len() > pdf::MAX_BYTES {
            self.pdf_too_large(number);
            return;
        }
        if let Some(doc) = self.doc_of(number) {
            doc.file = Arc::new(bytes.to_vec());
            self.pdf_start(number);
        }
    }

    /// Starts a worker for the document and has it open the file.
    fn pdf_start(&mut self, number: u64) {
        let Some(kind) = self.doc_of(number).map(|doc| doc.kind) else {
            return;
        };
        let words = kind.words();
        let program = match &self.pdf.program {
            Some(program) => Ok(program.clone()),
            None if kind.is_office() && matches!(self.server, Server::Scripted(_)) => {
                self.read_office_here(number);
                return;
            }
            None => host::this_program(self.pdf.began).map_err(|why| match kind {
                Kind::Pdf => why,
                Kind::Slides | Kind::Document => words.changed,
            }),
        };
        let (patience, heard) = (self.pdf.patience, self.pdf.heard.0.clone());
        let waker = self.pdf.waker.clone();
        let started = program.and_then(|program| {
            match kind {
                Kind::Pdf => {
                    Worker::start(&program, number, patience, heard, waker).map(Reader::Pdf)
                }
                Kind::Slides => {
                    Worker::start(&program, number, patience, heard, waker).map(Reader::Slides)
                }
                Kind::Document => {
                    Worker::start(&program, number, patience, heard, waker).map(Reader::Document)
                }
            }
            .map_err(|_| words.unread)
        });
        let worker = match started {
            Ok(worker) => worker,
            Err(why) => {
                self.pdf_failed(number, why);
                return;
            }
        };
        let Some(doc) = self.doc_of(number) else {
            return;
        };
        worker.ask(Ask::Open {
            password: doc.password.clone(),
            bytes: Arc::clone(&doc.file),
        });
        doc.worker = Some(worker);
        doc.waiting = Some(Asked::Open);
    }

    /// A scene has no worker: the Office file is read in the app.
    fn read_office_here(&mut self, number: u64) {
        let Some(doc) = self.doc_of(number) else {
            return;
        };
        let read = if doc.kind == Kind::Document {
            documents::open(&doc.file).and_then(|document| {
                let said = documents::opened_alone(&document)?;
                Ok((said, Office::Document(Box::new(document))))
            })
        } else {
            slides::open(&doc.file)
                .map(|deck| (slides::opened(&deck), Office::Slides(Box::new(deck))))
        };
        let said = match read {
            Ok((said, office)) => {
                doc.office = Some(office);
                said
            }
            Err(why) => Said::Refused(why),
        };
        self.pdf_said(number, said);
    }

    /// Takes what the worker said. True when there is something new to draw.
    pub(crate) fn hear_pdf(&mut self) -> bool {
        let heard: Vec<Heard> = self.pdf.heard.1.try_iter().collect();
        let changed = !heard.is_empty();
        for (number, said) in heard {
            self.in_pdf(number, |main| {
                match said {
                    Ok(said) => main.pdf_said(number, said),
                    Err(lost) => main.pdf_lost(number, lost),
                }
                main.pdf_next();
            });
        }
        changed
    }

    /// The worker is no more. A page it was lost over is given up and another worker takes the
    /// rest; a document it was lost over while opening fails.
    fn pdf_lost(&mut self, number: u64, lost: Lost) {
        let Some(doc) = self.doc_of(number) else {
            return;
        };
        doc.worker = None;
        let asked = doc.waiting.take();
        doc.lost += 1;
        if doc.lost <= MOST_LOST {
            // It had ended between two questions, which is no page's fault.
            if lost == Lost::Gone {
                self.pdf_start(number);
                return;
            }
            if let (Status::Open(open), Some(asked)) = (&mut doc.status, asked) {
                match asked {
                    Asked::Draw(page) => open.failed.insert(page),
                    Asked::Text(page) => open.unread.insert(page),
                    Asked::Open => false,
                };
                if !matches!(asked, Asked::Open) {
                    self.pdf_start(number);
                    return;
                }
            }
        }
        let words = doc.kind.words();
        let why = match (lost, &doc.status) {
            (Lost::Slow, Status::Open(_)) => words.slow_to_show,
            (Lost::Slow, _) => words.slow_to_load,
            _ => words.unread,
        };
        self.pdf_failed(number, why);
    }

    fn pdf_said(&mut self, number: u64, said: Said) {
        let place = (self.doc.as_ref()).and_then(|doc| self.pdf.places.get(&doc.key).copied());
        let Some(doc) = self.doc_of(number) else {
            return;
        };
        doc.waiting = None;
        match said {
            // A worker in a lost one's place: what was read stays.
            Said::Pages { .. } | Said::Slides { .. } | Said::Document { .. }
                if matches!(doc.status, Status::Open(_)) => {}
            Said::Pages { sizes, total } => {
                if sizes.is_empty() {
                    self.pdf_failed(number, Kind::Pdf.words().unread);
                    return;
                }
                let sizes: Vec<(f32, f32)> = sizes
                    .into_iter()
                    .take(pdf::MAX_PAGES)
                    .map(|(width, height)| {
                        (width.clamp(1.0, 20_000.0), height.clamp(1.0, 20_000.0))
                    })
                    .collect();
                doc.status = Status::Open(Box::new(Open::new(Kind::Pdf, sizes, total, place)));
            }
            Said::Slides { size, slides } => {
                let [width, height] = size.map(|side| side.clamp(1.0, 20_000.0));
                let sizes = vec![(width, height); slides.len()];
                let total = sizes.len();
                let mut open = Open::new(Kind::Slides, sizes, total, place);
                open.below = vec![0.0; total];
                open.slides = slides;
                doc.status = Status::Open(Box::new(open));
            }
            Said::Document {
                sizes,
                total,
                is_cut,
            } => {
                let sizes = { sizes.into_iter() }
                    .map(|size| size.map(|side| side.clamp(1.0, 20_000.0)).into())
                    .collect();
                let mut open = Open::new(Kind::Document, sizes, total, place);
                open.is_cut = is_cut;
                doc.status = Status::Open(Box::new(open));
            }
            Said::Refused(why) => {
                doc.status = Status::Refused(why);
                doc.worker = None;
                doc.file = Arc::default();
            }
            Said::Locked => {
                let wrong = matches!(&doc.status, Status::Locked { sent: true, .. });
                doc.status = Status::Locked {
                    wrong,
                    input: Box::new(TextEdit::new("").secure()),
                    sent: false,
                };
            }
            Said::Broken => self.pdf_failed(number, Kind::Pdf.words().unread),
            Said::Drawn {
                page,
                scale,
                width,
                height,
                rgba,
            } => {
                if let Status::Open(open) = &mut doc.status
                    && page < open.sizes.len()
                {
                    let pixels = Pixels::from_rgba(width, height, rgba);
                    open.pages.insert(page, Page { scale, pixels });
                    open.forget();
                }
            }
            Said::Text { page, runs } => {
                if let Status::Open(open) = &mut doc.status
                    && page < open.sizes.len()
                {
                    open.read += runs.iter().map(|run| run.text.len()).sum::<usize>();
                    open.texts.insert(page, runs.into());
                }
            }
            Said::Failed { page, text } => {
                if let Status::Open(open) = &mut doc.status {
                    if text {
                        open.unread.insert(page);
                    } else {
                        open.failed.insert(page);
                    }
                }
            }
        }
    }

    /// Asks the worker for the next thing, when nothing is out.
    pub(crate) fn pdf_next(&mut self) {
        while let Some((number, said)) = self.pdf_ask() {
            self.pdf_said(number, said);
        }
    }

    /// The answer, where the document is read in the app.
    fn pdf_ask(&mut self) -> Option<(u64, Said)> {
        let doc = self.doc.as_mut()?;
        let Status::Open(open) = &mut doc.status else {
            return None;
        };
        // Looks through what is here even while a question is out.
        let unread = open.scan();
        if doc.waiting.is_some() || (doc.worker.is_none() && doc.office.is_none()) {
            return None;
        }
        let ask = open.next(unread)?;
        if let Some(office) = &doc.office {
            return Some((doc.number, office.answer(&ask)?));
        }
        if let Some(worker) = &doc.worker {
            doc.waiting = Some(match ask {
                Ask::Open { .. } => Asked::Open,
                Ask::Draw { page, .. } => Asked::Draw(page),
                Ask::Text { page } => Asked::Text(page),
            });
            worker.ask(ask);
        }
        None
    }

    /// The words under a slide were laid out. When they take another room than before, gives where to
    /// scroll to, so that the view stays where it is.
    pub(crate) fn slide_below(&mut self, slide: usize, height: f32) -> Option<f32> {
        let open = self.pdf_open_mut()?;
        let below = open.below.get_mut(slide)?;
        let height = f64::from(height);
        // None: the tree of a narrow pane hides it.
        if height <= 0.0 || (*below - height).abs() <= 0.5 {
            return None;
        }
        *below = height;
        let top = open.go_to_held();
        self.pdf_next();
        Some(top)
    }

    /// Nothing is marked on the pages any more.
    pub(crate) fn pdf_unmark(&mut self) {
        if let Some(open) = self.pdf_open_mut() {
            open.marked = None;
        }
    }

    /// The view was laid out or scrolled, by what `source` says: `top` is how far.
    pub(crate) fn pdf_viewed(
        &mut self,
        width: f32,
        height: f32,
        top: f32,
        source: ScrollSource,
    ) -> Option<f32> {
        // Hidden by the tree of a narrow pane, it stays where it is.
        if width <= 0.0 {
            return None;
        }
        let open = self.pdf_open_mut()?;
        if open.kind.is_office() {
            open.view = (width, height);
            let mut go = None;
            open.seen = top;
            let is_ours = std::mem::take(&mut open.is_sent);
            // A screen reader's scroll is told as one of the app.
            let is_by_hand = match source {
                ScrollSource::None => false,
                ScrollSource::Programmatic => !is_ours,
                _ => true,
            };
            if is_by_hand {
                open.hold(top);
            } else {
                go = Some(open.go_to_held()).filter(|to| (to - top).abs() > 0.5);
            }
            open.forget();
            self.pdf_next();
            return go;
        }
        let first = open.view.0 <= 0.0;
        let resized = !first && (open.view.0 - width).abs() > 0.5;
        let before = open.width().1;
        open.view = (width, height);
        let mut go = None;
        if first && open.top > 0.0 && (top - open.top).abs() > 0.5 {
            // Where it was left.
            go = Some(open.top);
        } else if resized && open.zoom.is_none() {
            let after = open.width().1;
            let kept = pdf::resized_scroll_top(&open.ratios, f64::from(top), before, after);
            #[expect(clippy::cast_possible_truncation, reason = "a place in a view")]
            let kept = kept as f32;
            open.top = kept;
            go = Some(kept);
        } else {
            open.top = top;
        }
        open.forget();
        self.pdf_next();
        go
    }

    /// One step larger or smaller, or None to fill the width. Gives the place to scroll to.
    pub(crate) fn pdf_zoom(&mut self, larger: Option<bool>) -> Option<f32> {
        let open = self.pdf_open_mut()?;
        let (scale, before) = open.width();
        open.zoom = larger.map(|larger| pdf::step_zoom(scale, larger));
        let after = open.width().1;
        #[expect(clippy::cast_possible_truncation, reason = "a place in a view")]
        let top = if open.kind.is_office() {
            open.go_to_held()
        } else {
            pdf::resized_scroll_top(&open.ratios, f64::from(open.top), before, after) as f32
        };
        open.top = top;
        open.forget();
        self.pdf_next();
        Some(top)
    }

    /// The place to scroll to for the page to be at the top.
    pub(crate) fn pdf_go(&mut self, page: usize) -> Option<f32> {
        let open = self.pdf_open_mut()?;
        let page = page.min(open.sizes.len().saturating_sub(1));
        #[expect(clippy::cast_possible_truncation, reason = "a place in a view")]
        let top = if open.kind.is_office() {
            open.held = Held {
                slide: page,
                is_chosen: true,
                ..Held::default()
            };
            open.go_to_held()
        } else {
            pdf::page_scroll_top(&open.offsets(), page) as f32
        };
        open.top = top;
        open.forget();
        self.pdf_next();
        Some(top)
    }

    pub fn open_pdf_find(&mut self) -> bool {
        let Some(open) = self.pdf_open_mut() else {
            return false;
        };
        if open.find.is_none() {
            open.find = Some(Find {
                input: TextEdit::new(""),
                query: String::new(),
                due: None,
                pages: Vec::new(),
                hits: HashMap::new(),
                scanned: 0,
                current: 0,
                jump: false,
            });
        }
        true
    }

    /// True when there was a search to close.
    pub fn close_pdf_find(&mut self) -> bool {
        self.pdf_open_mut()
            .is_some_and(|open| open.find.take().is_some())
    }

    /// The field of the search changed: it is searched for once the typing rests, and when this
    /// gives a time, then.
    pub(crate) fn pdf_find_changed(&mut self, now: Millis) -> Option<Millis> {
        let find = self.pdf_open_mut()?.find.as_mut()?;
        if find.input.text.trim().is_empty() {
            self.pdf_search();
            return None;
        }
        find.due = (find.input.text != find.query).then(|| now + PAUSE);
        find.due
    }

    /// Searches for what is in the field, from the first page.
    pub(crate) fn pdf_search(&mut self) {
        let Some(find) = self.pdf_open_mut().and_then(|open| open.find.as_mut()) else {
            return;
        };
        find.due = None;
        if find.input.text == find.query {
            return;
        }
        find.query = find.input.text.clone();
        find.pages.clear();
        find.hits.clear();
        find.scanned = 0;
        find.current = 0;
        find.jump = false;
        self.pdf_next();
    }

    /// Searches when the typing has rested long enough. True when it did, and when to look again.
    pub(crate) fn pdf_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let due = self
            .pdf_open_mut()
            .and_then(|open| open.find.as_ref())
            .and_then(|find| find.due);
        match due {
            Some(due) if due <= now => {
                self.pdf_search();
                (true, None)
            }
            due => (false, due),
        }
    }

    /// The place to scroll to when a search has just found its first page.
    pub(crate) fn pdf_jump(&mut self) -> Option<f32> {
        let find = self.pdf_open_mut()?.find.as_mut()?;
        if !std::mem::take(&mut find.jump) {
            return None;
        }
        find.current = 0;
        let page = *find.pages.first()?;
        self.pdf_go(page)
    }

    /// Goes to the next page that holds the words, or the one before.
    pub(crate) fn pdf_step(&mut self, back: bool) -> Option<f32> {
        let open = self.pdf_open_mut()?;
        let find = open.find.as_mut()?;
        let count = find.pages.len();
        if count == 0 {
            return None;
        }
        find.current = (find.current + if back { count - 1 } else { 1 }) % count;
        let page = find.pages[find.current];
        self.pdf_go(page)
    }

    /// A drag over a page begins (`new`) or goes on, at a point given in points of the page.
    pub(crate) fn pdf_mark(&mut self, page: usize, x: f32, y: f32, new: bool) {
        let Some(open) = self.pdf_open_mut() else {
            return;
        };
        let Some(spot) = open.spot(page, x, y) else {
            return;
        };
        match &mut open.marked {
            Some((_, to)) if !new => *to = spot,
            _ => open.marked = Some((spot, spot)),
        }
    }

    /// Tries the password that is typed.
    pub(crate) fn pdf_unlock(&mut self) {
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let (Status::Locked { input, sent, .. }, Some(worker)) = (&mut doc.status, &doc.worker)
        else {
            return;
        };
        if input.text.is_empty() || *sent {
            return;
        }
        *sent = true;
        doc.password = input.text.clone();
        worker.ask(Ask::Open {
            password: input.text.clone(),
            bytes: Arc::default(),
        });
        doc.waiting = Some(Asked::Open);
    }

    /// A scene has no server and no worker: the document is read here.
    pub(crate) fn keep_pdf_of(&mut self, path: &str, bytes: Vec<u8>) {
        use crate::pdf::worker;
        let Some(cwd) = self.thread_row().map(|row| row.cwd.clone()) else {
            return;
        };
        self.pdf.number += 1;
        let number = self.pdf.number;
        self.doc = Some(Doc::new((cwd, path.to_owned()), Kind::Pdf, number));
        let pdf = match worker::open(Arc::new(bytes), "") {
            Ok(pdf) => pdf,
            Err(said) => {
                self.pdf_said(number, said);
                return;
            }
        };
        let pages = pdf.pages();
        let sizes: Vec<(f32, f32)> = (pages.iter())
            .map(hayro::hayro_syntax::page::Page::render_dimensions)
            .collect();
        let total = sizes.len();
        self.pdf_said(number, Said::Pages { sizes, total });
        let cache = hayro::RenderCache::new();
        let read = hayro::hayro_interpret::InterpreterCache::new();
        for (page, shown) in pages.iter().enumerate().take(3) {
            let runs = worker::text(shown, &read);
            self.pdf_said(number, Said::Text { page, runs });
        }
        // The view's size is not known yet: enough for a panel of the usual width.
        for (page, shown) in pages.iter().enumerate().take(3) {
            let drawn = worker::draw(shown, &cache, page, 1.6);
            self.pdf_said(number, drawn);
        }
    }
}
