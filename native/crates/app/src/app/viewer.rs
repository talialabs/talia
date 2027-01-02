//! Looking closely at pictures: those of the thread and those of the message being written, one at
//! a time over the window, and those an answer names, which are shown in it (`ExpandedImageDialog`,
//! `ChatMarkdownMedia`): the state, and what changes it.

mod ahead;
mod closer;
pub(in crate::app) mod sized;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use rune::Image;
use serde_json::Value;
use talia_native_client::attached::{self, Decoded, Source};
use talia_native_client::connection::State as Connection;
use talia_native_client::pictures::{self, Mark, Media, Named};
use talia_native_client::requests::Asked;
use talia_native_client::send::Picture;
use talia_native_client::thread::{Item, Kind, Status, ThreadView, Tool};
use talia_native_client::time::Millis;
use talia_native_client::unloaded::Unloaded;
use talia_native_client::{Call, NOT_REACHED, Refusal, file_link, work};

use super::drawing::Drawing;
use super::file_tools::{Shown, whole};
use super::notices::Notice;
use super::pages::Page;
use super::picture_shelf::Key;
use super::players::{self, Shelf};
use super::tab_player::is_of_tab;
use super::{Main, PaneId, settings};
use crate::late::Stand;

pub(crate) use ahead::{sent_when_near, when_near};
pub use closer::{AREA, Closer, Drawn, Room, STILL, Zoom};
pub(crate) use sized::file_size;

/// Pictures this far to each side are got with the one that is shown.
const NEAR: usize = 1;

/// Where a picture of the gallery is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Of a sent message, by its attachment.
    Attachment(String),
    /// One an answer names.
    Named { item: String, source: String },
    /// One a tool answered with.
    Output { item: String, index: usize },
    /// A file a tool looked at.
    Viewed { item: String, path: String },
    /// Of the message being written.
    Draft(Arc<[u8]>),
    /// One of a pull request's page, which is here already.
    Hosted {
        address: Option<String>,
        bytes: Arc<[u8]>,
    },
    /// A diagram of a text, by its source: drawn anew at every size. The file is what is saved.
    Diagram { source: String, file: Arc<[u8]> },
    /// What has a tab of its own to play in, by the key of its player.
    Tab(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub origin: Origin,
    /// What the window calls it.
    pub name: String,
}

impl Entry {
    /// What its file is called: the words an answer shows a picture with are no name of one.
    fn file_name(&self) -> String {
        match &self.origin {
            Origin::Named { source, .. } => name_of(source, ""),
            _ => self.name.clone(),
        }
    }
}

/// The picture at its own size, or as large as is kept of it.
pub struct Full {
    pub shown: Shown,
    /// For the clipboard.
    pub image: Image,
}

/// What is here of one picture.
#[derive(Default)]
pub struct Tile {
    asked: bool,
    /// The answer is not here yet.
    asking: bool,
    /// Why it cannot be shown.
    why: Option<Unloaded>,
    /// It was not got because its server was not reached.
    unreached: bool,
    /// It was asked for once more by itself since the server was last there again.
    again: bool,
    pub file: Option<Arc<[u8]>>,
    pub full: Option<Full>,
    making: bool,
}

impl Tile {
    #[must_use]
    pub fn failed(&self) -> bool {
        self.why.is_some()
    }

    #[must_use]
    pub fn unreached(&self) -> bool {
        self.unreached
    }

    /// It failed, and a second try can help.
    fn may_come(&self) -> bool {
        self.why.as_ref().is_some_and(|why| why.again)
    }
}

pub struct Open {
    /// The pane it was opened from, whose thread it shows.
    pub pane: PaneId,
    /// What that pane showed then.
    place: Place,
    /// The pane that had the keyboard then: another one that gets it is what the person looks at.
    keyboard: PaneId,
    /// The side chat or subagent beside it whose pictures these are, for those.
    of: Option<String>,
    /// So that what comes late goes to the viewer that asked.
    number: u64,
    pub entries: Vec<Entry>,
    pub at: usize,
    pub tiles: Vec<Tile>,
    /// How the shown one is looked at.
    pub(crate) closer: Closer,
    /// What is being drawn on the shown one.
    pub drawing: Option<Drawing>,
    /// The message being written whose pictures these are, for those.
    pub(super) message: Option<String>,
}

/// What the pictures were opened over: the thread and the page of a pane, and what stands in the
/// place of all panes. The report box, which has pictures too, floats over that as well.
#[derive(PartialEq)]
struct Place {
    thread: Option<String>,
    page: Option<Page>,
    settings: Option<settings::Page>,
    usage: bool,
}

impl Open {
    /// The side chat or subagent whose pictures these are.
    pub(super) fn of(&self) -> Option<&str> {
        self.of.as_deref()
    }

    #[must_use]
    pub fn entry(&self) -> &Entry {
        &self.entries[self.at]
    }

    #[must_use]
    pub fn tile(&self) -> &Tile {
        &self.tiles[self.at]
    }

    /// Whether it is one of the message being written.
    #[must_use]
    pub fn draft(&self) -> bool {
        matches!(self.entry().origin, Origin::Draft(_))
    }
}

/// A picture an answer names, shown in it.
pub enum Answer {
    Loading,
    Ready(Image),
    Failed,
}

/// A picture that did not come.
struct Lost {
    why: Unloaded,
    /// It is asked for again.
    asked: bool,
}

/// What becomes of a picture that did not come.
#[derive(PartialEq)]
pub(super) enum Missed {
    /// There is no connection: it is asked for on the next one.
    Later,
    /// It was lost with the connection before this one, or may have been.
    Again,
    /// Its place says why.
    Said,
}

/// What came is no picture, or one that nothing here can draw.
pub(crate) const UNREADABLE: &str = "The file cannot be shown as an image.";

/// The viewer, over the window.
#[derive(Default)]
pub struct State {
    open: Option<Open>,
    opened: u64,
}

/// What a pane has of the pictures, videos and sounds its thread names.
#[derive(Default)]
pub struct Seen {
    /// By source.
    answers: HashMap<String, Answer>,
    /// Those that could not be got, also while they are asked for again. Those of sent messages too,
    /// by [`attached_key`].
    lost: HashMap<String, Lost>,
    /// Those that were asked for once more by themselves since the connection was last there again.
    once: HashSet<String>,
    /// The place whose "Retry" was pressed last, by its key (`media::place_of`): it can hold the
    /// keyboard, also while it only says why.
    tried: Option<String>,
    /// What was asked for and did not come yet, by the key it is kept under, but for those of sent
    /// messages and those that stand in the words themselves.
    wanted: HashMap<String, (Option<String>, Origin)>,
    /// Videos and sounds an answer names: the address the server gave, once it is there.
    played: HashMap<String, Option<String>>,
    /// What plays those here, where this app does.
    pub(super) players: Shelf,
    /// Pictures that are being decoded.
    decoding: Vec<Image>,
    /// Frames of attached pictures and of files that are being read.
    moving: Vec<Image>,
    /// Of the pictures that are files of the host, by the key they are kept under.
    files: HashMap<String, Written>,
    /// The files of those that were unpacked with fewer pixels than they have.
    whole: HashMap<String, Arc<[u8]>>,
    /// Newer pictures of files, which take the old ones' place once they are decoded.
    coming: Vec<(String, Image)>,
    /// A video's or sound's address that is to be opened now.
    opening: Option<String>,
    /// A picture that is to go to the clipboard once it is read.
    copying: Option<Copying>,
    /// How wide the row of a message with pictures is, by [`kept`] and the message's id.
    rooms: HashMap<String, f32>,
    /// What is on the screen of what names or brings pictures (`media::in_sight`).
    sight: HashSet<String>,
    /// Those that were asked for before they were seen, and were not seen since.
    ahead: HashSet<String>,
    /// The first message on the screen, by its key, and how many rows stand over it there: the list
    /// tells of others a moment after there are others.
    first: Option<(String, usize)>,
    /// The rows on the screen when it was last looked for what is ahead.
    looked: Range<usize>,
    /// How the conversation is scrolled, for what is ahead.
    scrolled: ahead::Scrolled,
    /// Pictures that came onto the screen and wait for room on the line.
    held: HashSet<String>,
    /// What is near the screen with pictures that may not have been asked for.
    near: ahead::Near,
    /// How many pixels a point has on its screen, the zoom counted in; 0 before that is known.
    sharp: u32,
    /// Rows are drawn again when it changes.
    version: u64,
}

