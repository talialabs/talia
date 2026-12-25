//! Approvals and questions: what the user does with them.

use std::collections::BTreeMap;

use talia_native_client::unsent::{Answering, Unsent};

use super::*;
use crate::app::notices::Notice;

impl Main {
    /// The approvals of the open thread that wait.
    pub fn approvals(&self) -> impl Iterator<Item = &Approval> {
        let items = self.thread().into_iter().flat_map(|thread| &*thread.items);
        items.filter_map(|item| match &item.kind {
            Kind::Approval(approval) if approval.waiting.pending => Some(approval),
            _ => None,
        })
    }

    pub fn decide(&mut self, request: &str, decision: Decision) {
        self.decide_with(request, decision, None);
    }

    pub(super) fn decide_with(
        &mut self,
        request: &str,
        decision: Decision,
        feedback: Option<String>,
    ) {
        let thread = { self.side_asking(request) }
            .or_else(|| self.child_asking(request))
            .or_else(|| self.thread_id().map(str::to_owned));
        let Some(thread) = thread else {
            return;
        };
        let card = self.cards.entry(request.to_owned()).or_default();
        if card.responding {
            return;
        }
        card.responding = true;
        card.error = None;
        self.act(Action::Decide {
            thread,
            request: request.to_owned(),
            decision,
            feedback,
        });
        self.refold();
    }

    /// Since when the card has been on the screen, none once it has left it.
    pub(crate) fn approval_seen(&mut self, request: &str, since: Option<f64>) {
        match since {
            Some(_) => self.cards.entry(request.to_owned()).or_default().shown = since,
            // A card that went with its thread has nothing left to forget.
            None => {
                if let Some(card) = self.cards.get_mut(request) {
                    card.shown = None;
                }
            }
        }
    }

    /// Whether a key may answer this card: it has stood for longer than the presses of a double
    /// click are apart, and as long since a key answered the one before. A press that was under
    /// way is not one on it.
    fn approval_settled(&self, request: &str, clock: f64, wait: f64) -> bool {
        let shown = self.cards.get(request).and_then(|card| card.shown);
        // None: it is scrolled out of sight, and nobody sees what a key would answer.
        shown.is_some_and(|shown| {
            let since = self.answered_by_key.map_or(shown, |last| last.max(shown));
            crate::keys::settled(since, clock, wait)
        })
    }

    /// A button of the card, or a key that stands for one. Once the last approval is answered the
    /// message field has the keyboard (the web app's `onApprovalAnswered`).
    pub(crate) fn answer_from_card(
        &mut self,
        request: &str,
        decision: Decision,
        key: Option<(f64, f64)>,
    ) {
        if let Some((clock, wait)) = key {
            if !self.approval_settled(request, clock, wait) {
                return;
            }
            self.answered_by_key = Some(clock);
        }
        // Not that of a side chat, which has a field of its own.
        let last = self.approvals().count() + self.child_approvals().len() <= 1
            && self.side_asking(request).is_none();
        self.compose_after = last.then(|| request.to_owned());
        self.decide(request, decision);
    }

    /// What Return (`approve`) or Escape would answer: the first approval of the open thread that
    /// can still be answered, and how (the web app's `TimelinePendingApprovalRow.tsx`).
    pub(crate) fn approval_for_key(&self, approve: bool) -> Option<(String, Decision)> {
        let mut live = self.approvals();
        let approval = live.find(|one| one.waiting.reply != Reply::Lost)?;
        let card = self.cards.get(&approval.request)?;
        if card.shown.is_none() || card.responding {
            return None;
        }
        let buttons = approval.buttons();
        let one = match approve {
            // "Always allow this session" makes the approval count for the session.
            true if card.always => buttons.session.or(buttons.primary),
            true => buttons.primary,
            false => buttons.decline,
        };
        Some((approval.request.clone(), one?.decision))
    }

    /// `held` is a key that repeats, which answers nothing.
    pub(crate) fn answer_by_key(&mut self, approve: bool, held: bool, clock: f64, wait: f64) {
        if let Some((request, decision)) = self.approval_for_key(approve)
            && !held
        {
            self.answer_from_card(&request, decision, Some((clock, wait)));
        }
    }

