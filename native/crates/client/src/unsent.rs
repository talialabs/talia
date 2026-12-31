//! What a person has written and not sent, on disk, so that a quit, a crash or an update loses
//! none of it: `composerDraftStore.ts` of the web app.
//!
//! All of the app's reading, writing and deleting of it is here. In the app's folder,
//! `servers/<server>/drafts/` holds one JSON file for each thread, and the bytes of the attached pictures
//! and files in files of their own, so that typing rewrites only the words. Every file is its
//! owner's alone and is written whole and then renamed. A file that cannot be read loses only
//! itself. Nothing grows old: it goes when it is sent or thrown away, with its thread, or with its
//! server ([`Store::forget_unsent`]).

use std::collections::{HashMap, HashSet};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize as _;
use serde_json::{Map, Value, json};

use crate::browser_draw::drawn;
use crate::places::files::{File, Upload};
use crate::requests::Answer;
use crate::review::Record;
use crate::send::Picture;
use crate::store::Store;
use crate::threads::Ref;
use crate::time::Millis;

/// The most the pictures and files of one server's drafts take on disk. What is past it stays in
/// the app and is not written.
pub const MOST_BYTES: usize = 100 * 1024 * 1024;

/// What one thread has that the server has not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unsent {
    pub thread: String,
    /// What stands in the message field.
    pub written: Message,
    /// The server may have some of it already.
    pub unsure: bool,
    /// The model and the access mode chosen for the next message.
    pub model: Option<Value>,
    pub access: Option<String>,
    /// The thread is a new one, which the server may not have.
    pub new: Option<New>,
    /// The new thread was asked for with this and the server has not answered.
    pub asked: Option<Message>,
    /// Messages on their way, which the server has not taken yet.
    pub sending: Vec<Message>,
    /// The records of what any of these words have a link to.
    pub records: Vec<Value>,
    /// The record of the answer that the written words reply to.
    pub reply: Option<Value>,
    /// The comments on a diff that the words of these messages link to.
    pub comments: Vec<Record>,
    /// Put aside at this time, to be taken up in any thread: then `thread` is only its name.
    pub stashed: Option<Millis>,
    /// A queued message that was being written anew.
    pub editing: Option<Editing>,
    /// Half the answers to questions that wait.
    pub answering: Vec<Answering>,
}

/// What was chosen and typed for a question that waits, and not sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answering {
    pub request: String,
    /// Which of its questions was in front.
    pub index: usize,
    /// By the id of each question, in their order.
    pub answers: Vec<(String, Answer)>,
    /// The tasks that waited for it, where it is something the user has to do.
    pub waited: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Editing {
    pub run: String,
    /// What it said when it was taken up.
    pub original: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub text: String,
    pub pictures: Vec<Picture>,
    pub files: Vec<File>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct New {
    pub project: String,
    /// A new worktree, or the folder itself; unsaid, the settings say.
    pub worktree: Option<bool>,
    /// What a new worktree starts from, where the user said.
    pub base: Option<Ref>,
    /// The worktree of an earlier thread that it takes.
    pub held: Option<String>,
    pub from_origin: Option<bool>,
    /// The address and the branch of the pull request that was checked out for it.
    pub checkout: Option<(String, String)>,
    /// The model of the thread that was open when it was begun.
    pub carried: Option<Value>,
    /// The model that came along from another machine.
    pub brought: Option<Value>,
    /// Of the new threads, the later one has the greater number.
    pub begun: u64,
    /// The group it was begun in.
    pub group: Option<crate::thread_groups::Group>,
}

impl Message {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.pictures.is_empty() && self.files.is_empty()
    }

    fn bytes(&self) -> impl Iterator<Item = &Arc<[u8]>> {
        let pictures = self.pictures.iter().map(|picture| &picture.bytes);
        pictures.chain(self.files.iter().map(|file| &file.bytes))
    }
}

impl Unsent {
    /// Nothing that is worth a file. A new thread nobody has written in is as good as none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.written.is_empty()
            && self.model.is_none()
            && self.access.is_none()
            && self.asked.is_none()
            && self.sending.is_empty()
            && self.editing.is_none()
            && self.answering.is_empty()
            && self.reply.is_none()
    }

    fn messages(&self) -> impl Iterator<Item = &Message> {
        std::iter::once(&self.written)
            .chain(&self.asked)
            .chain(&self.sending)
    }
}