/// A picture on its way to the clipboard.
struct Copying {
    /// The message that says so.
    notice: u64,
    /// When it was first looked at after the press.
    since: Option<Millis>,
    image: Option<Image>,
}

/// A row that is wider has all the room that a picture in it can take.
const ROOM: f32 = 640.0;

/// A picture that is a file of the host: what is needed to ask for it anew.
struct Written {
    beside: Option<String>,
    /// The thread it is asked through.
    thread: String,
    path: String,
    relative: bool,
    /// What the agent had written when it was asked for ([`pictures::written_mark`]).
    mark: Option<Mark>,
    /// The server's word for the file's state, of the one that is shown.
    revision: Option<String>,
    /// How large the file's picture is, as the server says: what is here can be a copy.
    own: Option<(u32, u32)>,
}

/// The pictures of a tool call: the file it looked at and those it answered with. `fetched` is
/// how many its whole item holds, once that was got.
pub(crate) fn tool_entries(item: &Item, tool: &Tool, fetched: usize) -> Vec<Entry> {
    // The file may not be there before the step has ended well.
    let ended = item.status != Status::Running && !work::failed(item);
    let viewed = tool.viewed.iter().filter(|_| ended).map(|path| Entry {
        name: name_of(path, ""),
        origin: Origin::Viewed {
            item: item.id.clone(),
            path: path.clone(),
        },
    });
    let answered = (0..tool.pictures.max(fetched)).map(|index| Entry {
        name: format!("{} image {}", tool.title, index + 1),
        origin: Origin::Output {
            item: item.id.clone(),
            index,
        },
    });
    viewed.chain(answered).collect()
}

/// The key a tool's picture is kept under, among the sources of an answer: none of those can be it.
pub(crate) fn tool_key(origin: &Origin) -> String {
    match origin {
        Origin::Output { item, index } => format!("\0{item}:{index}"),
        Origin::Viewed { item, path } => format!("\0{item}:{path}"),
        _ => String::new(),
    }
}

/// The key a picture is kept under. What stands beside the thread has its own: its paths are told
/// from its own folder, and it is asked for anew when its own agent wrote.
pub(crate) fn kept(beside: Option<&str>, key: &str) -> String {
    match beside {
        None => key.to_owned(),
        Some(thread) => format!("\0beside:{thread}\0{key}"),
    }
}

const ATTACHED: &str = "\0attachment:";

/// The key an attached picture, video or sound is kept under.
pub(crate) fn attached_key(id: &str) -> String {
    format!("{ATTACHED}{id}")
}

pub(crate) fn is_attached(key: &str) -> bool {
    key.starts_with(ATTACHED)
}

/// What [`attached_key`] and [`kept`] made the key of a player from.
pub(super) fn played_origin(key: &str) -> (Option<&str>, Origin) {
    if let Some(id) = key.strip_prefix(ATTACHED) {
        return (None, Origin::Attachment(id.to_owned()));
    }
    if is_of_tab(key) {
        return (None, Origin::Tab(key.to_owned()));
    }
    let aside = key.strip_prefix("\0beside:");
    let (beside, source) = match aside.and_then(|rest| rest.split_once('\0')) {
        Some((thread, source)) => (Some(thread), source),
        None => (None, key),
    };
    let origin = Origin::Named {
        item: String::new(),
        source: source.to_owned(),
    };
    (beside, origin)
}

/// The name a source is known by: of a file, its last part.
pub(crate) fn name_of(source: &str, alt: &str) -> String {
    if !alt.is_empty() {
        return alt.to_owned();
    }
    if source.starts_with("data:") {
        return "image".to_owned();
    }
    let path = &source[..source.find(['?', '#']).unwrap_or(source.len())];
    let name = path.trim_end_matches('/').rsplit('/').next();
    let name = file_link::decode(name.unwrap_or_default());
    if name.is_empty() {
        "image".to_owned()
    } else {
        name
    }
}

/// The pictures, videos and sounds that words name. A chip of a sent message is none of them.
fn named_by(words: &str) -> Vec<String> {
    let mut sources = pictures::sources(words);
    sources.retain(|source| !source.starts_with("t3-context:"));
    sources
}

/// A source of an answer that is shown as a picture.
pub(crate) fn pictured(source: &str, cwd: Option<&str>) -> bool {
    match (pictures::media(source), pictures::named(source, cwd)) {
        (_, Named::Blocked) => false,
        (Some(Media::Picture), _) => true,
        // An address of the web without an ending is taken for a picture, as a browser does.
        (None, Named::Web(_) | Named::Data(_)) => true,
        _ => false,
    }
}

impl Seen {
    #[must_use]
    pub fn picture(&self, source: &str) -> Option<&Image> {
        match self.answers.get(source)? {
            Answer::Ready(image) => Some(image),
            Answer::Loading | Answer::Failed => None,
        }
    }

    #[must_use]
    pub fn failed(&self, source: &str) -> bool {
        matches!(self.answers.get(source), Some(Answer::Failed))
    }

    /// Whether a picture could not be got or read. It stays so until it is here.
    #[must_use]
    pub fn gone(&self, source: &str) -> bool {
        self.lost.contains_key(source)
            || self
                .picture(source)
                .is_some_and(|one| one.error().is_some())
    }

    /// It is asked for: what it says of the last time stays until there is an answer.
    pub(super) fn asks(&mut self, key: &str) {
        if let Some(lost) = self.lost.get_mut(key)
            && !std::mem::replace(&mut lost.asked, true)
        {
            self.version += 1;
        }
    }

    /// For a scene, whose rows come after the answers: they do not ask again for what failed.
    pub(crate) fn rest(&mut self) {
        for answer in self.answers.values_mut() {
            if matches!(answer, Answer::Failed) {
                *answer = Answer::Loading;
            }
        }
    }

    /// The place where a picture was tried again last, by its key.
    pub(crate) fn tried(&self) -> Option<&str> {
        self.tried.as_deref()
    }

    /// Its "Retry" was pressed or has the keyboard.
    pub(crate) fn set_tried(&mut self, place: &str) {
        self.tried = Some(place.to_owned());
    }

    pub(crate) fn is_tried(&self, place: &str) -> bool {
        self.tried() == Some(place)
    }

    /// It can be shown after all.
    pub(super) fn found(&mut self, key: &str) {
        self.lost.remove(key);
    }

    /// What came for it cannot be shown.
    pub(super) fn unreadable(&mut self, key: &str) {
        self.says(key, Unloaded::for_good(UNREADABLE));
    }

    /// The pane no longer shows the thread `beside`: what that names is asked for no more.
    pub(super) fn leaves(&mut self, beside: &str) {
        let Self {
            wanted,
            files,
            answers,
            lost,
            ..
        } = self;
        wanted.retain(|key, (of, _)| {
            let stays = of.as_deref() != Some(beside);
            if !stays {
                files.remove(key);
                answers.remove(key);
                lost.remove(key);
            }
            stays
        });
        self.version += 1;
    }

    fn says(&mut self, key: &str, why: Unloaded) {
        let lost = Lost { why, asked: false };
        self.lost.insert(key.to_owned(), lost);
        self.version += 1;
    }

    /// How wide the row of the message `item` is, up to [`ROOM`]; as wide until it was laid out.
    #[must_use]
    pub fn room(&self, beside: Option<&str>, item: &str) -> f32 {
        self.rooms.get(&kept(beside, item)).copied().unwrap_or(ROOM)
    }

    pub(crate) fn set_room(&mut self, beside: Option<&str>, item: &str, wide: f32) {
        let wide = wide.round().min(ROOM);
        #[expect(clippy::float_cmp, reason = "whole points")]
        if wide > 0.0 && self.room(beside, item) != wide {
            self.rooms.insert(kept(beside, item), wide);
            self.version += 1;
        }
    }

