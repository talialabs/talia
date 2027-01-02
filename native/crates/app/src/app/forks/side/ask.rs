//! A question asked in a side chat, answered in its pane. As in the thread, the field is then the
//! answer of one's own, and what was being written comes back afterwards.

use std::collections::HashMap;

use rune::Tx;
use talia_native_client::Action;
use talia_native_client::requests::{self, Answer, Asked};
use talia_native_client::thread::{Kind, Status};
use talia_native_client::time::Millis;
use talia_native_client::unsent::Answering;
use talia_native_client::wire::Question;

use crate::app::asked::{all_typed, half};
use crate::app::notices::Notice;
use crate::app::pages::Page;
use crate::app::pasted::Place;
use crate::app::quotes::{put, written};
use crate::app::{ADVANCE_AFTER, Main};
use crate::forks_view::{SIDE_FIELD, SIDE_PANE};
use crate::pane_view::{self, is_nowhere};

/// The parts of the window that are not over it.
const IN_THE_WINDOW: [&str; 4] = ["main-column", "sidebar", "details-column", "corner-buttons"];

pub struct Ask {
    pub request: String,
    /// The ids of its questions.
    questions: Vec<String>,
    pub index: usize,
    /// By question.
    answers: HashMap<String, Answer>,
    /// The answer or the dismissal is under way.
    pub responding: bool,
    /// The answer was sent, and may have arrived.
    sent: bool,
    /// What was in the field as the answer, or the dismissal, went.
    went_with: String,
    pub error: Option<String>,
    /// The message that was being written.
    pub(super) kept: String,
    /// When a picked choice goes on by itself.
    advance_at: Option<Millis>,
    /// Since when the question at [`Self::index`] has been on the screen.
    pub(in crate::app) shown: Option<f64>,
}

impl Ask {
    /// Nothing is half typed, here or for a question before this one.
    fn untyped(&self) -> bool {
        self.kept.trim().is_empty()
            && (self.answers.values()).all(|answer| answer.custom.trim().is_empty())
    }
}

impl Main {
    /// Whether `thread` stands beside a workflow's run, on the page in front.
    pub(in crate::app) fn shows_beside_run(&self, thread: &str) -> bool {
        let over = self.settings_page().is_some()
            || self.palette().is_some()
            || self.places.adding.is_some();
        !over && self.page() == Some(Page::Workflows) && self.side_shown() == Some(thread)
    }

    /// The question that waits in a side chat, the first if there are several.
    fn side_question(&self, thread: &str) -> Option<&Asked> {
        (self.side_items(thread))
            .filter_map(|kind| match kind {
                Kind::Question(asked) if asked.waiting.pending => Some(asked),
                _ => None,
            })
            .min_by_key(|asked| asked.waiting.since)
    }

    /// Whether a question waits in a side chat.
    pub(in crate::app) fn side_asks(&self) -> bool {
        let mut chats = self.forks.side.chats.values();
        chats.any(|chat| chat.ask.is_some())
    }

    /// The question that is shown in a side chat's pane, where its answer stands, and the answer
    /// with what is in the field.
    #[must_use]
    pub fn side_asked(&self, thread: &str) -> Option<(&Asked, &Ask, &Question, Answer)> {
        let asked = self.side_question(thread)?;
        let chat = self.side_chat(thread)?;
        let ask = chat.ask.as_ref()?;
        let question = asked.questions.get(ask.index)?;
        let mut answer = ask.answers.get(&question.id).cloned().unwrap_or_default();
        answer.custom = written(&chat.field);
        Some((asked, ask, question, answer))
    }

    /// Half the answers in the side chats: thread, and what is known.
    pub(in crate::app) fn side_answers(&self) -> impl Iterator<Item = (String, Answering)> {
        self.forks.side.chats.iter().filter_map(|(thread, chat)| {
            let known =
                |ask: &&Ask| !ask.responding || self.sent_files().contains_key(&ask.request);
            let ask = chat.ask.as_ref().filter(known)?;
            let mut answers = ask.answers.clone();
            if let Some(question) = ask.questions.get(ask.index) {
                let answer = answers.entry(question.clone()).or_default();
                answer.custom = written(&chat.field);
            }
            let half = half(&ask.request, ask.index, &ask.questions, answers);
            Some((thread.clone(), half))
        })
    }