/// Whether some of the pictures and files are too much to be written.
#[must_use]
pub fn over_limit(all: &[Unsent]) -> bool {
    let mut seen = HashSet::new();
    let each = all.iter().flat_map(Unsent::messages);
    let bytes: usize = each
        .flat_map(Message::bytes)
        .filter(|bytes| seen.insert(bytes.as_ptr()))
        .map(|bytes| bytes.len())
        .sum();
    bytes > MOST_BYTES
}

/// FNV-1a: a name for a file, from what is in it.
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The name of the file that keeps what is written for `thread`.
#[must_use]
pub fn file_name(thread: &str) -> String {
    format!("{:016x}.json", hash(thread.as_bytes()))
}

/// The folder of one server's drafts. What else is kept for the server is beside it.
pub(crate) fn server_folder(store: &Store, server: &str) -> PathBuf {
    // The id comes from the server: only a plain one is a folder's name as it is.
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    let name = if (1..=64).contains(&server.len()) && server.bytes().all(plain) {
        server.to_owned()
    } else {
        format!("{:016x}", hash(server.as_bytes()))
    };
    store.folder().join("servers").join(name).join("drafts")
}

impl Store {
    /// Throws away what was written for a server that is removed.
    ///
    /// # Errors
    /// When it is there and cannot be removed.
    pub fn forget_unsent(&self, server: &str) -> io::Result<()> {
        let folder = server_folder(self, server);
        match std::fs::remove_dir_all(&folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        // What waited for it goes with it.
        let _ = std::fs::remove_file(folder.with_file_name("queued.json"));
        // The server's own folder goes too, unless something else is in it.
        if let Some(server) = folder.parent() {
            let _ = std::fs::remove_dir(server);
        }
        Ok(())
    }
}

/// The files of one server's drafts.
pub struct Shelf {
    folder: PathBuf,
    /// The drafts' files this app has read or written, with what is in them. Only these are
    /// removed.
    written: HashMap<String, String>,
    /// The files of bytes this app has read or written.
    stored: HashSet<String>,
    /// Their names, so that bytes are hashed once.
    named: Vec<(Arc<[u8]>, String)>,
    /// What did not come back when the drafts were read.
    lost: Lost,
    /// And that of each file, by its name.
    gone: HashMap<String, Lost>,
}

/// What of the drafts could not be read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lost {
    /// How many whole drafts.
    pub drafts: usize,
    /// How many pictures and files of the drafts that are there.
    pub parts: usize,
}

