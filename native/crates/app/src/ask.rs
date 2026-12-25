//! The question the agent asks, above the message field, and its line in the thread (the web app's
//! `ComposerPendingUserInputPanel.tsx`). While it is there, the field is the answer of one's own.

use rune::{El, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use talia_native_client::attached;
use talia_native_client::requests::{self, Asked, Reply};
use talia_native_client::wire::Question;

use crate::app::{App, Ask, Main};
use crate::composer::FIELD;
use crate::look::{BODY, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::pane_view;
use crate::tables;
use crate::{icons, keys};

/// Nothing while no question waits.
/// `in_field`: a message field has the keyboard.
pub fn panel(look: &Look, main: &Main, in_field: bool) -> Option<El> {
    let (asked, ask, answer) = (main.question()?, main.ask()?, main.answer()?);
    let question = asked.questions.get(ask.index)?;
    let total = asked.questions.len();
    let dismissible = asked.message || asked.waiting.reply == Reply::Message;
    let off = ask.responding || asked.waiting.reply == Reply::Lost;
    let name = named(asked, ask.index);

    let sub = if ask.collapsed {
        question.question.as_str()
    } else {
        "The agent needs an answer"
    };
    let head = reached(row().key("question-head").role("button"))
        .help(if ask.collapsed {
            "Show the question and its options"
        } else {
            "Hide the question and its options"
        })
        .px(14.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .expanded(!ask.collapsed)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.collapse();
            }
        })
        .child(icon(&icons::QUESTION, 16.0).color(look.working))
        .child(text("Question").font(SMALL_MEDIUM).color(look.text))
        .child(text(sub).font(SMALL).color(look.muted).truncate().grow(1.0))
        .children((total > 1).then(|| {
            text(format!("{}/{total}", ask.index + 1))
                .font(TINY)
                .color(look.muted)
        }))
        .child(
            icon(
                if ask.collapsed {
                    &icons::CHEVRON
                } else {
                    &icons::CHEVRON_DOWN
                },
                14.0,
            )
            .color(look.muted),
        );
    let close = dismissible.then(|| {
        let button = reached(row().key("dismiss").role("button"));
        keys::comes(button, format!("{name}:dismiss"))
            .label("Dismiss question without answering")
            .help("Dismiss question without answering")
            .size(24.0, 24.0)
            .center()
            .radius(6.0)
            .on_press(keys::answers_question(None, |app, _| {
                if let Some(main) = app.main_mut() {
                    main.dismiss();
                }
            }))
            .child(icon(&icons::CLOSE, 13.0).color(look.muted))
    });
    let head = row()
        .items_center()
        .pr(8.0)
        .child(col().grow(1.0).min_w(0.0).child(head))
        .children(close);

    let body = (!ask.collapsed).then(|| {
        col()
            .key("question-body")
            .px(14.0)
            .pb(10.0)
            .gap(8.0)
            .child(
                col()
                    .max_h(280.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .gap(8.0)
                    .child(
                        look.typeset(
                            tables::markdown(&question.question, false),
                            &question.question,
                        )
                        .key("question-text")
                        .style(look.markdown.clone())
                        .selectable(true)
                        .build(&look.kit),
                    )
                    // With the keyboard in a side chat, the digits are its question's.
                    .child(choices(
                        look,
                        &name,
                        question,
                        &answer,
                        main.side_has_keyboard()
                            .is_none()
                            .then_some(in_field && !off),
                        off,
                    )),
            )
            .child(footer(
                look,
                main,
                asked,
                ask,
                question,
                &answer,
                dismissible,
            ))
    });
    let error = ask.error.as_ref().map(|error| {
        col()
            .role("alert")
            .px(14.0)
            .pb(8.0)
            .child(text(error.as_str()).font(TINY).color(look.failed).wrap())
    });
    let card = keys::hands_on_nothing(col(), format!("question:{}", asked.request))
        .on_unmount(|app: &mut App, tx: &mut Tx| left(app, None, tx));
    Some(
        card.key("question")
            .child(seen(None, asked, ask.index, question, &answer))
            .role("group")
            .label("Question")
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .child(head)
            .children(body)
            .children(error),
    )
}

/// Notes when a question comes on the screen, and takes the keyboard along to it from the choice a
/// key picked before: to what is chosen there, or to the first (`handleOptionSelection` in the web
/// app).
pub(crate) fn seen(
    side: Option<&str>,
    asked: &Asked,
    index: usize,
    question: &Question,
    answer: &requests::Answer,
) -> El {
    let chosen = question
        .options
        .iter()
        .position(|one| requests::is_selected(question, answer, requests::value_of(one)))
        .unwrap_or(0);
    let choice = match side {
        Some(_) => format!("side-choice:{chosen}"),
        None => format!("choice:{chosen}"),
    };
    let (side, none) = (side.map(str::to_owned), question.options.is_empty());
    let mark = el()
        .key(format!("asked:{}:{index}", asked.request))
        .absolute(0.0, 0.0)
        .size(0.0, 0.0);
    mark.on_mount(move |app: &mut App, tx: &mut Tx| {
        let clock = tx.clock();
        let Some(main) = app.main_mut() else {
            return;
        };
        let follows = main.question_seen(side.as_deref(), clock) && !none;
        let free = tx.focused().is_none_or(|key| key.contains("choice:"));
        if follows && free {
            pane_view::focus_now(main, tx, &choice, true);
        }
    })
}

/// The field is the message's again.
pub(crate) fn left(app: &mut App, side: Option<&str>, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.question_left(side, tx.clock());
    }
}

