//! The answering of a question: its choices, the reason that goes with whichever is picked, and
//! what became of the answer. The same under "Needs you" and on the run's own page.

use std::sync::Arc;

use rune::{El, TextEdit, Tx, col, el, row, text};
use rune_kit::TextInput;
use talia_native_client::workflows::Question;
use talia_native_client::workflows::list::{Asked, Choice};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::keys::Keys;

use super::{card_button, line_button};
use crate::app::workflows::Deciding;
use crate::app::{App, Main, Screen};
use crate::keys;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::prose::Prose as _;

/// The choices under "Needs you": each with what it means, and the reason below them.
pub(super) fn preview(look: &Look, main: &Main, question: &Arc<Question>, asked: &Asked) -> El {
    let key = question.key();
    let state = main.deciding(&key);
    if let Deciding::Answered(choice) = state {
        return answered(look, choice);
    }
    if matches!(state, Deciding::Closed | Deciding::ClosedUnanswered) {
        return closed(look, state == Deciding::ClosedUnanswered);
    }
    let locked = matches!(state, Deciding::Sending(_));
    let away = main.no_answer_now().filter(|_| !locked);
    let armed = match state {
        Deciding::Armed(choice) | Deciding::NeedsReason(choice) => Some(choice),
        _ => None,
    };
    let choices = asked
        .choices
        .iter()
        .enumerate()
        .map(|(index, choice)| {
            let waits = armed == Some(choice.value.as_str());
            let value = text(choice.value.clone()).font(SMALL_MEDIUM).color(
                match locked || away.is_some() {
                    true => look.muted,
                    false => look.title,
                },
            );
            let about = choice
                .description
                .clone()
                .map(|about| text(about).font(TINY).color(look.muted).wrap().max_lines(2));
            let tile = col()
                .key(format!("workflow-choice-{}", choice.value))
                .role("button")
                .label(choice.value.clone())
                .flex_basis(180.0)
                .grow(1.0)
                .min_w(0.0)
                .px(10.0)
                .py(8.0)
                .gap(2.0)
                .radius(8.0)
                .border(1.0, if waits { look.waiting } else { look.line })
                .fill(look.raised)
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(value)
                        .child(el().grow(1.0))
                        .children(number(look, index)),
                )
                .children(about);
            if locked {
                return tile;
            }
            // The keyboard still reaches it, and hears why.
            if let Some(why) = away {
                return tile.focusable(true).aria_disabled(true).help(why);
            }
            let (question, choice) = (Arc::clone(question), choice.clone());
            tile.focusable(true)
                .hover_fill(look.hover)
                .on_press(keys::meant(move |app: &mut App, _: &mut Tx| {
                    if let Some(main) = pressed(app) {
                        main.answer_workflow_question(&question, &choice);
                    }
                }))
        })
        .collect::<Vec<_>>();
    col()
        .key(format!("workflow-answer-{key}-{}", question.asked))
        .role("group")
        .label("Your answer")
        .pt(12.0)
        .gap(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(row().gap(8.0).flex_wrap().children(choices))
        .child(reason_field(
            look,
            main,
            question,
            "Reason. Goes with whichever answer you pick.",
            locked,
        ))
        .children(status(look, state))
}

/// The choices on the run's page, shorter: a reason is written only when a person asks to.
pub(super) fn card(look: &Look, main: &Main, question: &Arc<Question>, asked: &Asked) -> El {
    let key = question.key();
    let state = main.deciding(&key);
    if let Deciding::Answered(choice) = state {
        return answered(look, choice);
    }
    let locked = matches!(state, Deciding::Sending(_));
    let away = main.no_answer_now().filter(|_| !locked);
    let armed = match state {
        Deciding::Armed(choice) | Deciding::NeedsReason(choice) => Some(choice),
        _ => None,
    };
    // The numbers are for the question of the picked row only.
    let keyed =
        (main.picked_workflow_row()).is_some_and(|row| row.ask.is_some_and(|ask| ask.key() == key));
    let choices = asked
        .choices
        .iter()
        .enumerate()
        .map(|(index, choice)| {
            // The picked choice stands out; with none picked, the first.
            let first = armed.map_or(index == 0, |armed| armed == choice.value);
            let button = choice_button(look, question, choice, first, (locked, away));
            col()
                .gap(4.0)
                .items_start()
                .child(
                    row()
                        .gap(5.0)
                        .items_center()
                        .child(button)
                        .children(number(look, index).filter(|_| keyed)),
                )
                .children(
                    choice
                        .description
                        .clone()
                        .map(|about| text(about).font(TINY).color(look.muted).wrap().max_w(240.0)),
                )
        })
        .collect::<Vec<_>>();
    let field =
        (main.reason(&key).is_some() || matches!(state, Deciding::NeedsReason(_))).then(|| {
            reason_field(
                look,
                main,
                question,
                "Why, in a sentence. It goes with whichever answer you pick.",
                locked,
            )
        });
    let add = field.is_none().then(|| {
        let key = key.clone();
        card_button(look, "workflow-add-reason", "Add a reason", move |main| {
            main.add_reason(&key);
        })
    });
    // Its agent's thread, when that is on this machine.
    let agent = question
        .thread
        .as_ref()
        .filter(|thread| thread.environment.is_none())
        .map(|thread| {
            let id = thread.thread.clone();
            card_button(
                look,
                "workflow-ask-agent",
                "Ask the agent first",
                move |main| main.open_thread(&id),
            )
        });
    col()
        .key(format!("workflow-preview-{key}-{}", question.asked))
        .gap(8.0)
        .pt(4.0)
        .child(row().gap(8.0).flex_wrap().items_start().children(choices))
        .child(row().gap(8.0).flex_wrap().children(add).children(agent))
        .children(field)
        .children(status(look, state))
}