    /// The answered approval has gone: the message field has the keyboard, unless it is elsewhere.
    pub(super) fn compose_after_approval(&mut self, tx: &mut Tx) {
        let Some(request) = &self.compose_after else {
            return;
        };
        if self.approvals().any(|one| one.request == *request)
            || self.child_requests().any(|one| one == *request)
        {
            return;
        }
        self.compose_after = None;
        // Not into the thread that came in the place of one that went.
        if !self.covered() && !self.meant_for_gone() && tx.focused().is_none() {
            self.field_is_back(None, tx.clock());
            crate::composer::focus(self, tx);
        }
    }

    /// Changes the card of an approval.
    pub fn card(&mut self, request: &str, change: impl FnOnce(&mut Card)) {
        change(self.cards.entry(request.to_owned()).or_default());
        self.refold();
    }

    /// Shows or hides what a change would do.
    pub fn review(&mut self, request: &str) {
        if let Some(thread) = self.child_asking(request) {
            let card = self.cards.entry(request.to_owned()).or_default();
            card.diff = !card.diff;
            if card.diff {
                for item in self.child_files(&thread, request) {
                    self.ask_child_step(&thread, item);
                }
            }
            self.refold();
            return;
        }
        let files: Vec<String> = self
            .approvals()
            .filter(|approval| approval.request == request)
            .flat_map(|approval| approval.files.iter().map(|file| file.item.clone()))
            .collect();
        let card = self.cards.entry(request.to_owned()).or_default();
        card.diff = !card.diff;
        let open = card.diff;
        for item in files {
            // A row of the change that is open keeps what it has.
            if open || !self.open.contains(&item) {
                self.act_details(item, open);
            }
        }
        self.refold();
    }

    /// The question that is asked now, here or in a side chat, has come on the screen. True when
    /// a key picked the answer before it, so that the keyboard goes along.
    pub(crate) fn question_seen(&mut self, side: Option<&str>, clock: f64) -> bool {
        if let Some(shown) = self.question_since(side) {
            *shown = Some(clock);
        }
        std::mem::take(&mut self.picked_by_key)
    }

    fn question_since(&mut self, side: Option<&str>) -> Option<&mut Option<f64>> {
        match side {
            Some(thread) => self.side_ask_mut(thread).map(|ask| &mut ask.shown),
            None => self.ask_mut().map(|ask| &mut ask.shown),
        }
    }

    /// Whether a key may answer the question that is asked now: it was there before the press. One
    /// that came too early starts the time anew, so that who presses the same key again and again
    /// answers the first question alone.
    pub(crate) fn question_settled(&mut self, side: Option<&str>, clock: f64, wait: f64) -> bool {
        let Some(Some(shown)) = self.question_since(side) else {
            return false;
        };
        let settled = crate::keys::settled(*shown, clock, wait);
        if !settled {
            *shown = clock;
        }
        settled
    }

    /// The question has left the field, which is the message's again.
    pub(crate) fn question_left(&mut self, side: Option<&str>, clock: f64) {
        self.field_is_back(side, clock);
        self.picked_by_key = false;
    }

    fn field_is_back(&mut self, side: Option<&str>, clock: f64) {
        let of = side.map(str::to_owned);
        // Only for the thread's own field: half an answer in a side chat is not noticed yet.
        let half = side.is_none() && std::mem::take(&mut self.half_answered);
        let words = (!half).then(|| self.words_in_field(side).to_owned());
        self.field_back.insert(of, (clock, words));
    }

    fn words_in_field(&self, side: Option<&str>) -> &str {
        match side {
            Some(thread) => (self.side_chat(thread)).map_or("", |chat| &chat.field.text),
            None => &self.draft.text,
        }
    }

    /// Whether Return may send what is in the field, here or in a side chat. The second of two
    /// presses, which was meant for the question or the approval before, sends no draft, but one
    /// after words were typed since is no second press, and sends them. Nor does Return take an
    /// answer of before for a question that has just come, unless words are written. An answer that
    /// was being written when the question went is in the message now, and more words of it are no
    /// wish to send it as one.
    pub(crate) fn return_settled(&mut self, side: Option<&str>, clock: f64, wait: f64) -> bool {
        let words = match side {
            Some(thread) => self.side_asked(thread).map(|(.., answer)| answer.custom),
            None => self.answer().map(|answer| answer.custom),
        };
        let new = words.is_some_and(|words| words.trim().is_empty())
            && !self.question_settled(side, clock, wait);
        let back = self.field_back.get(&side.map(str::to_owned));
        !new && back.is_none_or(|(back, words)| {
            let typed = { words.as_ref() }.is_some_and(|words| words != self.words_in_field(side));
            typed || crate::keys::settled(*back, clock, wait)
        })
    }

