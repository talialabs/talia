//! What is done with a thread's messages and runs: the state, and what changes it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::image::ImageLimits;
use rune::{Image, ImageCache, Pixels};
use serde_json::Value;
use talia_native_client::attached::{Decoded, File, Source};
use talia_native_client::file_link::Target;
use talia_native_client::retry::{self, Failed};
use talia_native_client::thread::Kind;
use talia_native_client::{Call, NOT_REACHED, Refusal, attached, commands, commits, file_link};

use super::Main;
use super::right::Surface;
use crate::app::Notice;

/// Twice the points a picture takes in the conversation at most.
const SMALL: (u32, u32) = (1200, 768);
/// Of a picture opened over the window.
const LARGE: u32 = 2400;

/// A picture of a sent message.
#[derive(Clone)]
pub enum Loaded {
    Loading,
    Ready(Picture),
    /// It cannot be got or read.
    Gone,
}

/// A file in the panel, as far as it is read.
pub enum Opened {
    Loading,
    Ready {
        lines: Arc<[String]>,
        /// The same as it came.
        text: Arc<str>,
        /// Only the beginning of a large file came.
        truncated: bool,
    },
    Failed(String),
}

#[derive(Clone)]
pub struct Picture {
    pub pixels: Pixels,
    /// Its own width and height.
    pub natural: (f32, f32),
    file: Arc<[u8]>,
    /// For its right-click menu, while the pointer or the keys are on it.
    pub copyable: Option<Image>,
}

/// The picture that is open over the window.
struct Preview {
    id: String,
    name: String,
    /// The small one until the large one is made.
    picture: Picture,
}

impl Picture {
    pub(super) fn of(file: Arc<[u8]>, decoded: Decoded) -> Self {
        let (width, height) = decoded.natural;
        #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
        let natural = (width.max(1) as f32, height.max(1) as f32);
        let (width, height) = decoded.size;
        Self {
            pixels: Pixels::from_rgba(width, height, decoded.rgba),
            natural,
            file,
            copyable: None,
        }
    }
}

fn small(file: &[u8]) -> Option<Decoded> {
    decode(file, SMALL.0, SMALL.1)
}

pub(super) fn large(file: &[u8]) -> Option<Decoded> {
    decode(file, LARGE, LARGE)
}

pub(crate) fn decode(file: &[u8], width: u32, height: u32) -> Option<Decoded> {
    let limits = ImageLimits::default();
    let info = rune::image::probe_raster(file, limits).ok()?;
    let [own_width, own_height] = info.upright_size.unwrap_or(info.encoded_size);
    let (width, height, rgba) =
        rune::image::raster_rgba_contain(file, width, height, limits).ok()?;
    Some(Decoded {
        natural: (own_width, own_height),
        size: (width, height),
        rgba,
    })
}

#[derive(Default)]
pub struct State {
    /// Failures put away, by thread and words.
    dismissed: HashSet<(String, String)>,
    /// The run that was sent again. It stays so until the server says how it goes on, so that a
    /// slow one gives no second press.
    retrying: Option<String>,
    /// The runs whose workspace is asked to be prepared again.
    preparing: HashSet<String>,
    /// By attachment.
    pictures: HashMap<String, Loaded>,
    /// Counts what came, so that rows are drawn again.
    arrived: u64,
    preview: Option<Preview>,
    /// Makes what the clipboard takes.
    images: Option<ImageCache>,
    /// The thread whose pictures are kept.
    pictures_of: Option<String>,
    /// By folder and path.
    files: HashMap<(String, String), Opened>,
    /// The line each path was last opened at.
    lines: HashMap<String, u32>,
    /// The line to scroll to, once it is there.
    jump: Option<u32>,
    /// Files of messages that have a tab in the panel, by attachment.
    pub(super) opened: HashMap<String, super::attached_file::Opened>,
}

/// The strip over the message field that says why the last run failed.
#[derive(Debug)]
pub struct Failure {
    pub words: String,
    /// What a retry would send, if the failed run can be run again.
    pub retry: Option<Failed>,
    pub retrying: bool,
}

