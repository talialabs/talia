//! Pictures and files beside the answer to a question, in the pill and in a side chat. They are
//! kept as those of a message are, under a key of their own for each question, so that they have
//! the same limits, uploads and drafts on the disk. The answer names them (`questionAttachments.ts`).

use std::collections::{BTreeMap, HashMap};

use talia_native_client::answering::Attached;
use talia_native_client::places::files::{File, Upload};
use talia_native_client::requests::{Answer, Asked};
use talia_native_client::send::{MOST_PICTURES, Picture};
use talia_native_client::thread::{Kind, Status};
use talia_native_client::wire::Question;

use super::Main;
use super::notices::Notice;

/// The answers to a request that were sent, until the server has them: the words typed for them
/// and what they took along.
pub(super) struct Sent {
    thread: String,
    /// The thread of the message that has it if it comes too late: for a subagent's question the
    /// one above, where it was answered.
    message: String,
    typed: Vec<String>,
    by_question: BTreeMap<String, Attached>,
}

const ADDED: &str =
    "The files of an answer were added after you pressed send. Look at it, then send again.";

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

fn names_of(attached: &Attached) -> impl Iterator<Item = &str> {
    let pictures = attached.pictures.iter().map(|one| one.name.as_str());
    pictures.chain(attached.files.iter().map(|one| one.name.as_str()))
}

