//! The question of a side chat, above its field (`ComposerPendingUserInputPanel`): what the thread
//! has in its pill, with the field of the side chat for an answer of one's own.

use rune::{El, ScrollSpec, Tx, col, el, row};
use talia_native_client::requests::Reply;

use super::INSET;
use crate::app::pasted::Place;
use crate::app::{App, Main};
use crate::ask::{self, Choices, left_beside, named_beside, seen};
use crate::look::Look;
use crate::{approval, keys, pill_view};

/// The question scrolls where it is higher (`ComposerBanner.Scroll`), and the field stays.
const HIGH: f32 = 384.0;

/// `in_field`: a message field has the keyboard. `writes`: this pane has a field.
pub fn card(look: &Look, main: &Main, thread: &str, [in_field, writes]: [bool; 2]) -> Option<El> {
    let (asked, ask, question, answer) = main.side_asked(thread)?;
    // From the pill too, which shows it for the thread over this one.
    let sent = ask.responding || main.pill_answers_it(&asked.request);
    let lost = asked.waiting.reply == Reply::Lost;
    let off = sent || lost;
    let away = main.no_answer_now();
    let name = named_beside(asked, ask.index);
    // Digits choose here only while this pane has the keyboard. Beside a workflow's run they are the
    // page's, but for those that are held with Option or Alt in the field.
    let badges =
        !off && main.side_has_keyboard() == Some(thread) && (in_field || main.takes_thread_keys());
    let choices = Choices {
        look,
        name: &name,
        question,
        answer: &answer,
        side: Some(thread),
        badges: badges.then_some(in_field),
        off,
        away: away.filter(|_| Main::pick_sends(question, ask.index, asked.questions.len())),
    };
    let dismissible = asked.message || asked.waiting.reply == Reply::Message;
    let close = dismissible.then(|| ask::dismiss(look, &name, Some(thread), sent, away));
    let count = [ask.index, asked.questions.len()];
    // Without a field the card has what stands in that.
    let goes_on = (!writes)
        .then(|| self::answer(look, main, thread, false))
        .flatten()
        .map(|answer| {
            row()
                .key("side-answer-line")
                .items_center()
                .px(10.0)
                .pb(8.0)
                .children(answer.previous)
                .child(el().grow(1.0))
                .child(answer.goes_on)
        });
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
    let (gone, name) = (thread.to_owned(), format!("question:{}", asked.request));
    let card = keys::hands_on_nothing(col(), name.clone())
        .on_unmount(move |app: &mut App, tx: &mut Tx| left_beside(app, &gone, &name, tx));
    Some(
        pill_view::as_opened(look, card)
            .key("side-question")
            .role("group")
            .label("Question")
            .mx(INSET)
            .max_h(HIGH)
            .min_h(0.0)
            .child(seen(Some(thread), asked, ask.index, question, &answer))
            .child(said)
            .children(goes_on),
    )
}

/// What the field of a side chat has while it is the answer to a question, or the card where there
/// is no field.
pub(super) struct Answer {
    pub placeholder: &'static str,
    /// The way back to the question before.
    pub previous: Option<El>,
    /// On to the next question, or sends the answers.
    pub goes_on: El,
}

/// `in_field`: it stands there, outside the card.
pub(super) fn answer(look: &Look, main: &Main, thread: &str, in_field: bool) -> Option<Answer> {
    let (asked, ask, question, answer) = main.side_asked(thread)?;
    let last = ask.index + 1 >= asked.questions.len();
    let sent = ask.responding || main.pill_answers_it(&asked.request);
    let place = Place::side(thread);
    let given = main.answer_is_given(thread, &asked.request, question, &answer);
    let of_one = (!last).then_some(question.id.as_str());
    let away = main.no_answer_now().filter(|_| last);
    let waits = away.or_else(|| main.answer_waits(thread, &asked.request, of_one));
    // While a key waits in the field, the answer does not go and the field stays.
    let blocked = main.keys_block_at(&place);
    let off = sent || asked.waiting.reply == Reply::Lost || main.side_deleting(thread);
    let ready = given && waits.is_none() && blocked.is_none() && !off;
    let name = named_beside(asked, ask.index);
    let still = sent || main.is_saving_at(&place);
    // Another one for each question, as in the thread: the button that was pressed goes, and leaves
    // the keyboard nowhere. A second press of the key would send the next answer otherwise.
    let own = |part: &str, button: El| {
        let name = format!("{part}:{name}");
        let held = match in_field {
            true => keys::hands_on_nothing(row(), name.clone()),
            // The card does.
            false => row(),
        };
        held.key(name).child(button)
    };
    let goes_on = ask::goes_on(
        look,
        [ask.responding, last],
        ready,
        blocked.or(waits.filter(|_| given || away.is_some())),
        &name,
        Some(thread),
    );
    let previous = (ask.index > 0).then(|| ask::previous(look, &name, Some(thread), still));
    Some(Answer {
        placeholder: ask::placeholder(question),
        previous: previous.map(|button| own("side-back", button)),
        goes_on: own("side-on", goes_on),
    })
}