impl Main {
    #[must_use]
    pub fn failure(&self) -> Option<Failure> {
        let row = self.thread_row()?;
        let error = row.error.as_ref()?;
        let put_away = (row.id.clone(), error.clone());
        if self.conversation.dismissed.contains(&put_away) {
            return None;
        }
        // Another thread's rows are on screen for a moment after a switch.
        let thread = self.thread().filter(|thread| thread.id == row.id);
        let retry = thread.and_then(retry::failed);
        let under_way = self.conversation.retrying.as_ref();
        let asked = |it: &Failed| {
            under_way.is_some_and(|run| it.run == *run) || self.is_preparing_again(&it.run)
        };
        Some(Failure {
            words: retry::readable(error),
            retrying: retry.as_ref().is_some_and(asked),
            retry,
        })
    }

    /// The run of the open thread stopped while its workspace was prepared, and can do that again.
    #[must_use]
    pub fn can_prepare_again(&self, run: &str) -> bool {
        let runs = self.thread().map(|thread| &thread.runs);
        runs.is_some_and(|runs| { runs.iter() }.any(|one| one.id == run && one.retry_preparation))
    }

    #[must_use]
    pub fn is_preparing_again(&self, run: &str) -> bool {
        self.conversation.preparing.contains(run)
    }

    /// `prepared-run.retry`: the same run, from the making of its workspace.
    pub fn prepare_again(&mut self, run: &str) {
        let Some(thread) = self.thread().map(|thread| thread.id.clone()) else {
            return;
        };
        if !self.conversation.preparing.insert(run.to_owned()) {
            return;
        }
        // Its button is off until the answer.
        self.each_pane(Self::refold);
        let id = self.new_id("command");
        let command = retry::prepare_again(&id, &thread, run);
        let run = run.to_owned();
        self.call(Call::command(command), move |main, answer| {
            main.conversation.preparing.remove(&run);
            main.each_pane(Self::refold);
            if let Err(refusal) = answer {
                let why = commits::refusal_words(&refusal);
                main.notify(Notice::error("Could not retry workspace preparation").text(why));
            }
        });
    }

    /// Sends the failed run's message again, with the model and access the field stands at.
    pub fn retry_failed(&mut self) {
        let Some(failure) = self.failure().filter(|failure| !failure.retrying) else {
            return;
        };
        let (Some(failed), Some(row)) = (failure.retry, self.thread_row().cloned()) else {
            return;
        };
        // A run whose workspace failed has no turn to send again: its preparation is.
        if self.can_prepare_again(&failed.run) {
            self.prepare_again(&failed.run);
            return;
        }
        let (model, access) = self.take_changes(Some(&row));
        let id = self.new_id("command");
        let message = retry::payload(&id, &row.id, &failed, model.as_ref());
        self.notice = None;
        self.conversation.retrying = Some(failed.run);
        let thread = row.id.clone();
        // On its way from here on, so that nobody goes back in the thread between the two calls.
        self.message_sent_off(&thread);
        let Some(access) = access else {
            self.send_again(thread, message);
            return;
        };
        // The message goes only once the thread has the access: never with more than was chosen.
        let id = self.new_id("command");
        let set = commands::access(&id, &row.id, access);
        self.call(Call::command(set), |main, answer| match answer {
            Ok(_) => main.send_again(thread, message),
            Err(refusal) => {
                main.conversation.retrying = None;
                main.message_answered(&thread, None);
                main.say_not_sent(&thread, &refusal.text, false);
            }
        });
    }

    fn send_again(&mut self, thread: String, message: Value) {
        self.call(Call::command(message), move |main, answer| {
            let taken = answer.as_ref().ok();
            let sequence = taken.and_then(|answer| answer["sequence"].as_i64());
            main.message_answered(&thread, sequence);
            if let Err(refusal) = answer {
                main.conversation.retrying = None;
                let maybe = refusal.tag == NOT_REACHED && !refusal.never_sent();
                main.say_not_sent(&thread, &refusal.text, maybe);
            }
        });
    }

