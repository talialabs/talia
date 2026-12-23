//! A question asked in a side chat, answered in its pane. As in the thread, the field is then the
//! answer of one's own, and what was being written comes back afterwards.

use std::collections::HashMap;

use talia_native_client::Action;
use talia_native_client::requests::{self, Answer, Asked};
use talia_native_client::thread::Kind;
use talia_native_client::wire::Question;

use crate::app::Main;
use crate::app::quotes::{put, written};

pub struct Ask {
    pub request: String,
    pub index: usize,
    /// By question.
    answers: HashMap<String, Answer>,
    /// The answer or the dismissal is under way.
    pub responding: bool,
    pub error: Option<String>,
    /// The message that was being written.
    kept: String,
}

impl Main {
    /// The question that waits in a side chat, the first if there are several.
    fn side_question(&self, thread: &str) -> Option<&Asked> {
        (self.side_items(thread))
            .filter_map(|kind| match kind {
                Kind::Question(asked) if asked.waiting.pending => Some(asked),
                _ => None,
            })
            .min_by_key(|asked| asked.waiting.since)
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

    /// The field goes to a question that has come, and back once it is gone.
    pub(super) fn settle_side_ask(&mut self, thread: &str) {
        let waits = self
            .side_question(thread)
            .map(|asked| asked.request.clone());
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        if chat.ask.as_ref().map(|ask| &ask.request) == waits.as_ref() {
            return;
        }
        if let Some(old) = chat.ask.take() {
            put(&mut chat.field, &old.kept);
        }
        chat.ask = waits.map(|request| {
            let kept = written(&chat.field);
            chat.field.replace_text(String::new());
            Ask {
                request,
                index: 0,
                answers: HashMap::new(),
                responding: false,
                error: None,
                kept,
            }
        });
    }

    fn side_ask_mut(&mut self, thread: &str) -> Option<&mut Ask> {
        self.forks.side.chats.get_mut(thread)?.ask.as_mut()
    }

    /// A choice of the question. One of one choice goes on by itself.
    pub fn side_pick(&mut self, thread: &str, value: &str) {
        let Some((_, ask, question, mut answer)) = self.side_asked(thread) else {
            return;
        };
        if ask.responding {
            return;
        }
        answer.custom.clear();
        requests::toggle(question, &mut answer, value);
        let id = question.id.clone();
        let one = question.multi_select != Some(true);
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        chat.field.replace_text(String::new());
        if let Some(ask) = &mut chat.ask {
            ask.answers.insert(id, answer);
        }
        if one {
            self.side_advance(thread);
        }
    }

    /// To the next question, or sends the answers after the last one.
    pub fn side_advance(&mut self, thread: &str) {
        let Some((asked, ask, question, answer)) = self.side_asked(thread) else {
            return;
        };
        if ask.responding || requests::answer_of(question, &answer).is_none() {
            return;
        }
        let (id, request) = (question.id.clone(), asked.request.clone());
        let next = ask.index + 1;
        let last = next >= asked.questions.len();
        let mut given = ask.answers.clone();
        given.insert(id, answer);
        let answers = last.then(|| requests::answers(&asked.questions, &given));
        let typed = (asked.questions.get(next))
            .and_then(|question| given.get(&question.id))
            .map(|answer| answer.custom.clone());
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        let Some(ask) = &mut chat.ask else { return };
        ask.answers = given;
        match answers {
            None => {
                ask.index = next;
                put(&mut chat.field, &typed.unwrap_or_default());
                self.refold_side();
            }
            Some(Some(answers)) => {
                ask.responding = true;
                ask.error = None;
                let thread = thread.to_owned();
                self.act(Action::Answer {
                    thread,
                    request,
                    answers,
                });
                self.refold_side();
            }
            Some(None) => {}
        }
    }

    pub fn side_previous(&mut self, thread: &str) {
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
        }
        put(&mut chat.field, &typed.unwrap_or_default());
        self.refold_side();
    }

    /// Takes the question away without an answer.
    pub fn side_dismiss(&mut self, thread: &str) {
        let Some(ask) = self.side_ask_mut(thread) else {
            return;
        };
        if ask.responding {
            return;
        }
        ask.responding = true;
        ask.error = None;
        let request = ask.request.clone();
        let thread = thread.to_owned();
        self.act(Action::Dismiss { thread, request });
        self.refold_side();
    }

    /// The server did not take the answer to a question of a side chat.
    pub(crate) fn side_not_answered(&mut self, request: &str, reason: &str) {
        let asks = self.forks.side.chats.values_mut();
        let asks = asks.filter_map(|chat| chat.ask.as_mut());
        for ask in asks.filter(|ask| ask.request == request) {
            ask.responding = false;
            ask.error = Some(reason.to_owned());
        }
    }
}
