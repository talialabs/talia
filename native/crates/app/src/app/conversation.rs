//! What is done with a thread's messages and runs: the state, and what changes it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::image::ImageLimits;
use rune::{Image, ImageCache, Pixels};
use serde_json::Value;
use talia_native_client::attached::{Decoded, File, Source};
use talia_native_client::composer_tokens::{self, Kind as TokenKind};
use talia_native_client::file_link::Target;
use talia_native_client::retry::{self, Failed};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread::{Item, Kind, RunStatus, ThreadView};
use talia_native_client::timeline::{Row, turn_fold};
use talia_native_client::{
    Call, NOT_REACHED, Refusal, attached, commands, commits, file_link, readable_error,
};

use super::Main;
use super::moving;
use super::picture_shelf::Key;
use super::right::Surface;
use super::viewer::{Missed, attached_key, no_file};
use crate::app::Notice;

/// Twice the points a picture takes in the conversation at most.
const SMALL: (u32, u32) = (1200, 768);
/// A picture opened in the panel.
const LARGE: u32 = 2400;
/// A Retry takes no press of the pointer for this long after it came up, or for as long as a
/// double click may take.
const DOUBLE_CLICK: f64 = 0.5;
/// A picture of a sent message.
#[derive(Clone)]
pub enum Loaded {
    /// Its turn comes, or it is seen before that.
    Waiting,
    Loading,
    Ready(Box<Picture>),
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
    /// It is no text, and nothing here shows it.
    Binary,
    Failed(String),
}

#[derive(Clone)]
pub struct Picture {
    still: Pixels,
    /// Its frames, when it moves.
    moving: Option<Box<Image>>,
    /// Its own width and height.
    pub natural: (f32, f32),
    file: Arc<[u8]>,
    /// That file has fewer pixels than what was sent.
    copy: bool,
    /// For its right-click menu, while the pointer or the keys are on it.
    pub copyable: Option<Image>,
}

impl Picture {
    pub(super) fn of(file: Arc<[u8]>, decoded: Decoded) -> Self {
        let (width, height) = decoded.natural;
        #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
        let natural = (width.max(1) as f32, height.max(1) as f32);
        let (width, height) = decoded.size;
        Self {
            still: Pixels::from_rgba(width, height, decoded.rgba),
            moving: None,
            natural,
            file,
            copy: false,
            copyable: None,
        }
    }

    #[must_use]
    pub fn pixels(&self) -> &Pixels {
        moving::shown(self.moving.as_deref(), &self.still)
    }

    /// Whether the picture that was sent has more pixels than there are here.
    #[must_use]
    pub fn is_copy(&self) -> bool {
        self.copy
    }

    /// With its frames, no larger than `most` across and down.
    fn with_frames(mut self, main: &mut Main, most: u32) -> Self {
        self.moving = main.frames_of(&self.file, most).map(Box::new);
        self
    }

    /// The same for one that fills the panel.
    pub(super) fn with_large_frames(self, main: &mut Main) -> Self {
        self.with_frames(main, LARGE)
    }
}

