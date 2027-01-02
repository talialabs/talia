//! An archive of the File tab: its bytes, the folder that is open in it, and the file of it that
//! is shown.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use rune::ImageCache;
use rune::image::{Image, ImageLimits};
use talia_native_client::approval_text;
use talia_native_client::file_tools::archive::{Archive, Refused, Row, rows};

use super::Key;
use super::bytes::Unread;
use crate::app::Main;
use crate::late::Told;

/// A larger archive is unpacked beside the window's thread.
const AT_ONCE: usize = 256 * 1024;
/// As much of a text in an archive is shown (`BinaryViewer.tsx`).
const TEXT: usize = 1024 * 1024;
const OTHER: &str = "Only UTF-8 text and images can be opened inside an archive.";
/// The longer side a picture is decoded to, in points, and the pixels of a point.
const SIDE: f32 = 960.0;
const DENSITY: f32 = 2.0;
/// A picture with more pixels of its own is not decoded.
const MOST_PIXELS: u64 = 16_777_216;

type Parsed = Arc<OnceLock<Result<Archive, Refused>>>;

enum Got {
    Loading,
    /// Empty while it is unpacked.
    Read(Parsed),
    Unread(Unread),
}

/// The file of an archive that is shown.
#[derive(Clone)]
pub(crate) enum Member {
    /// Its lines, and whether there is more than they hold.
    Text(Arc<[String]>, bool),
    /// Its bytes and its own size; decoded beside the window's thread.
    Picture(Image, (u32, u32)),
    Not(Arc<str>),
}

struct Held {
    number: u64,
    /// What the file is called, which says how it is read.
    name: String,
    /// Its bytes, once they are here.
    size: Option<u64>,
    got: Got,
    /// The folder that is listed, empty or ending in `/`.
    folder: String,
    /// Its rows, sorted once: every entry is looked at for them.
    rows: OnceCell<Rc<Vec<Row>>>,
    /// The entry that is shown, by its index, and the path it is listed under.
    member: Option<(String, Member)>,
    /// The window is to be drawn again once the archive is unpacked or its picture decoded.
    waiting: bool,
}

impl Held {
    fn ready(&self) -> bool {
        let unpacking = matches!(&self.got, Got::Read(parsed) if parsed.get().is_none());
        let decoding =
            matches!(&self.member, Some((_, Member::Picture(image, _))) if !image.is_ready());
        !unpacking && !decoding
    }
}

/// What the view draws.
pub(crate) enum Shown<'a> {
    Loading,
    Failed(Told),
    Refused(Refused),
    Open {
        folder: &'a str,
        rows: &'a Rc<Vec<Row>>,
        member: Option<(&'a str, &'a Member)>,
        /// A guest's file that the owner has yet to judge: its words show each character that a
        /// screen would not draw.
        guests: bool,
    },
}

#[derive(Default)]
pub(super) struct State {
    held: HashMap<Key, Held>,
    asked: u64,
}

impl State {
    pub(super) fn keys(&self) -> impl Iterator<Item = &Key> {
        self.held.keys()
    }

    /// Lets go of the archives that `shown` does not name: they are read again when they are
    /// shown again.
    pub(super) fn keep(&mut self, shown: impl Fn(&Key) -> bool) {
        self.held.retain(|key, _| shown(key));
    }

    /// See [`Unread::again`]; `opened` is the file that was opened again.
    pub(super) fn ask_again(&mut self, opened: Option<&Key>) {
        (self.held).retain(
            |key, held| !matches!(&held.got, Got::Unread(why) if why.again(opened == Some(key))),
        );
    }

    pub(super) fn size(&self, key: &Key) -> Option<u64> {
        self.held.get(key)?.size
    }

    /// True when an archive was unpacked or a picture of one decoded since this was last asked.
    pub(super) fn arrived(&mut self) -> bool {
        let mut any = false;
        for held in self.held.values_mut() {
            if held.waiting && held.ready() {
                held.waiting = false;
                any = true;
            }
        }
        any
    }
}