    /// The field goes to a question that has come, and back once it is gone.
    pub(super) fn settle_side_ask(&mut self, thread: &str) {
        let waits = self.side_question(thread).map(|asked| {
            let questions: Vec<String> = asked.questions.iter().map(|one| one.id.clone()).collect();
            (asked.request.clone(), questions)
        });
        // Only what was read from the disk: the rest is what the thread itself shows in a pane.
        let restored = |main: &Self, request: &String| {
            { main.asks.get(request) }.is_some_and(|ask| ask.restored)
        };
        let request = waits.as_ref().map(|(request, _)| request.clone());
        let request = request.filter(|request| restored(self, request));
        let kept = request.and_then(|request| self.asks.remove(&request));
        let pending: Vec<String> = (self.side_items(thread))
            .filter_map(|kind| match kind {
                Kind::Question(asked) if asked.waiting.pending => Some(asked.request.clone()),
                _ => None,
            })
            .collect();
        let view = self.side_chat(thread).and_then(|chat| chat.view.as_ref());
        let open: Vec<String> = { view.into_iter() }
            .flat_map(|view| view.items.iter())
            .filter_map(|item| match &item.kind {
                Kind::Question(asked) if item.status == Status::Running => {
                    Some(asked.request.clone())
                }
                _ => None,
            })
            .collect();
        // For a question that is not there any more.
        let mut gone = Vec::new();
        if self
            .side_chat(thread)
            .and_then(|chat| chat.view.as_ref())
            .is_some_and(|view| view.loaded)
        {
            let of_it = self.asks.extract_if(|request, ask| {
                ask.restored
                    && ask.thread == thread
                    && !pending.contains(request)
                    && !(ask.sent && open.contains(request))
            });
            let of_it: Vec<(String, _)> = of_it.collect();
            for (request, mut ask) in of_it {
                if ask.responding {
                    self.forget_answer_files(thread, &request);
                    continue;
                }
                ask.answers
                    .retain(|_, answer| !self.words_arrived(&request, &answer.custom));
                gone.push(all_typed(&ask.questions, ask.answers, None));
            }
            // The question that is shown is looked at below.
            self.settle_answer_files(thread, |main, request| {
                let shown = main.side_chat(thread).and_then(|chat| chat.ask.as_ref());
                pending.iter().any(|one| one == request)
                    || shown.is_some_and(|ask| ask.request == request)
                    || main.asks.contains_key(request)
            });
        }
        let shown = self.side_chat(thread).and_then(|chat| chat.ask.as_ref());
        let said = shown.map_or_else(Vec::new, |ask| self.said_to(&ask.request));
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        for typed in gone.iter().filter(|typed| !typed.is_empty()) {
            chat.add_under(typed);
        }
        if chat.ask.as_ref().map(|ask| &ask.request) == waits.as_ref().map(|(request, _)| request) {
            return;
        }
        let (mut left, mut undecided) = (None, None);
        if let Some(old) = chat.ask.take() {
            let mut typed = written(&chat.field);
            put(&mut chat.field, &old.kept);
            if old.responding {
                // What was written since the answer went is not lost: it is the message's now.
                let since = typed.strip_prefix(&old.went_with).unwrap_or(&typed).trim();
                if !since.is_empty() {
                    chat.add_under(since);
                }
                typed.clone_from(&old.went_with);
            }
            if old.sent && open.contains(&old.request) {
                // It may have arrived: its card says so once it is closed.
                let mut answers = old.answers;
                if let Some(question) = old.questions.get(old.index) {
                    answers.entry(question.clone()).or_default().custom = typed;
                }
                let ask = crate::app::Ask {
                    thread: thread.to_owned(),
                    questions: old.questions,
                    index: old.index,
                    answers,
                    responding: old.responding,
                    sent: true,
                    restored: true,
                    ..Default::default()
                };
                undecided = Some((old.request, ask));
            } else if old.responding {
                left = Some((old.request, true));
            } else {
                left = Some((old.request, false));
                // What was typed for answers that were not sent from here is not lost.
                let has = |typed: &str| said.iter().any(|one| one == typed.trim());
                let mut answers = old.answers;
                answers.retain(|_, answer| !has(&answer.custom));
                let typed = if has(&typed) { String::new() } else { typed };
                let typed = all_typed(&old.questions, answers, Some((old.index, typed)));
                if !typed.is_empty() {
                    chat.add_under(&typed);
                }
            }
        }
        chat.ask = waits.map(|(request, questions)| {
            let message = written(&chat.field);
            let (index, answers) = kept.map_or_else(Default::default, |ask| {
                (
                    ask.index.min(questions.len().saturating_sub(1)),
                    ask.answers,
                )
            });
            let typed = { questions.get(index) }.and_then(|question| answers.get(question));
            put(
                &mut chat.field,
                typed.map_or("", |answer| answer.custom.as_str()),
            );
            Ask {
                request,
                questions,
                index,
                answers,
                responding: false,
                sent: false,
                went_with: String::new(),
                error: None,
                kept: message,
                advance_at: None,
                shown: None,
            }
        });
        self.asks.extend(undecided);
        match left {
            Some((request, true)) => self.forget_answer_files(thread, &request),
            Some((request, false)) => {
                self.answer_files_to_message(thread, &request, thread);
            }
            None => {}
        }
    }