impl Shelf {
    /// Opens the drafts of a server, by the id the server gives itself, and reads them.
    #[must_use]
    pub fn open(store: &Store, server: &str) -> (Self, Vec<Unsent>) {
        let mut shelf = Self {
            folder: server_folder(store, server),
            written: HashMap::new(),
            stored: HashSet::new(),
            named: Vec::new(),
            lost: Lost::default(),
            gone: HashMap::new(),
        };
        let mut all = Vec::new();
        let mut blobs = Vec::new();
        let mut broken = false;
        let entries = std::fs::read_dir(&shelf.folder).into_iter().flatten();
        for name in entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok()) {
            if name.ends_with(".new") {
                // A write that was cut off, by a crash or a full disk.
                let _ = std::fs::remove_file(shelf.folder.join(&name));
            } else if name.ends_with(".blob") {
                blobs.push(name);
            } else if name.ends_with(".bad") {
                // A file set aside may still name some.
                broken = true;
            } else if name.ends_with(".json") {
                let text = std::fs::read_to_string(shelf.folder.join(&name)).ok();
                let parts = shelf.lost.parts;
                match text.as_deref().and_then(|text| shelf.read(text)) {
                    Some(draft) => {
                        let text = text.unwrap_or_default();
                        if shelf.lost.parts > parts {
                            // The file is written anew without what is gone: as it was, it stays
                            // for the person.
                            broken = true;
                            let _ = shelf.keep_aside(&name, &text);
                            let gone = Lost {
                                drafts: 0,
                                parts: shelf.lost.parts - parts,
                            };
                            shelf.gone.insert(name.clone(), gone);
                        }
                        shelf.written.insert(name, text);
                        all.push(draft);
                    }
                    None => {
                        broken = true;
                        shelf.lost.drafts += 1;
                        let gone = Lost {
                            drafts: 1,
                            parts: 0,
                        };
                        shelf.gone.insert(name.clone(), gone);
                        // Half a file is set aside at once. One that cannot be opened, or is of
                        // a later version, stays where it is until the thread's next draft.
                        let damaged = text
                            .as_deref()
                            .is_some_and(|text| serde_json::from_str::<Value>(text).is_err());
                        if damaged {
                            // With no name free it stays where it is.
                            let file = shelf.folder.join(&name);
                            let _ = aside(&file).and_then(|aside| std::fs::rename(&file, aside));
                        }
                    }
                }
            }
        }
        // Left by a write that was cut off. A broken file may still name some, so then they stay.
        if !broken {
            for name in blobs.iter().filter(|name| !shelf.stored.contains(*name)) {
                let _ = std::fs::remove_file(shelf.folder.join(name));
            }
        }
        all.sort_by(|one, other| one.thread.cmp(&other.thread));
        (shelf, all)
    }

    /// What could not be read when the drafts were opened.
    #[must_use]
    pub fn lost(&self) -> Lost {
        self.lost
    }

    /// What could not be read of each file, by its name ([`file_name`]): a file that cannot be
    /// read does not say whose it was.
    #[must_use]
    pub fn gone(&self) -> &HashMap<String, Lost> {
        &self.gone
    }

    /// Sets a copy of the file `name`, which says `text`, aside.
    fn keep_aside(&self, name: &str, text: &str) -> io::Result<()> {
        let last = self.folder.join(format!("{name}.bad"));
        // The same file read again at the next start is there already.
        if std::fs::read_to_string(last).is_ok_and(|kept| kept == text) {
            return Ok(());
        }
        let aside = aside(&self.folder.join(name))?;
        let aside = aside.file_name().and_then(|name| name.to_str());
        write_private(&self.folder, aside.unwrap_or(name), text.as_bytes())
    }

    /// Makes the files say what `all` says: removes what is gone and writes what changed. A full
    /// disk does not keep what was sent: removing comes first, and each thread is written by
    /// itself.
    ///
    /// # Errors
    /// The first file that could not be written or removed. What was there before of a thread that
    /// could not be written is still there.
    pub fn keep(&mut self, all: &[Unsent]) -> io::Result<()> {
        let all: Vec<(String, &Unsent)> = { all.iter() }
            .filter(|draft| !draft.is_empty())
            .map(|draft| (file_name(&draft.thread), draft))
            .collect();
        let mut failed = None;
        let wanted: HashSet<&str> = all.iter().map(|(name, _)| name.as_str()).collect();
        let folder = &self.folder;
        self.written.retain(|name, _| {
            if wanted.contains(name.as_str()) {
                return true;
            }
            let removed = remove(&folder.join(name));
            let stays = removed.is_err();
            failed = failed.take().or(removed.err());
            stays
        });
        let mut referred = HashSet::new();
        let mut taken = 0;
        for (name, draft) in all {
            if let Err(error) = self.keep_one(name, draft, &mut referred, &mut taken) {
                failed.get_or_insert(error);
            }
        }
        if let Some(error) = failed {
            // A file that stayed as it was may name bytes, so none goes now.
            self.stored.extend(referred);
            return Err(error);
        }
        // Only now, when no file names them any more.
        for name in self.stored.difference(&referred) {
            remove(&self.folder.join(name))?;
        }
        self.stored = referred;
        self.named.retain(|(_, name)| self.stored.contains(name));
        Ok(())
    }

    fn keep_one(
        &mut self,
        name: String,
        draft: &Unsent,
        referred: &mut HashSet<String>,
        taken: &mut usize,
    ) -> io::Result<()> {
        let value = self.write(draft, referred, taken)?;
        let text = talia_json::stringify(&value);
        if self.written.get(&name) != Some(&text) {
            let file = self.folder.join(&name);
            // What stands there and was never read, as a half-written file or one of a later
            // version, is set aside for the person and not written over.
            if !self.written.contains_key(&name) && file.is_file() {
                std::fs::rename(&file, aside(&file)?)?;
            }
            write_private(&self.folder, &name, text.as_bytes())?;
            self.written.insert(name, text);
        }
        Ok(())
    }

    /// Writes the bytes of a picture or a file unless they are there, and gives their name. None
    /// when there is no room.
    fn blob(
        &mut self,
        bytes: &Arc<[u8]>,
        referred: &mut HashSet<String>,
        taken: &mut usize,
    ) -> io::Result<Option<String>> {
        let known = self.named.iter().find(|(of, _)| Arc::ptr_eq(of, bytes));
        let name = match known {
            Some((_, name)) => name.clone(),
            None => format!("{:016x}-{}.blob", hash(bytes), bytes.len()),
        };
        if !referred.contains(&name) {
            if *taken + bytes.len() > MOST_BYTES {
                return Ok(None);
            }
            *taken += bytes.len();
        }
        if !self.stored.contains(&name) && !referred.contains(&name) {
            write_private(&self.folder, &name, bytes)?;
        }
        if known.is_none() {
            self.named.push((Arc::clone(bytes), name.clone()));
        }
        referred.insert(name.clone());
        Ok(Some(name))
    }

    fn write(
        &mut self,
        draft: &Unsent,
        referred: &mut HashSet<String>,
        taken: &mut usize,
    ) -> io::Result<Value> {
        let mut value = self.message(&draft.written, referred, taken)?;
        value.insert("version".into(), 1.into());
        value.insert("thread".into(), draft.thread.clone().into());
        if let Some(model) = &draft.model {
            value.insert("model".into(), model.clone());
        }
        if let Some(access) = &draft.access {
            value.insert("access".into(), access.clone().into());
        }
        if let Some(new) = &draft.new {
            let new = json!({
                "project": new.project,
                "worktree": new.worktree,
                "base": new.base.as_ref().map(ref_value),
                "held": new.held,
                "fromOrigin": new.from_origin,
                "checkout": new.checkout,
                "carried": new.carried,
                "brought": new.brought,
                "begun": new.begun,
                "group": new.group,
            });
            value.insert("new".into(), new);
        }
        if let Some(asked) = &draft.asked {
            let asked = self.message(asked, referred, taken)?;
            value.insert("asked".into(), asked.into());
        }
        if !draft.sending.is_empty() {
            let mut sending = Vec::new();
            for message in &draft.sending {
                sending.push(Value::from(self.message(message, referred, taken)?));
            }
            value.insert("sending".into(), sending.into());
        }
        if !draft.records.is_empty() {
            value.insert("records".into(), draft.records.clone().into());
        }
        if let Some(reply) = &draft.reply {
            value.insert("reply".into(), reply.clone());
        }
        if !draft.comments.is_empty() {
            let comments = serde_json::to_value(&draft.comments)?;
            value.insert("comments".into(), comments);
        }
        if draft.unsure {
            value.insert("unsure".into(), true.into());
        }
        if let Some(at) = draft.stashed {
            value.insert("stashed".into(), at.into());
        }
        if let Some(edit) = &draft.editing {
            let edit = json!({"run": edit.run, "original": edit.original, "text": edit.text});
            value.insert("editing".into(), edit);
        }
        if !draft.answering.is_empty() {
            let answering = draft.answering.iter().map(|one| {
                let answers = one.answers.iter().map(|(question, answer)| {
                    json!({
                        "question": question,
                        "selected": answer.selected,
                        "custom": answer.custom,
                    })
                });
                json!({
                    "request": one.request,
                    "index": one.index,
                    "answers": answers.collect::<Vec<_>>(),
                    "waited": one.waited,
                })
            });
            value.insert("answering".into(), answering.collect());
        }
        Ok(value.into())
    }

    fn message(
        &mut self,
        message: &Message,
        referred: &mut HashSet<String>,
        taken: &mut usize,
    ) -> io::Result<Map<String, Value>> {
        let mut value = Map::new();
        value.insert("text".into(), message.text.clone().into());
        let mut pictures = Vec::new();
        for picture in &message.pictures {
            if let Some(blob) = self.blob(&picture.bytes, referred, taken)? {
                let mut one = json!({"tag": picture.id, "name": picture.name, "blob": blob});
                if let Some(source) = &picture.source {
                    one["source"] = source.as_ref().clone();
                }
                pictures.push(one);
            }
        }
        if !pictures.is_empty() {
            value.insert("pictures".into(), pictures.into());
        }
        let mut files = Vec::new();
        for file in &message.files {
            let blob = self.blob(&file.bytes, referred, taken)?;
            // What the server has goes by its id; the rest is nothing without its bytes.
            let id = match &file.upload {
                Upload::Done(id) => Some(id),
                Upload::UnderWay | Upload::Failed(_) => None,
            };
            if blob.is_some() || id.is_some() {
                let stored = file.stored;
                let mut one = json!({"name": file.name, "blob": blob, "id": id, "stored": stored});
                one["tag"] = file.id.clone().into();
                files.push(one);
            }
        }
        if !files.is_empty() {
            value.insert("files".into(), files.into());
        }
        Ok(value)
    }

    fn read(&mut self, text: &str) -> Option<Unsent> {
        let value: Value = serde_json::from_str(text).ok()?;
        if value["version"] != 1 {
            return None;
        }
        let text_of = |value: &Value| value.as_str().map(str::to_owned);
        let some = |value: &Value| (!value.is_null()).then(|| value.clone());
        let new = value.get("new").map(|new| {
            Some(New {
                project: text_of(&new["project"])?,
                worktree: new["worktree"].as_bool(),
                base: read_ref(&new["base"]),
                held: text_of(&new["held"]),
                from_origin: new["fromOrigin"].as_bool(),
                checkout: serde_json::from_value(new["checkout"].clone()).unwrap_or_default(),
                carried: some(&new["carried"]),
                brought: match &new["brought"] {
                    // It once was the model and the access. Nobody had picked that access, so it is
                    // left out and the thread's machine says its own.
                    Value::Array(both) => both.first().and_then(some),
                    model => some(model),
                },
                begun: new["begun"].as_u64().unwrap_or_default(),
                group: serde_json::from_value(new["group"].clone()).unwrap_or_default(),
            })
        });
        let asked = value.get("asked").map(|asked| self.read_message(asked));
        let sending = value["sending"].as_array().into_iter().flatten();
        Some(Unsent {
            thread: text_of(&value["thread"])?,
            written: self.read_message(&value),
            unsure: value["unsure"] == true,
            model: some(&value["model"]),
            access: text_of(&value["access"]),
            new: match new {
                Some(new) => Some(new?),
                None => None,
            },
            asked,
            sending: sending.map(|one| self.read_message(one)).collect(),
            records: value["records"].as_array().cloned().unwrap_or_default(),
            reply: some(&value["reply"]),
            comments: { value["comments"].as_array().into_iter().flatten() }
                .filter_map(|one| Record::deserialize(one).ok())
                .collect(),
            stashed: value["stashed"].as_i64(),
            editing: value.get("editing").and_then(|edit| {
                Some(Editing {
                    run: text_of(&edit["run"])?,
                    original: text_of(&edit["original"])?,
                    text: text_of(&edit["text"])?,
                })
            }),
            answering: { value["answering"].as_array().into_iter().flatten() }
                .filter_map(read_answering)
                .collect(),
        })
    }

    fn read_blob(&mut self, name: &Value) -> Option<Arc<[u8]>> {
        // Only a name this module makes is opened.
        let name = name.as_str().filter(|name| {
            let stem = name.strip_suffix(".blob");
            stem.is_some_and(|stem| stem.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        })?;
        if let Some((bytes, _)) = self.named.iter().find(|(_, of)| of == name) {
            return Some(Arc::clone(bytes));
        }
        let bytes: Arc<[u8]> = std::fs::read(self.folder.join(name)).ok()?.into();
        self.stored.insert(name.to_owned());
        self.named.push((Arc::clone(&bytes), name.to_owned()));
        Some(bytes)
    }

    fn read_message(&mut self, value: &Value) -> Message {
        let mut pictures = Vec::new();
        for picture in value["pictures"].as_array().into_iter().flatten() {
            let name = picture["name"].as_str().unwrap_or_default();
            let Some(bytes) = self.read_blob(&picture["blob"]) else {
                self.lost.parts += 1;
                continue;
            };
            let Some(mut read) = Picture::new(name, bytes.to_vec()) else {
                // What is no picture is left on the disk, not removed with the next write.
                if let Some(name) = picture["blob"].as_str() {
                    self.stored.remove(name);
                }
                self.lost.parts += 1;
                continue;
            };
            let source = picture.get("source").filter(|source| source.is_object());
            read.source = source.map(|source| Arc::new(source.clone()));
            // Drafts of an app that had no such ids still name a drawing's picture.
            let id = picture["tag"].as_str().or_else(|| drawn(name));
            read.id = id.unwrap_or_default().to_owned();
            // The same bytes under the name they have on disk.
            if let Some(slot) = self
                .named
                .iter_mut()
                .find(|(of, _)| Arc::ptr_eq(of, &bytes))
            {
                slot.0 = Arc::clone(&read.bytes);
            }
            pictures.push(read);
        }
        let mut files = Vec::new();
        for file in value["files"].as_array().into_iter().flatten() {
            let name = file["name"].as_str().unwrap_or_default();
            let bytes = self.read_blob(&file["blob"]);
            let id = file["id"].as_str();
            if bytes.is_none() && id.is_none() {
                self.lost.parts += 1;
                continue;
            }
            let mut read = File::new(0, name, Vec::new());
            read.bytes = bytes.unwrap_or_default();
            read.upload = match id {
                Some(id) => Upload::Done(id.to_owned()),
                None => Upload::UnderWay,
            };
            read.stored = file["stored"].as_i64();
            read.id = file["tag"].as_str().unwrap_or_default().to_owned();
            files.push(read);
        }
        Message {
            text: value["text"].as_str().unwrap_or_default().to_owned(),
            pictures,
            files,
        }
    }
}