fn is_copy(file: &File, own: (u32, u32)) -> bool {
    { file.decoded.as_ref() }.is_some_and(|decoded| attached::is_copy(decoded.natural, own))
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

/// Makes what the clipboard takes: of a picture that moves its first frame.
fn still_pictures() -> ImageCache {
    ImageCache::new(Arc::new(|| {})).with_default_limits(moving::first_frame())
}

/// A failed run that was sent again.
struct Again {
    run: String,
    thread: String,
    /// The message that begins the new one.
    message: String,
    /// Where the server put the message in its log, once it has answered.
    sequence: Option<i64>,
}

impl Again {
    /// Whether no turn of it is still to come, by what `view` shows: the new one is over, was
    /// cancelled before it began, or is gone.
    fn is_over(&self, view: &ThreadView) -> bool {
        let read = view.loaded && { self.sequence }.is_some_and(|at| view.rewind.sequence >= at);
        let waits = view.queued.iter().any(|one| one.message == self.message)
            || view.rewind.starting_messages.contains(&self.message);
        if self.thread != view.id || !read || waits {
            return false;
        }
        let mut items = view.items.iter();
        let item = items.find(|item| item.message.as_deref() == Some(&*self.message));
        item.is_none_or(|item| {
            let mut runs = view.runs.iter();
            let run = runs.find(|run| item.run.as_deref() == Some(&*run.id));
            run.is_some_and(|run| match run.status {
                RunStatus::Running => false,
                RunStatus::Held => run.completed.is_some(),
                _ => true,
            })
        })
    }
}

#[derive(Default)]
pub struct State {
    /// Failures put away, by thread and words.
    dismissed: HashSet<(String, String)>,
    /// The run that was sent again. It stays so until the server says how it goes on, so that a
    /// slow one gives no second press.
    retrying: Option<Again>,
    /// When the Retry of a run came up, or was last pressed.
    retry_since: HashMap<String, f64>,
    /// The errors a screen reader has heard of from their rows, by thread and words.
    heard: HashSet<(String, String)>,
    /// The threads whose "Resume" is on its way.
    pub(super) resuming: HashSet<String>,
    /// The runs whose workspace is asked to be prepared again.
    preparing: HashSet<String>,
    /// By attachment.
    pictures: HashMap<String, Loaded>,
    /// Counts what came, so that rows are drawn again.
    arrived: u64,
    /// The picture of the message field that is ready to be copied.
    attached: Option<(Arc<[u8]>, Image)>,
    /// Makes what the clipboard takes.
    images: Option<ImageCache>,
    /// The thread whose pictures are kept.
    pictures_of: Option<String>,
}

/// The strip over the message field that says why the last run failed, where no row of the
/// conversation says it.
#[derive(Debug)]
pub struct Failure {
    pub words: String,
    /// The error as it came.
    pub whole: String,
    /// What a retry would send, if the failed run can be run again and no row offers that.
    pub retry: Option<Failed>,
    pub retrying: bool,
}

/// What a row of the conversation has to do with the thread's failed run.
#[derive(Clone, Debug, Default, Hash, PartialEq)]
pub struct ErrorPlace {
    /// It says the thread's error.
    pub said: bool,
    /// It has the Retry: of which run, and whether that is on its way.
    pub retry: Option<(String, bool)>,
}

/// What the tab of a file has instead of it.
fn unreadable(refusal: Refusal) -> Opened {
    match refusal.tag == file_link::BINARY {
        true => Opened::Binary,
        false => Opened::Failed(refusal.text),
    }
}

impl Main {
    #[must_use]
    pub fn failure(&self) -> Option<Failure> {
        let row = self.thread_row()?;
        // A usage limit has a notice of its own, which says it once (`timelineThreadError`), and
        // so has a folder that is gone.
        if row.limited.is_some() || self.missing_folder().is_some() {
            return None;
        }
        let error = row.error.as_ref()?;
        let put_away = (row.id.clone(), error.clone());
        if self.conversation.dismissed.contains(&put_away) {
            return None;
        }
        // Until the rows are here nobody knows whether one says it: the strip would only flash.
        // Where they cannot be had, it is said here.
        let unread = self.thread().is_some_and(|thread| {
            thread.id == row.id && !thread.loaded && thread.problem.is_some()
        });
        if !unread && (self.current_thread().is_none() || self.error_row().is_some()) {
            return None;
        }
        let retry = self.retryable().filter(|_| self.retry_place().is_none());
        Some(Failure {
            words: readable_error::line(error),
            whole: error.clone(),
            retrying: retry.as_ref().is_some_and(|(_, asked)| *asked),
            retry: retry.map(|(failed, _)| failed),
        })
    }

    /// The pane's thread with its line of the list, once its rows are here and are not behind
    /// what that line says of its latest run.
    fn current_thread(&self) -> Option<(&ThreadView, &ThreadRow)> {
        let row = self.thread_row()?;
        // Another thread's rows are on screen for a moment after a switch.
        let thread = self.thread()?;
        let here = thread.id == row.id && thread.loaded && !super::notices::behind(thread, row);
        here.then_some((thread, row))
    }

    /// The key of the pane's row that says the error of `item`: its own, or the line its turn is
    /// folded into ("Fold each turn's work").
    fn row_of(&self, item: &Item) -> Option<&str> {
        let Kind::Error(failure) = &item.kind else {
            return None;
        };
        let own = self.rows.iter().rfind(
            |entry| matches!(&entry.row, Row::Item(one) | Row::Member(one) if one.id == item.id),
        );
        own.or_else(|| {
            let fold = turn_fold::key_of(item.run.as_deref()?);
            self.rows.iter().rfind(|entry| {
                matches!(&entry.row, Row::Fold { key, turn: Some(end), .. }
                    if *key == fold && end.said.as_deref() == Some(failure.detail.as_str()))
            })
        })
        .map(|entry| entry.row.key())
    }

    /// The row that says the thread's error: then nothing else does.
    #[must_use]
    pub fn error_row(&self) -> Option<&str> {
        let (thread, row) = self.current_thread()?;
        if row.limited.is_some() {
            return None;
        }
        self.row_of(retry::source(thread, row.error.as_ref()?)?)
    }

    /// The row of the failed run's error, where its Retry is, or that of its workspace.
    fn retry_place(&self) -> Option<&str> {
        let (thread, _) = self.current_thread()?;
        self.row_of(retry::latest_failure(thread)?)
    }

    /// The failed run that can be sent again, and whether that is on its way. None for a thread
    /// that takes no messages.
    fn retryable(&self) -> Option<(Failed, bool)> {
        let (thread, row) = self.current_thread()?;
        if row.limited.is_some() || row.runs_under.is_some() || self.missing_folder().is_some() {
            return None;
        }
        let failed = retry::failed(thread)?;
        let asked = { self.conversation.retrying.as_ref() }
            .is_some_and(|again| again.run == failed.run)
            || self.is_preparing_again(&failed.run);
        Some((failed, asked))
    }

    /// The failed run was sent again, and the server has not told of the new one.
    pub(super) fn is_retrying(&self) -> bool {
        matches!(self.retryable(), Some((_, true)))
    }

    /// What the row of this key has to do with the failed run.
    #[must_use]
    pub fn error_place(&self, key: &str) -> ErrorPlace {
        let retry = (self.retry_place() == Some(key))
            .then(|| self.retryable())
            .flatten()
            // A workspace that failed has its own Retry on the row.
            .filter(|(failed, _)| !self.can_prepare_again(&failed.run));
        ErrorPlace {
            said: self.error_row() == Some(key),
            retry: retry.map(|(failed, asked)| (failed.run, asked)),
        }
    }

    /// What a screen reader is told as the row that says the thread's error comes up, once.
    pub(crate) fn unheard_error(&mut self) -> Option<String> {
        self.error_row()?;
        let row = self.thread_row()?;
        let error = (row.id.clone(), row.error.clone()?);
        let words = readable_error::line(&error.1);
        self.conversation.heard.insert(error).then_some(words)
    }

    /// A Retry has come up.
    pub(crate) fn retry_came(&mut self, run: &str, clock: f64) {
        self.conversation.retry_since.insert(run.to_owned(), clock);
    }

    /// Whether a press of the pointer on a Retry is meant for it: not one that was on its way as
    /// the button came up under the pointer, nor the second of a double press.
    pub(crate) fn takes_retry(&mut self, run: &str, clock: f64, double_click: f64) -> bool {
        let since = self.conversation.retry_since.get(run);
        let meant = since.is_some_and(|since| clock - since >= double_click.max(DOUBLE_CLICK));
        self.retry_came(run, clock);
        meant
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
        // It is the same run: a Stop of it before is over.
        self.turn_stops.remove(&thread);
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
        let Some((failed, false)) = self.retryable() else {
            return;
        };
        let Some(row) = self.thread_row().cloned() else {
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
        let thread = row.id.clone();
        self.conversation.retrying = Some(Again {
            run: failed.run,
            thread: thread.clone(),
            message: id.clone(),
            sequence: None,
        });
        self.work_begins(&thread, &id);
        // On its way from here on, so that nobody goes back in the thread between the two calls.
        self.message_sent_off(&thread);
        let Some(access) = access else {
            self.send_again(thread, id, message);
            return;
        };
        let again = id;
        // The message goes only once the thread has the access: never with more than was chosen.
        let id = self.new_id("command");
        let set = commands::access(&id, &row.id, access);
        // A second message would be there before it, also from a pane that did not ask.
        self.retry_sets_access(&thread, true);
        self.call(Call::command(set), |main, answer| match answer {
            Ok(_) => {
                main.retry_sets_access(&thread, false);
                main.send_again(thread, again, message);
            }
            Err(refusal) => {
                main.retry_sets_access(&thread, false);
                main.conversation.retrying = None;
                // What waited behind it was written for the access that was chosen.
                main.cancel_held(&thread);
                main.work_gone(&thread, &again);
                main.message_answered(&thread, None);
                main.say_not_sent(&thread, &refusal.text, false);
            }
        });
    }

    /// The Retry can be pressed again once nothing more comes of the last one.
    pub(super) fn settle_retry(&mut self, view: &ThreadView) {
        self.conversation
            .retrying
            .take_if(|again| again.is_over(view));
    }

    fn send_again(&mut self, thread: String, id: String, message: Value) {
        self.call(Call::command(message), move |main, answer| {
            let taken = answer.as_ref().ok();
            let sequence = taken.and_then(|answer| answer["sequence"].as_i64());
            match answer {
                Ok(_) => {
                    main.work_taken(&id, sequence);
                    let again = main.conversation.retrying.as_mut();
                    if let Some(again) = again.filter(|again| again.message == id) {
                        again.sequence = sequence;
                    }
                }
                Err(_) => main.work_gone(&thread, &id),
            }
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

    /// The thread whose pictures, videos and sounds are kept: it changes when another one's view
    /// is here, a moment after that one was opened.
    pub(super) fn shelf_of(&self) -> Option<String> {
        self.conversation.pictures_of.clone()
    }

    /// Sees to the pictures of the messages of the open thread, and of its side chats, that are
    /// not here yet: each is asked for once it is on the screen.
    pub(super) fn load_pictures(&mut self) {
        let Some(thread) = self.own_thread().cloned() else {
            return;
        };
        // Those of the thread before are forgotten: they are large. Those of messages on their way
        // are here only.
        if self.conversation.pictures_of.as_ref() != Some(&thread.id) {
            self.conversation.pictures_of = Some(thread.id.clone());
            let ours = super::on_its_way::PICTURE;
            (self.conversation.pictures).retain(|id, _| id.starts_with(ours));
            self.forget_viewed();
        }
        let of = |item: &Arc<Item>| match &item.kind {
            Kind::User { attachments, .. } => Some(attached::attached(attachments)),
            Kind::Question(asked) => Some(attached::attached(&asked.files)),
            _ => None,
        };
        // Also those of the side chats, which hang on this thread.
        let beside = self.side_views().flat_map(|view| view.items.iter());
        let beside: Vec<_> = beside.filter_map(of).flatten().collect();
        let shown_beside: HashSet<String> = beside.iter().map(|one| one.id.clone()).collect();
        let shared = thread.shared.iter();
        let guests = shared.flat_map(|share| share.waiting.iter());
        let wanted: Vec<String> = { thread.items.iter().filter_map(of).flatten() }
            .chain(beside)
            .chain(guests.flat_map(|message| attached::attached(&message.attachments)))
            .filter(|one| one.picture && !self.conversation.pictures.contains_key(&one.id))
            .map(|one| one.id)
            .collect();
        for id in wanted.into_iter().rev() {
            // A side chat of a fork shows what the thread has: once is enough.
            if self.conversation.pictures.contains_key(&id) {
                continue;
            }
            // One that could not be reached is on the screen already.
            let name = attached_key(&id);
            let is_seen = self.seen().sees(&name);
            let from_side = shown_beside.contains(&id).then_some("a side chat");
            (self.conversation.pictures).insert(id.clone(), Loaded::Waiting);
            if is_seen && !self.holds_back(from_side, &name) {
                self.load_picture(id);
            }
        }
    }

    /// The pictures of a sent message are on screen: those that were not asked for are now.
    /// `beside` names the side chat or subagent that shows them, none in the conversation.
    pub(crate) fn want_sent_pictures(&mut self, beside: Option<&str>, ids: &[String]) {
        for id in ids {
            let name = attached_key(id);
            self.seen_mut().look_at(&name);
            if let Some(Loaded::Waiting) = self.conversation.pictures.get(id)
                && !self.holds_back(beside, &name)
            {
                self.load_picture(id.clone());
            }
        }
    }

    /// Shows a picture of a message on its way, from what was attached.
    pub(super) fn show_own_picture(&mut self, id: String, bytes: Arc<[u8]>) {
        self.conversation
            .pictures
            .insert(id.clone(), Loaded::Loading);
        self.get_file(Source::File(bytes), small, move |main, file| {
            main.keep_picture(&id, file.ok());
        });
    }

    /// The server's picture of a message is shown with what this app has of it, so that it is
    /// neither asked for nor blank for a moment.
    pub(super) fn hand_picture_on(&mut self, from: &str, to: String) {
        let ours = self.conversation.pictures.remove(from);
        if let Some(shape) = self.shape_of(&attached_key(from)) {
            self.learn_shape(&attached_key(&to), shape);
        }
        if let Some(Loaded::Ready(picture)) = ours {
            let key = Key::Attachment(to.clone());
            if !picture.copy {
                self.shelf.put(key, &picture.file, None);
            }
            let ready = Loaded::Ready(picture);
            self.conversation.pictures.insert(to, ready);
            self.conversation.arrived += 1;
        }
    }

    /// Their rows are drawn again.
    pub(super) fn pictures_changed(&mut self) {
        self.conversation.arrived += 1;
    }

    pub(super) fn forget_picture(&mut self, id: &str) {
        self.conversation.pictures.remove(id);
    }

    /// One that did not come is asked for as if it never was: once it is on the screen.
    pub(super) fn wait_for_picture(&mut self, id: &str) {
        if let Some(one) = self.conversation.pictures.get_mut(id) {
            *one = Loaded::Waiting;
            self.conversation.arrived += 1;
        }
    }

    pub(crate) fn load_picture(&mut self, id: String) {
        self.conversation
            .pictures
            .insert(id.clone(), Loaded::Loading);
        self.seen_mut().asks(&attached_key(&id));
        if let Some((file, _)) = self.shelf.get(&Key::Attachment(id.clone())) {
            self.get_file(Source::File(file), small, move |main, file| {
                main.picture_answered(&id, file);
            });
            return;
        }
        // How large it is itself is known from the last time.
        if let Some(own) = self.shape_of(&attached_key(&id))
            && let Some((file, _)) = self.shelf.get(&Key::Small(id.clone()))
        {
            self.get_file(Source::File(file), small, move |main, file| {
                main.picture_got(&id, file, Some(own));
            });
            return;
        }
        let call = self.in_room(attached::ask(&id), SMALL);
        self.call(call, move |main, answer| {
            let address = answer.map(|value| {
                let own = attached::own_size(&value);
                attached::address(&value).map(|address| (address.to_owned(), own))
            });
            match address {
                Ok(Some((path, own))) => {
                    main.get_file(Source::Path(path), small, move |main, file| {
                        if let Ok(file) = &file {
                            // Also where another thread is open by now.
                            let key = match own.filter(|own| is_copy(file, *own)) {
                                Some(_) => Key::Small(id.clone()),
                                None => Key::Attachment(id.clone()),
                            };
                            main.shelf.put(key, &file.bytes, None);
                        }
                        main.picture_got(&id, file, own);
                    });
                }
                Ok(None) => main.without_picture(&id, &no_file()),
                Err(refusal) => main.picture_answered(&id, Err(refusal)),
            }
        });
    }

    /// The same for what may be a copy of one that is `own` large.
    fn picture_got(&mut self, id: &str, mut file: Result<File, Refusal>, own: Option<(u32, u32)>) {
        let own = own.filter(|own| file.as_ref().is_ok_and(|file| is_copy(file, *own)));
        if let (Some(own), Ok(File { decoded, .. })) = (own, &mut file)
            && let Some(decoded) = decoded
        {
            decoded.natural = own;
        }
        self.picture_answered(id, file);
        let here = self.conversation.pictures.get_mut(id);
        if let Some(Loaded::Ready(picture)) = here {
            picture.copy = own.is_some();
        }
    }

    fn picture_answered(&mut self, id: &str, file: Result<File, Refusal>) {
        match file {
            Ok(file) => self.keep_picture(id, Some(file)),
            Err(refusal) => self.without_picture(id, &refusal),
        }
    }

    /// Without a connection it is asked for on the next one; else its place says why it is not here.
    fn without_picture(&mut self, id: &str, refusal: &Refusal) {
        // Another thread is open now.
        if !self.conversation.pictures.contains_key(id) {
            return;
        }
        match self.picture_missed(&attached_key(id), refusal) {
            Missed::Later => {
                self.conversation.pictures.remove(id);
            }
            Missed::Again => self.load_picture(id.to_owned()),
            Missed::Said => {
                (self.conversation.pictures).insert(id.to_owned(), Loaded::Gone);
            }
        }
        self.conversation.arrived += 1;
    }

    /// What came for a picture that was asked for: its file with its pixels, or nothing.
    fn keep_picture(&mut self, id: &str, file: Option<File>) {
        // Another thread is open now.
        if !self.conversation.pictures.contains_key(id) {
            return;
        }
        if let Some(decoded) = file.as_ref().and_then(|file| file.decoded.as_ref()) {
            self.learn_shape(&attached_key(id), decoded.natural);
        }
        let picture = file.and_then(|file| Some(Picture::of(file.bytes, file.decoded?)));
        let picture = picture.map(|picture| picture.with_frames(self, SMALL.0));
        let key = attached_key(id);
        let loaded = match picture {
            Some(picture) => {
                self.seen_mut().found(&key);
                Loaded::Ready(Box::new(picture))
            }
            None => {
                self.seen_mut().unreadable(&key);
                Loaded::Gone
            }
        };
        self.conversation.pictures.insert(id.to_owned(), loaded);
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
        let images = conversation.images.get_or_insert_with(still_pictures);
        for (other, loaded) in &mut conversation.pictures {
            if let Loaded::Ready(picture) = loaded {
                // Of a copy the menu gets the file when it is asked to (`media::copyable`).
                let armed = other == id && !picture.copy;
                picture.copyable = armed.then(|| images.load(Arc::clone(&picture.file)));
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

    /// The same for a picture that goes with the message being written.
    pub fn arm_attached(&mut self, file: &Arc<[u8]>) {
        if self.armed_attached(file).is_some() {
            return;
        }
        let conversation = &mut self.conversation;
        let images = conversation.images.get_or_insert_with(still_pictures);
        let image = images.load(Arc::clone(file));
        conversation.attached = Some((Arc::clone(file), image));
    }

    #[must_use]
    pub fn armed_attached(&self, file: &Arc<[u8]>) -> Option<&Image> {
        let (of, image) = self.conversation.attached.as_ref()?;
        Arc::ptr_eq(of, file).then_some(image)
    }

    /// The folder a message's files are read from.
    pub(crate) fn folder(&self) -> Option<String> {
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

    /// A press on a file's chip in a message field opens the file (the web app's `openMention`).
    /// False for a chip that is no file.
    pub(crate) fn open_mention(&mut self, link: &str) -> bool {
        let token = composer_tokens::tokens(&format!("{link} "))
            .into_iter()
            .next();
        let Some(TokenKind::File(path)) = token.map(|token| token.kind) else {
            return false;
        };
        let Some(cwd) = self.folder() else {
            return false;
        };
        let inside = path
            .strip_prefix(cwd.trim_end_matches('/'))
            .and_then(|rest| rest.strip_prefix('/'));
        let path = inside.unwrap_or(&path);
        let path = path.strip_prefix("./").unwrap_or(path).to_owned();
        self.open_file(cwd, Target { path, line: None });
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
        let Some(cwd) = cwd else {
            return;
        };
        let key = (cwd, path.to_owned());
        self.file_tools.files.remove(&key);
        for lines in [&mut self.file_tools.lines, &mut self.file_tools.jumps] {
            match line {
                Some(line) => lines.insert(key.clone(), line),
                None => lines.remove(&key),
            };
        }
    }

    /// Reads the file the pane shows, if it is not here.
    pub(super) fn load_shown_file(&mut self) {
        if self.follow_file_tools() {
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
        if self.file_tools.files.contains_key(&key) {
            return;
        }
        let call = file_link::read(&key.0, &key.1);
        self.file_tools.files.insert(key.clone(), Opened::Loading);
        let at = self.writes_of(&key);
        self.call(call, move |main, answer| match answer {
            _ if main.passed_by_a_write(&key, at) => {}
            Ok(value) => main.keep_file(key, &value),
            // Asked again when the connection is back.
            Err(refusal) if refusal.tag == NOT_REACHED => {
                main.file_tools.files.remove(&key);
            }
            Err(refusal) => {
                main.file_unreadable(&key);
                main.file_tools.files.insert(key, unreadable(refusal));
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
        self.file_tools.files.insert(key.clone(), opened);
        self.forget_whole(&key);
        self.file_read_again(&key);
        self.every_pane(Self::load_markdown_pictures);
        self.file_read(&key, answer);
    }

    /// Reads a file that is here once more: it may have changed. What is here is shown meanwhile.
    pub(super) fn refresh_file(&mut self, key: &(String, String)) {
        if !matches!(self.file_tools.files.get(key), Some(Opened::Ready { .. })) {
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
                    main.file_tools.files.insert(key, unreadable(refusal));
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
        if matches!(self.file_tools.files.get(key), Some(Opened::Loading)) {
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
        self.file_tools.files.insert(key.clone(), opened);
        self.file_read_again(key);
    }

    /// Forgets what a file said and reads it again if it is shown.
    pub(super) fn read_file_again(&mut self, key: &(String, String)) {
        self.file_tools.files.remove(key);
        self.every_pane(Self::load_shown_file);
    }

    pub(super) fn forget_file(&mut self, path: &str) {
        if let Some(cwd) = self.folder() {
            self.file_tools.files.remove(&(cwd, path.to_owned()));
        }
    }

    /// The tab of a file of a thread was closed. Another thread of the same folder may show it.
    pub(super) fn forget_file_of(&mut self, thread: &str, path: &str) {
        let row = { self.view.shell.thread(thread) }.map(|row| &**row);
        let Some(row) = row.or_else(|| self.threads.row(thread)) else {
            return;
        };
        let key = (row.cwd.clone(), path.to_owned());
        if !self.is_file_shown(&key) {
            self.file_tools.files.remove(&key);
            self.browse.file.close_find(&key);
        }
    }

    #[must_use]
    pub fn opened_file(&self, path: &str) -> Option<&Opened> {
        let key = (self.folder()?, path.to_owned());
        self.file_tools.files.get(&key)
    }

    #[must_use]
    pub fn opened_line(&self, path: &str) -> Option<u32> {
        let key = (self.folder()?, path.to_owned());
        self.file_tools.lines.get(&key).copied()
    }

    /// The line of the pane's file to scroll to now, once.
    pub(super) fn take_jump(&mut self) -> Option<u32> {
        let key = self.file.clone()?;
        let Some(Opened::Ready {
            lines, truncated, ..
        }) = self.file_tools.files.get(&key)
        else {
            return None;
        };
        // A line past the beginning of a large file waits for the whole of it.
        let line = *self.file_tools.jumps.get(&key)?;
        if *truncated && line as usize > lines.len() && !self.whole_is_fresh(&key.1) {
            return None;
        }
        self.file_tools.jumps.remove(&key)
    }

    pub fn dismiss_failure(&mut self) {
        let row = self.thread_row();
        if let Some((thread, Some(error))) = row.map(|row| (row.id.clone(), row.error.clone())) {
            self.conversation.dismissed.insert((thread, error));
        }
    }
}