/// The lines of the bytes of a file, when they are a text.
fn text_of(bytes: &[u8], guests: bool) -> Option<Member> {
    let cut = bytes.len() > TEXT;
    let head = &bytes[..bytes.len().min(TEXT)];
    let text = match std::str::from_utf8(head) {
        Ok(text) => text,
        // The cut may stand inside a letter.
        Err(error) if cut && error.error_len().is_none() => {
            std::str::from_utf8(&head[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    if text.contains('\0') {
        return None;
    }
    let named = guests.then(|| approval_text::named(text));
    let text = named.as_deref().unwrap_or(text);
    let lines = text.lines().map(str::to_owned).collect();
    Some(Member::Text(lines, cut))
}

/// What is shown of the bytes of an entry.
fn shown_of(bytes: Result<Vec<u8>, Refused>, cache: Option<&ImageCache>, guests: bool) -> Member {
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(Refused::EntryTooLarge) => {
            return Member::Not("This file is too large to open inside an archive.".into());
        }
        Err(_) => return Member::Not("This file could not be read from the archive.".into()),
    };
    // A drawing that says what to draw is shown as its text.
    let picture = rune::image::probe_raster(&bytes, ImageLimits::new()).ok();
    let (Some(info), Some(cache)) = (picture, cache) else {
        return text_of(&bytes, guests).unwrap_or_else(|| Member::Not(OTHER.into()));
    };
    let [width, height] = info.upright_size.unwrap_or(info.encoded_size);
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Member::Not("This picture is too large to show.".into());
    }
    let limits = ImageLimits::new().with_first_frame_only(true);
    let image = cache.load_scaled_with_limits(Arc::<[u8]>::from(bytes), SIDE, DENSITY, limits);
    Member::Picture(image, (width, height))
}

impl Main {
    /// Reads the archive that is shown, as far as it is not here.
    pub(super) fn follow_archive(&mut self, key: &Key, name: &str, changed: bool) {
        self.picture_cache();
        // Read again each time it is shown, and on Refresh: it may have changed since.
        if changed || !self.file_tools.archives.held.contains_key(key) {
            self.get_archive(key, name.to_owned());
        }
    }

    fn get_archive(&mut self, key: &Key, name: String) {
        let archives = &mut self.file_tools.archives;
        archives.asked += 1;
        let number = archives.asked;
        // The folder that was open stays open.
        let folder = { archives.held.get(key) }.map(|held| held.folder.clone());
        let held = Held {
            number,
            name,
            size: None,
            got: Got::Loading,
            folder: folder.unwrap_or_default(),
            rows: OnceCell::new(),
            member: None,
            waiting: false,
        };
        archives.held.insert(key.clone(), held);
        let of = key.clone();
        let asked = key.clone();
        let wanted = move |main: &Self| {
            let held = main.file_tools.archives.held.get(&asked);
            held.is_some_and(|held| held.number == number)
        };
        self.get_bytes(key, None, wanted, move |main, bytes| match bytes {
            Ok(bytes) => main.unpack(&of, number, bytes.to_vec()),
            Err(why) => main.keep_archive(&of, number, Got::Unread(why)),
        });
    }

    fn unpack(&mut self, key: &Key, number: u64, bytes: Vec<u8>) {
        // Nothing is unpacked for a tab that is gone or has asked again.
        let held = self.file_tools.archives.held.get_mut(key);
        let Some(held) = held.filter(|held| held.number == number) else {
            return;
        };
        held.size = Some(bytes.len() as u64);
        let name = held.name.clone();
        let parsed = Parsed::default();
        let into = Arc::clone(&parsed);
        let waker = self.file_tools.waker.clone();
        match waker {
            // A small gzipped file may hold a great deal.
            Some(waker) if bytes.len() > AT_ONCE || bytes.starts_with(&[0x1f, 0x8b]) => {
                std::thread::spawn(move || {
                    let _ = into.set(Archive::read(&name, bytes));
                    waker();
                });
            }
            _ => {
                let _ = into.set(Archive::read(&name, bytes));
            }
        }
        self.keep_archive(key, number, Got::Read(parsed));
    }

    fn keep_archive(&mut self, key: &Key, number: u64, got: Got) {
        let held = self.file_tools.archives.held.get_mut(key);
        if let Some(held) = held.filter(|held| held.number == number) {
            held.got = got;
            held.waiting = !held.ready();
        }
    }

    pub(crate) fn archive_shown(&self, key: &Key) -> Shown<'_> {
        let Some(held) = self.file_tools.archives.held.get(key) else {
            return Shown::Loading;
        };
        match &held.got {
            Got::Loading => Shown::Loading,
            Got::Unread(Unread::TooLarge) => Shown::Refused(Refused::TooLarge),
            Got::Unread(why) => {
                { self.unread_told("archive", why) }.map_or(Shown::Loading, Shown::Failed)
            }
            Got::Read(parsed) => match parsed.get() {
                None => Shown::Loading,
                Some(Err(refused)) => Shown::Refused(*refused),
                Some(Ok(archive)) => Shown::Open {
                    folder: &held.folder,
                    rows: held
                        .rows
                        .get_or_init(|| Rc::new(rows(&archive.entries, &held.folder))),
                    member: { held.member.as_ref() }.map(|(path, member)| (path.as_str(), member)),
                    guests: self.judges_file(key),
                },
            },
        }
    }

    /// Reads it anew, after it could not be loaded.
    pub(crate) fn archive_again(&mut self, key: &Key) {
        if let Some(held) = self.file_tools.archives.held.get(key) {
            let name = held.name.clone();
            self.get_archive(key, name);
        }
    }

    pub(crate) fn open_archive_folder(&mut self, key: &Key, folder: String) {
        if let Some(held) = self.file_tools.archives.held.get_mut(key) {
            held.folder = folder;
            held.rows = OnceCell::new();
            held.member = None;
        }
    }

    /// Shows the entry at `index`, listed as `listed`.
    pub(crate) fn open_archive_member(&mut self, key: &Key, index: usize, listed: String) {
        let guests = self.judges_file(key);
        let cache = self.file_tools.cache.as_ref();
        let Some(held) = self.file_tools.archives.held.get_mut(key) else {
            return;
        };
        let Got::Read(parsed) = &held.got else {
            return;
        };
        let Some(Ok(archive)) = parsed.get() else {
            return;
        };
        let link = { archive.entries.get(index) }.and_then(|entry| entry.link.as_deref());
        let member = match link {
            // A link is only said: what it points to is not read.
            Some(to) => Member::Not(format!("A link to {to}. It is not followed.").into()),
            None => shown_of(archive.member(index), cache, guests),
        };
        held.member = Some((listed, member));
        held.waiting = !held.ready();
    }
}
