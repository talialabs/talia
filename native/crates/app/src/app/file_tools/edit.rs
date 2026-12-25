//! Typing into a file: the editor's text, when it is written, and what happens when the disk says
//! something else than what the text was made from.
//!
//! The web app writes over whatever is there. Here the file is read before every write, and when
//! it is not the one that was read before, nothing is written until the person has chosen.
//! The write names the text that was read, so that talia's server refuses a file that changed
//! between the two; a server that does not know the field writes over such a change.

use rune::{TextEdit, Tx, WakeKey};
use rune_kit::CodeLayoutHandle;
use serde_json::Value;
use talia_native_client::connection::State as Connection;
use talia_native_client::file_tools::save::{Effect, Save};
use talia_native_client::file_tools::{self, FILE_CHANGED, Form, markdown, text};
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal, file_link};

use crate::file_tools_view::SCROLL_PATH as SCROLL;

use super::super::notices::Notice;
use super::{Key, Main};

/// Wakes the window when a write is due.
const WAKE: WakeKey = WakeKey::new(48);
/// A place further to the right than this is scrolled to.
const SIDEWAYS: f32 = 320.0;
/// Editors kept besides those with something unsaved.
const KEPT: usize = 8;
/// How long after a write that was not answered a file that is not shown is tried again.
const RETRY: Millis = 5_000;

/// What the disk is expected to hold when the next write is made.
#[derive(Debug)]
enum Expected {
    Text(String),
    /// It is gone, and the person wants it back.
    Missing,
    /// It could not be compared, and the person wants theirs all the same.
    Anything,
}

/// What was found instead.
#[derive(Debug)]
pub enum Disk {
    Changed(String),
    /// It has grown past what is read.
    Large,
    /// It cannot be read: it may be gone.
    Unreadable(String),
}

/// A file that is open in the editor.
pub struct Editing {
    pub edit: TextEdit,
    /// Where its lines were drawn, for scrolling to one of them.
    pub layout: CodeLayoutHandle,
    /// The file as it came, with its own line endings: what the text was made from.
    base: String,
    /// The file's line break, from the last text of it that had one.
    line_end: &'static str,
    expected: Expected,
    /// The text of a write that was sent and not answered: the disk may hold it.
    sent: Option<String>,
    /// When to try again, after the server did not answer.
    retry: Option<Millis>,
    save: Save,
    conflict: Option<Disk>,
    /// The editor's text when it was last looked at.
    seen: String,
    /// The message that says a write failed, while it does.
    failure: Option<u64>,
    /// Its lines are indented with tabs, so Tab types one.
    tabs: bool,
    /// The server refused the last write as changed, and it is being compared again.
    turned_away: bool,
    /// How many writes of it the server refused as changed.
    refusals: u32,
}

/// What the line numbers take of the editor's width, about.
const NUMBERS: f32 = 72.0;

/// Room under a line of the editor for a comment.
pub struct Room {
    /// Counted from zero.
    pub line: usize,
    pub height: f32,
    /// What its height is measured by.
    pub key: String,
    /// The comment's id; none for the one being written.
    pub comment: Option<String>,
}

fn indented_with_tabs(contents: &str) -> bool {
    contents.lines().any(|line| line.starts_with('\t'))
}

/// The line break of `contents`, if it has one.
fn line_end_of(contents: &str) -> Option<&'static str> {
    contents
        .contains(['\r', '\n'])
        .then(|| text::line_break(contents))
}

impl Editing {
    fn new(contents: &str) -> Self {
        let shown = text::for_editor(contents).into_owned();
        Self {
            edit: TextEdit::new(shown.clone()),
            layout: CodeLayoutHandle::new(),
            base: contents.to_owned(),
            line_end: line_end_of(contents).unwrap_or("\n"),
            expected: Expected::Text(contents.to_owned()),
            sent: None,
            retry: None,
            save: Save::default(),
            conflict: None,
            seen: shown,
            failure: None,
            tabs: indented_with_tabs(contents),
            turned_away: false,
            refusals: 0,
        }
    }

    /// The disk's text takes the editor's place; the caret stays where it can.
    fn take(&mut self, contents: &str) {
        contents.clone_into(&mut self.base);
        self.tabs = indented_with_tabs(contents);
        self.line_end = line_end_of(contents).unwrap_or(self.line_end);
        self.expected = Expected::Text(contents.to_owned());
        (self.sent, self.retry) = (None, None);
        let shown = text::for_editor(contents).into_owned();
        if self.edit.text != shown {
            let caret = shown.floor_char_boundary(self.edit.focus);
            self.edit = TextEdit::new(shown.clone());
            (self.edit.anchor, self.edit.focus) = (caret, caret);
        }
        self.seen = shown;
    }