fn read_answering(value: &Value) -> Option<Answering> {
    let answers = value["answers"].as_array()?.iter().filter_map(|one| {
        let selected = one["selected"].as_array().into_iter().flatten();
        let answer = Answer {
            selected: { selected.filter_map(Value::as_str) }
                .map(str::to_owned)
                .collect(),
            custom: one["custom"].as_str()?.to_owned(),
        };
        Some((one["question"].as_str()?.to_owned(), answer))
    });
    // An older version did not write it.
    let waited = value["waited"].as_array().into_iter().flatten();
    let waited = waited.filter_map(Value::as_str).map(str::to_owned);
    Some(Answering {
        request: value["request"].as_str()?.to_owned(),
        index: usize::try_from(value["index"].as_u64()?).ok()?,
        answers: answers.collect(),
        waited: waited.collect(),
    })
}

fn remove(file: &Path) -> io::Result<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The names a copy of `file` may be set aside under.
pub(crate) fn asides(file: &Path) -> impl Iterator<Item = PathBuf> {
    let ending = |end: &str| {
        let mut name = file.as_os_str().to_owned();
        name.push(end);
        PathBuf::from(name)
    };
    let first = ending(".bad");
    let later: Vec<PathBuf> = (2..100).map(|n| ending(&format!(".{n}.bad"))).collect();
    std::iter::once(first).chain(later)
}

