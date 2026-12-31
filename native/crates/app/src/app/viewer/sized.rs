//! Pictures with as many pixels as they are drawn with, from a server on another computer that can
//! make them (`crates/talia-web/src/copies.rs`); any other one sends its files as before.
//!
//! - Only what stands small in a conversation is got so: of a sent message, of an answer, and of a file
//!   that a step looked at. The viewer, "Save image", "Copy image" and "Add to chat" get the file.
//! - The server's answer to `assets.createUrl` says how large the file's picture is. So a copy is known
//!   by its size, and whatever goes by a picture's size goes by its own ([`Main::own_size`]).
//! - A server on this computer is asked for the files: they take nobody's line.

use rune::{Image, Pixels};
use talia_native_client::attached;
use talia_native_client::client::Call;

use super::{Answer, Origin, attached_key, kept, tool_key};
use crate::app::Main;
use crate::app::conversation::Loaded;
use crate::app::notices::Notice;
use crate::app::picture_shelf::Key;

/// The longest side of an answer's picture in points (`media::INLINE`).
const SIDE: u32 = 480;
/// At so many pixels to a point at least: a window can go to a sharper screen.
const LEAST: u32 = 2;
/// The server makes none larger than 4,096.
const LARGEST: u32 = 8;

impl Main {
    /// How many pixels a side of an answer's picture is asked for with. None for the whole file.
    fn side_wanted(&self) -> Option<u32> {
        let sharp = self.seen.sharp.clamp(LEAST, LARGEST);
        (!self.is_on_this_computer()).then_some(SIDE * sharp)
    }

    /// `call`, which asks where a picture is, for one of at most `room` pixels.
    pub(in crate::app) fn in_room(&self, call: Call, room: (u32, u32)) -> Call {
        if self.is_on_this_computer() {
            call
        } else {
            attached::in_room(call, room)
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
        let before = self.side_wanted();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small whole number"
        )]
        let sharp = scale.ceil().clamp(1.0, 64.0) as u32;
        self.seen.sharp = sharp;
        let after = self.side_wanted();
        if before.is_none() || after <= before {
            return;
        }
        let coarse: Vec<String> = { self.seen.answers.iter() }
            .filter(|(key, one)| matches!(one, Answer::Ready(image) if self.is_copy(key, image)))
            .map(|(key, _)| key.clone())
            .collect();
        for key in coarse {
            if let Some(written) = self.seen.files.get_mut(&key) {
                written.revision = None;
                self.ask_written(key);
            }
        }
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
        size.is_some_and(|size| self.own_size(key, size) != size)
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

    /// Gets the file of a picture and takes that to the clipboard.
    pub(in crate::app) fn copy_whole(&mut self, beside: Option<&str>, origin: Origin) {
        self.picture_file(beside, origin, |main, file| match file {
            Ok(file) => {
                let image = main.cached_image(file);
                main.seen.decoding.push(image.clone());
                main.seen.copying = Some(image);
            }
            Err(refusal) => {
                main.notify(Notice::error("Could not copy image").text(refusal.text));
            }
        });
    }

    /// The picture that is to go to the clipboard, once it is read.
    pub(in crate::app) fn take_copied(&mut self) -> Option<Image> {
        let image = self.seen.copying.as_ref()?;
        let read = image.is_ready() || image.error().is_some();
        read.then(|| self.seen.copying.take()).flatten()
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
                let [width, height] = image.size()?;
                let (width, height) = self.own_size(&key, (width, height));
                #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
                let own = (width.max(1) as f32, height.max(1) as f32);
                Some((image.pixels(), own))
            }
        }
    }
}

/// What a picture of the conversation is kept under there.
fn shown_key(beside: Option<&str>, origin: &Origin) -> String {
    match origin {
        Origin::Attachment(id) => attached_key(id),
        Origin::Named { source, .. } => kept(beside, source),
        other => kept(beside, &tool_key(other)),
    }
}