    #[must_use]
    pub fn indents_with_tabs(&self) -> bool {
        self.tabs
    }

    /// Something typed is not on the disk.
    #[must_use]
    pub fn is_unsaved(&self) -> bool {
        self.save.unsaved().is_some()
    }

    #[must_use]
    pub fn is_writing(&self) -> bool {
        self.save.is_writing()
    }

    #[must_use]
    pub fn has_failed(&self) -> bool {
        self.save.has_failed()
    }

    /// How many writes the server refused because the file was not what had been read.
    #[must_use]
    pub fn server_refusals(&self) -> u32 {
        self.refusals
    }

    /// The question that waits, if one does.
    #[must_use]
    pub fn conflict(&self) -> Option<&Disk> {
        self.conflict.as_ref()
    }
}

impl Main {
    pub(super) fn key_of(&self, path: &str) -> Option<Key> {
        let cwd = self.thread_row()?.cwd.clone();
        Some((cwd, path.to_owned()))
    }

    /// The file of this path in the thread's folder, when it is open in the editor.
    #[must_use]
    pub fn editing(&self, path: &str) -> Option<&Editing> {
        self.file_tools.editing.get(&self.key_of(path)?)
    }

    /// The editor's text, for the field to change.
    pub fn file_editor_mut(&mut self, path: &str) -> Option<&mut TextEdit> {
        let key = self.key_of(path)?;
        self.file_editor_of(&key)
    }

    /// Something typed in this file of a thread is not written yet.
    #[must_use]
    pub fn is_file_unsaved(&self, thread: &str, path: &str) -> bool {
        let row = { self.view.shell.thread(thread) }.map(|row| &**row);
        let key = row.map(|row| (row.cwd.clone(), path.to_owned()));
        let editing = key.and_then(|key| self.file_tools.editing.get(&key));
        editing.is_some_and(Editing::is_unsaved)
    }

    /// The same for a field, which knows its file by the folder too: whichever pane is worked for
    /// when something is typed.
    pub(crate) fn file_editor_of(&mut self, key: &Key) -> Option<&mut TextEdit> {
        Some(&mut self.file_tools.editing.get_mut(key)?.edit)
    }

    /// What was read of a file: the editor takes it, unless something typed is not saved yet.
    pub(crate) fn file_read(&mut self, key: &Key, answer: &Value) {
        let Some((contents, truncated)) = file_link::contents(answer) else {
            return;
        };
        let path = &key.1;
        // Files of the host, outside the project, are only read.
        let writable = !truncated
            && answer["readOnly"] != true
            && !path.starts_with('/')
            && !path.starts_with('~')
            && file_tools::form(path) != Form::Picture;
        self.notice_typing(key);
        let unsaved = self
            .file_tools
            .editing
            .get(key)
            .is_some_and(Editing::is_unsaved);
        // What is typed and not written is compared with the disk when it is written.
        if !unsaved {
            if !writable {
                self.file_tools.editing.remove(key);
                return;
            }
            match self.file_tools.editing.get_mut(key) {
                Some(editing) if editing.base != contents => editing.take(contents),
                Some(_) => {}
                None => {
                    let editing = Editing::new(contents);
                    self.make_room(key);
                    self.file_tools.editing.insert(key.clone(), editing);
                    if self.is_file_shown(key) {
                        self.hold_file(key);
                    }
                }
            }
        }
        if writable {
            self.check_session();
        }
        // A file opened at a line: the editor goes there.
        if self.is_file_shown(key)
            && let Some(line) = self.file_tools.jumps.remove(key)
        {
            self.reveal_line(key, line);
        }
    }

    /// The file cannot be read: an editor that holds nothing of the person's goes, so that this
    /// is what is shown.
    pub(crate) fn file_unreadable(&mut self, key: &Key) {
        let editing = self.file_tools.editing.get(key);
        if editing.is_some_and(|one| !one.is_unsaved() && !one.is_writing()) {
            self.file_tools.editing.remove(key);
        }
    }

    /// Drops the editors that hold nothing of the person's, when there are many.
    fn make_room(&mut self, key: &Key) {
        if self.file_tools.editing.len() > KEPT {
            let shown = self.of_all_panes(|main| main.file.clone());
            let shown: Vec<_> = shown.into_iter().flatten().collect();
            self.file_tools.editing.retain(|one, editing| {
                editing.is_unsaved() || editing.is_writing() || shown.contains(one) || one == key
            });
        }
    }

    fn reveal_line(&mut self, key: &Key, line: u32) {
        let Some(editing) = self.file_tools.editing.get_mut(key) else {
            return;
        };
        let line = line.saturating_sub(1) as usize;
        let start = { editing.edit.text.split_inclusive('\n') }
            .take(line)
            .map(str::len)
            .sum();
        (editing.edit.anchor, editing.edit.focus) = (start, start);
        self.file_tools.reveal.insert(key.clone(), start);
    }

