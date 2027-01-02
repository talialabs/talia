//! What can be done with an open file: editing, rendered forms, finding, comments, downloading: the state, and what changes it.

pub(crate) mod archive;
pub(crate) mod book;
pub(crate) mod bytes;
mod edit;
pub(crate) mod font;
pub(crate) mod notebook;
mod page;
mod quit;
pub(crate) mod sheets;
pub(crate) mod sqlite;
pub(super) mod table;
pub(crate) mod whole;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use rune::{Image, ImageCache, Pixels, Waker};
use talia_native_client::attached::{self, Decoded, File, Source};
use talia_native_client::file_tools::diff::Difference;
use talia_native_client::file_tools::{self, Form, Viewer, Views, markdown};
use talia_native_client::time::Millis;
use talia_native_client::unloaded::Unloaded;
use talia_native_client::{NOT_REACHED, Refusal, Store};

use super::Main;
use super::conversation::{Opened, decode};
use super::moving;
use super::notices::Notice;
use super::pdf::Kind;
use super::right::Surface;
use super::viewer::UNREADABLE;
use crate::late::Lost;

pub use edit::{Disk, Editing, Room};
pub use page::{At, Preview};
pub use quit::{Quitting, Unsaved};

/// The longest side a picture's pixels are kept at.
const LARGEST: u32 = 4096;
/// `MIN_ZOOM` and the largest of `PreviewImageContent.tsx`.
pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 8.0;
/// Around a picture that is fitted, both sides together.
const MARGIN: f32 = 32.0;
/// Lines of both texts around each change, and the most rows of a difference.
const AROUND: usize = 2;
const ROWS: usize = 200;
/// Pictures kept besides the one that is shown.
const KEPT: usize = 8;

/// A file, by the thread's folder and its path.
pub(crate) type Key = (String, String);

#[derive(Default)]
pub struct State {
    /// Counts the pages that were read.
    page_number: u64,
    /// The person wants to read why the app draws a page itself.
    tells_page: bool,
    /// Runs an HTML file as a web page. Without it the app draws the file itself.
    engine: Option<Rc<dyn crate::web_engine::Engine>>,
    /// Tells the window that a page asks for something.
    waker: Option<Waker>,
    views: Views,
    notebooks: notebook::State,
    fonts: font::State,
    whole: whole::State,
    archives: archive::State,
    books: book::State,
    databases: sqlite::State,
    sheets: sheets::State,
    /// Where they are kept; a scene has no place.
    store: Option<Store>,
    /// What was read of each file. It is of the file and not of a tab: two panes may show one.
    pub(super) files: HashMap<Key, Opened>,
    /// The line each was last opened at.
    pub(super) lines: HashMap<Key, u32>,
    /// The line to scroll to in it, once it is there.
    pub(super) jumps: HashMap<Key, u32>,
    /// How many times each file was written to, counted at the send and at the answer.
    written: HashMap<Key, u64>,
    pictures: HashMap<Key, Picture>,
    /// The line a file was opened at when its rendered form was asked for all the same.
    handled: HashMap<Key, u32>,
    /// Pictures of the Markdown files that are shown, by their path.
    embedded: HashMap<String, Embedded>,
    /// Those that are not decoded yet.
    decoding: HashSet<String>,
    /// Decodes them, and wakes the window when one is ready.
    cache: Option<ImageCache>,
    /// Files of messages that have a tab, by attachment.
    pub(super) attachments: HashMap<String, super::attached_file::Opened>,
    /// Files in the editor.
    pub(super) editing: HashMap<Key, Editing>,
    /// When the window last looked at them.
    now: Millis,
    /// The last two texts that were compared, and what tells them apart.
    compared: RefCell<Option<(String, String, Rc<Difference>)>>,
    /// The byte of an editor's text to scroll to, once.
    reveal: HashMap<Key, usize>,
    /// The line of an editor the pointer is over, counted from zero, and its pane.
    over: Option<(String, Key, usize)>,
    /// How wide the editor of each pane is, and how high each comment in it is.
    measured: HashMap<String, f32>,
    /// Whether there was a connection when the window last looked.
    online: bool,
}

/// A picture that a Markdown file shows.
enum Embedded {
    Loading,
    Read(Image),
    Failed,
}

