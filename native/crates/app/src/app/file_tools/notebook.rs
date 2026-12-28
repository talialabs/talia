//! A notebook of the File tab: what was read of it, and the whole file of one too large for the
//! read of a text file.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use rune::image::{Image, ImageLimits};
use talia_native_client::file_tools::notebook::{self, Output, Refused, STEP};
use talia_native_client::file_tools::{self, Form};

use super::Key;
use crate::app::Main;

/// Parsed notebooks that are kept at once, beside those a pane shows.
const KEPT: usize = 4;
/// The longer side an output's picture is decoded to, in points, and the pixels of a point.
const SIDE: f32 = 640.0;
const DENSITY: f32 = 2.0;
/// A picture with more pixels of its own is not decoded (`previewImageSize`).
const MOST_PIXELS: u64 = 16_777_216;
/// The pixels of all pictures of one notebook together, once decoded: what comes after is not.
const ALL_PIXELS: u64 = 40_000_000;

/// The picture of an output.
struct Picture {
    /// Its own width and height.
    size: (u32, u32),
    /// Decoded beside the window's thread, from when it is first drawn.
    image: OnceCell<Image>,
}

/// What is drawn for a picture.
pub(crate) enum Drawn {
    Ready(Image, (u32, u32)),
    Waiting((u32, u32)),
    Not,
}

/// A notebook as it is shown.
pub(crate) struct Read {
    pub(crate) book: Result<notebook::Notebook, Refused>,
    /// By cell and output; none for what is no picture or is not shown.
    pictures: Vec<Vec<Option<Picture>>>,
    /// Those that are being decoded.
    waiting: RefCell<Vec<Image>>,
}

/// The pixels a picture takes once it is decoded; none when it is not to be decoded.
fn cost((width, height): (u32, u32)) -> Option<u64> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MOST_PIXELS {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "sizes of pictures"
    )]
    let decoded = {
        let scale = (SIDE * DENSITY / width.max(height) as f32).min(1.0);
        (f64::from(width) * f64::from(height) * f64::from(scale * scale)) as u64
    };
    Some(decoded)
}

impl Read {
    fn of(text: &str) -> Self {
        let book = notebook::read(text);
        let mut left = ALL_PIXELS;
        let mut picture = |output: &Output| {
            let Output::Image(bytes) = output else {
                return None;
            };
            // A drawing that says what to draw is not one of these.
            let info = rune::image::probe_raster(bytes, ImageLimits::new()).ok()?;
            // A photograph that says it is turned is shown upright.
            let [width, height] = info.upright_size.unwrap_or(info.encoded_size);
            left = left.checked_sub(cost((width, height))?)?;
            Some(Picture {
                size: (width, height),
                image: OnceCell::new(),
            })
        };
        let cells = book.as_ref().map_or(&[][..], |book| &book.cells[..]);
        let pictures = cells
            .iter()
            .map(|cell| cell.outputs.iter().map(&mut picture).collect())
            .collect();
        Self {
            book,
            pictures,
            waiting: RefCell::default(),
        }
    }

    /// Takes the decoded pictures of `before` that are still in the notebook, so that a save
    /// does not blank them.
    fn carry(&self, before: &Self) {
        let held: Vec<(&[u8], &Image)> = (before.shown())
            .filter_map(|(bytes, picture)| Some((bytes, picture.image.get()?)))
            .collect();
        for (bytes, picture) in self.shown() {
            if let Some((_, image)) = held.iter().find(|(held, _)| *held == bytes)
                && picture.image.set((*image).clone()).is_ok()
                && !image.is_ready()
            {
                self.waiting.borrow_mut().push((*image).clone());
            }
        }
    }

    /// Each picture with the bytes it is made of.
    fn shown(&self) -> impl Iterator<Item = (&[u8], &Picture)> {
        let cells = self.book.as_ref().map_or(&[][..], |book| &book.cells[..]);
        (cells.iter().zip(&self.pictures)).flat_map(|(cell, pictures)| {
            (cell.outputs.iter().zip(pictures)).filter_map(|(output, picture)| match output {
                Output::Image(bytes) => Some((&bytes[..], picture.as_ref()?)),
                _ => None,
            })
        })
    }