    /// Whether this is on the screen, by the name it was given there.
    pub(crate) fn sees(&self, name: &str) -> bool {
        self.sight.contains(name)
    }

    pub(crate) fn see(&mut self, name: &str, on: bool) {
        if on {
            self.sight.insert(name.to_owned());
        } else {
            self.sight.remove(name);
        }
    }

    /// Somebody looks at this picture: nothing else is asked for before it is here.
    pub(super) fn look_at(&mut self, name: &str) {
        self.ahead.remove(name);
    }

    /// The pictures that are here, by what they are kept under, with their sizes.
    pub(super) fn decoded(&self) -> Vec<(String, (u32, u32))> {
        let one = |(key, answer): (&String, &Answer)| match answer {
            Answer::Ready(image) => Some((key.clone(), sized::file_size(image)?)),
            Answer::Loading | Answer::Failed => None,
        };
        self.answers.iter().filter_map(one).collect()
    }

    /// `image` takes the place of the one that is shown under `key` once it is decoded.
    fn comes(&mut self, key: String, image: Image) {
        self.decoding.push(image.clone());
        // One that was to do so and is not decoded yet is older.
        self.coming.retain(|(other, _)| *other != key);
        self.coming.push((key, image));
    }

    /// Where a video or a sound of an answer is played from, once the server has said.
    #[must_use]
    pub fn played(&self, source: &str) -> Option<&str> {
        self.played.get(source)?.as_deref()
    }

    /// None when nobody asked for its address, else whether that is here.
    pub(super) fn is_placed(&self, key: &str) -> Option<bool> {
        self.played.get(key).map(Option::is_some)
    }

    /// Lets go of a player and of where it had its file from.
    pub(super) fn forget_player(&mut self, key: &str) {
        self.played.remove(key);
        self.players.forget(key);
    }

    /// The player of a video or a sound, by the same key.
    #[must_use]
    pub fn player(&self, source: &str) -> Option<players::Shown> {
        self.players.get(source)
    }
}

impl Main {
    #[must_use]
    pub fn seen(&self) -> &Seen {
        &self.seen
    }

    pub(crate) fn seen_mut(&mut self) -> &mut Seen {
        &mut self.seen
    }

    /// What is shown: the open thread, or the side chat or subagent `beside` it.
    pub(crate) fn view_of(&self, beside: Option<&str>) -> Option<&ThreadView> {
        match beside {
            None => self.thread(),
            Some(thread) => self.side_chat(thread)?.view(),
        }
    }

    /// The same for its pictures: what stands for them is not decided while the thread's row is
    /// still to come.
    pub(crate) fn picture_folder(&self, beside: Option<&str>) -> Option<String> {
        let row = match beside {
            None => self.thread_row().is_some(),
            Some(thread) => self.view.shell.thread(thread).is_some(),
        };
        if row {
            self.folder_of(beside)
        } else {
            Some("/".to_owned())
        }
    }

    /// The folder from which its paths are told.
    pub(crate) fn folder_of(&self, beside: Option<&str>) -> Option<String> {
        let row = match beside {
            None => self.thread_row()?,
            Some(thread) => self.view.shell.thread(thread)?,
        };
        Some(row.cwd.clone()).filter(|cwd| !cwd.is_empty())
    }

    /// The thread the server knows an item under: what a fork took over stays its source's.
    fn thread_of_item(&self, beside: Option<&str>, item: &str) -> Option<String> {
        let inherited = (self.view_of(beside)).and_then(|view| view.origins.inherited.get(item));
        let shown = inherited.map(String::as_str);
        let shown = shown.or(beside).or_else(|| self.thread_id());
        shown.map(str::to_owned)
    }

    /// The pictures of one item, in the order they are shown.
    fn pictures_of(&self, beside: Option<&str>, item: &Item, cwd: Option<&str>) -> Vec<Entry> {
        let mut entries = Vec::new();
        match &item.kind {
            Kind::User { attachments, .. }
            | Kind::Question(Asked {
                files: attachments, ..
            }) => {
                entries.extend(attached_pictures(attachments));
            }
            Kind::Assistant { text, .. } | Kind::Plan { text, .. } | Kind::SentMessage(text)
                if text.contains("![") =>
            {
                for (source, alt) in pictures::named_sources(text) {
                    if pictured(&source, cwd) {
                        entries.push(Entry {
                            name: name_of(&source, alt.trim()),
                            origin: Origin::Named {
                                item: item.id.clone(),
                                source,
                            },
                        });
                    }
                }
            }
            Kind::Tool(tool) => {
                let count = match beside {
                    None => (self.own_detail(&item.id)).map(|detail| detail.pictures),
                    Some(thread) => {
                        (self.side_step(thread, &item.id)).map(|detail| detail.pictures)
                    }
                };
                let count = count.unwrap_or(0);
                entries.extend(tool_entries(item, tool, count));
            }
            _ => {}
        }
        entries
    }

    /// All of the thread's, the oldest first.
    #[must_use]
    pub fn gallery(&self) -> Vec<Entry> {
        self.gallery_of(None)
    }

    fn gallery_of(&self, beside: Option<&str>) -> Vec<Entry> {
        let Some(thread) = self.view_of(beside) else {
            return Vec::new();
        };
        let cwd = self.folder_of(beside);
        let items = thread.items.iter();
        // A guest's messages that wait stand at the end of the thread.
        let shared = thread.shared.as_ref().filter(|_| beside.is_none());
        let waiting = shared.into_iter().flat_map(|share| share.waiting.iter());
        items
            .flat_map(|item| self.pictures_of(beside, item, cwd.as_deref()))
            .chain(waiting.flat_map(|message| attached_pictures(&message.attachments)))
            .collect()
    }

    /// Opens a picture of the thread over the window.
    pub fn open_picture(&mut self, origin: &Origin) {
        self.open_picture_of(None, origin);
    }

    /// The same for one of the thread or of what stands `beside` it, among the others of that.
    pub fn open_picture_of(&mut self, beside: Option<&str>, origin: &Origin) {
        let entries = self.gallery_of(beside);
        let at = entries.iter().position(|entry| entry.origin == *origin);
        if let Some(at) = at {
            self.open_viewer(beside.map(str::to_owned), entries, at);
        }
    }

    /// Opens a picture of the message being written, among the others of it.
    pub fn open_draft_picture(&mut self, thread: &str, index: usize) {
        let entries: Vec<Entry> = (self.pictures_for(thread).iter())
            .map(|picture| Entry {
                origin: Origin::Draft(Arc::clone(&picture.bytes)),
                name: picture.name.clone(),
            })
            .collect();
        if index < entries.len() {
            self.open_viewer(None, entries, index);
            if let Some(open) = &mut self.viewer.open {
                open.message = Some(thread.to_owned());
            }
        }
    }

    /// What the message of `from` had is now in that of `to`, also the picture that is shown.
    pub(super) fn move_viewed(&mut self, from: &str, to: &str) {
        let message = { self.viewer.open.as_mut() }.and_then(|open| open.message.as_mut());
        if let Some(message) = message.filter(|message| *message == from) {
            to.clone_into(message);
        }
    }

    fn open_viewer(&mut self, of: Option<String>, entries: Vec<Entry>, at: usize) {
        self.viewer.opened += 1;
        let tiles = entries.iter().map(|_| Tile::default()).collect();
        self.viewer.open = Some(Open {
            pane: self.pane(),
            place: self.place_of_pictures(),
            keyboard: self.keyboard_pane(),
            of,
            number: self.viewer.opened,
            entries,
            at,
            tiles,
            closer: Closer::default(),
            drawing: None,
            message: None,
        });
        self.look_at(at);
    }

    /// Opens a file of the pane's folder that is a picture (`PreviewImageContent`).
    pub fn open_file_picture(&mut self, path: &str) {
        let entry = Entry {
            name: name_of(path, ""),
            origin: Origin::Viewed {
                item: String::new(),
                path: path.to_owned(),
            },
        };
        self.open_viewer(None, vec![entry], 0);
    }