    #[must_use]
    pub fn sent_pictures(&self) -> &HashMap<String, Loaded> {
        &self.conversation.pictures
    }

    #[must_use]
    pub fn pictures_arrived(&self) -> u64 {
        self.conversation.arrived
    }

    /// Gets the pictures of the open thread's messages that are not here yet.
    pub(super) fn load_pictures(&mut self) {
        let Some(thread) = self.own_thread().cloned() else {
            return;
        };
        // Those of the thread before are forgotten: they are large.
        if self.conversation.pictures_of.as_ref() != Some(&thread.id) {
            self.conversation.pictures_of = Some(thread.id.clone());
            self.conversation.pictures.clear();
            self.conversation.preview = None;
        }
        let wanted: Vec<String> = { thread.items.iter() }
            .filter_map(|item| match &item.kind {
                Kind::User { attachments, .. } => Some(attached::attached(attachments)),
                _ => None,
            })
            .flatten()
            .filter(|one| one.picture && !self.conversation.pictures.contains_key(&one.id))
            .map(|one| one.id)
            .collect();
        for id in wanted {
            self.load_picture(id);
        }
    }

    fn load_picture(&mut self, id: String) {
        self.conversation
            .pictures
            .insert(id.clone(), Loaded::Loading);
        self.call(attached::ask(&id), move |main, answer| match answer {
            Ok(value) => match attached::address(&value) {
                Some(path) => {
                    let source = Source::Path(path.to_owned());
                    main.get_file(source, small, move |main, file| match file {
                        Ok(file) => main.keep_picture(&id, Some(file)),
                        Err(refusal) => main.without_picture(&id, &refusal),
                    });
                }
                None => main.keep_picture(&id, None),
            },
            Err(refusal) => main.without_picture(&id, &refusal),
        });
    }

    /// Only the server's "no" is for good; after anything else it is asked again.
    fn without_picture(&mut self, id: &str, refusal: &Refusal) {
        if refusal.tag == NOT_REACHED {
            self.conversation.pictures.remove(id);
        } else {
            self.keep_picture(id, None);
        }
    }

    /// What came for a picture that was asked for: its file with its pixels, or nothing.
    fn keep_picture(&mut self, id: &str, file: Option<File>) {
        // Another thread is open now.
        let Some(slot) = self.conversation.pictures.get_mut(id) else {
            return;
        };
        let picture = file.and_then(|file| Some(Picture::of(file.bytes, file.decoded?)));
        *slot = picture.map_or(Loaded::Gone, Loaded::Ready);
        self.conversation.arrived += 1;
    }

    /// [`Main::keep_picture`] for a picture of a scene, which has no server.
    pub fn keep_picture_file(&mut self, id: &str, bytes: Vec<u8>) {
        let decoded = small(&bytes);
        let bytes = bytes.into();
        self.keep_picture(id, Some(File { bytes, decoded }));
    }

    /// Makes the picture that the pointer or the keys are on ready to be copied, in its own
    /// size. Only one is kept so.
    pub fn arm_picture(&mut self, id: &str) {
        let armed = |one: &Loaded| matches!(one, Loaded::Ready(one) if one.copyable.is_some());
        let conversation = &mut self.conversation;
        if conversation.pictures.get(id).is_none_or(armed) {
            return;
        }
        let images = conversation
            .images
            .get_or_insert_with(|| ImageCache::new(Arc::new(|| {})));
        for (other, loaded) in &mut conversation.pictures {
            if let Loaded::Ready(picture) = loaded {
                picture.copyable = (other == id).then(|| images.load(Arc::clone(&picture.file)));
            }
        }
        conversation.arrived += 1;
    }