    /// Selects the bytes from `start` to `end` of the editor's text and scrolls to them.
    pub fn reveal_range(&mut self, path: &str, start: usize, end: usize) {
        let Some(key) = self.key_of(path) else {
            return;
        };
        let Some(editing) = self.file_tools.editing.get_mut(&key) else {
            return;
        };
        let text = &editing.edit.text;
        let (start, end) = (
            text.floor_char_boundary(start),
            text.floor_char_boundary(end),
        );
        (editing.edit.anchor, editing.edit.focus) = (start, end);
        self.file_tools.reveal.insert(key, start);
    }

    /// Scrolls the pane's editor to what is to be shown in it, if something is.
    #[expect(clippy::cast_precision_loss, reason = "lines of a file")]
    pub(crate) fn scroll_editor(&mut self, tx: &mut Tx) {
        let Some(key) = self.file.clone() else {
            return;
        };
        let Some(at) = self.file_tools.reveal.remove(&key) else {
            return;
        };
        let Some(editing) = self.file_tools.editing.get(&key) else {
            return;
        };
        let high = crate::look::code_line(self.device());
        let place = editing.layout.position_for_byte(at);
        let [x, y] = place.unwrap_or_else(|| {
            let before = editing.edit.text.get(..at).unwrap_or_default();
            [0.0, before.matches('\n').count() as f32 * high]
        });
        let line = editing.edit.text.get(..at).unwrap_or_default();
        let line = line.matches('\n').count();
        let rooms = self.comment_rooms(&key.1);
        let above = rooms.iter().filter(|room| room.line < line);
        let y = y + above.map(|room| room.height).sum::<f32>();
        // Something of what stands before it and above it stays in sight.
        let x = if x > SIDEWAYS {
            x - SIDEWAYS / 2.0
        } else {
            0.0
        };
        let editor = format!("{}/{SCROLL}", self.pane_key());
        tx.scroll_to(editor, x, (y - 3.0 * high).max(0.0));
    }

    /// The rooms between the lines of a file that is in the editor: its comments, each under its
    /// last line, and the one being written.
    #[must_use]
    pub fn comment_rooms(&self, path: &str) -> Vec<Room> {
        let Some(editing) = self.editing(path) else {
            return Vec::new();
        };
        let kept = self.file_comments(path).into_iter();
        let kept = kept.map(|record| (record.end_index, Some(record.context_id.clone())));
        let writing = self.writing_file_comment(path).map(|line| (line, None));
        let places: Vec<_> = kept.chain(writing).collect();
        if places.is_empty() {
            return Vec::new();
        }
        let last = editing.edit.text.matches('\n').count();
        let room = |(line, comment): (usize, Option<String>)| {
            let key = self.room_key(comment.as_deref());
            let measured = self.file_tools.measured.get(&key).copied();
            Room {
                line: line.min(last),
                height: measured.unwrap_or(if comment.is_some() { 80.0 } else { 150.0 }),
                key,
                comment,
            }
        };
        places.into_iter().map(room).collect()
    }

    fn room_key(&self, comment: Option<&str>) -> String {
        format!("{}/{}", self.pane_key(), comment.unwrap_or("new"))
    }

    /// The width a comment between the lines has: what is in sight beside the numbers.
    #[must_use]
    pub fn room_width(&self) -> f32 {
        let wide = self.file_tools.measured.get(&self.pane_key()).copied();
        (wide.unwrap_or(560.0) - NUMBERS).clamp(180.0, 720.0)
    }

    /// A room, or the editor of a pane, was laid out. Says whether that changes anything.
    pub(crate) fn measured(&mut self, key: &str, points: f32) -> bool {
        let known = self.file_tools.measured.get(key);
        if points <= 0.0 || known.is_some_and(|known| (known - points).abs() < 0.5) {
            return false;
        }
        self.file_tools.measured.insert(key.to_owned(), points);
        true
    }

    /// The pointer is over this line of the editor, or over none. Says whether that is news.
    pub(crate) fn point_at_line(&mut self, pane: &str, path: &str, line: Option<usize>) -> bool {
        let over = { self.key_of(path).zip(line) }.map(|(key, line)| (pane.to_owned(), key, line));
        let left = over.is_none()
            && self
                .file_tools
                .over
                .as_ref()
                .is_some_and(|one| one.0 != pane);
        if left || self.file_tools.over == over {
            return false;
        }
        self.file_tools.over = over;
        true
    }

    /// The line "+" stands beside: the one the pointer is over, while no comment is being written.
    #[must_use]
    pub fn line_to_comment(&self, path: &str) -> Option<usize> {
        let (pane, key, line) = self.file_tools.over.as_ref()?;
        let here = *pane == self.pane_key() && self.key_of(path).as_ref() == Some(key);
        let free = self.thread_id().is_some() && self.writing_line_comment().is_none();
        (here && free).then_some(*line)
    }