/// A picture file in the panel.
pub enum Picture {
    Loading,
    Ready(Shown),
    Failed(Lost),
}

pub struct Shown {
    pub pixels: Pixels,
    /// Its frames, when it moves.
    pub(super) moving: Option<Image>,
    /// Its own width and height.
    pub natural: (f32, f32),
    /// None fits it to the room there is.
    pub zoom: Option<f32>,
    /// The room there is, once it was laid out.
    area: (f32, f32),
}

impl Shown {
    /// Fitted, and not laid out yet.
    pub(super) fn of(decoded: Decoded) -> Self {
        let (width, height) = decoded.natural;
        #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
        let natural = (width.max(1) as f32, height.max(1) as f32);
        let (width, height) = decoded.size;
        Self {
            pixels: Pixels::from_rgba(width, height, decoded.rgba),
            moving: None,
            natural,
            zoom: None,
            area: (0.0, 0.0),
        }
    }

    #[must_use]
    pub fn moving_or_still(&self) -> &Pixels {
        moving::shown(self.moving.as_ref(), &self.pixels)
    }

    fn fit(&self) -> f32 {
        let (width, height) = self.area;
        if width <= 0.0 || height <= 0.0 {
            return 1.0;
        }
        let (natural_width, natural_height) = self.natural;
        let across = (width - MARGIN).max(1.0) / natural_width;
        let down = (height - MARGIN).max(1.0) / natural_height;
        across.min(down).min(1.0)
    }

    #[must_use]
    pub fn scale(&self) -> f32 {
        self.zoom.unwrap_or_else(|| self.fit())
    }

    /// `changeZoom`: fit can be below the smallest that is chosen by hand, and zooming out then
    /// neither enlarges the picture nor leaves fit.
    fn change(&mut self, factor: f32) {
        let from = self.scale();
        if (factor - 1.0).abs() < f32::EPSILON || (factor < 1.0 && from <= MIN_ZOOM) {
            return;
        }
        self.zoom = Some((from * factor).clamp(MIN_ZOOM, MAX_ZOOM));
    }
}

/// The pixels of a picture, and of a drawing that says what to draw rather than which pixels.
pub(super) fn whole(file: &[u8]) -> Option<Decoded> {
    decode(file, LARGEST, LARGEST).or_else(|| drawing(file))
}

fn pictures(waker: Waker) -> ImageCache {
    ImageCache::new(waker)
}

fn drawing(file: &[u8]) -> Option<Decoded> {
    // Drawn at twice its size, so that it stays sharp when it is enlarged.
    let (width, height, rgba) = super::project_setup::svg(file, 0)?;
    Some(Decoded {
        natural: (width.div_ceil(2), height.div_ceil(2)),
        size: (width, height),
        rgba,
    })
}

/// What the view with pages takes a file for, if it shows it; a PDF is told apart before.
fn pages_of(name: &str) -> Option<Kind> {
    match file_tools::viewer(name)? {
        Viewer::Slides => Some(Kind::Slides),
        Viewer::Document => Some(Kind::Document),
        _ => None,
    }
}

impl Main {
    /// Some pane shows this file.
    pub(super) fn is_file_shown(&self, key: &Key) -> bool {
        let shows = |main: &Self| main.file.as_ref() == Some(key);
        self.of_all_panes(shows).contains(&true)
    }

    pub(super) fn writes_of(&self, key: &Key) -> u64 {
        self.file_tools.written.get(key).copied().unwrap_or(0)
    }

    fn count_write(&mut self, key: &Key) {
        *self.file_tools.written.entry(key.clone()).or_insert(0) += 1;
    }