    pub(in crate::app) fn side_ask_mut(&mut self, thread: &str) -> Option<&mut Ask> {
        self.forks.side.chats.get_mut(thread)?.ask.as_mut()
    }

    /// Nothing is half typed in a side chat: not a message and not an answer.
    pub(super) fn side_untyped(&self, thread: &str) -> bool {
        // A key that waits there is something typed.
        if self.has_side_keys(thread) {
            return false;
        }
        let side = self.side_chat(thread);
        let ask = side.and_then(|chat| chat.ask.as_ref());
        let attached = self.has_attached(thread)
            || ask.is_some_and(|ask| self.answers_have_files(thread, &ask.request));
        !attached
            && self.side_chat(thread).is_none_or(|chat| {
                chat.edit.is_none()
                    && written(&chat.field).trim().is_empty()
                    && chat.ask.as_ref().is_none_or(Ask::untyped)
            })
    }

    /// The side chat that is shown and has the keyboard: in its field or on its question. Also when
    /// nothing has it, as what had it there is gone or switched off, and the person has not gone
    /// elsewhere since ([`Self::note_side_keyboard`]): a key is then still meant for this chat, and
    /// never for what the thread beside it asks.
    #[must_use]
    pub fn side_has_keyboard(&self) -> Option<&str> {
        let thread = self.forks.side.keyboard.as_deref()?;
        self.shows_side(thread).then_some(thread)
    }

    /// The keyboard came into the pane of a side chat, or left it.
    pub(crate) fn side_keyboard(&mut self, thread: &str, within: bool, tx: &Tx) {
        if within {
            self.forks.side.keyboard = Some(thread.to_owned());
        } else {
            self.note_side_keyboard(tx);
        }
    }

    /// Which side chat the keyboard is for. With nothing at the keyboard that is the one in the pane
    /// that had it last or was pressed in, and none once the person is at something else in the
    /// window. What lies over the window gives it back. For every `poll`, and before a key. True
    /// when it is another one.
    pub(crate) fn note_side_keyboard(&mut self, tx: &Tx) -> bool {
        let had = self.forks.side.keyboard.as_deref();
        // A press on plain words gives it to the pane as a whole.
        let has = match tx.focused_path().filter(|_| !is_nowhere(tx)) {
            Some(path) => had.filter(|thread| {
                tx.focus_within(&format!("{SIDE_PANE}{thread}"))
                    || !path.split('/').any(|part| IN_THE_WINDOW.contains(&part))
            }),
            // Another server of the window has the keyboard.
            None if self.beside.behind => None,
            None => {
                let shown = |main: &Self| main.side_shown().map(str::to_owned);
                let shown = self.with_pane(self.keyboard_pane(), shown).flatten();
                if shown.as_deref() == had {
                    return false;
                }
                self.forks.side.keyboard = shown;
                return true;
            }
        };
        let gone = has.is_none() && had.is_some();
        if gone {
            self.forks.side.keyboard = None;
        }
        gone
    }

