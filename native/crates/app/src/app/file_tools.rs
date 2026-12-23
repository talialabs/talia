//! What can be done with an open file: editing, rendered forms, finding, comments, downloading: the state, and what changes it.

use std::collections::HashMap;

use rune::Pixels;
use talia_native_client::attached::{self, Decoded, Source};
use talia_native_client::file_tools::{self, Form, Views};
use talia_native_client::{NOT_REACHED, Refusal, Store};

use super::Main;
use super::conversation::decode;
use super::right::Surface;

/// The longest side a picture's pixels are kept at.
const LARGEST: u32 = 4096;
/// `MIN_ZOOM` and the largest of `PreviewImageContent.tsx`.
pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 8.0;
/// Around a picture that is fitted, both sides together.
const MARGIN: f32 = 32.0;
/// Pictures kept besides the one that is shown.
const KEPT: usize = 8;

/// A file, by the thread's folder and its path.
type Key = (String, String);

#[derive(Default)]
pub struct State {
    views: Views,
    /// Where they are kept; a scene has no place.
    store: Option<Store>,
    /// The file of the tab that is shown.
    shown: Option<Key>,
    pictures: HashMap<Key, Picture>,
    /// The line a file was opened at when its rendered form was asked for all the same.
    handled: Option<(String, u32)>,
}

/// A picture file in the panel.
pub enum Picture {
    Loading,
    Ready(Shown),
    Failed,
}

pub struct Shown {
    pub pixels: Pixels,
    /// Its own width and height.
    pub natural: (f32, f32),
    /// None fits it to the room there is.
    pub zoom: Option<f32>,
    /// The room there is, once it was laid out.
    area: (f32, f32),
}

impl Shown {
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
fn whole(file: &[u8]) -> Option<Decoded> {
    decode(file, LARGEST, LARGEST).or_else(|| drawing(file))
}

fn drawing(file: &[u8]) -> Option<Decoded> {
    // Drawn at twice its size, so that it stays sharp when it is enlarged.
    let options = rune::SvgRasterOptions::new(0);
    let (width, height, rgba) = rune::svg_rgba_with_options(file, &options).ok()?;
    Some(Decoded {
        natural: (width.div_ceil(2), height.div_ceil(2)),
        size: (width, height),
        rgba,
    })
}

impl Main {
    /// Keeps up with the tab that is shown. True when its file is not read as text.
    pub(super) fn follow_file_tools(&mut self) -> bool {
        let cwd = self.thread_row().map(|row| row.cwd.clone());
        let key = match (self.surface(), cwd.filter(|cwd| !cwd.is_empty())) {
            (Some(Surface::File(path)), Some(cwd)) => Some((cwd, path.clone())),
            _ => None,
        };
        let changed = key != self.file_tools.shown;
        self.file_tools.shown.clone_from(&key);
        let Some(key) = key else {
            return false;
        };
        if file_tools::form(&key.1) != Form::Picture {
            return false;
        }
        // Read again each time it is shown: it may have changed since.
        if changed || !self.file_tools.pictures.contains_key(&key) {
            self.load_file_picture(key);
        }
        true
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
        let call = file_tools::picture_address(&thread, &key.0, &key.1);
        self.call(call, move |main, answer| match answer {
            Ok(value) => match attached::address(&value) {
                Some(address) => {
                    let source = Source::Path(address.to_owned());
                    main.get_file(source, whole, move |main, file| match file {
                        Ok(file) => main.keep_file_picture(key, file.decoded),
                        Err(refusal) => main.without_file_picture(&key, &refusal),
                    });
                }
                None => main.keep_file_picture(key, None),
            },
            Err(refusal) => main.without_file_picture(&key, &refusal),
        });
    }

    /// Only the server's "no" is for good; after anything else it is asked again.
    fn without_file_picture(&mut self, key: &Key, refusal: &Refusal) {
        let pictures = &mut self.file_tools.pictures;
        if refusal.tag != NOT_REACHED {
            pictures.insert(key.clone(), Picture::Failed);
        } else if matches!(pictures.get(key), Some(Picture::Loading)) {
            pictures.remove(key);
        }
    }

    fn keep_file_picture(&mut self, key: Key, decoded: Option<Decoded>) {
        let before = match self.file_tools.pictures.get(&key) {
            Some(Picture::Ready(before)) => Some((before.zoom, before.area)),
            _ => None,
        };
        let (zoom, area) = before.unwrap_or((None, (0.0, 0.0)));
        let picture = decoded.map_or(Picture::Failed, |decoded| {
            let (width, height) = decoded.natural;
            #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
            let natural = (width.max(1) as f32, height.max(1) as f32);
            let (width, height) = decoded.size;
            Picture::Ready(Shown {
                pixels: Pixels::from_rgba(width, height, decoded.rgba),
                natural,
                zoom,
                area,
            })
        });
        self.file_tools.pictures.insert(key, picture);
    }

    /// [`Main::keep_file_picture`] for a scene, which has no server.
    pub fn keep_file_picture_of(&mut self, path: &str, bytes: &[u8]) {
        let Some(cwd) = self.thread_row().map(|row| row.cwd.clone()) else {
            return;
        };
        self.keep_file_picture((cwd, path.to_owned()), whole(bytes));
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
        if let Some(shown) = self.shown_picture(path) {
            shown.area = (width, height);
        }
    }

    /// How files were last shown.
    pub(crate) fn load_file_views(&mut self, store: Store) {
        self.file_tools.views = store.file_views();
        self.file_tools.store = Some(store);
    }

    /// Whether a Markdown file is shown rendered. One opened at a line shows its source until the
    /// rendered form is asked for.
    #[must_use]
    pub fn renders_markdown(&self, path: &str) -> bool {
        let line = self.opened_line(path);
        let handled = self.file_tools.handled.as_ref();
        file_tools::form(path) == Form::Markdown
            && self.file_tools.views.markdown
            && line.is_none_or(|line| handled.is_some_and(|(of, at)| of == path && *at == line))
    }

    pub fn set_markdown_rendered(&mut self, path: &str, rendered: bool) {
        let views = Views { markdown: rendered };
        let line = self.opened_line(path).filter(|_| rendered);
        self.file_tools.handled = line.map(|line| (path.to_owned(), line));
        self.file_tools.views = views;
        if let Some(store) = &self.file_tools.store
            && let Err(error) = store.keep_file_views(views)
        {
            self.notice = Some(format!("The choice could not be kept: {error}"));
        }
    }
}
