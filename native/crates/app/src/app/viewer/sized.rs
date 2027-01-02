//! Pictures with as many pixels as they are drawn with, from a server on another computer that can
//! make them (`crates/talia-web/src/copies.rs`); any other one sends its files as before.
//!
//! - Only what stands small in a conversation is got so: of a sent message, of an answer, and of a file
//!   that a step looked at. The viewer, "Save image", "Copy image" and "Add to chat" get the file.
//! - The server's answer to `assets.createUrl` says how large the file's picture is. So a copy is known
//!   by its size, and whatever goes by a picture's size goes by its own ([`Main::own_size`]).
//! - A server on this computer is asked for the files, and so is one over a line that answers within a few
//!   milliseconds: a file is here before a copy of it is made.
//! - A whole file that is here is unpacked with no more pixels either ([`Main::answer_image`]): a
//!   screenshot of 2,880 by 1,800 takes 28 MB as it is, and 3 as it is drawn. Rune keeps 96 MB of them
//!   for the graphics card, and one that was thrown out is empty for a moment when it comes back.

use std::sync::Arc;

use rune::image::ImageLimits;
use rune::{Image, Pixels, SurfaceFit, Tx};
use talia_native_client::Refusal;
use talia_native_client::attached;
use talia_native_client::client::Call;
use talia_native_client::time::Millis;

use super::{Answer, Copying, Origin, attached_key, kept, tool_key};
use crate::app::conversation::Loaded;
use crate::app::moving;
use crate::app::notices::Notice;
use crate::app::picture_shelf::Key;
use crate::app::{App, Main};

/// The longest side of an answer's picture in points (`media::INLINE`).
const SIDE: u32 = 480;
/// At so many pixels to a point at least: a window can go to a sharper screen.
const LEAST: u32 = 2;
/// Above that the whole file is asked for: the server makes no copy with more than 2,048 a side.
const LARGEST: u32 = 4;
/// The picture of a "Copy image" goes to the clipboard by itself when it is here so soon, in
/// milliseconds. Later the person may have copied something else, here or in another program, which
/// nobody can tell: then it is offered.
const SOON: Millis = 2000;
/// The message goes then, should the picture be forgotten with its thread.
const GIVEN_UP: Millis = 120_000;

impl Main {
    /// Whether a smaller copy is here sooner than the file: not from this computer, and not over a line
    /// that answers at once.
    fn wants_copies(&self) -> bool {
        let quick = self.view.way.as_ref().is_some_and(|way| way.quick);
        !quick && !self.is_on_this_computer()
    }

    /// How many pixels a side of an answer's picture is drawn with at most.
    fn side_drawn(&self) -> u32 {
        SIDE * self.seen.sharp.max(LEAST)
    }

    /// How many pixels a side of an answer's picture is asked for with. None for the whole file.
    pub(super) fn side_wanted(&self) -> Option<u32> {
        let side = self.side_drawn();
        (self.wants_copies() && side <= SIDE * LARGEST).then_some(side)
    }

    /// `call`, which asks where a picture is, for one of at most `room` pixels.
    pub(in crate::app) fn in_room(&self, call: Call, room: (u32, u32)) -> Call {
        if self.wants_copies() {
            attached::in_room(call, room)
        } else {
            call
        }
    }

    /// The same for a picture of an answer.
    pub(super) fn in_answer(&self, call: Call) -> Call {
        match self.side_wanted() {
            Some(side) => attached::in_room(call, (side, side)),
            None => call,
        }
    }

    /// What a file of the host is kept under, as it is shown in an answer.
    pub(super) fn answer_key(&self, thread: &str, path: &str) -> Key {
        let side = self.side_wanted().unwrap_or(0);
        Key::File(thread.to_owned(), path.to_owned(), side)
    }