    /// The card of a question or an approval has gone from a side chat: answered, here or
    /// elsewhere, or withdrawn. The chat's field has the keyboard then, if that was `on_card` or
    /// had nothing else to be on.
    pub(crate) fn compose_beside(&mut self, thread: &str, on_card: bool, tx: &mut Tx) {
        let waits = |kind: &Kind| match kind {
            Kind::Question(asked) => asked.waiting.pending,
            Kind::Approval(approval) => approval.waiting.pending,
            _ => false,
        };
        if self.side_has_keyboard() != Some(thread)
            || !(on_card || is_nowhere(tx))
            // The card is only out of sight, as in a list that was scrolled, or the next one asks.
            || self.side_items(thread).any(waits)
            || self.covered() && !self.shows_beside_run(thread)
            || self.meant_for_gone()
            // It takes no messages.
            || !self.is_answered_beside(thread)
        {
            return;
        }
        // The second of two presses was meant for what has gone, and sends no message.
        self.question_left(Some(thread), tx.clock());
        pane_view::focus_now(self, tx, &format!("{SIDE_FIELD}{thread}"), true);
    }

    /// When the next picked choice of a side chat goes on by itself.
    pub(crate) fn side_advance_at(&self) -> Option<Millis> {
        let asks = self.forks.side.chats.values();
        let asks = asks.filter_map(|chat| chat.ask.as_ref()?.advance_at);
        asks.min()
    }

    /// Goes on where a picked choice has waited long enough. True if one did.
    pub(crate) fn side_advance_due(&mut self, now: Millis) -> bool {
        let due: Vec<String> = (self.forks.side.chats.iter())
            .filter(|(_, chat)| {
                let ask = chat.ask.as_ref();
                ask.and_then(|ask| ask.advance_at)
                    .is_some_and(|at| at <= now)
            })
            .map(|(thread, _)| thread.clone())
            .collect();
        for thread in &due {
            self.side_advance(thread);
        }
        !due.is_empty()
    }

    /// A choice of the question. One of one choice goes on by itself, at `now` and a little, so
    /// that a second click does not choose from the question after it.
    pub fn side_pick(&mut self, thread: &str, value: &str, now: Millis) {
        let Some((asked, ask, question, mut answer)) = self.side_asked(thread) else {
            return;
        };
        if ask.responding || self.side_deleting(thread) {
            return;
        }
        if Self::pick_sends(question, ask.index, asked.questions.len())
            && self.no_answer_now().is_some()
        {
            self.say_no_answer();
            return;
        }
        let typed = std::mem::take(&mut answer.custom).trim().to_owned();
        requests::toggle(question, &mut answer, value);
        let id = question.id.clone();
        let one = question.multi_select != Some(true);
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        chat.field.replace_text(String::new());
        if let Some(ask) = &mut chat.ask {
            ask.answers.insert(id, answer);
            ask.advance_at = one.then_some(now + ADVANCE_AFTER);
        }
        // As in the thread: the choice takes the place of the words, which are kept.
        if !typed.is_empty() {
            chat.add_under(&typed);
            self.say_set_aside();
        }
    }

    /// The answer is to be written: a choice that was just picked does not go on by itself.
    pub(crate) fn side_write_own(&mut self, thread: &str) {
        if let Some(ask) = self.side_ask_mut(thread) {
            ask.advance_at = None;
        }
    }

