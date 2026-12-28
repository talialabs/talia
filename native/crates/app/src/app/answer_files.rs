//! Pictures and files beside the answer to a question, in the pill and in a side chat. They are
//! kept as those of a message are, under a key of their own for each question, so that they have
//! the same limits, uploads and drafts on the disk. The answer names them (`questionAttachments.ts`).

use std::collections::BTreeMap;

use talia_native_client::answering::Attached;
use talia_native_client::places::files::Upload;
use talia_native_client::send::MOST_PICTURES;
use talia_native_client::wire::Question;

use super::Main;
use super::notices::Notice;

/// What the answers to a request took along, until the server has them.
pub(super) struct Sent {
    thread: String,
    by_question: BTreeMap<String, Attached>,
}

const MARK: &str = "\u{241f}answer\u{241f}";

/// The keys of all questions of a request begin so.
fn of_request(thread: &str, request: &str) -> String {
    format!("{thread}{MARK}{request}\u{241f}")
}

fn key(thread: &str, request: &str, question: &str) -> String {
    format!("{}{question}", of_request(thread, request))
}

/// Whether this is where an answer keeps its files, and not a thread.
pub(super) fn is_answer_key(key: &str) -> bool {
    key.contains(MARK)
}

impl Main {
    /// Whether the server takes files with an answer. One that has not said what it can is asked.
    fn answers_take_files(&self) -> bool {
        let able = &self.server_config().value()["environment"]["capabilities"];
        !able.is_object() || able["questionAttachments"] == true
    }

    fn takes_files(&self, question: &Question) -> bool {
        question.allow_custom_answer != Some(false) && self.answers_take_files()
    }

    /// Where the files beside the answer in the pill are kept. None where it takes none.
    #[must_use]
    pub fn answer_files(&self) -> Option<String> {
        let (asked, ask, question) = self.asks()?;
        self.takes_files(question)
            .then(|| key(&ask.thread, &asked.request, &question.id))
    }

    /// Where what is attached in a side chat is kept: with the answer, or with its message.
    #[must_use]
    pub fn side_files(&self, thread: &str) -> String {
        let asked =
            { self.side_asked(thread) }.filter(|(_, _, question, _)| self.takes_files(question));
        asked.map_or_else(
            || thread.to_owned(),
            |(asked, _, question, _)| key(thread, &asked.request, &question.id),
        )
    }

    /// Where something that is attached under this key of an answer goes: into the thread's message
    /// once the answer is on its way or the question is gone.
    pub(super) fn attaching_to_answer(&self, key: &str) -> String {
        let Some((thread, rest)) = key.split_once(MARK) else {
            return key.to_owned();
        };
        let request = rest.split('\u{241f}').next().unwrap_or_default();
        let waits = { self.asks.get(request) }.is_some_and(|ask| !ask.responding) || {
            self.side_asked(thread)
        }
        .is_some_and(|(asked, ask, ..)| asked.request == request && !ask.responding);
        let to = if waits { key } else { thread };
        to.to_owned()
    }

    /// Every place where the answers to a request have something, or something comes.
    fn answer_keys(&self, thread: &str, request: &str) -> Vec<String> {
        self.keys_from(&of_request(thread, request))
    }

    fn keys_from(&self, start: &str) -> Vec<String> {
        let pictures = self.field.pictures.keys();
        let mut keys: Vec<String> = { pictures.chain(self.attached_files().keys()) }
            .cloned()
            .chain(self.coming_for())
            .filter(|key| key.starts_with(start))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        keys.retain(|key| self.has_attached(key));
        keys
    }

    pub(super) fn answer_has_files(&self, thread: &str, request: &str, question: &str) -> bool {
        self.has_attached(&key(thread, request, question))
    }

    pub(super) fn answers_have_files(&self, thread: &str, request: &str) -> bool {
        !self.answer_keys(thread, request).is_empty()
    }

    /// How many the other questions of the request of this key have: the limit is one for all.
    pub(super) fn beside_in_answer(&self, key: &str) -> usize {
        let Some((thread, rest)) = key.split_once(MARK) else {
            return 0;
        };
        let request = rest.split('\u{241f}').next().unwrap_or_default();
        let others = { self.answer_keys(thread, request).into_iter() }.filter(|one| one != key);
        others.map(|one| self.count_attached(&one)).sum()
    }