    /// The file is shown: its writes go on.
    pub(super) fn hold_file(&mut self, key: &Key) {
        let now = self.file_tools.now;
        if let Some(editing) = self.file_tools.editing.get_mut(key) {
            let effects = editing.save.hold(now);
            self.saving(key, effects);
        }
    }

    /// The file is left: what waits is written at once.
    pub(super) fn leave_file(&mut self, key: &Key) {
        self.notice_typing(key);
        let now = self.file_tools.now;
        if let Some(editing) = self.file_tools.editing.get_mut(key) {
            let effects = editing.save.leave(now);
            self.saving(key, effects);
        }
    }

    /// Takes what was typed since the last look.
    fn notice_typing(&mut self, key: &Key) {
        let now = self.file_tools.now;
        let Some(editing) = self.file_tools.editing.get_mut(key) else {
            return;
        };
        if editing.edit.text == editing.seen {
            return;
        }
        editing.seen.clone_from(&editing.edit.text);
        let contents = text::for_disk(&editing.seen, &editing.base, editing.line_end);
        let effects = editing.save.edit(contents, now);
        self.saving(key, effects);
    }

    /// The field's text or caret changed.
    pub fn file_typed(&mut self, path: &str, now: Millis, tx: &mut Tx) {
        self.file_tools.now = now;
        let Some(key) = self.key_of(path) else {
            return;
        };
        let again = self.file_tools.editing.get(&key);
        if again.is_some_and(|one| one.edit.text != one.seen) {
            self.file_read_again(&key);
            self.follow_file_comments(path);
        }
        self.notice_typing(&key);
        self.wake_for_files(tx);
    }

    /// A box of the rendered Markdown was pressed: its marker, at `at` of the editor's text, is
    /// rewritten, and saved as something typed is.
    pub fn tick_task(&mut self, path: &str, at: usize, checked: bool, now: Millis, tx: &mut Tx) {
        let Some(key) = self.key_of(path) else {
            return;
        };
        let Some(editing) = self.file_tools.editing.get_mut(&key) else {
            return;
        };
        let Some(text) = markdown::with_task(&editing.edit.text, at, checked) else {
            return;
        };
        // One step to undo; the caret stays where it was, the length being the same.
        let (anchor, focus) = (editing.edit.anchor, editing.edit.focus);
        editing.edit.replace_text_recorded(text);
        (editing.edit.anchor, editing.edit.focus) = (anchor, focus);
        self.file_typed(path, now, tx);
    }

    /// Writes what was typed now rather than after the pause.
    pub fn write_file_now(&mut self, path: &str) {
        let Some(key) = self.key_of(path) else {
            return;
        };
        self.notice_typing(&key);
        let now = self.file_tools.now;
        if let Some(editing) = self.file_tools.editing.get_mut(&key) {
            let effects = editing.save.write_now(now);
            self.saving(&key, effects);
        }
    }

    /// What is due: writes, and taking up what waited for the connection.
    pub(crate) fn files_tick(&mut self, now: Millis, tx: &mut Tx) {
        if let Some(due) = self.files_due(now) {
            tx.wake_at_unix_key(WAKE, due);
        }
        self.every_pane(|main| main.scroll_editor(tx));
    }

    /// [`Main::files_tick`] without a window, for a server that is not shown. When there is more
    /// to do.
    pub(super) fn files_due(&mut self, now: Millis) -> Option<Millis> {
        self.file_tools.now = now;
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let regained = connected && !self.file_tools.online;
        self.file_tools.online = connected;
        if regained {
            self.write_what_was_left();
        }
        let keys: Vec<Key> = self.file_tools.editing.keys().cloned().collect();
        for key in keys {
            self.notice_typing(&key);
            let Some(editing) = self.file_tools.editing.get_mut(&key) else {
                continue;
            };
            let mut effects = editing.save.set_writable(connected, now);
            effects.extend(editing.save.tick(now));
            self.saving(&key, effects);
            self.try_again(&key, connected);
        }
        let page = self.pages_due(now);
        let editing = self.file_tools.editing.values();
        editing
            .filter_map(|one| one.save.due().into_iter().chain(one.retry).min())
            .chain(page)
            .min()
    }