    /// Opens a diagram, which is drawn from its source, with the file it is saved as.
    pub fn open_diagram(&mut self, source: &str, file: &str, size: (u32, u32)) {
        let file: Arc<[u8]> = file.as_bytes().into();
        let image = self.cached_image(Arc::clone(&file));
        let entry = Entry {
            name: "Mermaid diagram".to_owned(),
            origin: Origin::Diagram {
                source: source.to_owned(),
                file: Arc::clone(&file),
            },
        };
        self.open_viewer(None, vec![entry], 0);
        let shown = Shown::of(Decoded {
            natural: size,
            size: (1, 1),
            rgba: vec![0; 4],
        });
        if let Some(open) = &mut self.viewer.open {
            open.tiles[0].file = Some(file);
            open.tiles[0].full = Some(Full { shown, image });
        }
    }

    #[must_use]
    pub fn viewer(&self) -> Option<&Open> {
        self.viewer.open.as_ref()
    }

    fn place_of_pictures(&self) -> Place {
        Place {
            thread: self.thread_id().map(str::to_owned),
            page: self.tab_page(),
            settings: self.settings_page(),
            usage: self.covers_panes(),
        }
    }

    /// The viewer as long as what it was opened from is on the screen: not under the settings or
    /// the usage, nor over another thread (`registerChatOverlay` in `ExpandedImageDialog.tsx`).
    /// One with a drawing that is not saved is not closed for that; upstream loses the drawing.
    #[must_use]
    pub fn viewer_shown(&self) -> Option<&Open> {
        let open = self.viewer()?;
        let drawn_on = open.drawing.as_ref().is_some_and(Drawing::dirty);
        (drawn_on || self.is_in_place(open)).then_some(open)
    }

    fn is_in_place(&self, open: &Open) -> bool {
        // Another server may be on the window, or have the keyboard there.
        let here = !self.aside && !self.beside.behind;
        let place = self.with_pane(open.pane, Self::place_of_pictures);
        here && self.keyboard_pane() == open.keyboard && place.as_ref() == Some(&open.place)
    }

    /// It was opened over the settings or the usage, from the report box.
    pub(crate) fn viewer_covers_all(&self) -> bool {
        self.viewer()
            .is_some_and(|open| open.place.settings.is_some() || open.place.usage)
    }

    /// The viewer goes with its place, however that was left.
    pub(super) fn tick_viewer(&mut self) -> bool {
        let goes = self.viewer().is_some() && self.viewer_shown().is_none();
        if goes {
            self.close_viewer();
        }
        goes
    }

    pub(super) fn viewer_mut(&mut self) -> Option<&mut Open> {
        self.viewer.open.as_mut()
    }

    /// The shown picture of the message was drawn on: it is another now.
    pub(super) fn viewed_replaced(&mut self, origin: Origin, name: String) {
        let Some(open) = &mut self.viewer.open else {
            return;
        };
        let at = open.at;
        open.entries[at] = Entry { origin, name };
        open.tiles[at] = Tile::default();
        open.drawing = None;
        open.closer = Closer::default();
        self.look_at(at);
    }

    pub fn close_viewer(&mut self) {
        self.viewer.open = None;
    }

    /// The next or the one before, around the ends.
    pub fn step_picture(&mut self, by: isize) {
        let Some(open) = &self.viewer.open else {
            return;
        };
        let count = open.entries.len();
        let at = (open.at + count).wrapping_add_signed(by) % count.max(1);
        self.look_at(at);
    }

    /// Shows the picture `at` and gets what is not here of it and of those beside it.
    pub fn look_at(&mut self, at: usize) {
        let first = self.gets_shown_first();
        let Some(open) = &mut self.viewer.open else {
            return;
        };
        if at >= open.entries.len() {
            return;
        }
        if at != open.at
            && let Some(drawing) = &open.drawing
        {
            // What was drawn is not lost by looking elsewhere: Done or Cancel first.
            if drawing.dirty() {
                return;
            }
            open.drawing = None;
        }
        if at != open.at {
            open.closer = Closer::default();
        }
        open.at = at;
        // Only the shown one and its neighbours keep their pixels: they are large.
        for (index, tile) in open.tiles.iter_mut().enumerate() {
            if index.abs_diff(at) > 1 {
                tile.full = None;
            }
        }
        // Those beside it wait until it is here ([`Self::keep_tile`]).
        let shown = &open.tiles[at];
        let read = !matches!(open.entries[at].origin, Origin::Diagram { .. });
        let alone = read && shown.file.is_none() && !shown.failed();
        let number = open.number;
        let of = open.of.clone();
        let count = open.entries.len();
        let near = if alone && first { 0 } else { NEAR };
        let wanted: Vec<(usize, Origin)> = (at.saturating_sub(near)..count.min(at + near + 1))
            .filter(|index| !open.tiles[*index].asked)
            .map(|index| (index, open.entries[index].origin.clone()))
            // Nothing of a diagram is read.
            .filter(|(_, origin)| !matches!(origin, Origin::Diagram { .. }))
            .collect();
        for (index, origin) in wanted {
            let Some(tile) = self.tile(number, index) else {
                return;
            };
            // The opened one was on the shelf, and has asked for those beside it.
            if tile.asked {
                continue;
            }
            tile.asked = true;
            tile.asking = true;
            tile.unreached = false;
            self.picture_file(of.as_deref(), origin, move |main, file| {
                main.keep_tile(number, index, file)
            });
        }
        self.make_full(number, at.saturating_sub(1)..count.min(at + 2));
    }

    fn tile(&mut self, number: u64, index: usize) -> Option<&mut Tile> {
        let open = self.viewer.open.as_mut()?;
        (open.number == number)
            .then(|| open.tiles.get_mut(index))
            .flatten()
    }

    fn keep_tile(&mut self, number: u64, index: usize, file: Result<Arc<[u8]>, Refusal>) {
        let is_there = matches!(self.view.connection, Connection::Connected { .. });
        let Some(tile) = self.tile(number, index) else {
            return;
        };
        tile.asking = false;
        match file {
            Ok(file) => {
                // Why it failed stays until it can be shown.
                tile.file = Some(file);
                let Some(open) = &self.viewer.open else {
                    return;
                };
                if open.at.abs_diff(index) <= 1 {
                    self.make_full(number, index..index + 1);
                }
            }
            // Asked again when it is looked at the next time, and when the server is there again.
            Err(refusal)
                if refusal.tag == NOT_REACHED
                    && Unloaded::of(&refusal).again
                    && !refusal.is_servers_error() =>
            {
                tile.asked = false;
                tile.unreached = true;
                tile.why = None;
                // A line that died silently is given up long after the server is there again, or
                // after another took its place.
                let once_more = is_there && !tile.again;
                if once_more
                    && let Some(open) = &self.viewer.open
                    && open.at == index
                {
                    if let Some(tile) = self.tile(number, index) {
                        tile.again = true;
                    }
                    self.look_at(index);
                }
                return;
            }
            Err(refusal) => tile.why = Some(Unloaded::of(&refusal)),
        }
        // Now those beside it.
        if let Some(open) = &self.viewer.open
            && open.at == index
        {
            self.look_at(index);
        }
    }

    /// The server is there again.
    pub(super) fn viewed_reconnected(&mut self) {
        if let Some(open) = &mut self.viewer.open {
            for tile in &mut open.tiles {
                tile.again = false;
                // Those beside the shown one are got with it, or when they are looked at.
                if tile.may_come() && !tile.asking && !tile.making {
                    tile.asked = false;
                }
            }
        }
        self.view_again();
    }

    /// Gets the shown picture again that could not be got and may be now.
    pub fn view_again(&mut self) {
        let Some(open) = &mut self.viewer.open else {
            return;
        };
        let at = open.at;
        let tile = &mut open.tiles[at];
        let failed = tile.may_come() && !tile.making;
        if failed {
            // Why it failed stays until there is an answer.
            tile.asked = false;
        }
        if failed || tile.unreached {
            self.look_at(at);
        }
    }