/// The question `index` of a request, as [`keys::comes`] tells its buttons from the next one's.
pub(crate) fn named(asked: &Asked, index: usize) -> String {
    format!("{}:{index}", asked.request)
}

/// `badges`: whether the digits are typed in a field, if the choices say theirs.
fn choices(
    look: &Look,
    name: &str,
    question: &Question,
    answer: &requests::Answer,
    badges: Option<bool>,
    off: bool,
) -> El {
    let many = question.multi_select == Some(true);
    let rows = question.options.iter().enumerate().map(|(index, choice)| {
        let value = requests::value_of(choice).to_owned();
        let selected = requests::is_selected(question, answer, &value);
        let description = (!choice.description.is_empty() && choice.description != choice.label)
            .then(|| choice.description.clone());
        let row = option(
            look,
            badges.and_then(|in_field| badge(index, in_field)),
            &choice.label,
            description,
            many,
            selected,
            off,
        );
        let row = row.key(format!("choice:{index}"));
        if off {
            return row;
        }
        let row = keys::comes(reached(row), format!("{name}:{index}"));
        row.on_press(keys::answers_question(None, move |app, by_key| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.pick(&value, now);
                if by_key {
                    main.follow_pick();
                }
            }
        }))
    });
    let own = (question.allow_custom_answer != Some(false)).then(|| {
        let typed = answer.custom.trim();
        let row = option(
            look,
            badges.and_then(|in_field| badge(question.options.len(), in_field)),
            "Let me write an answer",
            (!typed.is_empty()).then(|| typed.to_owned()),
            many,
            !typed.is_empty(),
            off,
        )
        .key("own");
        reached(row).on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.write_own();
                pane_view::focus_now(main, tx, FIELD, true);
            }
        })
    });
    col()
        .role("group")
        .label("Choices")
        .gap(2.0)
        .children(rows)
        .children(own)
}

/// Tab comes to it, and Return presses it as Space does (a button of the web app). A click leaves
/// the caret in the message field.
pub(crate) fn reached(button: El) -> El {
    button
        .focusable(true)
        .press_on_return()
        .preserve_focus_on_press(true)
}

/// What to press for the choice at `index`: the digit, and in a field, where the digit alone is
/// typed, Option or Alt with it (`shortcutBadgePrefix`).
pub(crate) fn badge(index: usize, in_field: bool) -> Option<String> {
    let held = match (in_field, cfg!(target_os = "macos")) {
        (false, _) => "",
        (true, true) => "⌥",
        (true, false) => "Alt+",
    };
    (index < 9).then(|| format!("{held}{}", index + 1))
}

