//! Approvals and questions: what the user does with them.

use std::collections::BTreeMap;
use std::ops::Range;

use talia_native_client::unsent::{Answering, Unsent};
use talia_native_client::wire::Question;

use super::*;
use crate::app::notices::Notice;
use crate::app::pill::About;

impl Main {
    /// The approvals of the open thread that wait.
    pub fn approvals(&self) -> impl Iterator<Item = &Approval> {
        let items = self.thread().into_iter().flat_map(|thread| &*thread.items);
        items.filter_map(|item| match &item.kind {
            Kind::Approval(approval) if approval.waiting.pending => Some(approval),
            _ => None,
        })
    }

    /// Those whose menu of other answers is open, here, in a thread under this one or in a side
    /// chat.
    pub(crate) fn approvals_with_menu(&self) -> impl Iterator<Item = &Approval> {
        let below = self
            .child_approvals()
            .into_iter()
            .map(|(_, item)| &item.kind);
        let others = below
            .chain(self.every_side_item())
            .filter_map(|kind| match kind {
                Kind::Approval(approval) if approval.waiting.pending => Some(approval),
                _ => None,
            });
        let open = self.pill_is_open(About::Approval);
        let shown = self.pill_ask().filter(|_| open);
        let shown = shown.map(|shown| shown.waits.request);
        let in_sight = move |approval: &&Approval| {
            // One that waits for its turn in the pill has no button that the menu hangs on.
            shown.as_ref() == Some(&approval.request)
                || !self.has_pill()
                || self.side_asking(&approval.request).is_some()
        };
        let all = self.approvals().chain(others).filter(in_sight);
        all.filter(|approval| {
            { self.cards.get(&approval.request) }.is_some_and(|card| {
                card.more
                    && !self.is_decided(&approval.request)
                    && approval.waiting.reply != Reply::Lost
            })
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
        let Some(thread) = self.asks_for_approval(request) else {
            return;
        };
        // The same request can stand in two panes, or come into the pill once the panel it was
        // decided in is closed.
        if self.is_decided(request) {
            return;
        }
        self.decided.insert(request.to_owned(), decision);
        let card = self.cards.entry(request.to_owned()).or_default();
        card.more = false;
        card.error = None;
        self.act(Action::Decide {
            thread,
            request: request.to_owned(),
            decision,
            feedback,
        });
        self.every_pane(Self::refold);
    }

    /// The thread in which this approval waits. None once it was withdrawn or answered elsewhere: the
    /// press was for what has gone.
    fn asks_for_approval(&self, request: &str) -> Option<String> {
        let own = || {
            let waits = self.approvals().any(|one| one.request == request);
            self.thread_id().filter(|_| waits).map(str::to_owned)
        };
        { self.side_asking(request) }
            .or_else(|| self.child_asking(request))
            .or_else(own)
    }

    /// Whether this approval was decided here: until the server says that this did not arrive,
    /// nobody decides it again.
    #[must_use]
    pub fn is_decided(&self, request: &str) -> bool {
        self.decided.contains_key(request)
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
        if self.asks_for_approval(request).is_none() {
            return;
        }
        if self.no_answer_now().is_some() {
            self.say_no_answer();
            return;
        }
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

    /// A message that would decline an approval cannot go now, and the press has said why. Nothing
    /// was taken out of the field. `side` is the side chat it is written in.
    pub(super) fn message_would_answer_now(&mut self, side: Option<&str>) -> bool {
        if self.no_answer_now().is_none() {
            return false;
        }
        let waits = match side {
            Some(side) => self.side_items(side).any(|kind| {
                matches!(kind, Kind::Approval(approval)
                    if approval.waiting.pending && approval.waiting.reply != Reply::Lost)
            }),
            None => { self.approvals() }.any(|one| one.waiting.reply != Reply::Lost),
        };
        if waits {
            self.say_no_answer();
        }
        waits
    }

    /// What Return (`approve`) or Escape would answer: the approval of the open thread that stands
    /// open in the pill, or where there is none the first that can still be answered, and how (the
    /// web app's `TimelinePendingApprovalRow.tsx`). Never that of another thread.
    pub(crate) fn approval_for_key(&self, approve: bool) -> Option<(String, Decision)> {
        let in_pill = self.pill_ask().map(|shown| shown.waits.request);
        let open = self.pill_is_open(About::Approval);
        let mut live = self.approvals().filter(|one| {
            let shown = in_pill.as_ref() == Some(&one.request);
            one.waiting.reply != Reply::Lost && (!self.has_pill() || open && shown)
        });
        let approval = live.next()?;
        let card = self.cards.get(&approval.request)?;
        if card.shown.is_none() || self.is_decided(&approval.request) {
            return None;
        }
        let buttons = approval.buttons();
        let one = match approve {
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

    /// The keyboard was brought to the question in the pill, or in this side chat: a second press right after that is not
    /// one on its answer.
    pub(crate) fn question_reached(&mut self, side: Option<&str>, clock: f64) {
        if let Some(shown) = self.question_since(side) {
            *shown = Some(clock);
        }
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

    pub(super) fn words_in_field(&self, side: Option<&str>) -> &str {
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
        // The thread's own question has a field of its own.
        let words = side.and_then(|thread| Some(self.side_asked(thread)?.3.custom));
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

    /// The question the pill shows, and the thread it is of: the open one, or one under it.
    #[must_use]
    pub fn asked_in_pill(&self) -> Option<(&str, &Asked)> {
        let shown = self.pill_ask()?.waits;
        let own = self.thread().zip(self.question());
        let own = own.map(|(thread, asked)| (thread.id.as_str(), asked));
        { own.into_iter() }
            .chain(self.child_questions())
            .find(|(_, asked)| shown.about == About::Asked && asked.request == shown.request)
    }

    /// Whether a question or an approval waits in the thread, in one of its side chats or in a
    /// thread under it: a press must not come to another button by itself.
    pub(crate) fn is_asked(&self) -> bool {
        self.question().is_some()
            || self.side_asks()
            || self.approvals().next().is_some()
            || self.side_approvals().next().is_some()
            || self.child_requests().next().is_some()
            || !self.child_questions().is_empty()
    }

    /// The question in the pill as [`Main::settle_requests`] left it: none in the moment in which
    /// another one takes its place.
    #[must_use]
    pub fn asks(&self) -> Option<(&Asked, &Ask, &Question)> {
        let (_, asked) = self.asked_in_pill()?;
        let request = { self.asking.as_ref() }.filter(|request| **request == asked.request)?;
        let ask = self.asks.get(request)?;
        Some((asked, ask, asked.questions.get(ask.index)?))
    }

    /// How far the question in the pill is, or what is written about what the user has to do there.
    #[must_use]
    pub fn ask(&self) -> Option<&Ask> {
        self.asks()
            .map(|(_, ask, _)| ask)
            .or_else(|| self.to_do_ask())
    }

    /// The answer to the current question, with what is in its field.
    #[must_use]
    pub fn answer(&self) -> Option<Answer> {
        let ask = self.ask()?;
        let question = ask.questions.get(ask.index)?;
        let mut answer = ask.answers.get(question).cloned().unwrap_or_default();
        answer.custom = self.answer_field.text.to_string();
        Some(answer)
    }

    /// The words in the field go to the question they are for.
    pub(super) fn store_field(&mut self) {
        let typed = self.answer_field.text.to_string();
        let Some(ask) = self.ask_mut() else { return };
        if let Some(id) = ask.questions.get(ask.index).cloned() {
            ask.answers.entry(id).or_default().custom = typed;
        }
    }

    /// This pane's field is for the answer to `request`.
    pub(super) fn is_asking(&self, request: &str) -> bool {
        self.asking.as_deref() == Some(request)
    }

    pub(super) fn knows_ask(&self, request: &str) -> bool {
        self.asks.contains_key(request)
    }

    /// An answer to `request` was sent from the pill.
    pub(crate) fn pill_answers_it(&self, request: &str) -> bool {
        self.asks.get(request).is_some_and(|ask| ask.responding)
    }

    /// The words of the answer to the question that `request` is at, in the field or not.
    pub(super) fn answer_words(&self, request: &str) -> String {
        if self.asking.as_deref() == Some(request) {
            return self.answer_field.text.to_string();
        }
        { self.asks.get(request) }
            .and_then(|ask| ask.answers.get(ask.questions.get(ask.index)?))
            .map_or_else(String::new, |answer| answer.custom.clone())
    }

    /// Puts `text` for the bytes `range` of those words.
    pub(super) fn splice_answer(&mut self, request: &str, range: Range<usize>, text: &str) {
        if self.asking.as_deref() == Some(request) {
            self.answer_field.set_selection(range.start, range.end);
            self.answer_field.insert(text);
            return;
        }
        if let Some(ask) = self.asks.get_mut(request)
            && let Some(id) = ask.questions.get(ask.index).cloned()
        {
            let answer = ask.answers.entry(id).or_default();
            answer.custom.replace_range(range, text);
        }
    }

    pub(super) fn current_question(&self) -> Option<String> {
        let ask = self.ask()?;
        ask.questions.get(ask.index).cloned()
    }

    pub(super) fn ask_mut(&mut self) -> Option<&mut Ask> {
        let request = self.asking.clone()?;
        self.asks.get_mut(&request)
    }

    /// The field shows what was typed for the current question.
    fn load_field(&mut self) {
        let ask = { self.asking.as_ref() }.and_then(|request| self.asks.get(request));
        let answer = ask.and_then(|ask| ask.answers.get(ask.questions.get(ask.index)?));
        let typed = answer.map_or_else(String::new, |answer| answer.custom.clone());
        self.answer_field.replace_text(typed);
    }

    /// A click on a choice. One of one choice goes on by itself, at `now` and a little.
    pub fn pick(&mut self, value: &str, now: Millis) {
        let (Some((asked, ask, question)), Some(mut answer)) = (self.asks(), self.answer()) else {
            return;
        };
        // What is being dictated is an answer too.
        if ask.responding || self.dictating_answer() {
            return;
        }
        if Self::pick_sends(question, ask.index, asked.questions.len())
            && self.no_answer_now().is_some()
        {
            self.say_no_answer();
            return;
        }
        let typed = answer.custom.trim().to_owned();
        requests::toggle(question, &mut answer, value);
        let id = question.id.clone();
        let one = question.multi_select != Some(true);
        if let Some(ask) = self.ask_mut() {
            ask.answers.insert(id, answer);
        }
        self.answer_field.replace_text("");
        self.advance_at = one.then_some(now + ADVANCE_AFTER);
        // The choice takes the place of the words, which are the person's all the same. What is
        // attached goes with the choice.
        if !typed.is_empty() {
            self.append_to_draft(&typed);
            let after = "It is in the message field now.";
            self.notify(Notice::info("Your typed text was set aside").text(after));
        }
    }

    /// A press on a choice of this question is all there is to do: the answers go by it.
    /// `index` is its place among the `count` questions of the request.
    pub(crate) fn pick_sends(question: &Question, index: usize, count: usize) -> bool {
        question.multi_select != Some(true) && index + 1 >= count
    }

    /// Half an answer has made way for a choice, and waits with the message.
    pub(super) fn say_set_aside(&mut self) {
        let after = "It will be back in the composer once the question is answered.";
        self.notify(Notice::info("Your typed text was set aside").text(after));
    }

    /// To the next question, or sends the answers after the last one.
    pub fn advance(&mut self) {
        self.advance_at = None;
        let (Some((asked, ask, question)), Some(answer)) = (self.asks(), self.answer()) else {
            return;
        };
        if ask.responding
            || self.side_answers_it(&asked.request)
            || self.dictating_answer()
            || !self.answer_is_given(&ask.thread, &asked.request, question, &answer)
        {
            return;
        }
        let (thread, request) = (ask.thread.clone(), asked.request.clone());
        let last = ask.index + 1 >= asked.questions.len();
        // What was chosen and written stays in the question.
        if last && self.no_answer_now().is_some() {
            self.say_no_answer();
            return;
        }
        let one = (!last).then(|| question.id.clone());
        if self.answer_is_held(&thread, &request, one.as_deref()) {
            return;
        }
        if let Some(why) = self.answer_place().and_then(|at| self.keys_block_at(&at)) {
            self.notify(Notice::error(why));
            return;
        }
        self.store_field();
        if !last {
            if let Some(ask) = self.ask_mut() {
                ask.index += 1;
                ask.shown = None;
            }
            // The caret goes along to the next question's field.
            self.pill.typed_on |= self.pill.answering;
            self.load_field();
            return;
        }
        let answers = self.asks().and_then(|(asked, ask, _)| {
            let has_files = |id: &str| self.answer_has_files(&thread, &request, id);
            let answers = requests::answers_with(&asked.questions, &ask.answers, has_files)?;
            Some((answers, ask.questions.clone(), ask.answers.clone()))
        });
        let Some((answers, questions, given)) = answers else {
            return;
        };
        let message = self.thread_id().unwrap_or(&thread).to_owned();
        let attached = self.take_answer_files((&thread, &message), &request, &questions, &given);
        if let Some(ask) = self.ask_mut() {
            (ask.responding, ask.dismissed, ask.sent) = (true, false, true);
            ask.error = None;
        }
        self.act(Action::Answer {
            thread,
            request,
            answers,
            attached,
        });
    }

    /// Whether there is an answer, in words, a choice or files.
    pub(crate) fn answer_is_given(
        &self,
        thread: &str,
        request: &str,
        question: &Question,
        answer: &Answer,
    ) -> bool {
        let files = self.answer_has_files(thread, request, &question.id);
        requests::answer_with(question, answer, files).is_some()
    }

    /// Says why the answer to `question`, or with none all of them, cannot go on yet.
    pub(super) fn answer_is_held(
        &mut self,
        thread: &str,
        request: &str,
        question: Option<&str>,
    ) -> bool {
        self.renew_answer_files(thread, request);
        let why = self.answer_waits(thread, request, question);
        if let Some(why) = why {
            self.notify(Notice::warning(why));
        }
        why.is_some()
    }

    pub fn previous(&mut self) {
        if self.dictating_answer() {
            return;
        }
        // A key that waits is for this question's answer.
        if let Some(why) = self.answer_place().and_then(|at| self.keys_block_at(&at)) {
            self.notify(Notice::error(why));
            return;
        }
        self.advance_at = None;
        self.pill.typed_on |= self.pill.answering;
        self.store_field();
        if let Some(ask) = self.ask_mut() {
            ask.index = ask.index.saturating_sub(1);
            ask.shown = None;
        }
        self.load_field();
    }

    /// Takes the question away without an answer.
    pub fn dismiss(&mut self) {
        let Some((asked, ask, _)) = self.asks().filter(|(_, ask, _)| !ask.responding) else {
            return;
        };
        if self.side_answers_it(&asked.request) {
            return;
        }
        if self.no_answer_now().is_some() {
            return;
        }
        let (thread, request) = (ask.thread.clone(), asked.request.clone());
        // What is being dictated for it goes with it.
        if self.dictating_answer() {
            self.cancel_dictation();
        }
        if let Some(ask) = self.ask_mut() {
            (ask.responding, ask.dismissed) = (true, true);
            ask.error = None;
        }
        self.act(Action::Dismiss { thread, request });
    }

    /// Half the answers, of every thread, for the disk: a quit is no reason to begin again.
    pub(super) fn unsent_answers(&self, all: &mut BTreeMap<String, Unsent>) {
        // What stands in the fields has not gone to its question yet.
        let in_fields = self.of_all_panes(|main| {
            let request = main.asking.clone()?;
            Some((request, main.current_question()?, main.answer()?))
        });
        let mut halves: Vec<_> = { self.asks.iter() }
            // On its way it is known again after a quit, with its files.
            .filter(|(request, ask)| !ask.responding || self.sent_files().contains_key(*request))
            .map(|(request, ask)| {
                let mut answers = ask.answers.clone();
                let field = in_fields.iter().flatten().find(|(of, ..)| of == request);
                if let Some((_, question, answer)) = field {
                    answers.insert(question.clone(), answer.clone());
                }
                let mut half = half(request, ask.index, &ask.questions, answers);
                half.waited.clone_from(&ask.waited);
                (ask.thread.clone(), half)
            })
            .collect();
        halves.extend(self.side_answers());
        halves.sort_by(|(_, one), (_, other)| one.request.cmp(&other.request));
        for (thread, half) in halves {
            let said = |(_, answer): &(String, Answer)| *answer != Answer::default();
            // Files alone too: without it nobody would know whose they are.
            let files = self.answers_have_files(&thread, &half.request)
                || self.sent_files().contains_key(&half.request);
            if half.index > 0 || files || half.answers.iter().any(said) {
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
            waited: half.waited,
            ..Ask::default()
        };
        self.asks.insert(half.request, ask);
    }

    /// The pane leaves its thread: what is in the field stays with the question.
    pub(super) fn park(&mut self) {
        self.store_field();
        self.asking = None;
        self.answer_field.replace_text("");
        self.pill.asks = Default::default();
    }

    /// Looks at what waits now: the pill shows one of it, and what was done on a card or a
    /// question that no longer waits is forgotten.
    pub(super) fn settle_requests(&mut self) {
        let Some(thread) = self.thread() else {
            return;
        };
        let (thread, loaded) = (thread.id.clone(), thread.loaded);
        self.settle_pill_ask();
        // Those of the side chats too: their cards are in the panel. And those of the threads
        // under this one, whose cards are among its rows.
        let waiting: HashSet<String> = self
            .approvals()
            .map(|approval| approval.request.clone())
            .chain(self.side_approvals())
            .chain(self.child_requests())
            .collect();
        self.cards.retain(|request, _| waiting.contains(request));
        let asked = self.asked_in_pill().map(|(thread, asked)| {
            let questions: Vec<String> = asked.questions.iter().map(|one| one.id.clone()).collect();
            (thread.to_owned(), asked.request.clone(), questions)
        });
        let asked = asked.or_else(|| self.to_do_asked());
        if self.asking.as_ref() != asked.as_ref().map(|(_, request, _)| request) {
            self.advance_at = None;
            self.leave_question();
            if let Some((thread, request, questions)) = asked {
                let ask = self.asks.entry(request.clone()).or_insert_with(|| Ask {
                    thread,
                    questions,
                    ..Ask::default()
                });
                ask.restored = false;
                ask.shown = None;
                self.asking = Some(request);
                self.load_field();
            }
        }
        self.settle_to_do();
        // What could not be read says nothing of its questions.
        if !loaded {
            return;
        }
        // Questions that went while they were not in the pill.
        let gone: Vec<String> = { self.asks.iter() }
            .filter(|(request, ask)| {
                (ask.thread == thread || self.is_asked_here(&ask.thread))
                    && !self.may_ask(request, &ask.thread)
                    && !self.is_undecided(request, ask.sent)
            })
            .map(|(request, _)| request.clone())
            .collect();
        for request in gone {
            self.forget_ask(&request);
        }
        self.settle_answer_files(&thread, |main, request| {
            main.asks.contains_key(request) || main.may_ask(request, &thread)
        });
    }

    /// Whether the question waits, as far as this pane knows. What a thread under it asks is known
    /// only while that is followed.
    fn may_ask(&self, request: &str, thread: &str) -> bool {
        if let Some(waits) = self.may_do(request, thread) {
            return waits;
        }
        if self.thread_id() != Some(thread) {
            return self.child_may_ask(thread, request);
        }
        let mut items = self.thread().into_iter().flat_map(|thread| &*thread.items);
        items.any(|item| {
            matches!(&item.kind, Kind::Question(asked)
                if asked.waiting.pending && asked.request == request)
        })
    }

    /// The question leaves the pill: another one takes its place, or it was answered, here or
    /// somewhere else.
    pub(super) fn leave_question(&mut self) {
        // Nothing would say that the microphone is open: the words come to where the answer is.
        self.finish_answer_dictation();
        self.store_field();
        self.answer_field.replace_text("");
        let Some(request) = self.asking.take() else {
            return;
        };
        let Some(ask) = self.asks.get(&request) else {
            return;
        };
        // One that was sent stays known while it waits, so that it is not sent a second time.
        if !self.may_ask(&request, &ask.thread) && !self.is_undecided(&request, ask.sent) {
            self.half_answered |= self.forget_ask(&request);
        }
    }

    /// True where words that were typed for it are in the message now: those of answers that were
    /// not sent from here are not lost.
    pub(super) fn forget_ask(&mut self, request: &str) -> bool {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.keys_to_message(request, &thread);
        }
        let Some(ask) = self.asks.remove(request) else {
            return false;
        };
        if ask.responding {
            self.forget_answer_files(&ask.thread, request);
            return false;
        }
        let mut answers = ask.answers;
        answers.retain(|_, answer| !self.words_arrived(request, &answer.custom));
        let typed = all_typed(&ask.questions, answers, None);
        self.append_to_draft(&typed);
        let message = self.thread_id().unwrap_or(&ask.thread).to_owned();
        let files = self.answer_files_to_message(&ask.thread, request, &message);
        files || !typed.is_empty()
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
        waited: Vec::new(),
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
