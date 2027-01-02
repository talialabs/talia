//! What the user has to do for what runs, as the pill asks for it. It waits there beside the
//! approvals and questions ([`super::pill_asks`]), one at a time, and what is written about it is
//! kept as the answer to a question is: by its request, with its files, keys and dictation, on the
//! disk too. "Done" says that it is done; words alone say something about it, and it waits on.

use rune::Tx;
use talia_native_client::Action;
use talia_native_client::background::action::Need;
use talia_native_client::requests::Reply;
use talia_native_client::send::Outgoing;

use super::background::Done;
use super::notices::Notice;
use super::pasted::Place;
use super::pill::About;
use super::{Ask, Main, answer_files};

/// The one thing that is asked of it, as the id of a question.
const WORDS: &str = "words";

/// Why a message does not go yet.
pub(super) const BEFORE_IT: &str = "The message before it is still on its way.";

/// How its requests begin, which are this app's own.
const TO_DO: &str = "to-do:";

fn is_to_do(request: &str) -> bool {
    request.starts_with(TO_DO)
}

/// What was sent about one of them, until it is asked for no more.
pub struct Told {
    thread: String,
    message: String,
    request: String,
    /// The tasks that wait, and since when: marked anew, it is another wait.
    of: Vec<(String, Option<String>)>,
    done: bool,
    pub words: String,
    /// How many pictures and files went along.
    pub files: usize,
    /// The server has it.
    pub arrived: bool,
}

impl Main {
    /// Whether anything of the thread waits for the user: asked often, and seldom so.
    fn has_to_do(&self) -> bool {
        let listed = self.thread_row().and_then(|row| row.background.as_deref());
        match listed {
            Some(tasks) => tasks.iter().any(|task| task.needs_user),
            None => self.thread().is_some_and(|thread| {
                let mut tasks = thread.work.agents.iter().flat_map(|(_, tasks)| tasks);
                tasks.any(|task| task.needs_user)
            }),
        }
    }

    /// Each thing the user has to do in the open thread, with its request.
    pub(super) fn to_do(&self) -> Vec<(String, Need)> {
        let Some(thread) = self.thread_id().filter(|_| self.has_to_do()) else {
            return Vec::new();
        };
        let needs = self.background_lines().0.map(|line| line.needs());
        let needs = needs.unwrap_or_default();
        let name = |task: &String| format!("{TO_DO}{thread}:{task}");
        let listed = needs.iter().flat_map(|need| &need.tasks).map(name);
        let listed: Vec<String> = listed.collect();
        let mut taken = Vec::new();
        let named = |need: Need| {
            // Where one of several commands that wait for the same ends, what was written stays,
            // also when that was the one it is named after.
            let begun = { need.tasks.iter().map(name) }.find(|name| self.knows_ask(name));
            let begun = begun.or_else(|| {
                let (name, _) = self.asks.iter().find(|(name, ask)| {
                    ask.thread == thread
                        && !listed.contains(name)
                        && !taken.contains(*name)
                        && ask.waited.iter().any(|task| need.tasks.contains(task))
                })?;
                taken.push(name.clone());
                Some(name.clone())
            });
            (begun.unwrap_or_else(|| name(&need.key)), need)
        };
        needs.into_iter().map(named).collect()
    }

    /// Whether what is not in that list is known to wait no more. The thread can be here before the
    /// server's list with its row, and while a turn runs the row says nothing: then the agents'
    /// own lists do, of which not all is shown.
    fn knows_to_do(&self, request: &str) -> bool {
        let shell = &self.view.shell;
        let Some(row) = self.thread_row().filter(|_| shell.loaded && !shell.copied) else {
            return false;
        };
        if row.background.is_some() {
            return true;
        }
        self.thread().is_some_and(|thread| {
            let waited = self.asks.get(request).map(|ask| &ask.waited);
            let is_it = |task: &str| {
                request == format!("{TO_DO}{}:{task}", row.id)
                    || waited.is_some_and(|waited| waited.iter().any(|one| one == task))
            };
            let mut tasks = thread.work.agents.iter().flat_map(|(_, tasks)| tasks);
            thread.loaded && !thread.behind && !tasks.any(|task| task.needs_user && is_it(&task.id))
        })
    }