/// `badge`: what to press for it, where a key chooses it.
pub(crate) fn option(
    look: &Look,
    badge: Option<String>,
    label: &str,
    description: Option<String>,
    many: bool,
    selected: bool,
    off: bool,
) -> El {
    let badge = badge.map(|keys| {
        row()
            .key("badge")
            .h(20.0)
            .min_w(20.0)
            .px(4.0)
            .center()
            .radius(5.0)
            .fill(look.code)
            .child(text(keys).font(TINY).color(look.muted))
    });
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(label).font(BODY).color(look.text).wrap())
        .children(
            description.map(|words| text(words).font(TINY).color(look.muted).wrap().max_lines(2)),
        );
    let tick = selected.then(|| icon(&icons::CHECK, 12.0).color(look.text));
    let mark = if many {
        el().size(16.0, 16.0)
            .center()
            .radius(4.0)
            .border(1.0, look.muted)
            .children(tick)
    } else {
        el().size(16.0, 16.0).center().children(tick)
    };
    let row = row()
        .role(if many { "checkbox" } else { "radio" })
        .label(label)
        .checked(selected)
        .px(10.0)
        .py(8.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .opacity(if off { 0.5 } else { 1.0 });
    let row = if selected { row.fill(look.hover) } else { row };
    row.children(badge).child(words).child(mark)
}

fn footer(
    look: &Look,
    main: &Main,
    asked: &Asked,
    ask: &Ask,
    question: &Question,
    answer: &requests::Answer,
    dismissible: bool,
) -> El {
    let last = ask.index + 1 >= asked.questions.len();
    let ready = requests::answer_of(question, answer).is_some()
        && !ask.responding
        && asked.waiting.reply != Reply::Lost;
    let primary = if ask.responding {
        "Submitting…"
    } else if !last {
        "Next"
    } else if asked.questions.len() > 1 {
        "Submit answers"
    } else {
        "Answer"
    };
    let name = named(asked, ask.index);
    let skip = dismissible.then(|| {
        let button = Button::new("Skip")
            .control_size(ControlSize::Small)
            .disabled(ask.responding)
            .on_press(keys::answers_question(None, |app, _| {
                if let Some(main) = app.main_mut() {
                    main.dismiss();
                }
            }))
            .build(&look.kit)
            .key("skip")
            .press_on_return();
        keys::comes(button, format!("{name}:skip"))
    });
    let previous = (ask.index > 0).then(|| {
        Button::new("Previous")
            .control_size(ControlSize::Small)
            .disabled(ask.responding || main.is_saving_keys())
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.previous();
                }
            })
            .build(&look.kit)
            .key("previous")
            .press_on_return()
            // The answer goes on being typed (`preventPointerFocus` of the web app's button).
            .preserve_focus_on_press(true)
    });
    // A pasted key that waits in the field holds the answer, and the button says why.
    let blocked = main.keys_block();
    let send = Button::new(primary)
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Small)
        .disabled(!ready || blocked.is_some())
        .on_press(keys::answers_question(None, |app, _| {
            if let Some(main) = app.main_mut() {
                main.advance();
            }
        }))
        .build(&look.kit)
        .key("answer")
        .press_on_return()
        // To the next question the caret comes along; after the last one there is no answer.
        .preserve_focus_on_press(!last);
    let send = keys::comes(send, format!("{name}:answer"));
    let send = match blocked {
        Some(why) => send.help(why),
        None => send,
    };
    // Another one for each question: the keyboard does not stay on a button that now stands for the
    // next, and the second of two presses does nothing there.
    row()
        .key(format!("question-footer:{}:{}", asked.request, ask.index))
        .gap(8.0)
        .items_center()
        .child(
            text(requests::hint(question, answer))
                .font(TINY)
                .color(look.muted)
                .truncate()
                .grow(1.0),
        )
        .children(skip)
        .children(previous)
        .child(send)
}

/// The question in the thread: that it waits, or what was answered.
#[must_use]
pub fn title(asked: &Asked) -> &'static str {
    if asked.given.is_empty() {
        "Input requested"
    } else {
        "Answered questions"
    }
}