    /// A file whose write was not answered, though the connection stands: it is said, and one
    /// that is not shown is sent again. The one that is shown goes on by itself.
    fn try_again(&mut self, key: &Key, connected: bool) {
        let now = self.file_tools.now;
        let Some(editing) = self.file_tools.editing.get_mut(key) else {
            return;
        };
        if !connected || editing.retry.is_none_or(|due| due > now) {
            return;
        }
        editing.retry = None;
        if !editing.is_unsaved() || editing.conflict.is_some() {
            return;
        }
        if editing.failure.is_none() {
            let said = Notice::warning(format!("Not saved yet: {}", key.1))
                .text("The server did not answer. It is tried again.")
                .stays();
            let id = self.notify(said);
            if let Some(editing) = self.file_tools.editing.get_mut(key) {
                editing.failure = Some(id);
            }
        }
        if !self.is_file_shown(key) {
            self.flush_file(key);
        }
    }

    /// Writes what waits of one file now, shown or not.
    fn flush_file(&mut self, key: &Key) {
        self.notice_typing(key);
        let now = self.file_tools.now;
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let shown = self.is_file_shown(key);
        let Some(editing) = self.file_tools.editing.get_mut(key) else {
            return;
        };
        if !editing.is_unsaved() {
            return;
        }
        let mut effects = editing.save.set_writable(connected, now);
        effects.extend(editing.save.hold(now));
        if shown {
            effects.extend(editing.save.write_now(now));
        } else {
            effects.extend(editing.save.leave(now));
        }
        self.saving(key, effects);
    }

    /// Starts every write that can be made: before a quit, and as the server is put aside.
    pub(crate) fn write_all_files(&mut self) {
        let keys: Vec<Key> = self.file_tools.editing.keys().cloned().collect();
        for key in keys {
            self.flush_file(&key);
        }
    }

    /// The paths of the files with something that is not on the disk, in order.
    #[must_use]
    pub(crate) fn unsaved_files(&self) -> Vec<String> {
        let editing = self.file_tools.editing.iter();
        let mut paths: Vec<String> = editing
            .filter(|(_, one)| one.is_unsaved() || one.edit.text != one.seen)
            .map(|(key, _)| key.1.clone())
            .collect();
        paths.sort();
        paths
    }

    /// One of them is on its way, or about to be.
    #[must_use]
    pub(super) fn files_pending(&self) -> bool {
        let mut editing = self.file_tools.editing.values();
        editing.any(|one| one.is_unsaved() && (one.is_writing() || one.save.due().is_some()))
    }

    /// The editors of the screen this one takes the place of. What was under way there is not
    /// answered any more, so each starts again from what is not saved.
    pub(in crate::app) fn take_over_files(&mut self, old: &mut Main) {
        let now = old.file_tools.now;
        self.file_tools.now = now;
        for (key, mut editing) in std::mem::take(&mut old.file_tools.editing) {
            let typed = editing.edit.text != editing.seen;
            let unsaved = if typed {
                editing.seen.clone_from(&editing.edit.text);
                let contents = text::for_disk(&editing.seen, &editing.base, editing.line_end);
                Some(contents)
            } else {
                editing.save.unsaved().map(str::to_owned)
            };
            editing.save = Save::default();
            editing.save.set_writable(false, now);
            if let Some(unsaved) = unsaved {
                editing.save.edit(unsaved, now);
            }
            if editing.conflict.is_some() {
                editing.save.refuse(now);
            }
            (editing.failure, editing.retry) = (None, None);
            editing.turned_away = false;
            self.file_tools.editing.insert(key, editing);
        }
    }

    /// The connection is back: what a file that is no longer shown still holds is written.
    fn write_what_was_left(&mut self) {
        let now = self.file_tools.now;
        let left: Vec<Key> = { self.file_tools.editing.iter() }
            .filter(|(key, one)| {
                one.is_unsaved() && one.conflict.is_none() && !self.is_file_shown(key)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in left {
            let Some(editing) = self.file_tools.editing.get_mut(&key) else {
                continue;
            };
            let mut effects = editing.save.set_writable(true, now);
            effects.extend(editing.save.hold(now));
            effects.extend(editing.save.leave(now));
            self.saving(&key, effects);
        }
    }

    fn wake_for_files(&self, tx: &mut Tx) {
        let due = { self.file_tools.editing.values() }.filter_map(|one| one.save.due());
        if let Some(due) = due.min() {
            tx.wake_at_unix_key(WAKE, due);
        }
    }

    fn saving(&mut self, key: &Key, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Write(contents) => self.compare_and_write(key.clone(), contents),
                Effect::FailureGone => {
                    let editing = self.file_tools.editing.get_mut(key);
                    if let Some(id) = editing.and_then(|one| one.failure.take()) {
                        self.dismiss_notice(id);
                    }
                }
                // The editor stays, with what can be undone in it.
                Effect::Closed | Effect::Pending(_) | Effect::Saved(_) | Effect::FailureShown => {}
            }
        }
    }