    /// How it stands with the shown picture, which could not be got.
    pub(crate) fn viewed_stand(&self) -> Option<Stand> {
        let open = self.viewer.open.as_ref()?;
        let tile = open.tile();
        Some(Stand {
            why: Some(tile.why.clone()?),
            asked: tile.asking || tile.making,
            away: !self.is_of_web(open.of(), &open.entry().origin) && self.is_away(),
        })
    }

    /// Whether a picture is not got through the server.
    fn is_of_web(&self, beside: Option<&str>, origin: &Origin) -> bool {
        let Origin::Named { source, .. } = origin else {
            return false;
        };
        let cwd = self.folder_of(beside);
        matches!(pictures::named(source, cwd.as_deref()), Named::Web(_))
    }

    fn make_full(&mut self, number: u64, which: std::ops::Range<usize>) {
        for index in which {
            let Some(tile) = self.tile(number, index) else {
                continue;
            };
            let Some(file) = tile.file.clone() else {
                continue;
            };
            if tile.full.is_some() || tile.making {
                continue;
            }
            tile.making = true;
            let bytes = Arc::clone(&file);
            self.get_file(Source::File(file), whole, move |main, made| {
                let image = main.cached_image(Arc::clone(&bytes));
                main.seen.decoding.push(image.clone());
                let Some(tile) = main.tile(number, index) else {
                    return;
                };
                tile.making = false;
                match made.ok().and_then(|made| made.decoded) {
                    Some(decoded) => {
                        tile.why = None;
                        let mut shown = Shown::of(decoded);
                        shown.moving = Some(image.clone());
                        tile.full = Some(Full { shown, image });
                    }
                    None => tile.why = Some(Unloaded::for_good(UNREADABLE)),
                }
            });
        }
    }

    /// The bytes of a picture, from wherever it is.
    pub(super) fn picture_file(
        &mut self,
        beside: Option<&str>,
        origin: Origin,
        then: impl FnOnce(&mut Self, Result<Arc<[u8]>, Refusal>) + 'static,
    ) {
        match origin {
            Origin::Draft(bytes)
            | Origin::Hosted { bytes, .. }
            | Origin::Diagram { file: bytes, .. } => then(self, Ok(bytes)),
            Origin::Attachment(id) => {
                let call = attached::ask(&id);
                self.kept_file(Key::Attachment(id), call, then);
            }
            Origin::Named { source, .. } => self.named_file(beside, &source, then),
            Origin::Viewed { path, .. } => {
                let cwd = self.folder_of(beside).unwrap_or_default();
                let (path, relative) = viewed_file(&cwd, &path);
                self.host_file(beside, &path, relative, then);
            }
            Origin::Output { item, index } => match self.thread_of_item(beside, &item) {
                Some(thread) => {
                    let call = pictures::output_address(&thread, &item, index);
                    self.kept_file(Key::Output(item, index), call, then);
                }
                None => then(self, Err(no_file())),
            },
            // A video or a sound, never a picture.
            Origin::Tab(_) => then(self, Err(no_file())),
        }
    }

    fn named_file(
        &mut self,
        beside: Option<&str>,
        source: &str,
        then: impl FnOnce(&mut Self, Result<Arc<[u8]>, Refusal>) + 'static,
    ) {
        let cwd = self.folder_of(beside);
        match pictures::named(source, cwd.as_deref()) {
            Named::Web(address) => self.get_file(
                Source::Web(address),
                |_| None,
                move |main, file| then(main, file.map(|file| file.bytes)),
            ),
            Named::Data(bytes) => then(self, Ok(bytes.into())),
            Named::File { path, relative } => self.host_file(beside, &path, relative, then),
            Named::Blocked => then(self, Err(no_file())),
        }
    }

    fn host_file(
        &mut self,
        beside: Option<&str>,
        path: &str,
        relative: bool,
        then: impl FnOnce(&mut Self, Result<Arc<[u8]>, Refusal>) + 'static,
    ) {
        match beside.or_else(|| self.thread_id()).map(str::to_owned) {
            Some(thread) => {
                self.asked_file(pictures::file_address(&thread, path, relative), then);
            }
            None => then(self, Err(no_file())),
        }
    }

    /// One that never changes: from the shelf, or from the server and then kept there.
    fn kept_file(
        &mut self,
        key: Key,
        call: Call,
        then: impl FnOnce(&mut Self, Result<Arc<[u8]>, Refusal>) + 'static,
    ) {
        if let Some((file, _)) = self.shelf.get(&key) {
            return then(self, Ok(file));
        }
        self.asked_file(call, move |main, file| {
            if let Ok(file) = &file {
                main.shelf.put(key, file, None);
            }
            then(main, file);
        });
    }

    /// Asks where the file is, and gets it.
    fn asked_file(
        &mut self,
        call: Call,
        then: impl FnOnce(&mut Self, Result<Arc<[u8]>, Refusal>) + 'static,
    ) {
        self.call(call, move |main, answer| {
            let address = answer.and_then(|answer| {
                let address = attached::address(&answer).map(str::to_owned);
                address.ok_or_else(no_file)
            });
            match address {
                Ok(address) => main.get_file(
                    Source::Path(address),
                    |_| None,
                    move |main, file| then(main, file.map(|file| file.bytes)),
                ),
                Err(refusal) => then(main, Err(refusal)),
            }
        });
    }

    // What an answer names, in the answer.

    #[must_use]
    pub fn viewer_version(&self, beside: Option<&str>) -> u64 {
        // A row says of a picture that it is to come only where its folder is known, and the row of
        // a side chat's thread can come after what was said in it.
        let homeless = (
            self.folder_of(beside).is_none(),
            self.picture_folder(beside).is_none(),
        );
        // What is not here says so where there is no connection.
        let away = u64::from(self.is_away()) << 61;
        self.seen.version ^ away ^ (u64::from(homeless.0) << 63) ^ (u64::from(homeless.1) << 62)
    }

    /// Gets what the answer `item` names and is not here: its row is on screen, as a page's
    /// pictures are got when they are scrolled to.
    pub fn want_answer_media(&mut self, item: &str) {
        self.want_answer_media_of(None, item);
    }

    /// The same for an answer of the thread or of what stands `beside` it.
    pub fn want_answer_media_of(&mut self, beside: Option<&str>, item: &str) {
        self.want_named(beside, item, true, true);
    }

    /// Only its pictures, while it is not yet in sight: a video or a sound is got once it is.
    pub(crate) fn want_answer_pictures_of(&mut self, beside: Option<&str>, item: &str) {
        self.want_named(beside, item, true, false);
    }

    /// Only its videos and sounds, while it is still being said: they are players already, and
    /// its pictures are asked for once it has been.
    pub(crate) fn want_players_of(&mut self, beside: Option<&str>, item: &str) {
        self.want_named(beside, item, false, true);
    }

    fn want_named(&mut self, beside: Option<&str>, item: &str, pictures: bool, players: bool) {
        let Some(thread) = self.view_of(beside) else {
            return;
        };
        let item = thread.items.iter().find(|one| one.id == item);
        let Some(
            Kind::Assistant { text, .. }
            | Kind::Plan { text, .. }
            | Kind::User { text, .. }
            | Kind::SentMessage(text),
        ) = item.map(|item| &item.kind)
        else {
            return;
        };
        let cwd = self.folder_of(beside);
        for source in named_by(text) {
            if let Some(Media::Video | Media::Audio) = pictures::media(&source) {
                if players {
                    self.want_played(beside, &source, cwd.as_deref());
                }
            } else if pictures && pictured(&source, cwd.as_deref()) {
                let key = kept(beside, &source);
                let origin = Origin::Named {
                    item: String::new(),
                    source,
                };
                if !self.holds_back(beside, &key) {
                    self.want_picture(beside, key, origin);
                }
            }
        }
    }