    /// To the next question, or sends the answers after the last one.
    pub fn side_advance(&mut self, thread: &str) {
        if let Some(ask) = self.side_ask_mut(thread) {
            ask.advance_at = None;
        }
        if self.side_deleting(thread) {
            return;
        }
        let Some((asked, ask, question, answer)) = self.side_asked(thread) else {
            return;
        };
        if ask.responding
            || self.pill_answers_it(&asked.request)
            || !self.answer_is_given(thread, &asked.request, question, &answer)
        {
            return;
        }
        if let Some(why) = self.keys_block_at(&Place::side(thread)) {
            self.notify(Notice::error(why));
            return;
        }
        let (id, request) = (question.id.clone(), asked.request.clone());
        let next = ask.index + 1;
        let last = next >= asked.questions.len();
        if last && self.no_answer_now().is_some() {
            self.say_no_answer();
            return;
        }
        let mut given = ask.answers.clone();
        let of_one = (!last).then(|| id.clone());
        given.insert(id, answer);
        let has_files = |id: &str| self.answer_has_files(thread, &request, id);
        let answers = last.then(|| requests::answers_with(&asked.questions, &given, has_files));
        let questions = ask.questions.clone();
        let typed = (asked.questions.get(next))
            .and_then(|question| given.get(&question.id))
            .map(|answer| answer.custom.clone());
        if self.answer_is_held(thread, &request, of_one.as_deref()) {
            return;
        }
        let attached = match &answers {
            Some(Some(_)) => self.take_answer_files((thread, thread), &request, &questions, &given),
            _ => Default::default(),
        };
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        let Some(ask) = &mut chat.ask else { return };
        ask.answers = given;
        match answers {
            None => {
                ask.index = next;
                ask.shown = None;
                put(&mut chat.field, &typed.unwrap_or_default());
                self.refold_side();
            }
            Some(Some(answers)) => {
                (ask.responding, ask.sent) = (true, true);
                ask.went_with = written(&chat.field);
                ask.error = None;
                let thread = thread.to_owned();
                self.act(Action::Answer {
                    thread,
                    request,
                    answers,
                    attached,
                });
                self.refold_side();
            }
            Some(None) => {}
        }
    }

    pub fn side_previous(&mut self, thread: &str) {
        // The field stays while a key in it is saved.
        if self.is_saving_at(&Place::side(thread)) {
            return;
        }
        let Some((asked, ask, question, answer)) = self.side_asked(thread) else {
            return;
        };
        let Some(before) = ask.index.checked_sub(1) else {
            return;
        };
        let id = question.id.clone();
        let typed = (asked.questions.get(before))
            .and_then(|question| ask.answers.get(&question.id))
            .map(|answer| answer.custom.clone());
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        if let Some(ask) = &mut chat.ask {
            ask.answers.insert(id, answer);
            ask.index = before;
            ask.shown = None;
            ask.advance_at = None;
        }
        put(&mut chat.field, &typed.unwrap_or_default());
        self.refold_side();
    }

    /// A side chat has this question over its field.
    pub(in crate::app) fn a_side_asks(&self, request: &str) -> bool {
        let mut asks = { self.forks.side.chats.values() }.filter_map(|chat| chat.ask.as_ref());
        asks.any(|ask| ask.request == request)
    }

    /// An answer to `request` was sent from a side chat's own field.
    pub(crate) fn side_answers_it(&self, request: &str) -> bool {
        let mut asks = { self.forks.side.chats.values() }.filter_map(|chat| chat.ask.as_ref());
        asks.any(|ask| ask.request == request && ask.responding)
    }

    /// Takes the question away without an answer.
    pub fn side_dismiss(&mut self, thread: &str) {
        if self.side_deleting(thread) || self.no_answer_now().is_some() {
            return;
        }
        let typed = (self.side_chat(thread)).map_or_else(String::new, |chat| written(&chat.field));
        let sent = { self.side_asked(thread) }
            .is_some_and(|(asked, ..)| self.pill_answers_it(&asked.request));
        let Some(ask) = self
            .side_ask_mut(thread)
            .filter(|ask| !sent && !ask.responding)
        else {
            return;
        };
        ask.responding = true;
        ask.went_with = typed;
        ask.error = None;
        ask.advance_at = None;
        let request = ask.request.clone();
        let thread = thread.to_owned();
        self.act(Action::Dismiss { thread, request });
        self.refold_side();
    }

    /// The server did not take the answer to a question of a side chat.
    pub(crate) fn side_not_answered(&mut self, request: &str, reason: &str, maybe_arrived: bool) {
        let asks = self.forks.side.chats.values_mut();
        let asks = asks.filter_map(|chat| chat.ask.as_mut());
        for ask in asks.filter(|ask| ask.request == request) {
            ask.responding = false;
            ask.sent &= maybe_arrived;
            ask.error = Some(reason.to_owned());
        }
    }
}