    /// Reads the file, and writes it only if it is still the one the text was made from.
    fn compare_and_write(&mut self, key: Key, contents: String) {
        let call = file_link::read(&key.0, &key.1);
        self.call(call, move |main, answer| {
            main.compared(key, contents, answer);
        });
    }

    fn compared(&mut self, key: Key, contents: String, answer: Result<Value, Refusal>) {
        // What was typed while the file was read.
        self.notice_typing(&key);
        let now = self.file_tools.now;
        let Some(editing) = self.file_tools.editing.get_mut(&key) else {
            return;
        };
        // A write that was never answered was made all the same.
        if let (Some(sent), Ok(value)) = (&editing.sent, &answer)
            && file_link::contents(value) == Some((sent.as_str(), false))
        {
            editing.expected = Expected::Text(sent.clone());
            editing.sent = None;
        }
        // What the write may go over: all of what was just read.
        let read = { answer.as_ref().ok() }
            .and_then(file_link::contents)
            .and_then(|(disk, cut)| (!cut).then(|| disk.to_owned()));
        let found = match answer {
            Ok(value) => match file_link::contents(&value) {
                Some((disk, false)) if disk == contents => {
                    // Somebody else has written the same.
                    return self.file_written(key, contents, Ok(()));
                }
                Some((disk, false)) => match &editing.expected {
                    Expected::Text(expected) if disk == expected => None,
                    Expected::Anything => None,
                    Expected::Text(_) | Expected::Missing => Some(Disk::Changed(disk.to_owned())),
                },
                _ => match editing.expected {
                    Expected::Anything => None,
                    _ => Some(Disk::Large),
                },
            },
            Err(refusal) if refusal.tag == NOT_REACHED => return self.file_lost(&key),
            Err(refusal) => match editing.expected {
                Expected::Missing | Expected::Anything => None,
                Expected::Text(_) => Some(Disk::Unreadable(refusal.text)),
            },
        };
        match found {
            None => {
                let call = file_tools::write(&key.0, &key.1, &contents, read.as_deref());
                self.send_file_write(key, contents, call);
            }
            // Nothing the person did would be lost: the text is as it was read.
            Some(Disk::Changed(disk))
                if contents == editing.base
                    && editing.save.unsaved() == Some(contents.as_str()) =>
            {
                editing.take(&disk);
                let effects = editing.save.give_up();
                self.saving(&key, effects);
            }
            Some(found) => {
                editing.turned_away = false;
                editing.conflict = Some(found);
                let effects = editing.save.refuse(now);
                // The question stands over the editor. A file that is left has none.
                if !self.is_file_shown(&key) {
                    self.notify(
                        Notice::warning(format!("Not saved: {} changed on disk", key.1))
                            .text("Open the file again to choose which to keep.")
                            .stays(),
                    );
                }
                self.saving(&key, effects);
            }
        }
    }

    fn send_file_write(&mut self, key: Key, contents: String, call: Call) {
        if let Some(editing) = self.file_tools.editing.get_mut(&key) {
            editing.sent = Some(contents.clone());
        }
        self.count_write(&key);
        self.call(call, move |main, answer| {
            main.count_write(&key);
            main.file_written(key, contents, answer.map(|_| ()));
        });
    }

    /// The server did not answer: the text stays, and is sent again.
    fn file_lost(&mut self, key: &Key) {
        let now = self.file_tools.now;
        if let Some(editing) = self.file_tools.editing.get_mut(key) {
            editing.retry = Some(now + RETRY);
            let effects = editing.save.lost(now);
            self.saving(key, effects);
        }
    }

    fn file_written(&mut self, key: Key, contents: String, answer: Result<(), Refusal>) {
        let now = self.file_tools.now;
        let Some(editing) = self.file_tools.editing.get_mut(&key) else {
            return;
        };
        let effects = match answer {
            // Changed between the read and the write: compared again, which asks. Once only,
            // so that a server that goes on refusing is a write that failed.
            Err(refusal) if refusal.tag == FILE_CHANGED && !editing.turned_away => {
                editing.turned_away = true;
                editing.refusals += 1;
                return self.compare_and_write(key, contents);
            }
            Ok(()) => {
                editing.turned_away = false;
                editing.base.clone_from(&contents);
                editing.expected = Expected::Text(contents.clone());
                (editing.sent, editing.retry) = (None, None);
                let said = editing.failure.take();
                if let Some(id) = said {
                    self.dismiss_notice(id);
                }
                // What the listing and the rendered forms are made from.
                self.keep_written(&key, &contents);
                let Some(editing) = self.file_tools.editing.get_mut(&key) else {
                    return;
                };
                editing.save.written(true, now)
            }
            Err(refusal) if refusal.tag == NOT_REACHED => return self.file_lost(&key),
            Err(refusal) => {
                let effects = editing.save.written(false, now);
                if effects.contains(&Effect::FailureShown) {
                    let said = Notice::error("Could not save file")
                        .text(format!("{}: {}", key.1, refusal.text))
                        .stays();
                    let id = self.notify(said);
                    if let Some(editing) = self.file_tools.editing.get_mut(&key) {
                        editing.failure = Some(id);
                    }
                }
                effects
            }
        };
        self.saving(&key, effects);
    }