    /// Notes which tasks wait for each thing that something is written about.
    fn note_waited(&mut self) {
        for (request, need) in self.to_do() {
            if let Some(ask) = self.asks.get_mut(&request) {
                ask.waited = need.tasks;
            }
        }
    }

    /// The one in the pill, with its request.
    #[must_use]
    pub fn to_do_in_pill(&self) -> Option<(String, Need)> {
        let shown = self.pill_ask()?.waits;
        let mut all = self.to_do().into_iter();
        all.find(|(request, _)| shown.about == About::ForUser && *request == shown.request)
    }

    /// The question that stands for it while its field is there: its thread, its request, and that.
    pub(super) fn to_do_asked(&self) -> Option<(String, String, Vec<String>)> {
        let (request, _) = self.to_do_in_pill()?;
        Some((
            self.thread_id()?.to_owned(),
            request,
            vec![WORDS.to_owned()],
        ))
    }

    /// What is being written about the one in the pill.
    #[must_use]
    pub fn to_do_ask(&self) -> Option<&Ask> {
        let request = self.asking.as_ref().filter(|request| is_to_do(request))?;
        let shown = self.pill_ask()?.waits.request == *request;
        self.asks.get(request).filter(|_| shown)
    }

    /// Whether a request may still have to be done; none for one that is not of this kind. Of a
    /// thread that is not open nobody knows.
    pub(super) fn may_do(&self, request: &str, thread: &str) -> Option<bool> {
        is_to_do(request).then(|| {
            self.thread_id() != Some(thread)
                || self.to_do().iter().any(|(one, _)| one == request)
                || !self.knows_to_do(request)
        })
    }

    /// The same task asks for something else now, or anew. A press that was on its way is not for
    /// that; the words stay, and so does the caret.
    pub(super) fn settle_to_do(&mut self) {
        self.note_waited();
        let now = self.to_do_in_pill().filter(|_| self.to_do_ask().is_some());
        let now = now.map(|(request, need)| (request, need.words, need.marked));
        if now == self.pill.to_do {
            return;
        }
        let before = std::mem::replace(&mut self.pill.to_do, now);
        let (Some(before), Some(now)) = (before, &self.pill.to_do) else {
            return;
        };
        if before.0 == now.0 {
            self.pill.typed_on |= self.pill.answering;
            if let Some(ask) = self.ask_mut() {
                ask.shown = None;
            }
        }
    }

