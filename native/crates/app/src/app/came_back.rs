//! A message that the server did not answer for comes back into the field, though the server may
//! have it. Once the thread shows the message, by its id, what came back leaves the field again,
//! unless it has been changed since. The web app leaves it there, to be sent a second time.
//!
//! The id is not kept on disk: what a start brings back stays in the field.

use std::sync::Arc;

use talia_native_client::attached::words;
use talia_native_client::send::Outgoing;
use talia_native_client::thread::{Kind, ThreadView};

use super::Main;
use super::quotes::{put, written};

const SHOWN: &str = "The thread shows the message that came back, so it left the field.";

/// What one such message put into the field.
pub(super) struct Part {
    id: String,
    words: String,
    pictures: Vec<Arc<[u8]>>,
    files: Vec<u64>,
    /// It armed "Fresh context" again.
    fresh: bool,
}

impl Part {
    pub(super) fn of(message: &Outgoing, fresh: bool) -> Self {
        let pictures = message.pictures.iter();
        Self {
            id: message.id.clone(),
            words: message.text.clone(),
            pictures: pictures.map(|one| Arc::clone(&one.bytes)).collect(),
            files: message.files.iter().map(|file| file.tag).collect(),
            fresh,
        }
    }
}

/// What has come back into one thread's field.
pub(super) struct CameBack {
    /// The latest first, as their words stand.
    parts: Vec<Part>,
    /// What stood in the field before the first of them.
    before: String,
    /// The field's words as the last of them left them.
    left: String,
    /// Something in the field was in doubt before the first of them: that stays in doubt.
    doubted: bool,
}

impl Main {
    /// The words of the thread's own field, wherever they are.
    pub(super) fn field_words(&mut self, thread: &str) -> String {
        // While a question has the field of a side chat they are aside.
        if let Some(words) = self.side_words_aside(thread) {
            return words.to_owned();
        }
        match self.side_field(thread) {
            Some(field) => written(field),
            None => self.own_words(thread),
        }
    }

    fn set_field_words(&mut self, thread: &str, words: &str) {
        if self.side_chat(thread).is_some() {
            self.in_side_words(thread, |field| put(field, words));
        } else {
            self.set_own_words(thread, words);
        }
    }

    /// `part` has just been put back into a field that said `before`, and of which it was
    /// already not known whether it had arrived when `doubted`.
    pub(super) fn came_back(&mut self, thread: &str, part: Part, before: String, doubted: bool) {
        let left = self.field_words(thread);
        match self.came_back.get_mut(thread) {
            // Nothing was changed since the one before.
            Some(kept) if kept.left == before => {
                kept.parts.insert(0, part);
                kept.left = left;
            }
            _ => {
                let parts = vec![part];
                let kept = CameBack {
                    parts,
                    before,
                    left,
                    doubted,
                };
                self.came_back.insert(thread.to_owned(), kept);
            }
        }
    }

    /// What `view` shows by now was sent: it leaves the field.
    pub(super) fn settle_came_back(&mut self, view: &ThreadView) {
        let thread = view.id.as_str();
        while let Some(mut kept) = self.came_back.remove(thread) {
            let Some(at) = kept.parts.iter().position(|part| shows(view, &part.id)) else {
                self.came_back.insert(thread.to_owned(), kept);
                return;
            };
            let part = kept.parts.remove(at);
            // Changed: it is the person's now, all of it.
            if self.field_words(thread) != kept.left || !self.still_holds(thread, &part) {
                return;
            }
            self.take_out(thread, &part);
            // A send that waits was of these words too.
            self.take_back_held(thread, SHOWN);
            let words = { kept.parts.iter().map(|part| part.words.as_str()) }
                .chain([kept.before.as_str()])
                .filter(|words| !words.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            let words = self.with_added(thread, words, &kept.left);
            if words != kept.left {
                self.set_field_words(thread, &words);
            }
            if kept.parts.is_empty() {
                if !kept.doubted {
                    self.drop_doubt(thread);
                }
                return;
            }
            kept.left = self.field_words(thread);
            self.came_back.insert(thread.to_owned(), kept);
        }
    }

    /// The app has put a chip into these words, or taken one out: that is no change of them.
    pub(super) fn came_back_says(&mut self, thread: &str, before: &str, after: &str) {
        let kept = self.came_back.get_mut(thread);
        if let Some(kept) = kept.filter(|kept| kept.left == before) {
            after.clone_into(&mut kept.left);
        }
    }

    /// The words with the chips of what was attached since: `left` had them.
    fn with_added(&self, thread: &str, words: String, left: &str) -> String {
        let named = words::ids(left);
        let pictures = { self.pictures_for(thread).iter() }
            .filter(|one| named.contains(&words::picture_id(one)))
            .map(|one| words::picture_link(&one.id, &one.name));
        let files = { self.files_for(thread).iter() }
            .filter(|one| named.contains(&words::file_id(one)))
            .map(words::file_link);
        words::ensured(&words, pictures.chain(files))
    }

    fn still_holds(&self, thread: &str, part: &Part) -> bool {
        let pictures = self.pictures_for(thread);
        let files = self.attached_files().get(thread);
        { part.pictures.iter() }.all(|bytes| {
            let mut all = pictures.iter();
            all.any(|one| Arc::ptr_eq(&one.bytes, bytes))
        }) && { part.files.iter() }
            .all(|tag| files.is_some_and(|files| files.iter().any(|file| file.tag == *tag)))
    }

    /// The pictures and files of `part` leave; what was added stays.
    fn take_out(&mut self, thread: &str, part: &Part) {
        let mut pictures = self.field.take(thread);
        pictures
            .retain(|one| !{ part.pictures.iter() }.any(|bytes| Arc::ptr_eq(&one.bytes, bytes)));
        self.field.give_back(thread, pictures);
        let mut files = self.take_files(thread);
        files.retain(|file| !part.files.contains(&file.tag));
        self.give_files_back(thread, files);
        if part.fresh {
            self.fresh.remove(thread);
        }
    }

    /// Nothing is left of what came back that could be sent a second time.
    fn drop_doubt(&mut self, thread: &str) {
        if self.may_have_arrived(thread) {
            self.forget_doubt(thread);
        }
    }
}

/// Whether the thread has the message of this id, as a row, in its queue, or about to start.
pub(super) fn shows(view: &ThreadView, id: &str) -> bool {
    let row = { view.items.iter() }
        .any(|item| matches!(item.kind, Kind::User { .. }) && item.message.as_deref() == Some(id));
    row || view.queued.iter().any(|one| one.message == id)
        || (view.rewind.starting_messages.iter()).any(|one| one == id)
}