    /// A key picked the choice that was just picked.
    pub(crate) fn follow_pick(&mut self) {
        self.picked_by_key = true;
    }

    /// The answer is to be written: a choice that was just picked does not go on by itself.
    pub(crate) fn write_own(&mut self) {
        self.advance_at = None;
    }

    /// The question that waits, the first if there are several.
    #[must_use]
    pub fn question(&self) -> Option<&Asked> {
        let items = self.thread().into_iter().flat_map(|thread| &*thread.items);
        items
            .filter_map(|item| match &item.kind {
                Kind::Question(asked) if asked.waiting.pending => Some(asked),
                _ => None,
            })
            .min_by_key(|asked| asked.waiting.since)
    }

    /// Whether a question or an approval waits in the thread, in one of its side chats or in a
    /// thread under it: a press must not come to another button by itself.
    pub(crate) fn is_asked(&self) -> bool {
        self.question().is_some()
            || self.side_asks()
            || self.approvals().next().is_some()
            || self.side_approvals().next().is_some()
            || self.child_requests().next().is_some()
    }

    #[must_use]
    pub fn ask(&self) -> Option<&Ask> {
        self.asks.get(&self.asking.as_ref()?.request)
    }

    /// The answer to the current question, with what is in the field.
    #[must_use]
    pub fn answer(&self) -> Option<Answer> {
        let (asked, ask) = (self.question()?, self.ask()?);
        let question = asked.questions.get(ask.index)?;
        let mut answer = ask.answers.get(&question.id).cloned().unwrap_or_default();
        answer.custom = self.draft_words();
        Some(answer)
    }

    /// The current question's answer goes from the field to the question, or back.
    pub(super) fn store_field(&mut self) {
        let Some(answer) = self.answer() else { return };
        let Some(id) = self.current_question() else {
            return;
        };
        if let Some(ask) = self.ask_mut() {
            ask.answers.insert(id, answer);
        }
    }

    pub(super) fn current_question(&self) -> Option<String> {
        let (asked, ask) = (self.question()?, self.ask()?);
        asked.questions.get(ask.index).map(|one| one.id.clone())
    }

    pub(super) fn ask_mut(&mut self) -> Option<&mut Ask> {
        let request = &self.asking.as_ref()?.request.clone();
        self.asks.get_mut(request)
    }

    /// The field shows what was typed for the current question.
    pub(super) fn load_field(&mut self) {
        let id = self.current_question();
        let typed = id.and_then(|id| self.ask()?.answers.get(&id).map(|one| one.custom.clone()));
        self.set_draft_words(&typed.unwrap_or_default());
    }

    /// A click on a choice. One of one choice goes on by itself, at `now` and a little.
    pub fn pick(&mut self, value: &str, now: Millis) {
        // What is written about a quote belongs to its chip, as before a question comes.
        self.close_comment();
        let (Some(asked), Some(mut answer)) = (self.question(), self.answer()) else {
            return;
        };
        let Some(ask) = self.ask() else { return };
        let Some(question) = asked.questions.get(ask.index) else {
            return;
        };
        if ask.responding {
            return;
        }
        let typed = answer.custom.trim().to_owned();
        requests::toggle(question, &mut answer, value);
        let id = question.id.clone();
        let one = question.multi_select != Some(true);
        if let Some(ask) = self.ask_mut() {
            ask.answers.insert(id, answer);
        }
        self.draft.replace_text("");
        self.advance_at = one.then_some(now + ADVANCE_AFTER);
        // The choice takes the place of the words, which are the person's all the same.
        if !typed.is_empty()
            && let Some(asking) = &mut self.asking
        {
            asking.kept = under(&asking.kept, &typed);
            self.say_set_aside();
        }
    }

    /// Half an answer has made way for a choice, and waits with the message.
    pub(super) fn say_set_aside(&mut self) {
        let after = "It will be back in the composer once the question is answered.";
        self.notify(Notice::info("Your typed text was set aside").text(after));
    }