    /// Why nothing about it can go to the agent now: where the thread takes no message it cannot.
    #[must_use]
    pub fn to_do_held(&self) -> Option<&'static str> {
        if let Some(why) = self.no_answer_now() {
            return Some(why);
        }
        // A message would decline it. One that nobody hears any more is not in the way.
        let mut approvals = self.approvals();
        if approvals.any(|approval| approval.waiting.reply != Reply::Lost) {
            Some("Answer the approval first.")
        } else if self.rewinding() {
            Some("The thread is being rewound.")
        } else if self.handoff_closes_composer() {
            Some("This thread has moved to another machine.")
        } else if self.missing_folder().is_some() {
            Some("The folder of this thread is gone.")
        } else if self.open_clone().is_some() {
            Some("The project is still being cloned.")
        } else if { self.thread_id() }.is_some_and(|thread| self.would_overtake(thread)) {
            Some(BEFORE_IT)
        } else {
            None
        }
    }

    /// Whether there is something to send about it, and why it cannot go yet.
    pub(crate) fn to_do_words(&self, request: &str) -> (bool, Option<&'static str>) {
        let Some(thread) = self.thread_id() else {
            return (false, None);
        };
        let given = !self.answer_words(request).trim().is_empty()
            || self.answer_has_files(thread, request, WORDS);
        let held = self.keys_block_at(&Place::answer(thread, request));
        let waits = held.or_else(|| self.answer_waits(thread, request, None));
        (given, self.to_do_held().or(waits))
    }

    /// Where the pictures and files beside those words are kept.
    pub(super) fn to_do_files(&self) -> Option<String> {
        let ask = self.to_do_ask()?;
        let request = self.asking.as_deref()?;
        Some(answer_files::key(&ask.thread, request, WORDS))
    }

    /// What was last said of it from here, while it waits as it did then.
    #[must_use]
    pub fn told_of(&self, need: &Need) -> Option<&Told> {
        let of_it = |told: &&Told| {
            !told.done
                && Some(told.thread.as_str()) == self.thread_id()
                && need.marks.iter().any(|mark| told.of.contains(mark))
        };
        self.background.told.iter().rfind(of_it)
    }

    /// The user has done it: a message of theirs says so, which wakes the agent. What is written
    /// about it goes along; what is in the message's field stays there, as do the changes that
    /// wait for the next message.
    pub fn say_done(&mut self, request: &str, tx: &mut Tx) {
        self.tell_agent(request, true, tx);
    }

    /// Sends what is written about it. It is not done by that: the mark stays the agent's to take
    /// down.
    pub fn say_about(&mut self, request: &str, tx: &mut Tx) {
        self.tell_agent(request, false, tx);
    }

    fn tell_agent(&mut self, request: &str, done: bool, tx: &mut Tx) {
        let need = { self.to_do().into_iter() }.find(|(one, _)| one == request);
        let (Some((_, need)), Some(row)) = (need, self.thread_row()) else {
            return;
        };
        let (thread, leave_plan) = (row.id.clone(), row.plan_mode);
        if self.dictating_answer() {
            return;
        }
        let words = self.answer_words(request).trim().to_owned();
        let written = !words.is_empty() || self.answer_has_files(&thread, request, WORDS);
        // Return comes here too, where the button would not be pressed and says why.
        if let Some(why) = self.to_do_held() {
            if done || written {
                self.notify(Notice::error(why));
            }
            return;
        }
        if let Some(why) = self.keys_block_at(&Place::answer(&thread, request)) {
            self.notify(Notice::error(why));
            return;
        }
        if self.answer_is_held(&thread, request, None) {
            return;
        }
        if !done && !written {
            return;
        }
        let files = answer_files::key(&thread, request, WORDS);
        let message = Outgoing {
            id: self.new_id("command"),
            text: match done {
                true => need.done(&words),
                false => need.about(&words),
            },
            queue: self.follow_up_queues(false),
            follows: self.goes_into_turn(&thread),
            leave_plan,
            pictures: self.field.take(&files),
            files: self.take_files(&files),
            done: if done { need.tasks } else { Vec::new() },
            ..Outgoing::default()
        };
        self.set_answer_words(request, String::new());
        if let Some(ask) = self.asks.get_mut(request) {
            ask.error = None;
        }
        self.background.told.push(Told {
            thread: thread.clone(),
            message: message.id.clone(),
            request: request.to_owned(),
            of: need.marks.clone(),
            done,
            words,
            files: message.pictures.len() + message.files.len(),
            arrived: false,
        });
        if done {
            let done = Done::new(&thread, &message.id, need.marks);
            self.background.done.push(done);
        }
        self.notice = self.field_says(&thread);
        self.record_branch();
        self.message_sent_off(&thread);
        // A "Done" alone has nothing that somebody wrote.
        if written {
            self.sending(&thread, &message);
        }
        self.show_sent(&thread, &message);
        self.follow_sent(tx);
        self.act(Action::Send { thread, message });
        self.settle_requests();
        self.follow_background();
    }

    /// The server has the message `message`, if it is about something to be done.
    pub(super) fn about_taken(&mut self, message: &Outgoing, sequence: i64) {
        let mut done = self.background.done.iter_mut();
        if let Some(done) = done.find(|done| done.message == message.id) {
            done.sequence = Some(sequence);
        }
        let mut told = self.background.told.iter_mut();
        if let Some(told) = told.find(|told| told.message == message.id) {
            told.arrived = true;
        }
    }

    /// A message about something to be done did not arrive, or nobody knows: that waits for the
    /// user as before, with their words in its field, and it is said. False for any other message.
    pub(super) fn about_not_sent(
        &mut self,
        thread: &str,
        message: &Outgoing,
        reason: &str,
        maybe_arrived: bool,
    ) -> bool {
        let told = { self.background.told.iter() }.position(|told| told.message == message.id);
        let told = told.map(|at| self.background.told.remove(at));
        if message.done.is_empty() && told.is_none() {
            return false;
        }
        self.background
            .done
            .retain(|done| done.message != message.id);
        self.message_answered(thread, None);
        self.sending_ended(thread, message);
        self.sent_gone(thread, &message.id);
        let done = !message.done.is_empty();
        let what = if done { "\u{201c}Done\u{201d}" } else { "this" };
        let said = match maybe_arrived {
            true => format!(
                "It is not known whether {what} was sent. {reason} \
                 Look at the thread before you {} it again.",
                if done { "press" } else { "send" }
            ),
            false if done => format!("{what} was not sent. {reason}"),
            false => format!("Not sent. {reason}"),
        };
        let Some(told) = told else {
            // Of a connection that was replaced: its words are the message's.
            if let Some((_, words)) = message.text.split_once("\n\n") {
                self.put_back(thread, words.to_owned());
            }
            self.field.give_back(thread, message.pictures.clone());
            self.give_files_back(thread, message.files.clone());
            self.say(Some(thread), said);
            return true;
        };
        let error = (!done).then(|| said.clone());
        let request = told.request.clone();
        let pane = self.pane_of(thread);
        if let Some(pane) = pane {
            self.in_pane(pane, |main| main.about_back(told, message, reason, error));
        } else {
            self.about_back(told, message, reason, error);
        }
        // Said on its card, where that is.
        let on_card = pane.is_some() && self.knows_ask(&request);
        if done || !on_card {
            self.say(Some(thread), said);
        }
        true
    }

    /// What was written stands in its field again, or where that is gone in the message's.
    fn about_back(&mut self, told: Told, message: &Outgoing, reason: &str, error: Option<String>) {
        let (thread, request) = (told.thread, told.request);
        self.asks.entry(request.clone()).or_insert_with(|| Ask {
            thread: thread.clone(),
            questions: vec![WORDS.to_owned()],
            waited: told.of.iter().map(|(task, _)| task.clone()).collect(),
            ..Ask::default()
        });
        let since = self.answer_words(&request);
        let words = [told.words.trim(), since.trim()];
        let words: Vec<&str> = words.into_iter().filter(|one| !one.is_empty()).collect();
        self.set_answer_words(&request, words.join("\n\n"));
        let files = answer_files::key(&thread, &request, WORDS);
        self.field.give_back(&files, message.pictures.clone());
        self.give_files_back(&files, message.files.clone());
        self.mark_gone_files(&files, reason);
        if let Some(ask) = self.asks.get_mut(&request) {
            ask.error = error;
        }
        if self.thread_id() == Some(&thread) {
            self.settle_requests();
        }
    }

    fn set_answer_words(&mut self, request: &str, words: String) {
        if self.is_asking(request) {
            self.answer_field.replace_text(words.clone());
        }
        if let Some(ask) = self.asks.get_mut(request) {
            let answer = ask.answers.entry(WORDS.to_owned()).or_default();
            answer.custom = words;
        }
    }

    /// Shows words about the one in the pill as sent, for a picture of that.
    pub(crate) fn note_told(&mut self, words: &str) {
        let told = self.thread_id().map(str::to_owned);
        let told = told.zip(self.to_do_in_pill());
        self.background
            .told
            .extend(told.map(|(thread, (request, need))| Told {
                thread,
                message: String::new(),
                request,
                of: need.marks,
                done: false,
                words: words.to_owned(),
                files: 0,
                arrived: true,
            }));
    }

    /// Forgets what was said of what nobody has to do any more.
    pub(super) fn forget_told(&mut self) {
        if self.background.told.is_empty() {
            return;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let waits = self.to_do();
        self.background.told.retain(|told| {
            let of_it =
                |(_, need): &(String, Need)| need.marks.iter().any(|mark| told.of.contains(mark));
            !told.arrived || told.thread != thread || !told.done && waits.iter().any(of_it)
        });
    }
}