    /// Keeps up with the file the pane shows. True when that is not read as text.
    pub(super) fn follow_file_tools(&mut self) -> bool {
        let cwd = self.thread_row().map(|row| row.cwd.clone());
        let key = match (self.surface(), cwd.filter(|cwd| !cwd.is_empty())) {
            (Some(Surface::File(path)), Some(cwd)) => Some((cwd, path.clone())),
            _ => None,
        };
        let changed = key != self.file;
        let before = std::mem::replace(&mut self.file, key.clone());
        if changed {
            self.table.left();
            let any = self.of_all_panes(|main| main.file.is_some() && main.file != key);
            if !any.contains(&true) {
                self.file_tools.embedded.clear();
                self.file_tools.decoding.clear();
            }
            // Its writes go on as long as another pane shows it.
            if let Some(before) = before.as_ref().filter(|one| !self.is_file_shown(one)) {
                self.leave_file(before);
            }
            (self.file_tools.notebooks).keep_read(|key| self.is_file_shown(key));
            // A file of a message stays as long as its tab does.
            let fonts: HashSet<Key> = (self.file_tools.fonts.keys())
                .filter(|key| key.0.is_empty() || self.is_file_shown(key))
                .cloned()
                .collect();
            self.file_tools.fonts.keep(|key| fonts.contains(key));
            let mut whole = std::mem::take(&mut self.file_tools.whole);
            whole.leave(|key| self.is_file_shown(key));
            self.file_tools.whole = whole;
            crate::browse_view::forget_painted();
            let shown: HashSet<Key> = (self.file_tools.archives.keys())
                .filter(|key| key.0.is_empty() || self.is_file_shown(key))
                .cloned()
                .collect();
            self.file_tools.archives.keep(|key| shown.contains(key));
            let shown: HashSet<Key> = (self.file_tools.databases.keys())
                .filter(|key| key.0.is_empty() || self.is_file_shown(key))
                .cloned()
                .collect();
            self.file_tools.databases.keep(|key| shown.contains(key));
            self.keep_shown_books();
            let shown: HashSet<Key> = (self.file_tools.sheets.keys())
                .filter(|key| key.0.is_empty() || self.is_file_shown(key))
                .cloned()
                .collect();
            self.file_tools.sheets.keep(|key| shown.contains(key));
            if let Some(key) = &key {
                self.hold_file(key);
                self.refresh_file(key);
            }
        }
        let Some(key) = key else {
            // The slides or pages of a file of a message.
            let shown = match self.surface() {
                Some(Surface::Attachment { id, name }) => {
                    pages_of(name).map(|kind| (bytes::attachment_key(id), kind))
                }
                _ => None,
            };
            self.follow_pdf(shown.as_ref().map(|(key, kind)| (key, *kind)));
            return false;
        };
        // A PDF is not read as text either: a process of its own gets its bytes.
        if talia_native_client::pdf::is_pdf(&key.1) {
            self.follow_pdf(Some((&key, Kind::Pdf)));
            return true;
        }
        // Nor is a presentation or a document, whose slides or pages are shown. It is read again each time it is
        // shown, and on Refresh: it may have changed since.
        if let Some(kind) = pages_of(&key.1) {
            if changed {
                self.follow_pdf(None);
            }
            self.follow_pdf(Some((&key, kind)));
            return true;
        }
        self.follow_pdf(None);
        // Nor is an archive, a book, a database, a font or a workbook, which has a viewer of its own.
        if self.follow_viewer(&key, &key.1, changed) {
            return true;
        }
        // Nor is what a player plays, which gets it in parts.
        if self.follow_file_player(&key, changed) {
            return true;
        }
        if file_tools::form(&key.1) != Form::Picture {
            self.load_markdown_pictures();
            return false;
        }
        // Read again each time it is shown: it may have changed since.
        if changed || !self.file_tools.pictures.contains_key(&key) {
            self.load_file_picture(key);
        }
        true
    }

    /// The next look at the tab that is shown reads its pictures again, and draws its page anew.
    pub(super) fn read_pictures_again(&mut self) {
        self.file = None;
        self.close_file_page();
    }