    /// The window is drawn with so many pixels to a point now, the zoom counted in. The pictures of
    /// answers that are too coarse for it are got again; until then they stay.
    pub fn see_scale(&mut self, scale: f32) {
        let before = self.side_drawn();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small whole number"
        )]
        let sharp = scale.ceil().clamp(1.0, 64.0) as u32;
        self.seen.sharp = sharp;
        // Not by what is asked for: over a line that turned out to be quick that is the file, and what
        // came before is a copy.
        if self.side_drawn() <= before {
            return;
        }
        let coarse: Vec<String> = { self.seen.answers.iter() }
            .filter(|(key, one)| match one {
                Answer::Ready(image) => {
                    self.seen.whole.contains_key(*key) || self.is_copy(key, image)
                }
                Answer::Loading | Answer::Failed => false,
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in coarse {
            match self.seen.whole.get(&key).map(Arc::clone) {
                Some(file) => {
                    let image = self.answer_image(&key, file);
                    self.seen.comes(key, image);
                }
                None => self.ask_finer(key),
            }
        }
    }

    /// The picture of `file` for the place under `key` in an answer, with as many pixels as it is drawn
    /// with. One that moves is as it is: of one that is made smaller only the first frame is kept.
    pub(super) fn answer_image(&mut self, key: &str, file: Arc<[u8]>) -> Image {
        let side = self.side_drawn();
        let limits = ImageLimits::new();
        let is_larger = !moving::may_move(&file)
            && rune::image::probe_raster(&file, limits)
                .is_ok_and(|info| info.encoded_size.iter().any(|one| *one > side));
        if !is_larger {
            self.seen.whole.remove(key);
            return self.cached_image(file);
        }
        self.seen.whole.insert(key.to_owned(), Arc::clone(&file));
        #[expect(clippy::cast_precision_loss, reason = "the side of a picture")]
        let room = [side as f32; 2];
        self.picture_cache()
            .load_resized_with_limits(file, room, 1.0, SurfaceFit::Fit, limits)
    }

    fn ask_finer(&mut self, key: String) {
        if let Some(written) = self.seen.files.get_mut(&key) {
            written.revision = None;
            self.ask_written(key);
        }
    }

    /// `file` came for the picture under `key`, asked for with `side`. The window may have gone to a
    /// sharper screen meanwhile.
    pub(super) fn came_with(&mut self, key: &str, side: Option<u32>, file: &[u8]) {
        let own = self.seen.files.get(key).and_then(|written| written.own);
        let is_copy = attached::png_size(file)
            .zip(own)
            .is_some_and(|(size, own)| attached::is_copy(size, own));
        if is_copy && side.is_some_and(|side| self.side_drawn() > side) {
            self.ask_finer(key.to_owned());
        }
    }

    /// Whether pictures from here are got one after the other: the one that is looked at first.
    pub(super) fn gets_shown_first(&self) -> bool {
        !self.is_on_this_computer()
    }

    /// How large the picture under `key` is, of which `size` is here.
    pub(crate) fn own_size(&self, key: &str, size: (u32, u32)) -> (u32, u32) {
        let said = self.seen.files.get(key).and_then(|written| written.own);
        { said.or_else(|| self.shape_of(key)) }
            .filter(|own| attached::is_copy(size, *own))
            .unwrap_or(size)
    }

    fn is_copy(&self, key: &str, image: &Image) -> bool {
        let size = image.size().map(|[width, height]| (width, height));
        { size.zip(file_size(image)) }.is_some_and(|(size, file)| self.own_size(key, file) != size)
    }

    /// Whether what is here of a picture of the conversation has fewer pixels than its file.
    pub(in crate::app) fn is_small(&self, beside: Option<&str>, origin: &Origin) -> bool {
        match origin {
            Origin::Attachment(id) => {
                matches!(self.sent_pictures().get(id), Some(Loaded::Ready(one)) if one.is_copy())
            }
            _ => {
                let key = shown_key(beside, origin);
                { self.seen.picture(&key) }.is_some_and(|image| self.is_copy(&key, image))
            }
        }
    }

    /// Gets the file of a picture and takes that to the clipboard. A second one takes the place of the
    /// first, and in another thread nothing comes of it.
    pub(in crate::app) fn copy_whole(&mut self, beside: Option<&str>, origin: Origin) {
        if let Some(before) = self.seen.copying.take() {
            self.dismiss_notice(before.notice);
        }
        let loading = Notice::loading("Loading image\u{2026}").lasting(GIVEN_UP);
        let notice = self.notify(loading);
        self.seen.copying = Some(Copying {
            notice,
            since: None,
            image: None,
        });
        let here = self.seen.whole.get(&shown_key(beside, &origin));
        let here = here.map(Arc::clone);
        let then = move |main: &mut Self, file: Result<Arc<[u8]>, Refusal>| {
            if { main.seen.copying.as_ref() }.is_none_or(|one| one.notice != notice) {
                return main.dismiss_notice(notice);
            }
            match file {
                Ok(file) => {
                    let image = main.cached_image(file);
                    main.seen.decoding.push(image.clone());
                    if let Some(copying) = &mut main.seen.copying {
                        copying.image = Some(image);
                    }
                }
                Err(refusal) => {
                    main.seen.copying = None;
                    let failed = Notice::error("Could not copy image").text(refusal.text);
                    main.replace_notice(notice, failed);
                }
            }
        };
        match here {
            Some(file) => then(self, Ok(file)),
            None => self.picture_file(beside, origin, then),
        }
    }

    /// The picture that is to go to the clipboard now, once it is read. One that took longer is
    /// offered.
    pub(in crate::app) fn take_copied(&mut self, now: Millis) -> Option<Image> {
        let copying = self.seen.copying.as_mut()?;
        let since = *copying.since.get_or_insert(now);
        let image = copying.image.as_ref()?;
        if !image.is_ready() && image.error().is_none() {
            return None;
        }
        let Copying { notice, image, .. } = self.seen.copying.take()?;
        let image = image?;
        if now - since <= SOON {
            self.dismiss_notice(notice);
            return Some(image);
        }
        let here = Notice::info("The image is loaded")
            .action_tx("Copy image", move |_, tx| copy(&image, tx));
        self.replace_notice(notice, here);
        None
    }

    /// What the conversation has of the picture that the viewer is getting, and its own size.
    pub(crate) fn viewed_meanwhile(&self) -> Option<(&Pixels, (f32, f32))> {
        let open = self.viewer()?;
        match &open.entry().origin {
            Origin::Attachment(id) => match self.sent_pictures().get(id)? {
                Loaded::Ready(one) => Some((one.pixels(), one.natural)),
                _ => None,
            },
            origin => {
                let key = shown_key(open.of(), origin);
                let image = self.seen.picture(&key).filter(|image| image.is_ready())?;
                let (width, height) = self.own_size(&key, file_size(image)?);
                #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
                let own = (width.max(1) as f32, height.max(1) as f32);
                Some((image.pixels(), own))
            }
        }
    }
}

/// How large the picture of the file is that `image` was unpacked from, perhaps with fewer pixels.
pub(crate) fn file_size(image: &Image) -> Option<(u32, u32)> {
    let [width, height] = image.size()?;
    let [wide, high] = image.intrinsic_size()?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the sides of a picture"
    )]
    let file = (wide.round() as u32, high.round() as u32);
    // A drawing is unpacked with more.
    Some(if attached::is_copy((width, height), file) {
        file
    } else {
        (width, height)
    })
}

/// What a picture of the conversation is kept under there.
fn shown_key(beside: Option<&str>, origin: &Origin) -> String {
    match origin {
        Origin::Attachment(id) => attached_key(id),
        Origin::Named { source, .. } => kept(beside, source),
        other => kept(beside, &tool_key(other)),
    }
}

/// Takes it to the clipboard and says what came of it.
pub(in crate::app) fn copy(image: &Image, tx: &mut Tx) {
    tx.copy_image_then(image, |app: &mut App, copied, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            crate::viewer_view::tell_copied(main, copied);
        }
    });
}