/// Where `file` goes when it is set aside: one set aside before stays.
///
/// # Errors
/// When every name is taken.
pub(crate) fn aside(file: &Path) -> io::Result<PathBuf> {
    let free = asides(file).find(|path| !path.exists());
    free.ok_or_else(|| io::Error::other("No name is free to set the file aside under."))
}

/// Written whole beside the file, then renamed over it; its owner alone can read it.
pub(crate) fn write_private(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)?;
    let new = folder.join(format!("{name}.new"));
    // Left by a write that was cut off; its mode would stay as it is.
    remove(&new)?;
    let mut options = std::fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(new, folder.join(name))
}

/// Of a chosen ref what choosing it said; the rest of it is git's to say anew.
fn ref_value(one: &Ref) -> Value {
    json!({
        "name": one.name,
        "remote": one.remote,
        "remoteName": one.remote_name,
        "worktree": one.worktree,
    })
}

fn read_ref(value: &Value) -> Option<Ref> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    Some(Ref {
        name: text(&value["name"])?,
        remote: value["remote"] == true,
        remote_name: text(&value["remoteName"]),
        worktree: text(&value["worktree"]),
        ..Ref::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(name: &str, last: u8) -> Picture {
        Picture::new(name, vec![0x89, b'P', b'N', b'G', last]).unwrap()
    }

    fn draft(thread: &str, text: &str, pictures: Vec<Picture>) -> Unsent {
        Unsent {
            thread: thread.into(),
            written: Message {
                text: text.into(),
                pictures,
                files: Vec::new(),
            },
            ..Unsent::default()
        }
    }

    fn files(folder: &Path, ending: &str) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(folder).into_iter().flatten();
        let paths = entries.map(|entry| entry.unwrap().path());
        paths
            .filter(|path| path.to_string_lossy().ends_with(ending))
            .collect()
    }

    fn folder_of(store: &Store) -> PathBuf {
        server_folder(store, "a server")
    }

    #[test]
    fn everything_comes_back_and_what_goes_is_removed() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let (mut shelf, found) = Shelf::open(&store, "a server");
        assert_eq!(found, []);

        let mut file = File::new(0, "tides.txt", b"high at seven".to_vec());
        file.upload = Upload::Done("file-1".into());
        file.stored = Some(1_700_000_000_000);
        let mut shot = picture("a.png", 1);
        shot.source = Some(Arc::new(
            json!({"kind": "snap-shot", "windowTitle": "Notes"}),
        ));
        let mut one = draft("one", "about the lamp", vec![shot]);
        one.written.files.push(file);
        one.model = Some(json!({"instanceId": "claude", "model": "opus"}));
        one.access = Some("full-access".into());
        one.editing = Some(Editing {
            run: "run".into(),
            original: "as it was".into(),
            text: "written anew".into(),
        });
        let chosen = Answer {
            selected: vec!["Fog".into()],
            custom: "and the \"west\" one".into(),
        };
        one.answering.push(Answering {
            request: "which".into(),
            index: 1,
            answers: vec![
                ("station".into(), chosen),
                ("time".into(), Answer::default()),
            ],
            waited: vec!["phone".into(), "tablet".into()],
        });
        one.comments.push(Record {
            context_id: "review-comment_c1".into(),
            text: "Why here?".into(),
            start_index: 3,
            ..Record::default()
        });
        let two = Unsent {
            thread: "two".into(),
            new: Some(New {
                project: "talia".into(),
                worktree: Some(true),
                base: Some(Ref {
                    name: "origin/main".into(),
                    remote: true,
                    remote_name: Some("origin".into()),
                    ..Ref::default()
                }),
                held: Some("/work/lamp".into()),
                from_origin: Some(false),
                checkout: Some(("https://github.com/a/b/pull/7".into(), "lamp".into())),
                carried: None,
                brought: Some(serde_json::json!({"instanceId": "claudeAgent", "model": "lamp"})),
                begun: 2,
                group: None,
            }),
            asked: Some(one.written.clone()),
            sending: vec![draft("", "on its way", Vec::new()).written],
            records: vec![serde_json::json!({"contextId": "terminal_a", "text": "seen"})],
            ..Unsent::default()
        };
        // Put aside, in no thread.
        let aside = Unsent {
            stashed: Some(1_000),
            ..draft("stash-1", "later", vec![picture("b.png", 2)])
        };
        let empty = draft("three", "", Vec::new());
        let all = vec![one.clone(), two.clone(), aside.clone(), empty];
        shelf.keep(&all).unwrap();
        shelf.keep(&all).unwrap();

        let (mut again, found) = Shelf::open(&store, "a server");
        assert_eq!(found, [one.clone(), aside, two.clone()]);
        // Another server sees none of it, and no id leads out of the folder.
        assert_eq!(Shelf::open(&store, "another").1, []);
        let odd = server_folder(&store, "../..");
        assert!(odd.starts_with(store.folder().join("servers")), "{odd:?}");
        assert_eq!(
            odd.components().count(),
            folder_of(&store).components().count()
        );

        let folder = server_folder(&store, "a server");
        assert_eq!(files(&folder, ".json").len(), 3);
        assert_eq!(files(&folder, ".blob").len(), 3);
        #[cfg(unix)]
        for path in files(&folder, "") {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // Sent: its file goes, and the bytes no draft names.
        again.keep(&[draft("two", "next", Vec::new())]).unwrap();
        assert_eq!(files(&folder, ".json").len(), 1);
        assert_eq!(files(&folder, ".blob").len(), 0);

        store.forget_unsent("a server").unwrap();
        store.forget_unsent("a server").unwrap();
        assert_eq!(Shelf::open(&store, "a server").1, []);
    }

    #[test]
    fn a_draft_of_an_older_version_is_still_read() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let folder = server_folder(&store, "a server");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(file_name("old")),
            r#"{"version":1,"thread":"old","text":"about the lamp","answering":[{"request":"which","index":0,"answers":[]}],"new":{"project":"talia","worktree":true,"held":"/work/lamp","brought":[{"instanceId":"claudeAgent","model":"lamp"},"full-access"]}}"#,
        )
        .unwrap();

        let found = Shelf::open(&store, "a server").1;
        let new = found[0].new.as_ref().unwrap();
        assert_eq!(found[0].written.text, "about the lamp");
        assert_eq!(found[0].answering[0].waited, Vec::<String>::new());
        assert_eq!(new.held.as_deref(), Some("/work/lamp"));
        assert_eq!(new.checkout, None);
        // An access that nobody had picked came along with the model; it is not taken.
        let model = serde_json::json!({"instanceId": "claudeAgent", "model": "lamp"});
        assert_eq!(new.brought, Some(model));
        assert_eq!(found[0].access, None);
    }

    #[test]
    fn a_write_that_fails_holds_up_no_other() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let (mut shelf, _) = Shelf::open(&store, "a server");
        let sent = draft("sent", "gone by now", Vec::new());
        shelf.keep(std::slice::from_ref(&sent)).unwrap();

        // Nothing can be renamed over a folder, as nothing is written to a full disk.
        let folder = server_folder(&store, "a server");
        std::fs::create_dir(folder.join(file_name("one"))).unwrap();
        let all = [
            draft("one", "refused", vec![picture("a.png", 1)]),
            draft("two", "written", Vec::new()),
        ];
        shelf.keep(&all).unwrap_err();
        std::fs::write(folder.join("half.json.new"), "{").unwrap();

        let found = Shelf::open(&store, "a server").1;
        assert_eq!(found, [draft("two", "written", Vec::new())]);
        assert!(!folder.join("half.json.new").exists());
    }

    #[test]
    fn what_was_not_read_is_not_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path());
        let drafts = folder_of(&store);
        std::fs::create_dir_all(&drafts).unwrap();
        // Half of a file, and one of a later version of the app.
        let old = [
            (
                "t1",
                r#"{"version":1,"thread":"t1","text":"Trim the lamp bef"#,
            ),
            (
                "t2",
                r#"{"version":2,"thread":"t2","words":["Oil the clock"]}"#,
            ),
        ];
        for (thread, text) in old {
            std::fs::write(drafts.join(file_name(thread)), text).unwrap();
        }
        let (mut shelf, read) = Shelf::open(&store, "a server");
        assert!(read.is_empty());
        let new = [
            draft("t1", "A new word", Vec::new()),
            draft("t2", "Another", Vec::new()),
        ];
        shelf.keep(&new).unwrap();
        for (thread, text) in old {
            let bad = drafts.join(format!("{}.bad", file_name(thread)));
            assert_eq!(std::fs::read_to_string(bad).unwrap(), text, "{thread}");
        }
        assert_eq!(Shelf::open(&store, "a server").1.len(), 2);
    }

    #[test]
    fn a_broken_file_loses_only_itself() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let (mut shelf, _) = Shelf::open(&store, "a server");
        let one = draft("one", "kept", vec![picture("a.png", 1)]);
        let two = draft("two", "cut off", Vec::new());
        shelf.keep(&[one.clone(), two]).unwrap();

        let folder = server_folder(&store, "a server");
        let name = format!("{:016x}.json", hash(b"two"));
        let (broken, half) = (folder.join(&name), "{\"version\":1,\"thr");
        std::fs::write(&broken, half).unwrap();
        let (mut again, found) = Shelf::open(&store, "a server");
        assert_eq!(found, std::slice::from_ref(&one));
        assert_eq!(
            again.lost(),
            Lost {
                drafts: 1,
                parts: 0
            }
        );
        // It is set aside for the person, and nothing removes it.
        again.keep(&[]).unwrap();
        assert!(!broken.exists());
        let aside = folder.join(format!("{name}.bad"));
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), half);
        // A second one does not take the place of the first.
        std::fs::write(&broken, "{").unwrap();
        assert_eq!(Shelf::open(&store, "a server").0.lost().drafts, 1);
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), half);
        let second = folder.join(format!("{name}.2.bad"));
        assert_eq!(std::fs::read_to_string(second).unwrap(), "{");

        // A picture that is gone takes only itself, and the file that names it is kept.
        again.keep(&[one]).unwrap();
        for blob in files(&folder, ".blob") {
            std::fs::remove_file(blob).unwrap();
        }
        let file = folder.join(file_name("one"));
        let as_it_was = std::fs::read_to_string(&file).unwrap();
        for _ in 0..2 {
            let (shelf, found) = Shelf::open(&store, "a server");
            assert_eq!(found, [draft("one", "kept", Vec::new())]);
            assert_eq!(
                shelf.lost(),
                Lost {
                    drafts: 0,
                    parts: 1
                }
            );
        }
        let aside = folder.join(format!("{}.bad", file_name("one")));
        assert_eq!(std::fs::read_to_string(aside).unwrap(), as_it_was);
        assert!(!folder.join(format!("{}.2.bad", file_name("one"))).exists());
    }

    #[test]
    fn what_is_too_much_stays_out_of_the_files() {
        let mut bytes = vec![0x89, b'P', b'N', b'G'];
        bytes.resize(crate::send::LARGEST_PICTURE, 0);
        let pictures: Vec<Picture> = (0..11u8)
            .map(|number| {
                bytes[4] = number;
                Picture::new("large.png", bytes.clone()).unwrap()
            })
            .collect();
        let all = [draft("one", "large", pictures)];
        assert!(over_limit(&all));
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        Shelf::open(&store, "a server").0.keep(&all).unwrap();
        let found = Shelf::open(&store, "a server").1;
        assert_eq!(found[0].written.pictures.len(), 10);
        assert_eq!(found[0].written.text, "large");
    }
}