/// What a question's line says: what was asked, and what was answered, once it was
/// (`getQuestionTextPreview`, `getQuestionAnswerHistory`). An answer without words is its files.
pub fn told(asked: &Asked) -> (String, String) {
    fn on_a_line<'a>(parts: impl Iterator<Item = &'a str>) -> String {
        let parts = parts.map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "));
        parts
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
    let question = match asked.questions.is_empty() {
        true => on_a_line(asked.given.iter().map(|(question, _)| question.as_str())),
        false => on_a_line(asked.questions.iter().map(|one| one.question.as_str())),
    };
    let question = match question.is_empty() {
        true => title(asked).to_owned(),
        false => question,
    };
    let mut answer = on_a_line(asked.given.iter().map(|(_, answer)| answer.as_str()));
    if answer.is_empty() {
        answer = file_names(asked);
    }
    (question, answer)
}

fn file_names(asked: &Asked) -> String {
    let files = attached::attached(&asked.files).into_iter();
    files.map(|file| file.name).collect::<Vec<_>>().join(", ")
}

/// What a question's line shows when it is opened. `files` draws those of the answers; where
/// they cannot be had their names are said.
pub fn history(look: &Look, asked: &Asked, files: Option<Vec<El>>) -> El {
    let say = |words: &str, ink| {
        text(words)
            .font(SMALL)
            .color(ink)
            .wrap_anywhere()
            .selectable(true)
    };
    if asked.given.is_empty() {
        let asked = asked.questions.iter().map(|question| {
            let choices = question
                .options
                .iter()
                .map(|choice| format!("• {}", choice.label));
            let lines: Vec<String> = std::iter::once(question.question.clone())
                .chain(choices)
                .collect();
            say(&lines.join("\n"), look.muted)
        });
        return col().gap(10.0).children(asked);
    }
    let given = asked.given.iter().map(|(question, answer)| {
        col()
            .gap(2.0)
            .child(say(question, look.muted))
            .children((!answer.is_empty()).then(|| col().pl(12.0).child(say(answer, look.text))))
    });
    let files = files.unwrap_or_else(|| {
        let names = file_names(asked);
        let named = (!names.is_empty()).then(|| say(&names, look.text));
        named.into_iter().collect()
    });
    col().gap(8.0).children(given).children(
        files
            .into_iter()
            .map(|file| col().pl(12.0).items_start().child(file)),
    )
}

/// What a digit chooses of a question: a value, or else writing one's own.
fn digit_choice(question: &Question, digit: usize) -> Option<Option<String>> {
    let own = question.allow_custom_answer != Some(false) && digit == question.options.len() + 1;
    let choice = question.options.get(digit - 1);
    let choice = choice.map(|choice| requests::value_of(choice).to_owned());
    choice.map(Some).or(own.then_some(None))
}

/// Digits pick a choice of the question while no field takes typing, as in the web app.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.shift || mods.alt || tx.text_focused() {
        return false;
    }
    if app.main().is_some_and(Main::meant_for_gone) {
        return false;
    }
    let rune::Key::Text(typed) = &event.key else {
        return false;
    };
    let Some(digit) = digit_of(typed) else {
        return false;
    };
    // The details card over a narrow window hides the choices.
    let chooses = |main: &Main| {
        main.takes_thread_keys() && !main.card_floats() && chosen(main, digit).is_some()
    };
    if !app.main().is_some_and(chooses) {
        return false;
    }
    let held = holds(tx);
    keys::uncovered_digit(tx, move |app, tx| {
        choose(app, digit, held, tx);
    });
    true
}

/// The digits while the answer is typed, before the field takes the key: on a Mac Option types.
pub fn capture(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let side = app.main().and_then(Main::side_has_keyboard);
    let answers = tx.focus_within(FIELD)
        || side.is_some_and(|thread| tx.focus_within(&format!("side-field-{thread}")));
    let code = tx.physical_key().map(|code| format!("{code:?}"));
    let digit = answer_digit(event, code.as_deref(), cfg!(target_os = "macos"));
    match digit {
        Some(digit) if answers => choose(app, digit, holds(tx), tx),
        _ => false,
    }
}

fn digit_of(typed: &str) -> Option<usize> {
    let digit = typed.parse().ok()?;
    (1..=9).contains(&digit).then_some(digit)
}