    /// The person's text stays: it is written over what is there.
    pub fn keep_my_file(&mut self, path: &str) {
        let Some(key) = self.key_of(path) else {
            return;
        };
        let now = self.file_tools.now;
        let Some(editing) = self.file_tools.editing.get_mut(&key) else {
            return;
        };
        let Some(found) = editing.conflict.take() else {
            return;
        };
        editing.expected = match found {
            // What the person was asked about; another change since asks again.
            Disk::Changed(disk) => Expected::Text(disk),
            Disk::Large => Expected::Anything,
            Disk::Unreadable(_) => Expected::Missing,
        };
        let effects = editing.save.keep_mine(now);
        self.saving(&key, effects);
    }

    /// The file's text stays: what was typed is given up.
    pub fn take_disk_file(&mut self, path: &str) {
        let Some(key) = self.key_of(path) else {
            return;
        };
        let Some(editing) = self.file_tools.editing.get_mut(&key) else {
            return;
        };
        let Some(found) = editing.conflict.take() else {
            return;
        };
        let effects = editing.save.give_up();
        if let Disk::Changed(disk) = found {
            editing.take(&disk);
            self.saving(&key, effects);
        } else {
            self.file_tools.editing.remove(&key);
        }
        self.read_file_again(&key);
    }
}

#[cfg(test)]
mod unsaved_text {
    use rune::QuitResponse;
    use serde_json::json;
    use talia_native_client::{Action, Event, Store};

    use super::*;
    use crate::app::right::Surface;
    use crate::app::{App, Server};

    const PATH: &str = "notes.txt";

    /// The last request of `method`, by its number, with what it writes.
    fn asked(main: &Main, method: &str) -> Option<(u64, Value)> {
        let Server::Scripted(actions) = &main.server else {
            return None;
        };
        actions.iter().rev().find_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
    }

    fn reads(main: &mut Main, number: u64, contents: &str) {
        let answer = Ok(json!({"contents": contents, "truncated": false}));
        main.heard(Event::Answered { number, answer });
    }

    fn read(main: &mut Main, contents: &str) {
        let (number, _) = asked(main, "projects.readFile").expect("a read");
        reads(main, number, contents);
    }

    fn write(main: &mut Main, answer: Result<Value, Refusal>) -> String {
        let (number, payload) = asked(main, "projects.writeFile").expect("a write");
        main.heard(Event::Answered { number, answer });
        payload["contents"].as_str().expect("contents").to_owned()
    }

    fn opened(contents: &str) -> App {
        let folder = std::env::temp_dir().join("talia-native-review-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        crate::scenes::tools(&mut app, false);
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File(PATH.to_owned()));
        read(main, contents);
        assert!(main.editing(PATH).is_some());
        app
    }

    fn types(main: &mut Main, text: &str) {
        main.file_editor_mut(PATH).expect("the editor").text = text.to_owned();
        let key = main.key_of(PATH).expect("a key");
        main.notice_typing(&key);
    }

    fn text_of(main: &Main) -> String {
        main.editing(PATH).expect("the editor").edit.text.clone()
    }

    #[test]
    fn what_is_typed_while_an_undone_text_is_compared_stays() {
        let mut app = opened("one\n");
        let main = app.main_mut().expect("the main screen");
        types(main, "one!\n");
        types(main, "one\n");
        main.write_file_now(PATH);
        // The comparison is under way, and the person types on.
        types(main, "one, and a long thought\n");
        read(main, "agent\n");
        let editing = main.editing(PATH).expect("the editor");
        assert_eq!(editing.edit.text, "one, and a long thought\n");
    }