    fn count_attached(&self, key: &str) -> usize {
        self.pictures_for(key).len()
            + self.pictures_coming(key)
            + self.files_for(key).len()
            + self.files_coming(key)
    }

    /// Why an answer cannot go on yet: `question` alone, or with none every one of the request.
    #[must_use]
    pub fn answer_waits(
        &self,
        thread: &str,
        request: &str,
        question: Option<&str>,
    ) -> Option<&'static str> {
        let keys = match question {
            Some(question) => vec![key(thread, request, question)],
            None => self.answer_keys(thread, request),
        };
        let failed = |key: &String| {
            let mut files = self.files_for(key).iter();
            files.any(|file| matches!(file.upload, Upload::Failed(_)))
        };
        if keys.iter().any(failed) {
            return Some("A file was not uploaded. Try it again or remove it.");
        }
        let adds = |key: &String| self.adding_to(key);
        (keys.iter().any(adds)).then_some("The answer waits until its files are uploaded.")
    }

    /// Sends up again what the server has thrown away by now.
    pub(super) fn renew_answer_files(&mut self, thread: &str, request: &str) {
        for key in self.answer_keys(thread, request) {
            self.renew_files_of(&key);
        }
    }

    /// What goes with the answers that are sent now. It stays known until they have arrived.
    pub(super) fn take_answer_files(
        &mut self,
        thread: &str,
        request: &str,
        questions: &[String],
    ) -> BTreeMap<String, Attached> {
        let mut by_question = BTreeMap::new();
        for question in questions {
            let key = key(thread, request, question);
            let attached = Attached {
                pictures: self.field.take(&key),
                files: self.take_files(&key),
            };
            if !attached.is_empty() {
                by_question.insert(question.clone(), attached);
            }
        }
        if !by_question.is_empty() {
            let sent = Sent {
                thread: thread.to_owned(),
                by_question: by_question.clone(),
            };
            self.sent_answer_files().insert(request.to_owned(), sent);
        }
        by_question
    }

    /// The answers did not arrive: their files stand beside them again.
    pub(super) fn answer_files_back(&mut self, request: &str, why: &str) {
        let Some(sent) = self.sent_answer_files().remove(request) else {
            return;
        };
        for (question, attached) in sent.by_question {
            let key = key(&sent.thread, request, &question);
            self.field.give_back(&key, attached.pictures);
            self.give_files_back(&key, attached.files);
            self.mark_gone_files(&key, why);
        }
    }

    /// Another connection takes the place of the one the answers went over.
    pub(super) fn all_answer_files_back(&mut self) {
        let requests: Vec<String> = self.sent_answer_files().keys().cloned().collect();
        for request in requests {
            self.answer_files_back(&request, "");
        }
    }

    /// The request was answered or dismissed here, and is gone: its files are done with.
    pub(super) fn forget_answer_files(&mut self, thread: &str, request: &str) {
        self.sent_answer_files().remove(request);
        self.drop_attached(&of_request(thread, request));
    }

    /// The thread is gone, and its questions with it.
    pub(super) fn forget_answer_files_of(&mut self, thread: &str) {
        self.sent_answer_files()
            .retain(|_, sent| sent.thread != thread);
        self.drop_attached(&format!("{thread}{MARK}"));
    }

    fn drop_attached(&mut self, start: &str) {
        for key in self.keys_from(start) {
            self.drop_all_attached(&key);
        }
    }

    /// The request is gone without an answer from here: what was attached goes to the message of
    /// `to`, as the words do. True where there was something.
    pub(super) fn answer_files_to_message(
        &mut self,
        thread: &str,
        request: &str,
        to: &str,
    ) -> bool {
        let keys = self.answer_keys(thread, request);
        for key in &keys {
            self.move_attached(key, to);
        }
        !keys.is_empty()
    }

    /// A choice takes the place of the answer of one's own: its files go to the message of `to`.
    /// None, and nothing moves, where that has no room for them. Else whether there were any.
    pub(super) fn set_answer_files_aside(
        &mut self,
        (thread, request, question): (&str, &str, &str),
        to: &str,
    ) -> Option<bool> {
        let from = key(thread, request, question);
        let moving = self.count_attached(&from);
        if moving == 0 {
            return Some(false);
        }
        if moving + self.count_attached(to) > MOST_PICTURES {
            self.notify(Notice::error("The attachment limit has been reached."));
            return None;
        }
        self.move_attached(&from, to);
        Some(true)
    }
}