    /// The pictures of the tool call `item`, in the order they are shown.
    #[must_use]
    pub fn tool_pictures(&self, beside: Option<&str>, item: &str) -> Vec<Entry> {
        let Some(thread) = self.view_of(beside) else {
            return Vec::new();
        };
        let item = thread.items.iter().find(|one| one.id == item);
        let item = item.filter(|item| matches!(item.kind, Kind::Tool(_)));
        item.map_or_else(Vec::new, |item| self.pictures_of(beside, item, None))
    }

    /// Gets the pictures of an open tool call.
    pub fn want_tool_media(&mut self, item: &str) {
        self.want_tool_media_of(None, item);
    }

    /// The same for a tool call of the thread or of what stands `beside` it.
    pub fn want_tool_media_of(&mut self, beside: Option<&str>, item: &str) {
        for entry in self.tool_pictures(beside, item) {
            let key = kept(beside, &tool_key(&entry.origin));
            self.want_picture(beside, key, entry.origin);
        }
    }

    fn want_picture(&mut self, beside: Option<&str>, key: String, origin: Origin) {
        self.seen.look_at(&key);
        if self.seen.answers.contains_key(&key) {
            return;
        }
        self.seen.answers.insert(key.clone(), Answer::Loading);
        self.seen.asks(&key);
        let in_words =
            matches!(&origin, Origin::Named { source, .. } if source.starts_with("data:"));
        if !in_words {
            let of = (beside.map(str::to_owned), origin.clone());
            self.seen.wanted.insert(key.clone(), of);
        }
        if let Some((path, relative)) = self.host_path(beside, &origin)
            && let Some(thread) = beside.or_else(|| self.thread_id()).map(str::to_owned)
        {
            // The file itself, got over a quicker line, serves as well as a copy.
            let whole = Key::File(thread.clone(), path.clone(), 0);
            let of = self.answer_key(&thread, &path);
            let kept = self.shelf.get(&of).or_else(|| self.shelf.get(&whole));
            let (file, revision) = kept.unzip();
            let written = Written {
                beside: beside.map(str::to_owned),
                thread,
                path,
                relative,
                mark: self.view_of(beside).and_then(pictures::written_mark),
                revision: revision.flatten(),
                own: None,
            };
            self.seen.files.insert(key.clone(), written);
            // Shown as it was last, until the server says that it is another now.
            if let Some(file) = file {
                self.keep_answer(key.clone(), Ok(file));
            }
            self.ask_written(key);
            return;
        }
        let of = self.shelf_of();
        self.picture_file(beside, origin, move |main, file| {
            // Another thread's pictures are kept now.
            if main.shelf_of() == of {
                main.keep_answer(key, file);
            }
        });
    }

    /// The path of a picture that is a file of the host, and whether it was named from the folder.
    fn host_path(&self, beside: Option<&str>, origin: &Origin) -> Option<(String, bool)> {
        match origin {
            Origin::Named { source, .. } => {
                let cwd = self.folder_of(beside);
                match pictures::named(source, cwd.as_deref()) {
                    Named::File { path, relative } => Some((path, relative)),
                    _ => None,
                }
            }
            Origin::Viewed { path, .. } => {
                let cwd = self.folder_of(beside).unwrap_or_default();
                Some(viewed_file(&cwd, path))
            }
            _ => None,
        }
    }

    /// Asks where a file of the host is now, and gets it unless the one shown is that one still
    /// (`keepUnchangedFile`).
    fn ask_written(&mut self, key: String) {
        let Some(written) = self.seen.files.get(&key) else {
            return;
        };
        let call = pictures::file_address(&written.thread, &written.path, written.relative);
        let call = self.in_answer(call);
        let of = self.answer_key(&written.thread, &written.path);
        let whole = Key::File(written.thread.clone(), written.path.clone(), 0);
        self.seen.asks(&key);
        let side = self.side_wanted();
        // Not the open thread: that one can be a draft, and this one is opened again after it.
        let kept = self.shelf_of();
        self.call(call, move |main, answer| {
            let is_here = main.shelf_of() == kept;
            let wanted = match answer {
                _ if !is_here => None,
                Ok(answer) => main.changed_file(&key, &answer),
                Err(refusal) => {
                    if refusal.tag != NOT_REACHED {
                        main.shelf.forget(&of);
                        main.shelf.forget(&whole);
                    }
                    main.keep_answer(key.clone(), Err(refusal));
                    None
                }
            };
            let Some((address, revision)) = wanted else {
                return;
            };
            main.get_file(
                Source::Path(address),
                |_| None,
                move |main, file| {
                    let file = file.map(|file| file.bytes);
                    // Without a word for its state it could not be told from the next one.
                    match &file {
                        Ok(file) if revision.is_some() => main.shelf.put(of, file, revision),
                        Ok(_) => main.shelf.forget(&of),
                        Err(_) => {}
                    }
                    if main.shelf_of() == kept {
                        let came = file.as_ref().ok().map(Arc::clone);
                        main.keep_answer(key.clone(), file);
                        if let Some(came) = came {
                            main.came_with(&key, side, &came);
                        }
                    }
                },
            );
        });
    }

    /// Where the file is to be got that the server speaks of in `answer`, and its revision. None
    /// when the one that is shown is that one.
    fn changed_file(&mut self, key: &str, answer: &Value) -> Option<(String, Option<String>)> {
        let revision = answer["fileRevision"].as_str().map(str::to_owned);
        let shown = matches!(self.seen.answers.get(key), Some(Answer::Ready(_)));
        let written = self.seen.files.get_mut(key)?;
        written.own = attached::own_size(answer);
        if shown && revision.is_some() && written.revision == revision {
            return None;
        }
        written.revision.clone_from(&revision);
        let address = attached::address(answer).map(str::to_owned);
        if address.is_none() {
            self.keep_answer(key.to_owned(), Err(no_file()));
        }
        Some((address?, revision))
    }

    fn keep_answer(&mut self, key: String, file: Result<Arc<[u8]>, Refusal>) {
        let shown = matches!(self.seen.answers.get(&key), Some(Answer::Ready(_)));
        match file {
            Ok(file) => {
                let image = self.answer_image(&key, file);
                self.seen.wanted.remove(&key);
                if shown {
                    self.seen.comes(key, image);
                } else {
                    self.seen.decoding.push(image.clone());
                    self.seen.found(&key);
                    self.seen.answers.insert(key, Answer::Ready(image));
                }
            }
            Err(refusal) => {
                let unreached = refusal.tag == NOT_REACHED;
                if unreached && let Some(written) = self.seen.files.get_mut(&key) {
                    written.revision = None;
                }
                // What is shown stays, and is asked about again on the next connection.
                if !(shown && unreached) {
                    match self.picture_missed(&key, &refusal) {
                        // Also when it is wanted the next time.
                        Missed::Later => {
                            self.seen.answers.remove(&key);
                        }
                        Missed::Again => {
                            self.seen.answers.remove(&key);
                            self.retry_picture(&key);
                        }
                        Missed::Said => {
                            self.seen.answers.insert(key, Answer::Failed);
                        }
                    }
                }
            }
        }
        self.seen.version += 1;
    }

    /// The picture under `key` did not come.
    pub(super) fn picture_missed(&mut self, key: &str, refusal: &Refusal) -> Missed {
        let why = Unloaded::of(refusal);
        if refusal.tag == NOT_REACHED && why.again {
            if !self.is_connected() {
                if let Some(lost) = self.seen.lost.get_mut(key) {
                    lost.asked = false;
                }
                self.seen.version += 1;
                return Missed::Later;
            }
            // The client gives up what has waited too long only after it has told of the connection
            // there is now (`Main::lost_before_this_connection`).
            if !refusal.is_servers_error() && self.seen.once.insert(key.to_owned()) {
                return Missed::Again;
            }
        }
        self.seen.says(key, why);
        Missed::Said
    }

    /// "Retry" in this `place` of the picture under `key`.
    pub(crate) fn try_picture(&mut self, key: &str, place: &str) {
        self.seen.set_tried(place);
        self.seen.version += 1;
        self.retry_picture(key);
    }

    /// Whether the place of the picture under `key` has "Retry" now.
    pub(crate) fn offers_picture(&self, key: &str) -> bool {
        let stand = self.picture_stand(key);
        !stand.away && stand.why.is_some_and(|why| why.again)
    }