    /// The picture that is ready to be copied.
    #[must_use]
    pub fn armed_picture(&self) -> Option<&Image> {
        self.conversation
            .pictures
            .values()
            .find_map(|one| match one {
                Loaded::Ready(one) => one.copyable.as_ref(),
                _ => None,
            })
    }

    pub fn preview_picture(&mut self, id: &str) {
        let Some(Loaded::Ready(picture)) = self.conversation.pictures.get(id) else {
            return;
        };
        let picture = picture.clone();
        let file = Source::File(Arc::clone(&picture.file));
        let name = self.thread().and_then(|thread| {
            { thread.items.iter() }.find_map(|item| match &item.kind {
                Kind::User { attachments, .. } => attached::attached(attachments)
                    .into_iter()
                    .find(|one| one.id == id)
                    .map(|one| one.name),
                _ => None,
            })
        });
        let name = name.unwrap_or_default();
        let id = id.to_owned();
        self.conversation.preview = Some(Preview {
            id: id.clone(),
            name,
            picture,
        });
        self.get_file(file, large, move |main, file| {
            let preview = main.conversation.preview.as_mut();
            if let Some(preview) = preview.filter(|preview| preview.id == id)
                && let Ok(File {
                    bytes,
                    decoded: Some(decoded),
                }) = file
            {
                let copyable = preview.picture.copyable.take();
                preview.picture = Picture {
                    copyable,
                    ..Picture::of(bytes, decoded)
                };
            }
        });
    }

    #[must_use]
    pub fn previewed(&self) -> Option<(&str, &Picture)> {
        let preview = self.conversation.preview.as_ref();
        preview.map(|preview| (preview.name.as_str(), &preview.picture))
    }

    pub fn close_preview(&mut self) {
        self.conversation.preview = None;
    }

    fn folder(&self) -> Option<String> {
        let row = self.thread_row()?;
        Some(row.cwd.clone()).filter(|cwd| !cwd.is_empty())
    }

    /// Opens the file a link of a message names, in the panel. False when it names none.
    pub fn open_link(&mut self, href: &str) -> bool {
        let Some(cwd) = self.folder() else {
            return false;
        };
        let Some(target) = file_link::target(href, &cwd) else {
            return false;
        };
        self.open_file(cwd, target);
        true
    }

    /// Shows a file of the folder `cwd` in the panel, at the line it is named with.
    pub(super) fn open_file(&mut self, cwd: String, target: Target) {
        self.reread_in(Some(cwd), &target.path, target.line);
        self.open_surface(Surface::File(target.path));
    }

    /// Before a file is opened: it is read again (the agent may have changed it), and shown at
    /// `line`.
    pub(super) fn reread_at(&mut self, path: &str, line: Option<u32>) {
        self.reread_in(self.folder(), path, line);
    }

    fn reread_in(&mut self, cwd: Option<String>, path: &str, line: Option<u32>) {
        if let Some(cwd) = cwd {
            self.conversation.files.remove(&(cwd, path.to_owned()));
        }
        match line {
            Some(line) => self.conversation.lines.insert(path.to_owned(), line),
            None => self.conversation.lines.remove(path),
        };
        self.conversation.jump = line;
    }

    /// Reads the file of the tab that is shown, if it is not here. Only the panel beside the pane
    /// with the keyboard is drawn: a file of another one is not shown, and what is typed in it is
    /// written as it is left.
    pub(super) fn load_shown_file(&mut self) {
        if !self.has_panel() || self.follow_file_tools() {
            return;
        }
        if let Some(Surface::Attachment { id, name }) = self.surface() {
            let (id, name) = (id.clone(), name.clone());
            return self.load_attachment(id, name);
        }
        let Some(Surface::File(path)) = self.surface() else {
            return;
        };
        let path = path.clone();
        let Some(cwd) = self.folder() else {
            return;
        };
        let key = (cwd, path);
        if self.conversation.files.contains_key(&key) {
            return;
        }
        let call = file_link::read(&key.0, &key.1);
        self.conversation.files.insert(key.clone(), Opened::Loading);
        let at = self.writes_of(&key);
        self.call(call, move |main, answer| match answer {
            _ if main.passed_by_a_write(&key, at) => {}
            Ok(value) => main.keep_file(key, &value),
            // Asked again when the connection is back.
            Err(refusal) if refusal.tag == NOT_REACHED => {
                main.conversation.files.remove(&key);
            }
            Err(refusal) => {
                main.file_unreadable(&key);
                main.conversation
                    .files
                    .insert(key, Opened::Failed(refusal.text));
            }
        });
    }

