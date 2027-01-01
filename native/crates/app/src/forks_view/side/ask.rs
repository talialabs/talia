//! The question of a side chat, above its field (`ComposerPendingUserInputPanel`): what the thread
//! has in its pill, with the field of the side chat for an answer of one's own.

use rune::{El, ScrollSpec, Tx, col};
use talia_native_client::requests::Reply;

use super::INSET;
use crate::app::pasted::Place;
use crate::app::{App, Main};
use crate::ask::{self, Choices, left_beside, named, seen};
use crate::look::Look;
use crate::{approval, keys, pill_view};

/// The question scrolls where it is higher (`ComposerBanner.Scroll`), and the field stays.
const HIGH: f32 = 384.0;

/// What tells the buttons of this question from those of every other one, also from the same one in
/// the pill.
fn name_of(request: &str) -> String {
    format!("side:{request}")
}

/// `in_field`: a message field has the keyboard.
pub fn card(look: &Look, main: &Main, thread: &str, in_field: bool) -> Option<El> {
    let (asked, ask, question, answer) = main.side_asked(thread)?;
    // From the pill too, which shows it for the thread over this one.
    let sent = ask.responding || main.pill_answers_it(&asked.request);
    let lost = asked.waiting.reply == Reply::Lost;
    let off = sent || lost;
    let name = name_of(&named(asked, ask.index));
    // Digits choose here only while this pane has the keyboard.
    let badges = !off && main.side_has_keyboard() == Some(thread);
    let choices = Choices {
        look,
        name: &name,
        question,
        answer: &answer,
        side: Some(thread),
        badges: badges.then_some(in_field),
        off,
    };
    let dismissible = asked.message || asked.waiting.reply == Reply::Message;
    let close = dismissible.then(|| ask::dismiss(look, &name, Some(thread), sent));
    let count = [ask.index, asked.questions.len()];
    let said = col()
        .key("side-question-body")
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(10.0)
        .py(8.0)
        .gap(4.0)
        .child(ask::head(look, question, count, Some(thread), close))
        .children(choices.draw())
        .children(lost.then(|| ask::unheard(look, approval::LOST)))
        .children({ ask.error.as_deref() }.map(|error| ask::refused(look, error)));
    let (gone, request) = (thread.to_owned(), asked.request.clone());
    let card = keys::hands_on_nothing(col(), format!("question:{}", asked.request))
        .on_unmount(move |app: &mut App, tx: &mut Tx| left_beside(app, &gone, &request, tx));
    Some(
        pill_view::as_opened(look, card)
            .key("side-question")
            .role("group")
            .label("Question")
            .mx(INSET)
            .max_h(HIGH)
            .min_h(0.0)
            .child(seen(Some(thread), asked, ask.index, question, &answer))
            .child(said),
    )
}

/// What the field of a side chat has while it is the answer to a question.
pub(super) struct Answer {
    pub placeholder: &'static str,
    /// The way back to the question before.
    pub previous: Option<El>,
    /// On to the next question, or sends the answers.
    pub goes_on: El,
}

pub(super) fn answer(look: &Look, main: &Main, thread: &str) -> Option<Answer> {
    let (asked, ask, question, answer) = main.side_asked(thread)?;
    let last = ask.index + 1 >= asked.questions.len();
    let sent = ask.responding || main.pill_answers_it(&asked.request);
    let place = Place::side(thread);
    let given = main.answer_is_given(thread, &asked.request, question, &answer);
    let of_one = (!last).then_some(question.id.as_str());
    let waits = main.answer_waits(thread, &asked.request, of_one);
    // While a key waits in the field, the answer does not go and the field stays.
    let blocked = main.keys_block_at(&place);
    let off = sent || asked.waiting.reply == Reply::Lost || main.side_deleting(thread);
    let ready = given && waits.is_none() && blocked.is_none() && !off;
    let name = name_of(&named(asked, ask.index));
    let still = sent || main.is_saving_at(&place);
    Some(Answer {
        placeholder: ask::placeholder(question),
        previous: (ask.index > 0).then(|| ask::previous(look, Some(thread), still)),
        goes_on: ask::goes_on(
            look,
            [ask.responding, last],
            ready,
            blocked.or(waits.filter(|_| given)),
            &name,
            Some(thread),
        ),
    })
}