/// `away`: why it cannot be sent now.
fn choice_button(
    look: &Look,
    question: &Arc<Question>,
    choice: &Choice,
    first: bool,
    (locked, away): (bool, Option<&str>),
) -> El {
    let (question, choice_) = (Arc::clone(question), choice.clone());
    let variant = if first {
        Variant::Default
    } else {
        Variant::Secondary
    };
    let button = Button::new(choice.value.clone())
        .variant(variant)
        .size(Size::Compact)
        .disabled(locked)
        .unavailable(away.is_some());
    let button =
        match away {
            Some(why) => button.help(why).build(look.paint()),
            None => button.build(look.paint()).on_press(keys::meant(
                move |app: &mut App, _: &mut Tx| {
                    if let Some(main) = pressed(app) {
                        main.answer_workflow_question(&question, &choice_);
                    }
                },
            )),
        };
    button.key(format!("workflow-choice-{}", choice.value))
}

fn reason_field(
    look: &Look,
    main: &Main,
    question: &Arc<Question>,
    hint: &str,
    locked: bool,
) -> El {
    let key = question.key();
    let empty = TextEdit::new("");
    let written = main.reason(&key).unwrap_or(&empty);
    let question = Arc::clone(question);
    TextInput::new(written)
        .label("Reason")
        .placeholder(hint.to_owned())
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .disabled(locked)
        .on_edit(move |app: &mut App| match &mut app.screen {
            Screen::Main(main) => main.reason_mut(&key),
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = pressed(app) {
                main.send_armed(&question);
            }
        })
        .build(&look.kit)
        .prose()
        .key("workflow-reason")
}

/// The screen, told what time it is: a choice is taken only once its question has stood a while.
pub(super) fn pressed(app: &mut App) -> Option<&mut Main> {
    let now = app.time();
    let main = app.main_mut()?;
    main.note_time(now);
    Some(main)
}

fn closed(look: &Look, perhaps_by_us: bool) -> El {
    let words = if perhaps_by_us {
        "No answer came; it is closed now, perhaps by your answer. Press J for the next one."
    } else {
        "This question was closed somewhere else, so nothing here can answer it. Press J for the \
         next one."
    };
    el().key("workflow-closed")
        .role("status")
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

/// The key that picks a choice.
fn number(look: &Look, index: usize) -> Option<El> {
    (index < 9).then(|| Keys::new([(index + 1).to_string()]).build(look.paint()))
}

fn answered(look: &Look, choice: &str) -> El {
    el().key("workflow-answered").role("status").child(
        text(format!("Answered {choice}. The run goes on without you."))
            .font(SMALL)
            .color(look.text)
            .wrap(),
    )
}

fn status(look: &Look, state: Deciding) -> Option<El> {
    let (words, color) = match state {
        Deciding::Sending(choice) => (format!("Sending {choice}…"), look.muted),
        Deciding::Refused(problem) => (
            format!("Not answered: {problem}. Nothing changed; try again."),
            look.failed,
        ),
        Deciding::NeedsReason(choice) => (
            format!("{choice} needs a reason. Write it, then press Enter."),
            look.text,
        ),
        Deciding::Armed(choice) => (format!("Press Enter to answer {choice}."), look.text),
        Deciding::Unanswered => (
            "No answer came; it may have been done.".to_owned(),
            look.failed,
        ),
        Deciding::Open | Deciding::Answered(_) | Deciding::Closed | Deciding::ClosedUnanswered => {
            return None;
        }
    };
    let cancel = matches!(state, Deciding::Armed(_) | Deciding::NeedsReason(_))
        .then(|| line_button(look, "workflow-disarm", "Cancel", |main| main.disarm()));
    Some(
        row()
            .key("workflow-answer-status")
            .role("status")
            .gap(8.0)
            .items_center()
            .child(
                text(words)
                    .font(TINY)
                    .color(color)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .children(cancel),
    )
}