    fn load_file_picture(&mut self, key: Key) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let pictures = &mut self.file_tools.pictures;
        if pictures.len() > KEPT {
            pictures.retain(|kept, _| *kept == key);
        }
        // The last picture stays on screen while the file is read again.
        pictures.entry(key.clone()).or_insert(Picture::Loading);
        let over = self.connection_number();
        let call = file_tools::picture_address(&thread, &key.0, &key.1);
        self.call(call, move |main, answer| match answer {
            Ok(value) => match attached::address(&value) {
                Some(address) => {
                    let source = Source::Path(address.to_owned());
                    main.get_file(source, whole, move |main, file| match file {
                        Ok(file) => main.keep_file_picture(key, Some(file)),
                        Err(refusal) => main.without_file_picture(&key, over, &refusal),
                    });
                }
                None => {
                    let why = Unloaded::again("The server's answer could not be read.");
                    let lost = Picture::Failed(Lost::new(why, false, over));
                    main.file_tools.pictures.insert(key, lost);
                }
            },
            Err(refusal) => main.without_file_picture(&key, over, &refusal),
        });
    }

    /// "Retry" in the place of a picture that did not come.
    pub(crate) fn file_picture_again(&mut self, path: &str) {
        let Some(key) = self.key_of(path) else {
            return;
        };
        self.file_tools.pictures.remove(&key);
        self.load_file_picture(key);
    }

    /// One that is on the screen stays there unless the server says "no".
    fn without_file_picture(&mut self, key: &Key, over: u64, refusal: &Refusal) {
        let lost = Lost::new(Unloaded::of(refusal), refusal.is_unreached(), over);
        let shown = matches!(self.file_tools.pictures.get(key), Some(Picture::Ready(_)));
        if shown && lost.why.again {
            return;
        }
        // The line broke while it was on its way, and is there again by now.
        let anew = self.asks_anew(&lost);
        let pictures = &mut self.file_tools.pictures;
        pictures.insert(key.clone(), Picture::Failed(lost));
        if anew {
            self.file_pictures_reconnected();
            self.every_pane(Self::load_shown_file);
        }
    }

    /// The server is there again: a picture that did not come is asked for when it is shown.
    pub(super) fn file_pictures_reconnected(&mut self) {
        let pictures = self.file_tools.pictures.iter();
        let again = pictures.filter(|(_, one)| match one {
            Picture::Failed(lost) => self.asks_anew(lost),
            _ => false,
        });
        let again: Vec<Key> = again.map(|(key, _)| key.clone()).collect();
        for key in again {
            self.file_tools.pictures.remove(&key);
        }
    }

    fn keep_file_picture(&mut self, key: Key, file: Option<File>) {
        let moving = { file.as_ref() }.and_then(|file| self.frames_of(&file.bytes, LARGEST));
        let decoded = file.and_then(|file| file.decoded);
        let before = match self.file_tools.pictures.get(&key) {
            Some(Picture::Ready(before)) => Some((before.zoom, before.area)),
            _ => None,
        };
        let (zoom, area) = before.unwrap_or((None, (0.0, 0.0)));
        let why = Unloaded::for_good(UNREADABLE);
        let unreadable = Lost::new(why, false, self.connection_number());
        let picture = decoded.map_or(Picture::Failed(unreadable), |decoded| {
            Picture::Ready(Shown {
                zoom,
                area,
                moving,
                ..Shown::of(decoded)
            })
        });
        self.file_tools.pictures.insert(key, picture);
    }

    /// [`Main::keep_file_picture`] for a scene, which has no server.
    pub fn keep_file_picture_of(&mut self, path: &str, bytes: &[u8]) {
        let Some(cwd) = self.thread_row().map(|row| row.cwd.clone()) else {
            return;
        };
        let decoded = whole(bytes);
        let bytes = bytes.into();
        self.keep_file_picture((cwd, path.to_owned()), Some(File { bytes, decoded }));
    }

    #[must_use]
    pub fn file_picture(&self, path: &str) -> Option<&Picture> {
        let cwd = self.thread_row()?.cwd.clone();
        self.file_tools.pictures.get(&(cwd, path.to_owned()))
    }

    fn shown_picture(&mut self, path: &str) -> Option<&mut Shown> {
        let cwd = self.thread_row()?.cwd.clone();
        match self.file_tools.pictures.get_mut(&(cwd, path.to_owned()))? {
            Picture::Ready(shown) => Some(shown),
            _ => None,
        }
    }

    pub fn zoom_picture(&mut self, path: &str, factor: f32) {
        if let Some(shown) = self.shown_picture(path) {
            shown.change(factor);
        }
    }

    /// None fits it, 1 is its own size.
    pub fn set_picture_zoom(&mut self, path: &str, zoom: Option<f32>) {
        if let Some(shown) = self.shown_picture(path) {
            shown.zoom = zoom;
        }
    }

    pub(crate) fn picture_area(&mut self, path: &str, width: f32, height: f32) {
        // Hidden by the tree of a narrow pane it has no room, and keeps its size.
        if width > 0.0
            && let Some(shown) = self.shown_picture(path)
        {
            shown.area = (width, height);
        }
    }

    /// Reads the pictures of the Markdown file that is shown rendered, as far as they are not
    /// here.
    pub(super) fn load_markdown_pictures(&mut self) {
        // What decodes the pictures of a shown notebook.
        if (self.file.as_ref()).is_some_and(|key| self.renders_notebook(&key.1)) {
            self.picture_cache();
        }
        self.follow_whole();
        let Some((cwd, path)) = self.file.clone() else {
            return;
        };
        if !self.renders_markdown(&path) {
            return;
        }
        let Some(Opened::Ready { text, .. }) = self.opened_file(&path) else {
            return;
        };
        let wanted: Vec<String> = markdown::picture_sources(&markdown::masked(text))
            .iter()
            .filter_map(|src| markdown::picture_path(src, &cwd, &path))
            .filter(|file| file_tools::form(file) == Form::Picture)
            .collect();
        for file in wanted {
            if !self.file_tools.embedded.contains_key(&file) {
                self.load_embedded(file);
            }
        }
    }

    fn load_embedded(&mut self, file: String) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let call = file_tools::picture_address(&thread, "", &file);
        self.file_tools
            .embedded
            .insert(file.clone(), Embedded::Loading);
        self.call(call, move |main, answer| match answer {
            Ok(value) => match attached::address(&value) {
                Some(address) => {
                    let source = Source::Path(address.to_owned());
                    // Only its bytes: the cache of pictures decodes them.
                    main.get_file(
                        source,
                        |_| None,
                        move |main, got| match got {
                            Ok(got) => main.keep_embedded(file, got.bytes),
                            Err(refusal) => main.without_embedded(file, &refusal),
                        },
                    );
                }
                None => {
                    main.file_tools.embedded.insert(file, Embedded::Failed);
                }
            },
            Err(refusal) => main.without_embedded(file, &refusal),
        });
    }

    fn without_embedded(&mut self, file: String, refusal: &Refusal) {
        if refusal.tag == NOT_REACHED {
            self.file_tools.embedded.remove(&file);
        } else {
            self.file_tools.embedded.insert(file, Embedded::Failed);
        }
    }

    fn keep_embedded(&mut self, file: String, bytes: Arc<[u8]>) {
        let image = self.cached_image(bytes);
        self.file_tools.decoding.insert(file.clone());
        self.file_tools.embedded.insert(file, Embedded::Read(image));
    }

    /// A picture that is decoded beside the window's thread.
    pub(super) fn cached_image(&mut self, bytes: Arc<[u8]>) -> Image {
        let limits = moving::limits(&bytes);
        self.picture_cache().load_with_limits(bytes, limits)
    }

    pub(super) fn picture_cache(&mut self) -> &ImageCache {
        self.file_tools
            .cache
            .get_or_insert_with(|| pictures(Arc::new(|| {})))
    }

    /// What wakes the window when a picture of a page is decoded.
    pub(crate) fn set_file_waker(&mut self, waker: Option<Waker>) {
        self.file_tools.cache = waker.map(pictures);
    }

    /// True when a picture of a page was decoded since this was last asked.
    pub(crate) fn file_pictures_arrived(&mut self) -> bool {
        let before = self.file_tools.decoding.len();
        let embedded = &self.file_tools.embedded;
        self.file_tools.decoding.retain(
            |file| matches!(embedded.get(file), Some(Embedded::Read(image)) if !image.is_ready()),
        );
        let notebooks = self.file_tools.notebooks.pictures_arrived();
        let archives = self.file_tools.archives.arrived();
        let fonts = self.file_tools.fonts.arrived();
        let databases = self.file_tools.databases.arrived();
        let books = self.books_arrived();
        self.file_tools.decoding.len() < before
            || notebooks
            || archives
            || fonts
            || databases
            || books
    }

    /// The pictures of the file `from` that are here, by their source as `words` writes it.
    #[must_use]
    pub fn page_pictures(&self, from: &str, words: &str) -> HashMap<String, Image> {
        let Some(cwd) = self.thread_row().map(|row| row.cwd.clone()) else {
            return HashMap::new();
        };
        markdown::picture_sources(words)
            .into_iter()
            .filter_map(|src| {
                let file = markdown::picture_path(&src, &cwd, from)?;
                match self.file_tools.embedded.get(&file)? {
                    Embedded::Read(image) => Some((src, image.clone())),
                    Embedded::Loading | Embedded::Failed => None,
                }
            })
            .collect()
    }

    /// Opens what a link of the Markdown file `from` names, in the panel. False when it names
    /// nothing.
    pub fn open_file_link(&mut self, href: &str, from: &str) -> bool {
        let Some(cwd) = self.thread_row().map(|row| row.cwd.clone()) else {
            return false;
        };
        let Some(target) = markdown::link(href, &cwd, from) else {
            return false;
        };
        self.open_file(cwd, target);
        true
    }

    /// What tells the file's text on the disk from the person's, both with the editor's line
    /// breaks.
    #[must_use]
    pub fn file_difference(&self, theirs: &str, mine: &str) -> Rc<Difference> {
        let mut compared = self.file_tools.compared.borrow_mut();
        match &*compared {
            Some((one, other, found)) if one == theirs && other == mine => Rc::clone(found),
            _ => {
                let found = Rc::new(Difference::between(theirs, mine, AROUND, ROWS));
                *compared = Some((theirs.to_owned(), mine.to_owned(), Rc::clone(&found)));
                found
            }
        }
    }

    /// How files were last shown.
    pub(crate) fn load_file_views(&mut self, store: Store) {
        self.file_tools.views = store.file_views();
        self.file_tools.store = Some(store);
    }

    pub(super) fn take_up_file_views(&mut self, store: &Store) {
        self.file_tools.views = store.file_views();
    }

    /// Whether a Markdown file is shown rendered. One opened at a line shows its source until the
    /// rendered form is asked for.
    #[must_use]
    pub fn renders_markdown(&self, path: &str) -> bool {
        file_tools::form(path) == Form::Markdown && self.renders(path)
    }

    /// Whether a CSV or TSV file is shown as a table, which holds by the same rule.
    #[must_use]
    pub fn renders_table(&self, path: &str) -> bool {
        file_tools::form(path) == Form::Table && self.renders(path)
    }

    /// Whether an HTML file is shown as the page it is, by the same rule.
    #[must_use]
    pub fn renders_page(&self, path: &str) -> bool {
        file_tools::form(path) == Form::Page && self.renders(path)
    }

    /// Whether the other form of a file that has one is chosen, and no line waits to be seen.
    fn renders(&self, path: &str) -> bool {
        let chosen = match file_tools::form(path) {
            Form::Markdown => self.file_tools.views.markdown,
            Form::Table => self.file_tools.views.table,
            Form::Page => self.file_tools.views.page,
            Form::Notebook => self.file_tools.views.notebook,
            Form::Picture | Form::Text => false,
        };
        let line = self.opened_line(path);
        let handled = { self.key_of(path) }.and_then(|key| self.file_tools.handled.get(&key));
        chosen && line.is_none_or(|line| handled == Some(&line))
    }

    /// Chooses how files of this kind are shown: rendered, or as their source.
    pub fn set_rendered(&mut self, path: &str, rendered: bool) {
        // Another running app may have chosen for the other kind.
        let store = self.file_tools.store.as_ref();
        let mut views = store.map_or(self.file_tools.views, Store::file_views);
        match file_tools::form(path) {
            Form::Markdown => views.markdown = rendered,
            Form::Table => views.table = rendered,
            Form::Page => views.page = rendered,
            Form::Notebook => views.notebook = rendered,
            Form::Picture | Form::Text => return,
        }
        let line = self.opened_line(path).filter(|_| rendered);
        if let Some(key) = self.key_of(path) {
            match line {
                Some(line) => self.file_tools.handled.insert(key, line),
                None => self.file_tools.handled.remove(&key),
            };
        }
        self.file_tools.views = views;
        self.every_pane(Self::load_markdown_pictures);
        // The page is read from the disk: what is typed goes there first.
        if self.renders_page(path) {
            self.write_file_now(path);
        }
        self.sync_browser();
        if let Some(store) = &self.file_tools.store
            && let Err(error) = store.keep_file_views(views)
        {
            self.notify(Notice::error("The choice could not be kept").text(error.to_string()));
        }
    }
}
