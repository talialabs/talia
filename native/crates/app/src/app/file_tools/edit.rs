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

use super::{Key, Main};

/// Wakes the window when a write is due.
const WAKE: WakeKey = WakeKey::new(48);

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
}

impl Editing {
    fn new(contents: &str) -> Self {
        let shown = text::for_editor(contents);
        Self {
            edit: TextEdit::new(shown.clone()),
            base: contents.to_owned(),
            expected: Expected::Text(contents.to_owned()),
            save: Save::default(),
            conflict: None,
            seen: shown,
        }
    }

    /// The disk's text takes the editor's place; the caret stays where it can.
    fn take(&mut self, contents: &str) {
        contents.clone_into(&mut self.base);
        self.expected = Expected::Text(contents.to_owned());
        let shown = text::for_editor(contents);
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
        if unsaved {
            // Compared when it is written.
            return;
        }
        if !writable {
            self.file_tools.editing.remove(key);
            return;
        }
        match self.file_tools.editing.get_mut(key) {
            Some(editing) if editing.base != contents => editing.take(contents),
            Some(_) => {}
            None => {
                let editing = Editing::new(contents);
                self.file_tools
                    .editing
                    .insert(key.clone(), editing);
                if self.file_tools.shown.as_ref() == Some(key) {
                    self.hold_file(key);
                }
            }
        }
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
                // Nothing of it is needed once it is all on the disk and not shown.
                Effect::Closed => {
                    let editing = self.file_tools.editing.get(key);
                    if editing.is_some_and(|one| !one.is_unsaved()) {
                        self.file_tools.editing.remove(key);
                    }
                }
                Effect::Pending(_)
                | Effect::Saved(_)
                | Effect::FailureShown
                | Effect::FailureGone => {}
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
                    return self.written(key, contents, Ok(()));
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
                self.saving(&key, effects);
            }
        }
    }

    fn send_file_write(&mut self, key: Key, contents: String, call: Call) {
        self.call(call, move |main, answer| {
            main.written(key, contents, answer.map(|_| ()));
        });
    }

    fn written(&mut self, key: Key, contents: String, answer: Result<(), Refusal>) {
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
                    self.notice = Some(format!("Could not save file. {}", refusal.text));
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
        self.read_file_again(key);
    }
}