    /// Whether that is not pressed yet.
    pub(crate) fn may_retry_picture(&self, key: &str) -> bool {
        self.offers_picture(key) && !self.picture_stand(key).asked
    }

    /// Asks for the picture under `key` once more.
    pub(crate) fn retry_picture(&mut self, key: &str) {
        if let Some(id) = key.strip_prefix(ATTACHED) {
            self.load_picture(id.to_owned());
        } else if self.seen.files.contains_key(key) {
            self.seen.answers.insert(key.to_owned(), Answer::Loading);
            self.ask_written(key.to_owned());
        } else if let Some((beside, origin)) = self.seen.wanted.get(key).cloned() {
            self.seen.answers.remove(key);
            self.want_picture(beside.as_deref(), key.to_owned(), origin);
        }
    }

    /// The pictures of the pane, when there is news or the server is there `again`. A side chat has a
    /// pane of its own, with its own pictures.
    pub(super) fn tend_pictures(&mut self, again: bool) {
        self.load_pictures();
        let stale = self.reask_written(again);
        if !again {
            return;
        }
        self.pictures_reconnected(stale);
        if (self.viewer.open.as_ref()).is_some_and(|open| open.pane == self.pane()) {
            self.viewed_reconnected();
        }
    }

    /// The server is there again: what could not be got and may be now is asked for, and so are the
    /// `stale` ones of [`Main::reask_written`]. As when they were asked for first: what is in sight
    /// in its order, as far as the line has room, and the rest of the conversation once it comes
    /// into sight. What stands beside the conversation, or in an opened step, waits for nothing.
    pub(super) fn pictures_reconnected(&mut self, stale: Vec<String>) {
        self.seen.once.clear();
        let failed = { self.seen.lost.iter() }
            .filter(|(_, lost)| lost.why.again && !lost.asked)
            .map(|(key, _)| key);
        let unasked =
            { self.seen.wanted.keys() }.filter(|key| !self.seen.answers.contains_key(*key));
        let mut again: HashSet<String> = failed.chain(unasked).cloned().collect();
        again.extend(stale);
        if again.is_empty() {
            return;
        }
        let (in_sight, far) = self.pictures_by_sight();
        for key in in_sight {
            if !again.remove(&key) {
                continue;
            }
            if self.holds_back(None, &key) {
                self.unask_picture(&key);
            } else {
                self.retry_picture(&key);
            }
        }
        for key in far {
            if again.remove(&key) {
                self.unask_picture(&key);
            }
        }
        for key in again {
            self.retry_picture(&key);
        }
    }

    /// Nobody has asked for the picture under `key`: it is got when it comes into sight, or when
    /// there is room on the line. What is said of the last time stays.
    fn unask_picture(&mut self, key: &str) {
        match key.strip_prefix(ATTACHED) {
            Some(id) => self.wait_for_picture(id),
            None => {
                self.seen.answers.remove(key);
            }
        }
        // What was got early in vain may be got so again.
        self.seen.ahead.remove(key);
        self.seen.version += 1;
    }

    /// How it stands with the picture under `key`, which is not here.
    pub(crate) fn picture_stand(&self, key: &str) -> Stand {
        let lost = self.seen.lost.get(key);
        let broken = self
            .seen
            .picture(key)
            .is_some_and(|one| one.error().is_some());
        let why = match lost {
            Some(lost) => Some(lost.why.clone()),
            None => broken.then(|| Unloaded::for_good(UNREADABLE)),
        };
        let web = { self.seen.wanted.get(key) }
            .is_some_and(|(beside, origin)| self.is_of_web(beside.as_deref(), origin));
        Stand {
            why,
            asked: lost.is_some_and(|lost| lost.asked),
            away: !web && self.is_away(),
        }
    }

    /// The agent may have written files: their pictures are asked for again. And so are, once the
    /// server is there `again`, those it could not be asked about; the ones of them that are not
    /// shown are only named, for [`Main::pictures_reconnected`].
    pub(crate) fn reask_written(&mut self, again: bool) -> Vec<String> {
        let mut unseen = Vec::new();
        if self.seen.files.is_empty() {
            return unseen;
        }
        let mut marks: HashMap<Option<String>, Option<Mark>> = HashMap::new();
        for written in self.seen.files.values() {
            if !marks.contains_key(&written.beside)
                && let Some(view) = self.view_of(written.beside.as_deref())
            {
                marks.insert(written.beside.clone(), pictures::written_mark(view));
            }
        }
        let mut stale = Vec::new();
        let Seen {
            files,
            lost,
            answers,
            ..
        } = &mut self.seen;
        for (key, written) in files {
            let Some(mark) = marks.get(&written.beside) else {
                continue;
            };
            // Of one that was here, or whose address was, the state is known, and it can still have
            // failed since.
            let failed = { lost.get(key) }.is_some_and(|lost| lost.why.again);
            if *mark != written.mark || (again && (failed || written.revision.is_none())) {
                written.mark.clone_from(mark);
                let shown = matches!(answers.get(key), Some(Answer::Ready(_)));
                if again && !shown {
                    unseen.push(key.clone());
                } else {
                    stale.push(key.clone());
                }
            }
        }
        for key in stale {
            // On its way, so that its row does not ask too.
            self.seen
                .answers
                .entry(key.clone())
                .or_insert(Answer::Loading);
            self.ask_written(key);
        }
        unseen
    }

    /// Gets the pictures of `entries` that are not here.
    pub(crate) fn want_pictures(&mut self, beside: Option<&str>, entries: &[Entry]) {
        for entry in entries {
            let key = kept(beside, &tool_key(&entry.origin));
            if !self.holds_back(beside, &key) {
                self.want_picture(beside, key, entry.origin.clone());
            }
        }
    }

    /// Asks again for those of `entries` that could not be got.
    pub(crate) fn retry_pictures(&mut self, beside: Option<&str>, entries: &[Entry]) {
        let keys = entries.iter().map(|entry| tool_key(&entry.origin));
        if self.forget_failed(beside, keys) {
            self.want_pictures(beside, entries);
        }
    }

    /// The same for a tool call's. Like [`Self::want_tool_media_of`] they wait for no room: an
    /// opened step is no row that a waiting one is found by.
    pub(crate) fn retry_tool_media(&mut self, beside: Option<&str>, item: &str) {
        let entries = self.tool_pictures(beside, item);
        let keys = entries.iter().map(|entry| tool_key(&entry.origin));
        if self.forget_failed(beside, keys) {
            self.want_tool_media_of(beside, item);
        }
    }

    /// The same for what an answer names. A picture the web app mounts anew is asked for again;
    /// it has no button for it.
    pub(crate) fn retry_answer_media(&mut self, beside: Option<&str>, item: &str) {
        let Some(thread) = self.view_of(beside) else {
            return;
        };
        let item_of = thread.items.iter().find(|one| one.id == item);
        let Some(
            Kind::Assistant { text, .. }
            | Kind::Plan { text, .. }
            | Kind::User { text, .. }
            | Kind::SentMessage(text),
        ) = item_of.map(|item| &item.kind)
        else {
            return;
        };
        let keys = named_by(text);
        if self.forget_failed(beside, keys.into_iter()) {
            self.want_answer_media_of(beside, item);
        }
    }

    fn forget_failed(&mut self, beside: Option<&str>, keys: impl Iterator<Item = String>) -> bool {
        let mut forgot = false;
        for key in keys {
            let key = kept(beside, &key);
            if self.seen.failed(&key) {
                self.seen.answers.remove(&key);
                forgot = true;
            }
        }
        if forgot {
            self.seen.version += 1;
        }
        forgot
    }

    /// Opens one of `entries` over the window, to go through only those.
    pub(crate) fn open_among(&mut self, beside: Option<&str>, entries: Vec<Entry>, at: usize) {
        if at < entries.len() {
            self.open_viewer(beside.map(str::to_owned), entries, at);
        }
    }