    fn keep_file(&mut self, key: (String, String), answer: &Value) {
        let opened = match file_link::contents(answer) {
            Some((contents, truncated)) => Opened::Ready {
                lines: contents.lines().map(str::to_owned).collect(),
                text: contents.into(),
                truncated,
            },
            None => Opened::Failed("The file cannot be read.".to_owned()),
        };
        self.conversation.files.insert(key.clone(), opened);
        self.file_read_again(&key.1);
        self.load_markdown_pictures();
        self.file_read(&key, answer);
    }

    /// Reads a file that is here once more: it may have changed. What is here is shown meanwhile.
    pub(super) fn refresh_file(&mut self, key: &(String, String)) {
        if !matches!(self.conversation.files.get(key), Some(Opened::Ready { .. })) {
            return;
        }
        let key = key.clone();
        let at = self.writes_of(&key);
        self.call(
            file_link::read(&key.0, &key.1),
            move |main, answer| match answer {
                _ if main.passed_by_a_write(&key, at) => {}
                Ok(value) => main.keep_file(key, &value),
                // What is here stays. A write compares it with the disk anyway.
                Err(refusal) if refusal.tag == NOT_REACHED => {}
                Err(refusal) => {
                    main.file_unreadable(&key);
                    main.conversation
                        .files
                        .insert(key, Opened::Failed(refusal.text));
                }
            },
        );
    }

    /// True for the answer of a read that a write has passed: it may hold what was there
    /// before, and is not taken.
    fn passed_by_a_write(&mut self, key: &(String, String), at: u64) -> bool {
        if self.writes_of(key) == at {
            return false;
        }
        if matches!(self.conversation.files.get(key), Some(Opened::Loading)) {
            self.read_file_again(key);
        }
        true
    }

    /// What was written to a file is what it says now.
    pub(super) fn keep_written(&mut self, key: &(String, String), contents: &str) {
        let opened = Opened::Ready {
            lines: contents.lines().map(str::to_owned).collect(),
            text: contents.into(),
            truncated: false,
        };
        self.conversation.files.insert(key.clone(), opened);
        self.file_read_again(&key.1);
    }

    /// Forgets what a file said and reads it again if it is shown.
    pub(super) fn read_file_again(&mut self, key: &(String, String)) {
        self.conversation.files.remove(key);
        self.load_shown_file();
    }

    pub(super) fn forget_file(&mut self, path: &str) {
        if let Some(cwd) = self.folder() {
            self.conversation.files.remove(&(cwd, path.to_owned()));
        }
    }

    #[must_use]
    pub fn opened_file(&self, path: &str) -> Option<&Opened> {
        let key = (self.folder()?, path.to_owned());
        self.conversation.files.get(&key)
    }

    #[must_use]
    pub fn opened_line(&self, path: &str) -> Option<u32> {
        self.conversation.lines.get(path).copied()
    }

    /// The line to scroll to now, once.
    pub(super) fn take_jump(&mut self) -> Option<u32> {
        let Some(Surface::File(path)) = self.surface() else {
            return None;
        };
        match self.opened_file(path) {
            Some(Opened::Ready { .. }) => self.conversation.jump.take(),
            _ => None,
        }
    }

    pub fn dismiss_failure(&mut self) {
        let row = self.thread_row();
        if let Some((thread, Some(error))) = row.map(|row| (row.id.clone(), row.error.clone())) {
            self.conversation.dismissed.insert((thread, error));
        }
    }
}