/// The digit that picks a choice in the answer's field, held with Option or Alt and on a Mac also
/// with Control (`answerBoxShortcutDigit`). It is that of the key, whatever the key types; but what
/// Option types on a Mac of ASCII, such as the `#` of a British keyboard, is typed.
fn answer_digit(event: &KeyEvent, code: Option<&str>, mac: bool) -> Option<usize> {
    let mods = event.mods;
    // Off macOS Rune reports Control as `cmd` too.
    let (meta, control) = if mac {
        (mods.cmd || mods.logo, mods.ctrl)
    } else {
        (mods.logo, mods.ctrl || mods.cmd)
    };
    if meta || mods.shift || mods.alt == control || control && !mac {
        return None;
    }
    let typed = match &event.key {
        rune::Key::Text(typed) => typed.as_str(),
        _ => "",
    };
    let Some(code) = code else {
        // The window did not say which key it was.
        return digit_of(typed);
    };
    let mut letters = typed.chars();
    let one = letters.next().filter(|_| letters.next().is_none());
    let ascii = one.is_some_and(|one| one.is_ascii_graphic() && !one.is_ascii_digit());
    if mac && mods.alt && ascii {
        return None;
    }
    digit_of(code.strip_prefix("Digit")?)
}

/// The choice a digit is for: of the question whose field or card has the keyboard.
fn chosen(main: &Main, digit: usize) -> Option<Option<String>> {
    if let Some(thread) = main.side_has_keyboard() {
        let (_, ask, question, _) = main.side_asked(thread)?;
        return digit_choice(question, digit).filter(|_| !ask.responding);
    }
    let (asked, ask) = main.question().zip(main.ask())?;
    if ask.collapsed || ask.responding {
        return None;
    }
    digit_choice(asked.questions.get(ask.index)?, digit)
}

/// Whether the question that waits takes `typed` as one of its digits.
pub(crate) fn takes_digit(main: &Main, typed: &str) -> bool {
    digit_of(typed).is_some_and(|digit| chosen(main, digit).is_some())
}

/// Whether the key repeats, and when it was pressed: the moment, and how far apart the presses of
/// a double click are.
type Held = (bool, f64, f64);

fn holds(tx: &Tx) -> Held {
    (tx.key_repeat(), tx.clock(), tx.double_click_interval())
}

/// A key that repeats picks only once, and the second of two presses nothing from the question
/// that came in between.
fn choose(app: &mut App, digit: usize, (held, clock, wait): Held, tx: &mut Tx) -> bool {
    let now = app.time();
    let Some(main) = app.main_mut() else {
        return false;
    };
    let Some(choice) = chosen(main, digit) else {
        return false;
    };
    let side = main.side_has_keyboard().map(str::to_owned);
    match (choice, side) {
        (_, side) if held || !main.question_settled(side.as_deref(), clock, wait) => {}
        (Some(value), Some(thread)) => main.side_pick(&thread, &value, now),
        (Some(value), None) => main.pick(&value, now),
        (None, Some(thread)) => {
            main.side_write_own(&thread);
            pane_view::focus_now(main, tx, &format!("side-field-{thread}"), true);
        }
        (None, None) => {
            main.write_own();
            pane_view::focus_now(main, tx, FIELD, true);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use rune::{Key, Mods};

    use super::*;

    #[test]
    fn a_digit_of_the_answer_s_field_is_that_of_the_key() {
        let press = |typed: &str, mods: Mods| KeyEvent {
            key: Key::Text(typed.to_owned()),
            mods,
        };
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        let control = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let digit = |typed, mods, code, mac| answer_digit(&press(typed, mods), code, mac);
        // Option types another letter on a Mac.
        assert_eq!(digit("™", alt, Some("Digit2"), true), Some(2));
        assert_eq!(digit("2", control, Some("Digit2"), true), Some(2));
        // `#` on a British keyboard is typed, and so is a letter.
        assert_eq!(digit("#", alt, Some("Digit3"), true), None);
        assert_eq!(digit("&", alt, Some("Digit1"), false), Some(1));
        assert_eq!(digit("å", alt, Some("KeyA"), true), None);
        // The number pad writes a letter's number on Windows.
        assert_eq!(digit("2", alt, Some("Numpad2"), false), None);
        assert_eq!(digit("2", Mods::default(), Some("Digit2"), true), None);
        let off_mac = Mods {
            cmd: true,
            ..control
        };
        assert_eq!(digit("2", off_mac, Some("Digit2"), false), None);
        assert_eq!(digit("2", alt, None, true), Some(2));
    }
}
