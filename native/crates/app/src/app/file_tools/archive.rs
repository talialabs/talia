//! An archive of the File tab: its bytes, the folder that is open in it, and the file of it that
//! is shown.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use rune::ImageCache;
use rune::image::{Image, ImageLimits};
use serde_json::json;
use talia_native_client::Call;
use talia_native_client::attached::{self, Source};
use talia_native_client::file_tools::archive::{Archive, Refused, Row, rows};

use super::Key;
use crate::app::Main;

/// A larger archive is unpacked beside the window's thread.
const AT_ONCE: usize = 256 * 1024;
/// As much of a text in an archive is shown (`BinaryViewer.tsx`).
const TEXT: usize = 1024 * 1024;
const UNREAD: &str = "This archive could not be loaded.";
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
    Failed,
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
    Failed(&'static str),
    Refused(Refused),
    Open {
        folder: &'a str,
        rows: &'a Rc<Vec<Row>>,
        member: Option<(&'a str, &'a Member)>,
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
fn text_of(bytes: &[u8]) -> Option<Member> {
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
    let lines = text.lines().map(str::to_owned).collect();
    Some(Member::Text(lines, cut))
}

/// What is shown of the bytes of an entry.
fn shown_of(bytes: Result<Vec<u8>, Refused>, cache: Option<&ImageCache>) -> Member {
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
        return text_of(&bytes).unwrap_or_else(|| Member::Not(OTHER.into()));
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
    pub(super) fn follow_archive(&mut self, key: &Key, changed: bool) {
        self.picture_cache();
        // Read again each time it is shown, and on Refresh: it may have changed since.
        if changed || !self.file_tools.archives.held.contains_key(key) {
            self.get_archive(key.clone());
        }
    }

    fn get_archive(&mut self, key: Key) {
        let archives = &mut self.file_tools.archives;
        archives.asked += 1;
        let number = archives.asked;
        // The folder that was open stays open.
        let folder = { archives.held.get(&key) }.map(|held| held.folder.clone());
        let held = Held {
            number,
            got: Got::Loading,
            folder: folder.unwrap_or_default(),
            rows: OnceCell::new(),
            member: None,
            waiting: false,
        };
        archives.held.insert(key.clone(), held);
        let resource = json!({"_tag": "draft-workspace-file", "cwd": key.0, "path": key.1,
            "disposition": "attachment"});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| {
            let address = answer
                .as_ref()
                .ok()
                .and_then(|value| attached::address(value).map(str::to_owned));
            let Some(address) = address else {
                main.keep_archive(&key, number, Got::Failed);
                return;
            };
            main.get_file(
                Source::Path(address),
                |_| None,
                move |main, file| match file {
                    Ok(file) => main.unpack(&key, number, file.bytes.to_vec()),
                    // An answer longer than the app reads is told as one that did not arrive.
                    Err(refusal) if refusal.text.contains("length limit") => {
                        let large = Parsed::default();
                        let _ = large.set(Err(Refused::TooLarge));
                        main.keep_archive(&key, number, Got::Read(large));
                    }
                    Err(_) => main.keep_archive(&key, number, Got::Failed),
                },
            );
        });
    }

    fn unpack(&mut self, key: &Key, number: u64, bytes: Vec<u8>) {
        let parsed = Parsed::default();
        let name = key.1.clone();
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

    fn held_archive(&self, path: &str) -> Option<&Held> {
        self.file_tools.archives.held.get(&self.key_of(path)?)
    }

    pub(crate) fn archive_shown(&self, path: &str) -> Shown<'_> {
        let Some(held) = self.held_archive(path) else {
            return Shown::Loading;
        };
        match &held.got {
            Got::Loading => Shown::Loading,
            Got::Failed => Shown::Failed(UNREAD),
            Got::Read(parsed) => match parsed.get() {
                None => Shown::Loading,
                Some(Err(refused)) => Shown::Refused(*refused),
                Some(Ok(archive)) => Shown::Open {
                    folder: &held.folder,
                    rows: held
                        .rows
                        .get_or_init(|| Rc::new(rows(&archive.entries, &held.folder))),
                    member: { held.member.as_ref() }.map(|(path, member)| (path.as_str(), member)),
                },
            },
        }
    }

    /// Reads it anew, after it could not be loaded.
    pub(crate) fn archive_again(&mut self, path: &str) {
        if let Some(key) = self.key_of(path) {
            self.get_archive(key);
        }
    }

    pub(crate) fn open_archive_folder(&mut self, path: &str, folder: String) {
        let Some(key) = self.key_of(path) else {
            return;
        };
        if let Some(held) = self.file_tools.archives.held.get_mut(&key) {
            held.folder = folder;
            held.rows = OnceCell::new();
            held.member = None;
        }
    }

    /// Shows the entry at `index`, listed as `listed`.
    pub(crate) fn open_archive_member(&mut self, path: &str, index: usize, listed: String) {
        let Some(key) = self.key_of(path) else {
            return;
        };
        let cache = self.file_tools.cache.as_ref();
        let Some(held) = self.file_tools.archives.held.get_mut(&key) else {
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
            None => shown_of(archive.member(index), cache),
        };
        held.member = Some((listed, member));
        held.waiting = !held.ready();
    }
}
