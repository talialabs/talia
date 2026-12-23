//! Typing into a file: the editor's text, when it is written, and what happens when the disk says
//! something else than what the text was made from.
//!
//! The web app writes over whatever is there. Here the file is read before every write, and when
//! it is not the one that was read before, nothing is written until the person has chosen.
//! `projects.writeFile` takes no expected version, so a change between that read and the write
//! is not seen.

use rune::{TextEdit, Tx, WakeKey};
use serde_json::Value;
use talia_native_client::connection::State as Connection;
use talia_native_client::file_tools::save::{Effect, Save};
use talia_native_client::file_tools::{self, Form, text};
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal, file_link};

use crate::file_tools_view::{LINE, SCROLL};

use super::super::notices::Notice;
use super::{Key, Main};

/// Wakes the window when a write is due.
const WAKE: WakeKey = WakeKey::new(48);
/// Editors kept besides those with something unsaved.
const KEPT: usize = 8;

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
    /// The file as it came, with its own line endings: what the text was made from.
    base: String,
    expected: Expected,
    save: Save,
    conflict: Option<Disk>,
    /// The editor's text when it was last looked at.
    seen: String,
    /// The message that says a write failed, while it does.
    failure: Option<u64>,
}

impl Editing {
    fn new(contents: &str) -> Self {
        let shown = text::for_editor(contents).into_owned();
        Self {
            edit: TextEdit::new(shown.clone()),
            base: contents.to_owned(),
            expected: Expected::Text(contents.to_owned()),
            save: Save::default(),
            conflict: None,
            seen: shown,
            failure: None,
        }
    }

    /// The disk's text takes the editor's place; the caret stays where it can.
    fn take(&mut self, contents: &str) {
        contents.clone_into(&mut self.base);
        self.expected = Expected::Text(contents.to_owned());
        let shown = text::for_editor(contents).into_owned();
        if self.edit.text != shown {
            let caret = shown.floor_char_boundary(self.edit.focus);
            self.edit = TextEdit::new(shown.clone());
            (self.edit.anchor, self.edit.focus) = (caret, caret);
        }
        self.seen = shown;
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

    /// The question that waits, if one does.
    #[must_use]
    pub fn conflict(&self) -> Option<&Disk> {
        self.conflict.as_ref()
    }
}

impl Main {
    fn key_of(&self, path: &str) -> Option<Key> {
        let cwd = self.thread_row()?.cwd.clone();
        Some((cwd, path.to_owned()))
    }

    /// The file of this path in the thread's folder, when it is open in the editor.
    #[must_use]
    pub fn editing(&self, path: &str) -> Option<&Editing> {
        self.file_tools.editing.get(&self.key_of(path)?)
    }

    /// The editor's text, for the field to change.
    pub fn editor_mut(&mut self, path: &str) -> Option<&mut TextEdit> {
        let key = self.key_of(path)?;
        let editing = self.file_tools.editing.get_mut(&key)?;
        Some(&mut editing.edit)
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
                    if self.file_tools.shown.as_ref() == Some(key) {
                        self.hold_file(key);
                    }
                }
            }
        }
        // A file opened at a line: the editor goes there.
        if self.file_tools.shown.as_ref() == Some(key)
            && let Some(line) = self.take_jump()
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
        let files = &mut self.file_tools;
        if files.editing.len() > KEPT {
            let shown = files.shown.as_ref();
            files.editing.retain(|one, editing| {
                editing.is_unsaved() || editing.is_writing() || Some(one) == shown || one == key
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
        self.file_tools.reveal = Some(line);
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
        let line = text[..start].matches('\n').count();
        (editing.edit.anchor, editing.edit.focus) = (start, end);
        self.file_tools.reveal = Some(line);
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
        let contents = text::for_disk(&editing.seen, &editing.base);
        let effects = editing.save.edit(contents, now);
        self.saving(key, effects);
    }

    /// The field's text or caret changed.
    pub fn file_typed(&mut self, path: &str, now: Millis, tx: &mut Tx) {
        self.file_tools.now = now;
        let Some(key) = self.key_of(path) else {
            return;
        };
        self.notice_typing(&key);
        self.wake_for_files(tx);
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
        }
        self.wake_for_files(tx);
        if let Some(line) = self.file_tools.reveal.take() {
            // A few lines above it stay in sight.
            #[expect(clippy::cast_precision_loss, reason = "lines of a file")]
            let above = line.saturating_sub(3) as f32 * LINE;
            tx.scroll_to(SCROLL, 0.0, above);
        }
    }

    /// The connection is back: what a file that is no longer shown still holds is written.
    fn write_what_was_left(&mut self) {
        let now = self.file_tools.now;
        let shown = self.file_tools.shown.clone();
        let left: Vec<Key> = { self.file_tools.editing.iter() }
            .filter(|(key, one)| {
                Some(*key) != shown.as_ref() && one.is_unsaved() && one.conflict.is_none()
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
        let now = self.file_tools.now;
        let Some(editing) = self.file_tools.editing.get_mut(&key) else {
            return;
        };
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
            Err(refusal) if refusal.tag == NOT_REACHED => {
                let effects = editing.save.lost(now);
                return self.saving(&key, effects);
            }
            Err(refusal) => match editing.expected {
                Expected::Missing | Expected::Anything => None,
                Expected::Text(_) => Some(Disk::Unreadable(refusal.text)),
            },
        };
        match found {
            None => {
                let call = file_tools::write(&key.0, &key.1, &contents);
                self.send_file_write(key, contents, call);
            }
            // Nothing the person did would be lost: the text is as it was read.
            Some(Disk::Changed(disk)) if contents == editing.base => {
                editing.take(&disk);
                let effects = editing.save.give_up();
                self.saving(&key, effects);
            }
            Some(found) => {
                editing.conflict = Some(found);
                let effects = editing.save.refuse(now);
                // The question stands over the editor. A file that is left has none.
                if self.file_tools.shown.as_ref() != Some(&key) {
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
        self.call(call, move |main, answer| {
            main.file_written(key, contents, answer.map(|_| ()));
        });
    }

    fn file_written(&mut self, key: Key, contents: String, answer: Result<(), Refusal>) {
        let now = self.file_tools.now;
        let Some(editing) = self.file_tools.editing.get_mut(&key) else {
            return;
        };
        let effects = match answer {
            Ok(()) => {
                editing.base.clone_from(&contents);
                editing.expected = Expected::Text(contents.clone());
                // What the listing and the rendered forms are made from.
                self.keep_written(&key, &contents);
                let Some(editing) = self.file_tools.editing.get_mut(&key) else {
                    return;
                };
                editing.save.written(true, now)
            }
            Err(refusal) if refusal.tag == NOT_REACHED => editing.save.lost(now),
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
