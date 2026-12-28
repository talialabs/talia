//! The question of a side chat, above its field (`ComposerPendingUserInputPanel`).

use rune::{El, Tx, col, row, text};
use talia_native_client::requests::{self, Reply};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::pasted::Place;
use crate::app::{App, Main};
use crate::ask::{badge, left, named, option, reached, seen};
use crate::keys;
use crate::look::{Look, TINY};
use crate::tables;

/// `in_field`: a message field has the keyboard.
pub fn card(look: &Look, main: &Main, thread: &str, in_field: bool) -> Option<El> {
    let (asked, ask, question, answer) = main.side_asked(thread)?;
    let total = asked.questions.len();
    let off = ask.responding || asked.waiting.reply == Reply::Lost;
    let side = Some(thread.to_owned());
    let name = named(asked, ask.index);
    let many = question.multi_select == Some(true);
    // Digits choose here only while this pane has the keyboard.
    let badges = !off && main.side_has_keyboard() == Some(thread);
    let choices = question.options.iter().enumerate().map(|(index, choice)| {
        let value = requests::value_of(choice).to_owned();
        let selected = requests::is_selected(question, &answer, &value);
        let description = (!choice.description.is_empty() && choice.description != choice.label)
            .then(|| choice.description.clone());
        let row = option(
            look,
            badges.then(|| badge(index, in_field)).flatten(),
            &choice.label,
            description,
            many,
            selected,
            off,
        );
        let row = row.key(format!("side-choice:{index}"));
        if off {
            return row;
        }
        let thread = thread.to_owned();
        let row = keys::comes(reached(row), format!("{name}:{index}"));
        row.on_press(keys::answers_question(side.clone(), move |app, by_key| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.side_pick(&thread, &value, now);
                if by_key {
                    main.follow_pick();
                }
            }
        }))
    });
    let place = Place::side(thread);
    let (saving, blocked) = (main.is_saving_at(&place), main.keys_block_at(&place));
    let unanswered = !main.answer_is_given(thread, &asked.request, question, &answer);
    let of_one = (ask.index + 1 < total).then_some(question.id.as_str());
    let waits = main.answer_waits(thread, &asked.request, of_one);
    let button = |label: &str, key: &str, what: fn(&mut Main, &str), variant: Variant| {
        let thread = thread.to_owned();
        // While a key waits in the field, the answer does not go and the field stays.
        let held = match key {
            "side-answer" => blocked.is_some() || unanswered || waits.is_some(),
            "side-previous" => saving,
            _ => false,
        };
        let button = Button::new(label)
            .variant(variant)
            .size(Size::Micro)
            .disabled(off || held)
            .build(look.paint())
            .on_press(keys::answers_question(side.clone(), move |app, _| {
                if let Some(main) = app.main_mut() {
                    what(main, &thread);
                }
            }))
            .key(key)
            .press_on_return()
            // As in the thread: the caret stays in the field while there is an answer to type.
            .preserve_focus_on_press(
                key == "side-previous" || key == "side-answer" && ask.index + 1 < total,
            );
        let button = match waits.filter(|_| key == "side-answer") {
            Some(why) => button.help(why),
            None => button,
        };
        keys::comes(button, format!("{name}:{key}"))
    };
    let dismissible = asked.message || asked.waiting.reply == Reply::Message;
    let next = if ask.index + 1 < total {
        "Next"
    } else if total > 1 {
        "Submit answers"
    } else {
        "Answer"
    };
    let footer = row()
        // Another one for each question, as in the thread.
        .key(format!(
            "side-question-footer:{}:{}",
            asked.request, ask.index
        ))
        .gap(8.0)
        .items_center()
        .child(
            text(if total > 1 {
                format!("{}/{total}", ask.index + 1)
            } else {
                String::new()
            })
            .font(TINY)
            .color(look.muted)
            .grow(1.0),
        )
        .children(
            dismissible.then(|| button("Skip", "side-skip", Main::side_dismiss, Variant::Ghost)),
        )
        .children((ask.index > 0).then(|| {
            button(
                "Previous",
                "side-previous",
                Main::side_previous,
                Variant::Secondary,
            )
        }))
        .child(button(
            next,
            "side-answer",
            Main::side_advance,
            Variant::Default,
        ));
    let error = ask.error.as_ref().map(|error| {
        col()
            .key("side-question-error")
            .role("alert")
            .child(text(error.as_str()).font(TINY).color(look.failed).wrap())
    });
    let gone = thread.to_owned();
    let box_ = keys::hands_on_nothing(col(), format!("question:{}", asked.request))
        .on_unmount(move |app: &mut App, tx: &mut Tx| left(app, Some(&gone), tx));
    Some(
        box_.key("side-question")
            .child(seen(Some(thread), asked, ask.index, question, &answer))
            .role("group")
            .label("Question")
            .mx(12.0)
            .padding(12.0)
            .gap(8.0)
            .radius(14.0)
            .fill(look.raised)
            .box_shadow(look.raised_shadow)
            .child(
                look.typeset(
                    tables::markdown(&question.question, false),
                    &question.question,
                )
                .key("side-question-text")
                .style(look.markdown.clone())
                .selectable(true)
                .build(&look.kit),
            )
            .child(
                col()
                    .key("side-choices")
                    .role("group")
                    .label("Choices")
                    .gap(2.0)
                    .children(choices),
            )
            .child(footer)
            .children(error),
    )
}