    /// To the next question, or sends the answers after the last one.
    pub fn advance(&mut self) {
        self.advance_at = None;
        // `/side` as the answer of one's own starts a side chat and leaves the question, and
        // `/usage-limits` shows the limits.
        if self.side_command() || self.limits_command() {
            return;
        }
        let (Some(asked), Some(answer), Some(ask)) = (self.question(), self.answer(), self.ask())
        else {
            return;
        };
        let Some(question) = asked.questions.get(ask.index) else {
            return;
        };
        if ask.responding || requests::answer_of(question, &answer).is_none() {
            return;
        }
        // Nor an answer without a key that waits in it.
        if let Some(why) = self.keys_block() {
            self.notify(Notice::error(why));
            return;
        }
        let (request, last) = (
            asked.request.clone(),
            ask.index + 1 >= asked.questions.len(),
        );
        self.store_field();
        if !last {
            if let Some(ask) = self.ask_mut() {
                ask.index += 1;
                ask.shown = None;
            }
            self.load_field();
            return;
        }
        let answers = { self.question() }.zip(self.ask());
        let Some(answers) =
            answers.and_then(|(asked, ask)| requests::answers(&asked.questions, &ask.answers))
        else {
            return;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if let Some(ask) = self.ask_mut() {
            ask.responding = true;
            ask.error = None;
        }
        self.act(Action::Answer {
            thread,
            request,
            answers,
        });
    }

    pub fn previous(&mut self) {
        // The field stays while a key in it is saved.
        if self.is_saving_keys() {
            return;
        }
        self.advance_at = None;
        self.store_field();
        if let Some(ask) = self.ask_mut() {
            ask.index = ask.index.saturating_sub(1);
            ask.shown = None;
        }
        self.load_field();
    }

    /// Takes the question away without an answer.
    pub fn dismiss(&mut self) {
        let Some(request) = self.asking.as_ref().map(|asking| asking.request.clone()) else {
            return;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(ask) = self.ask_mut() else { return };
        if ask.responding {
            return;
        }
        ask.responding = true;
        ask.error = None;
        self.act(Action::Dismiss { thread, request });
    }

    /// Shows the question and its choices.
    pub(crate) fn show_question(&mut self) {
        if let Some(ask) = self.ask_mut() {
            ask.collapsed = false;
        }
    }

    /// Hides or shows the question and its choices.
    pub fn collapse(&mut self) {
        if let Some(ask) = self.ask_mut() {
            ask.collapsed = !ask.collapsed;
        }
    }

    /// Half the answers, of every thread, for the disk: a quit is no reason to begin again.
    pub(super) fn unsent_answers(&self, all: &mut BTreeMap<String, Unsent>) {
        // What stands in the fields has not gone to its question yet.
        let in_fields = self.of_all_panes(|main| {
            let request = main.asking.as_ref()?.request.clone();
            Some((request, main.current_question()?, main.answer()?))
        });
        let mut halves: Vec<_> = { self.asks.iter() }
            .filter(|(_, ask)| !ask.responding)
            .map(|(request, ask)| {
                let mut answers = ask.answers.clone();
                let field = in_fields.iter().flatten().find(|(of, ..)| of == request);
                if let Some((_, question, answer)) = field {
                    answers.insert(question.clone(), answer.clone());
                }
                let half = half(request, ask.index, &ask.questions, answers);
                (ask.thread.clone(), half)
            })
            .collect();
        halves.extend(self.side_answers());
        halves.sort_by(|(_, one), (_, other)| one.request.cmp(&other.request));
        for (thread, half) in halves {
            let said = |(_, answer): &(String, Answer)| *answer != Answer::default();
            if half.index > 0 || half.answers.iter().any(said) {
                let one = all.entry(thread.clone()).or_insert_with(|| Unsent {
                    thread,
                    ..Unsent::default()
                });
                one.answering.push(half);
            }
        }
    }

    /// What was read of it waits for its question. If that is gone, its words go to the message.
    pub(super) fn bring_back_answer(&mut self, thread: &str, half: Answering) {
        let ask = Ask {
            thread: thread.to_owned(),
            questions: half.answers.iter().map(|(id, _)| id.clone()).collect(),
            index: half.index.min(half.answers.len().saturating_sub(1)),
            answers: half.answers.into_iter().collect(),
            restored: true,
            ..Ask::default()
        };
        self.asks.insert(half.request, ask);
    }

    /// Gives the field back to the message.
    pub(super) fn park(&mut self) {
        self.store_field();
        if let Some(asking) = self.asking.take() {
            self.set_draft_words(&asking.kept);
        }
    }

    /// Looks at what waits now: the field belongs to the first question, and what was done on a card
    /// or a question that no longer waits is forgotten.
    pub(super) fn settle_requests(&mut self) {
        let Some(thread) = self.thread() else {
            return;
        };
        let thread = thread.id.clone();
        // Those of the side chats too: their cards are in the panel. And those of the threads
        // under this one, whose cards are among its rows.
        let waiting: HashSet<String> = self
            .approvals()
            .map(|approval| approval.request.clone())
            .chain(self.side_approvals())
            .chain(self.child_requests())
            .collect();
        self.cards.retain(|request, _| waiting.contains(request));
        let ids = |asked: &Asked| asked.questions.iter().map(|one| one.id.clone()).collect();
        let questions: Vec<String> = self.question().map_or_else(Vec::new, ids);
        let asked = self.question().map(|asked| asked.request.clone());
        if self.asking.as_ref().map(|asking| &asking.request) != asked.as_ref() {
            self.advance_at = None;
            self.leave_question();
            if let Some(request) = asked {
                let ask = self.asks.entry(request.clone()).or_insert_with(|| Ask {
                    thread: thread.clone(),
                    questions,
                    ..Ask::default()
                });
                ask.collapsed = false;
                ask.restored = false;
                // What is written about a quote goes into its chip while that is in the field.
                self.close_comment();
                let kept = self.draft_words();
                self.asking = Some(Asking { request, kept });
                self.load_field();
            }
        }
        // Questions that went while this thread was not open.
        let items = self.thread().into_iter().flat_map(|thread| &*thread.items);
        let pending: HashSet<String> = items
            .filter_map(|item| match &item.kind {
                Kind::Question(asked) if asked.waiting.pending => Some(asked.request.clone()),
                _ => None,
            })
            .collect();
        let gone: Vec<String> = { self.asks.iter() }
            .filter(|(request, ask)| ask.thread == thread && !pending.contains(*request))
            .map(|(request, _)| request.clone())
            .collect();
        for request in gone {
            self.forget_ask(&request);
        }
    }

    /// The question in the field went away: it was answered, here or somewhere else.
    pub(super) fn leave_question(&mut self) {
        if self.asking.is_some() {
            self.close_comment();
        }
        let Some(asking) = self.asking.take() else {
            return;
        };
        let typed = self.draft_words();
        self.set_draft_words(&asking.kept);
        let Some(ask) = self.asks.remove(&asking.request) else {
            return;
        };
        // What was typed for answers that were not sent from here is not lost.
        if !ask.responding {
            let typed = all_typed(&ask.questions, ask.answers, Some((ask.index, typed)));
            if !typed.is_empty() {
                self.half_answered = true;
            }
            self.append_to_draft(&typed);
        }
    }

    pub(super) fn forget_ask(&mut self, request: &str) {
        let Some(ask) = self.asks.remove(request) else {
            return;
        };
        if ask.responding {
            return;
        }
        self.append_to_draft(&all_typed(&ask.questions, ask.answers, None));
    }
}

/// What is known of the answers to `request`, for the disk.
pub(super) fn half(
    request: &str,
    index: usize,
    questions: &[String],
    mut answers: HashMap<String, Answer>,
) -> Answering {
    let answer = |id: &String| (id.clone(), answers.remove(id).unwrap_or_default());
    Answering {
        request: request.to_owned(),
        index,
        answers: questions.iter().map(answer).collect(),
    }
}

/// All that was typed for these questions, in their order. `field`: which question had the field,
/// and what stands there.
pub(super) fn all_typed(
    questions: &[String],
    mut answers: HashMap<String, Answer>,
    field: Option<(usize, String)>,
) -> String {
    let mut words: Vec<String> = { questions.iter() }
        .map(|id| answers.remove(id).unwrap_or_default().custom)
        .collect();
    if let Some((at, typed)) = field {
        match words.get_mut(at) {
            Some(stored) => *stored = typed,
            None => words.push(typed),
        }
    }
    // Of questions that nobody knows any more.
    words.extend(answers.into_values().map(|answer| answer.custom));
    let words: Vec<&str> = { words.iter().map(|one| one.trim()) }
        .filter(|one| !one.is_empty())
        .collect();
    words.join("\n\n")
}

/// The words as they stand under the message that was being written.
pub(super) fn under(kept: &str, typed: &str) -> String {
    match kept.trim_end() {
        "" => typed.to_owned(),
        kept => format!("{kept}\n\n{typed}"),
    }
}