    /// True when a picture was decoded since this was last asked.
    fn arrived(&self) -> bool {
        let mut waiting = self.waiting.borrow_mut();
        let before = waiting.len();
        waiting.retain(|image| !image.is_ready());
        waiting.len() < before
    }
}

/// A file's text, and what was found in it.
type Parsed = (Box<str>, Rc<Read>);

#[derive(Default)]
pub(super) struct State {
    /// The text last read of each file, and what was found in it.
    read: RefCell<HashMap<Key, Parsed>>,
    /// The cells shown of each, past the first.
    more: HashMap<Key, usize>,
}

impl State {
    /// Lets go of what was parsed and decoded of files that `shown` does not name.
    pub(super) fn keep_read(&self, shown: impl Fn(&Key) -> bool) {
        self.read.borrow_mut().retain(|key, _| shown(key));
    }

    /// True when a picture of a notebook was decoded since this was last asked.
    pub(super) fn pictures_arrived(&self) -> bool {
        let read = self.read.borrow();
        read.values()
            .fold(false, |any, (_, read)| read.arrived() || any)
    }
}

impl Main {
    /// Whether a notebook is shown as its cells rather than as its source.
    #[must_use]
    pub fn renders_notebook(&self, path: &str) -> bool {
        file_tools::form(path) == Form::Notebook && self.renders(path)
    }

    /// What `text`, the text of the file `path`, holds: read once.
    pub(crate) fn notebook_of(&self, path: &str, text: &str) -> Rc<Read> {
        let Some(key) = self.key_of(path) else {
            return Rc::new(Read::of(text));
        };
        let mut held = self.file_tools.notebooks.read.borrow_mut();
        if let Some((of, read)) = held.get(&key)
            && &**of == text
        {
            return Rc::clone(read);
        }
        if held.len() >= KEPT {
            held.retain(|key, _| self.is_file_shown(key));
        }
        let read = Rc::new(Read::of(text));
        if let Some((_, before)) = held.get(&key) {
            read.carry(before);
        }
        held.insert(key, (text.into(), Rc::clone(&read)));
        read
    }

    /// The picture of an output, decoded beside the window's thread.
    pub(crate) fn notebook_picture(&self, read: &Read, cell: usize, output: usize) -> Drawn {
        let held = read.pictures.get(cell).and_then(|cell| cell.get(output));
        let Some(Some(picture)) = held else {
            return Drawn::Not;
        };
        let found = read.book.as_ref().ok().and_then(|book| {
            match book.cells.get(cell)?.outputs.get(output)? {
                Output::Image(bytes) => Some(bytes),
                _ => None,
            }
        });
        let (Some(bytes), Some(cache)) = (found, self.file_tools.cache.as_ref()) else {
            return Drawn::Waiting(picture.size);
        };
        let image = picture.image.get_or_init(|| {
            let limits = ImageLimits::new().with_first_frame_only(true);
            let image =
                cache.load_scaled_with_limits(Arc::<[u8]>::from(&bytes[..]), SIDE, DENSITY, limits);
            read.waiting.borrow_mut().push(image.clone());
            image
        });
        match (image.is_ready(), image.size()) {
            (false, _) => Drawn::Waiting(picture.size),
            (true, Some(_)) => Drawn::Ready(image.clone(), picture.size),
            (true, None) => Drawn::Not,
        }
    }

    #[must_use]
    pub(crate) fn notebook_cells(&self, path: &str) -> usize {
        let more = { self.key_of(path) }.and_then(|key| self.file_tools.notebooks.more.get(&key));
        STEP + more.copied().unwrap_or(0)
    }

    pub(crate) fn show_more_cells(&mut self, path: &str) {
        if let Some(key) = self.key_of(path) {
            *self.file_tools.notebooks.more.entry(key).or_insert(0) += STEP;
        }
    }
}