    fn want_played(&mut self, beside: Option<&str>, source: &str, cwd: Option<&str>) {
        let key = kept(beside, source);
        if self.seen.played.contains_key(&key) || self.seen.players.is_lost(&key) {
            return;
        }
        let Some(thread) = beside.or_else(|| self.thread_id()).map(str::to_owned) else {
            return;
        };
        let media = pictures::media(source).unwrap_or(Media::Video);
        match pictures::named(source, cwd) {
            Named::Web(address) => {
                self.player_at_address(&key, media, &address);
                self.seen.played.insert(key, Some(address));
                self.seen.version += 1;
            }
            Named::File { path, relative } => {
                let call = pictures::file_address(&thread, &path, relative);
                self.play_from(key, media, call);
            }
            Named::Data(_) | Named::Blocked => {}
        }
    }

    /// The same for a video or a sound that was sent with a message.
    pub fn want_attached_media(&mut self, id: &str, media: Media) {
        let key = attached_key(id);
        if !self.seen.played.contains_key(&key) && !self.seen.players.is_lost(&key) {
            self.play_from(key, media, attached::ask(id));
        }
    }

    /// Has `address` opened in the system's program, if the server there is still the session's.
    ///
    /// Left open: that program connects by itself, with no check, and may connect again while it
    /// plays. A network that changes after the check gives another server the signed address, which
    /// lets it name and read this one file where it is the same server's.
    pub(crate) fn open_media(&mut self, address: String) {
        self.get_file(
            Source::Reach,
            |_| None,
            move |main, answer| match answer {
                Ok(_) => main.seen.opening = Some(address),
                Err(refusal) => {
                    main.notify(Notice::error(refusal.text));
                }
            },
        );
    }

    pub(crate) fn take_media_to_open(&mut self) -> Option<String> {
        self.seen.opening.take()
    }

    /// Asks where `key` is played from.
    pub(super) fn play_from(&mut self, key: String, media: Media, call: Call) {
        self.player_asked(&key, media, &call);
        let asked = call.clone();
        self.seen.played.insert(key.clone(), None);
        let origin = self.origin.clone();
        let of = self.shelf_of();
        self.call(call, move |main, answer| {
            // Another thread is open now, or its tab has gone.
            if main.shelf_of() != of || main.seen.is_placed(&key).is_none() {
                return;
            }
            let address = answer.ok();
            match address.as_ref().and_then(attached::address) {
                Some(path) => {
                    if let Some(answer) = &address {
                        main.seen.players.keep_revision(&key, answer);
                    }
                    let address = format!("{}{path}", origin.trim_end_matches('/'));
                    main.player_at_path(&key, path);
                    main.seen.played.insert(key, Some(address));
                }
                // Its card says so, and has the button that asks again.
                None => {
                    main.seen.played.remove(&key);
                    main.refuse_player(&key, media, asked);
                }
            }
            main.seen.version += 1;
        });
    }

    /// True when a picture was decoded since this was last asked.
    pub(crate) fn answer_pictures_arrived(&mut self) -> bool {
        let before = self.seen.decoding.len();
        self.seen.decoding.retain(|image| !image.is_ready());
        let arrived = self.seen.decoding.len() < before;
        let frames = self.frames_arrived();
        if arrived {
            let coming = std::mem::take(&mut self.seen.coming);
            for (key, image) in coming {
                if image.is_ready() {
                    self.seen.answers.insert(key, Answer::Ready(image));
                } else {
                    self.seen.coming.push((key, image));
                }
            }
            self.seen.version += 1;
            self.learn_pictures();
        }
        arrived || frames
    }

    pub(super) fn await_frames(&mut self, image: Image) {
        self.seen.moving.push(image);
    }

    fn frames_arrived(&mut self) -> bool {
        let before = self.seen.moving.len();
        self.seen.moving.retain(|image| !image.is_ready());
        let arrived = self.seen.moving.len() < before;
        if arrived {
            self.pictures_changed();
        }
        arrived
    }

    /// Another thread is open in the pane: its pictures are forgotten, they are large.
    pub(super) fn forget_viewed(&mut self) {
        let pane = self.pane();
        if (self.viewer.open.as_ref()).is_some_and(|open| open.pane == pane) {
            self.viewer.open = None;
        }
        self.seen.answers.clear();
        self.seen.lost.clear();
        self.seen.once.clear();
        self.seen.tried = None;
        self.seen.wanted.clear();
        self.seen.played.clear();
        self.seen.players.clear();
        self.seen.decoding.clear();
        self.seen.moving.clear();
        self.seen.files.clear();
        self.seen.rooms.clear();
        self.seen.coming.clear();
        self.seen.whole.clear();
        self.seen.ahead.clear();
        self.seen.held.clear();
        self.seen.scrolled = ahead::Scrolled::default();
        self.seen.first = None;
    }

    // What is done with the shown one.

    /// Adds the shown picture to the message being written (`AttachPreviewFileButton`).
    pub fn attach_viewed(&mut self) {
        let Some(open) = &self.viewer.open else {
            return;
        };
        let Some(file) = open.tile().file.clone() else {
            return;
        };
        let name = attached_name(&open.entry().file_name(), &file);
        if let Some(picture) = Picture::new(&name, file.to_vec()) {
            let count = |main: &Self| {
                let coming = main.thread_id().map_or(0, |id| main.pictures_coming(id));
                main.pictures().len() + coming
            };
            let before = count(self);
            self.attach(picture);
            if count(self) > before {
                self.notify(Notice::success("Added to chat").text(name));
            }
        } else {
            let before = self.files().len();
            self.attach_file(&name, file.to_vec());
            if self.files().len() > before {
                self.notify(Notice::success("Added to chat").text(name));
            }
        }
    }

    /// The name the shown picture is saved under, with its bytes.
    #[must_use]
    pub fn saved_picture(&self) -> Option<(String, Arc<[u8]>)> {
        let open = self.viewer.open.as_ref()?;
        let file = open.tile().file.clone()?;
        Some((attached_name(&open.entry().file_name(), &file), file))
    }

    /// Writes the picture where the dialog said, over the file the person gave up there.
    pub fn save_picture_to(&mut self, path: &std::path::Path, bytes: Arc<[u8]>) {
        let failed = |why: &str| Notice::error("Could not save image").text(why);
        let name = path.file_name().and_then(|name| name.to_str());
        let (Some(folder), Some(name)) = (path.parent(), name) else {
            self.notify(failed("That is no name for a file."));
            return;
        };
        let (folder, name): (PathBuf, String) = (folder.to_owned(), name.to_owned());
        self.save_as_answered(folder, name, bytes, move |main, saved| match saved {
            Ok(path) => {
                let path = path.as_str().unwrap_or_default();
                main.notify(Notice::success("File downloaded").text(path));
            }
            Err(refusal) => {
                main.notify(failed(&refusal.text));
            }
        });
    }
}

/// The file a tool says it looked at: a literal path, not a destination of Markdown.
pub(super) fn viewed_file(cwd: &str, path: &str) -> (String, bool) {
    let path = path.strip_prefix("file://").unwrap_or(path);
    let relative = !path.starts_with('/');
    let path = talia_native_client::file_tools::absolute(cwd, path);
    (path, relative)
}

/// The pictures among what a message carries.
fn attached_pictures(stored: &[Value]) -> impl Iterator<Item = Entry> {
    let attached = attached::attached(stored).into_iter();
    attached.filter(|one| one.picture).map(|one| Entry {
        origin: Origin::Attachment(one.id),
        name: one.name,
    })
}

pub(super) fn no_file() -> Refusal {
    Refusal {
        tag: String::new(),
        text: "The file is unavailable.".to_owned(),
    }
}

/// The picture's name with an ending that fits its bytes, as a file's name.
pub(super) fn attached_name(name: &str, file: &[u8]) -> String {
    let name: String = (name.chars())
        .map(|c| if "/\\:".contains(c) { '-' } else { c })
        .collect();
    let ending = match file {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, 0xFF, ..] => "jpg",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "webp",
        _ => "svg",
    };
    if pictures::media(&name) == Some(Media::Picture) {
        name
    } else {
        format!("{name}.{ending}")
    }
}