    #[test]
    fn an_own_write_whose_answer_was_lost_is_no_foreign_change() {
        let mut app = opened("one\n");
        let main = app.main_mut().expect("the main screen");
        types(main, "one two\n");
        main.write_file_now(PATH);
        read(main, "one\n");
        // It was written, and the connection broke before the answer.
        let lost = Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection broke before the server answered.".to_owned(),
        };
        write(main, Err(lost));
        types(main, "one two three\n");
        let key = main.key_of(PATH).expect("a key");
        let editing = main.file_tools.editing.get_mut(&key).expect("the editor");
        let effects = editing.save.set_writable(true, 0);
        main.saving(&key, effects);
        main.write_file_now(PATH);
        read(main, "one two\n");
        assert!(main.editing(PATH).expect("the editor").conflict().is_none());
    }

    #[test]
    fn a_windows_file_that_was_emptied_keeps_its_line_breaks() {
        let mut app = opened("a\r\nb\r\n");
        let main = app.main_mut().expect("the main screen");
        types(main, "");
        main.write_file_now(PATH);
        read(main, "a\r\nb\r\n");
        assert_eq!(write(main, Ok(json!({}))), "");
        // Undone, or pasted anew.
        types(main, "a\nb\n");
        main.write_file_now(PATH);
        read(main, "");
        let (_, payload) = asked(main, "projects.writeFile").expect("a write");
        assert_eq!(payload["contents"], "a\r\nb\r\n");
    }

    #[test]
    fn an_answer_older_than_the_last_write_does_not_take_the_editor_back() {
        let mut app = opened("one\n");
        let main = app.main_mut().expect("the main screen");
        let key = main.key_of(PATH).expect("a key");
        main.refresh_file(&key);
        let (early, _) = asked(main, "projects.readFile").expect("a read");
        types(main, "one two\n");
        main.write_file_now(PATH);
        read(main, "one\n");
        write(main, Ok(json!({})));
        reads(main, early, "one\n");
        assert_eq!(text_of(main), "one two\n");
    }

    #[test]
    fn a_left_file_whose_write_timed_out_is_written_or_spoken_of() {
        let mut app = opened("one\n");
        let main = app.main_mut().expect("the main screen");
        main.file_tools.online = true;
        types(main, "one two\n");
        main.close_surface(&Surface::File(PATH.to_owned()).id());
        read(main, "one\n");
        let refusal = Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The time was over.".to_owned(),
        };
        write(main, Err(refusal));
        let before = asked(main, "projects.readFile");
        let mut tx = Tx::default();
        main.files_tick(10_000, &mut tx);
        main.files_tick(100_000, &mut tx);
        assert!(main.editing(PATH).expect("the editor").is_unsaved());
        assert!(asked(main, "projects.readFile") != before || main.notice.is_some());
    }

    #[test]
    fn a_write_the_server_turns_away_is_compared_again_and_asked_about() {
        let changed = || Refusal {
            tag: FILE_CHANGED.to_owned(),
            text: "It has changed since it was read. Nothing was written.".to_owned(),
        };
        let expected = |main: &Main| {
            let (_, payload) = asked(main, "projects.writeFile").expect("a write");
            payload["expected"].clone()
        };
        let hash = |of: &str| file_tools::write("", "", "", Some(of));
        let hash = |of: &str| hash(of).payload["expected"].clone();
        let mut app = opened("one\n");
        let main = app.main_mut().expect("the main screen");
        types(main, "one two\n");
        main.write_file_now(PATH);
        read(main, "one\n");
        assert_eq!(expected(main), hash("one\n"));
        // It changed between the read and the write.
        write(main, Err(changed()));
        read(main, "agent\n");
        assert!(main.editing(PATH).expect("the editor").conflict().is_some());
        main.keep_my_file(PATH);
        read(main, "agent\n");
        // What the person was shown is what may be written over.
        assert_eq!(expected(main), hash("agent\n"));
        // A server that goes on refusing a file that reads the same is not asked for ever.
        write(main, Err(changed()));
        read(main, "agent\n");
        let (last, _) = asked(main, "projects.writeFile").expect("a write");
        write(main, Err(changed()));
        assert_eq!(
            asked(main, "projects.writeFile").map(|one| one.0),
            Some(last)
        );
        assert!(main.editing(PATH).expect("the editor").has_failed());
    }

    #[test]
    fn a_quit_waits_for_what_is_typed_to_be_written() {
        let mut app = opened("one\n");
        types(app.main_mut().expect("the main screen"), "one two\n");
        let mut tx = Tx::default();
        assert!(matches!(app.quit_asked(&mut tx), QuitResponse::Defer));
        assert!(app.quit_question().is_none());
        let main = app.main_mut().expect("the main screen");
        read(main, "one\n");
        assert_eq!(write(main, Ok(json!({}))), "one two\n");
        assert!(app.files_tick_all(1, &mut tx));
        assert!(matches!(app.quit_asked(&mut tx), QuitResponse::Quit));
    }

    #[test]
    fn a_quit_names_what_cannot_be_written() {
        let mut app = opened("one\n");
        types(app.main_mut().expect("the main screen"), "one two\n");
        let mut tx = Tx::default();
        assert!(matches!(app.quit_asked(&mut tx), QuitResponse::Defer));
        read(app.main_mut().expect("the main screen"), "agent\n");
        assert!(app.files_tick_all(1, &mut tx));
        let named = app.quit_question().expect("a question");
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].path, PATH);
        app.stay(&mut tx);
        assert!(app.quit_question().is_none());
    }
}