/// Whether the answer that the card has came with a file of this name.
fn has_file(asked: &Asked, name: &str) -> bool {
    asked.files.iter().any(|file| file["name"] == name)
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
        if waits {
            return key.to_owned();
        }
        // Where the rest of the answer went, as [`Main::forget_ask`] does it.
        let here = self.side_chat(thread).is_none() && self.is_asked_here(thread);
        let to = self.thread_id().filter(|_| here).unwrap_or(thread);
        to.to_owned()
    }

    /// The question of `request` once its card is closed, as some thread that is read here has it.
    /// That it does not wait any more is said before what was answered.
    fn closed_question(&self, request: &str) -> Option<&Asked> {
        let open = { self.thread().into_iter() }.flat_map(|thread| thread.items.iter());
        let aside = self.side_views().flat_map(|view| view.items.iter());
        let closed = { open.chain(self.child_items()).chain(aside) }
            .filter(|item| item.status != Status::Running);
        { closed.map(|item| &item.kind) }.find_map(|kind| match kind {
            Kind::Question(asked) if asked.request == request => Some(asked),
            _ => None,
        })
    }

    /// The answer to `request` may have arrived, and the card, which is seen, is not closed: what
    /// it was answered with is said after that it does not wait any more.
    pub(super) fn is_undecided(&self, request: &str, sent: bool) -> bool {
        let open = { self.thread().into_iter() }.flat_map(|thread| thread.items.iter());
        let aside = self.side_views().flat_map(|view| view.items.iter());
        sent && { open.chain(self.child_items()).chain(aside) }.any(|item| {
            item.status == Status::Running
                && matches!(&item.kind, Kind::Question(asked) if asked.request == request)
        })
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

    /// What goes with these answers, which are sent now. It stays known until they have arrived,
    /// and so do their words.
    pub(super) fn take_answer_files(
        &mut self,
        (thread, message): (&str, &str),
        request: &str,
        questions: &[String],
        answers: &HashMap<String, Answer>,
    ) -> BTreeMap<String, Attached> {
        let typed = questions.iter().filter_map(|id| answers.get(id));
        let typed: Vec<String> = { typed.map(|answer| answer.custom.trim()) }
            .filter(|typed| !typed.is_empty())
            .map(str::to_owned)
            .collect();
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
        if !by_question.is_empty() || !typed.is_empty() {
            let sent = Sent {
                thread: thread.to_owned(),
                message: message.to_owned(),
                typed,
                by_question: by_question.clone(),
            };
            self.sent_answer_files().insert(request.to_owned(), sent);
        }
        by_question
    }

    /// The answers did not arrive: their files stand beside them again.
    pub(super) fn answer_files_back(&mut self, request: &str, why: &str, maybe_arrived: bool) {
        let Some(sent) = self.sent_answer_files().remove(request) else {
            return;
        };
        if !self.asks.contains_key(request) && !self.a_side_asks(request) {
            // The question is gone too.
            if !(maybe_arrived && self.sent_has_arrived(request, &sent)) {
                self.sent_to_message(sent);
            }
            return;
        }
        for (question, attached) in sent.by_question {
            let key = key(&sent.thread, request, &question);
            self.field.give_back(&key, attached.pictures);
            self.give_files_back(&key, attached.files);
            self.mark_gone_files(&key, why);
        }
    }

    /// Whether the closed card has the answer: its words, and what went with it.
    fn sent_has_arrived(&self, request: &str, sent: &Sent) -> bool {
        let Some(asked) = self.closed_question(request) else {
            return false;
        };
        let mut files = sent.by_question.values().flat_map(names_of);
        files.all(|name| has_file(asked, name)) && { sent.typed.iter() }
            .all(|typed| self.words_arrived(request, typed))
    }

    /// Another connection takes the place of the one the answers went over.
    pub(super) fn all_answer_files_back(&mut self) {
        let requests: Vec<String> = self.sent_answer_files().keys().cloned().collect();
        for request in requests {
            self.answer_files_back(&request, "", true);
        }
    }

    /// The request was answered or dismissed here, and is gone. What is beside it still was
    /// dismissed with it; what went with the answer waits for the server's word.
    pub(super) fn forget_answer_files(&mut self, thread: &str, request: &str) {
        self.drop_attached(&of_request(thread, request));
    }

    /// The server has the answers to this request, and what went with them.
    pub(super) fn answer_taken(&mut self, request: &str) {
        self.sent_answer_files().remove(request);
    }

    /// Whether the closed card has these words among its answers: they were sent, and the server's
    /// word for it did not come.
    pub(super) fn words_arrived(&self, request: &str, typed: &str) -> bool {
        let said = self.said_to(request);
        said.iter().any(|said| said == typed.trim())
    }

    /// The answers that the closed card of this request has.
    pub(super) fn said_to(&self, request: &str) -> Vec<String> {
        let asked = self.closed_question(request);
        asked.map_or_else(Vec::new, |asked| {
            asked.given.iter().map(|(_, said)| said.clone()).collect()
        })
    }

    /// Whether the closed card has all that is kept under this key: an answer that arrived after
    /// the app was quit.
    fn has_arrived(&self, key: &str, request: &str) -> bool {
        // What is still being read was not sent.
        if self.pictures_coming(key) + self.files_coming(key) > 0 {
            return false;
        }
        let Some(asked) = self.closed_question(request) else {
            return false;
        };
        let pictures = self.pictures_for(key).iter().map(|one| one.name.as_str());
        let files = self.files_for(key).iter().map(|one| one.name.as_str());
        { pictures.chain(files) }.all(|name| has_file(asked, name))
    }

    /// An answer that came too late goes to the message.
    fn sent_to_message(&mut self, sent: Sent) {
        let to = sent.message;
        if !sent.by_question.is_empty() {
            self.take_back_held(&to, ADDED);
        }
        if !sent.typed.is_empty() {
            self.put_back(&to, sent.typed.join("\n\n"));
        }
        for attached in sent.by_question.into_values() {
            self.field.give_back(&to, attached.pictures);
            self.give_files_back(&to, attached.files);
        }
        self.notify(Notice::warning("Answer not sent").text(
            "The question was closed before the answer arrived. It is with the message now.",
        ));
    }

    /// What is on its way with answers, by the key it had: a quit does not lose it.
    pub(super) fn answer_files_under_way(
        &self,
    ) -> impl Iterator<Item = (String, &[Picture], &[File])> {
        self.sent_files().iter().flat_map(|(request, sent)| {
            let questions = sent.by_question.iter();
            questions.map(move |(question, attached)| {
                let key = key(&sent.thread, request, question);
                (key, &*attached.pictures, &*attached.files)
            })
        })
    }

    /// Files whose question nobody knows any more, as after a start or a new connection, go to the
    /// thread's message. `waits`: whether a request still does.
    pub(super) fn settle_answer_files(
        &mut self,
        thread: &str,
        waits: impl Fn(&Self, &str) -> bool,
    ) {
        for from in self.keys_from(&format!("{thread}{MARK}")) {
            let rest = from.split_once(MARK).map_or("", |(_, rest)| rest);
            let request = rest.split('\u{241f}').next().unwrap_or_default();
            if waits(self, request) {
                continue;
            }
            if self.has_arrived(&from, request) {
                self.drop_all_attached(&from);
                continue;
            }
            self.take_back_held(thread, ADDED);
            self.move_attached(&from, thread);
        }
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
        let all = self.answer_keys(thread, request).into_iter();
        let (arrived, keys): (Vec<_>, Vec<_>) = all.partition(|key| self.has_arrived(key, request));
        for key in arrived {
            self.drop_all_attached(&key);
        }
        if !keys.is_empty() {
            self.take_back_held(to, ADDED);
        }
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
        self.take_back_held(to, ADDED);
        self.move_attached(&from, to);
        Some(true)
    }
}
