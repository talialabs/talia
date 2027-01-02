//! The question the agent asks, in the pill over the message field with a field of its own, and its
//! line in the thread (refurnish's `ComposerPendingUserInputPanel.tsx`). A side chat, which has no
//! pill, asks with the same parts over its message field, and that is the answer of one's own there.

use rune::{ClipboardContent, El, Key, KeyEvent, Mods, Tx, col, el, icon, row, text};
use rune_kit::TextArea;
use talia_native_client::attached;
use talia_native_client::preferences::Return;
use talia_native_client::question_words;
use talia_native_client::requests::{self, Asked, Reply};
use talia_native_client::time::Millis;
use talia_native_client::wire::{Choice, Question};
use talia_native_parts::button::{IconButton, Square, Variant};
use talia_native_parts::keys::Keys;
use talia_native_parts::link::{Link, Tone};

use crate::app::pill::About;
use crate::app::pill_asks::Shown as Asks;
use crate::app::right::Surface;
use crate::app::{App, Ask, Main};
use crate::broadcast_view::Mask;
use crate::forks_view::SIDE_FIELD;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::prose::Prose as _;
use crate::writing_view::{files_of, picture_of, words_of};
use crate::{
    attachments, composer, dictation_view, icons, keys, pane_view, pasted_view, pill_view, tables,
};

/// The key of the answer's own field.
pub(crate) const ANSWER: &str = "pill-answer";

/// More letters than this do not stand beside two or three other choices.
const SHORT_OF_TWO: usize = 30;
const SHORT_OF_THREE: usize = 15;

fn described(choice: &Choice) -> Option<&str> {
    (!choice.description.is_empty() && choice.description != choice.label)
        .then_some(choice.description.as_str())
}

/// Whether the choices stand side by side: a few short ones of which one is chosen.
#[must_use]
pub(crate) fn is_compact(question: &Question) -> bool {
    let count = question.options.len();
    let short = if count == 2 {
        SHORT_OF_TWO
    } else {
        SHORT_OF_THREE
    };
    question.multi_select != Some(true) && count <= 3 && { question.options.iter() }
        .all(|one| one.label.chars().count() <= short && described(one).is_none())
}

/// The question in the pill, with its choices and the field for an answer of one's own.
/// `in_field`: a message field has the keyboard, and the digits are typed there.
pub(crate) fn in_pill(look: &Look, main: &Main, in_field: bool) -> Option<El> {
    let ((asked, ask, question), answer) = (main.asks()?, main.answer()?);
    let total = asked.questions.len();
    let dismissible = asked.message || asked.waiting.reply == Reply::Message;
    let lost = asked.waiting.reply == Reply::Lost;
    // From the panel beside the thread too, which may be closed by now.
    let sent = ask.responding || main.side_answers_it(&asked.request);
    let off = sent || lost || main.dictating_answer();
    let away = main.no_answer_now();
    let name = named(asked, ask.index);
    let shown = main.pill_ask()?;

    let close = dismissible.then(|| dismiss(look, &name, None, sent, away));
    let head = head(look, question, [ask.index, total], None, close);
    let error = ask.error.as_deref().map(|error| refused(look, error));
    let lost = lost.then(|| {
        let words = match &shown.waits.child {
            Some(_) => crate::approval::LOST_CHILD,
            None => crate::approval::LOST,
        };
        unheard(look, words)
    });
    // With the keyboard in a side chat the digits are its question's, in the message field they
    // are letters of the message.
    let badges =
        (!off && !in_field && main.side_has_keyboard().is_none()).then_some(main.pill.answering);
    let choices = Choices {
        look,
        name: &name,
        question,
        answer: &answer,
        side: None,
        badges,
        off,
        away: away.filter(|_| Main::pick_sends(question, ask.index, asked.questions.len())),
    };
    let card = keys::hands_on_nothing(col(), format!("question:{}", asked.request))
        .on_unmount(|app: &mut App, tx: &mut Tx| left(app, None, tx));
    // Over the question they are its answer's; elsewhere in the thread the message's.
    let card = match main.answer_files() {
        Some(into) if !off => card.on_drop_files(move |app: &mut App, paths, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.attach_files_to(&into, paths);
            }
        }),
        _ => card,
    };
    Some(
        card.key("question")
            .role("group")
            .label("Question")
            .px(10.0)
            .pt(8.0)
            .pb(8.0)
            .gap(4.0)
            .child(seen(None, asked, ask.index, question, &answer))
            .children(whose(look, main, &shown))
            .child(head)
            .children(choices.draw())
            .children(own_answer(
                look, main, asked, ask, question, &answer, &name, off,
            ))
            .children(lost)
            .children(error),
    )
}

/// The cross that takes the question away without an answer.
/// `away`: why it cannot now.
pub(crate) fn dismiss(
    look: &Look,
    name: &str,
    side: Option<&str>,
    sent: bool,
    away: Option<&'static str>,
) -> El {
    let label = "Dismiss question without answering";
    let key = match side {
        Some(_) => "side-skip",
        None => "dismiss",
    };
    let button = IconButton::new(&icons::CLOSE, label)
        .help(away.unwrap_or(label))
        .size(Square::Xs)
        .variant(Variant::GhostMuted)
        .icon_size(13.0)
        .unavailable(sent || away.is_some())
        .build(look.paint())
        .key(key);
    let button = keys::comes(reached(button), format!("{name}:{key}"));
    if sent || away.is_some() {
        return button;
    }
    let of = side.map(str::to_owned);
    answering(button, name, side, move |main, _, _| match &of {
        Some(thread) => main.side_dismiss(thread),
        None => main.dismiss(),
    })
}

/// The words of the question, which of how many it is, and what takes it away.
pub(crate) fn head(
    look: &Look,
    question: &Question,
    [index, total]: [usize; 2],
    side: Option<&str>,
    close: Option<El>,
) -> El {
    let count = (total > 1).then(|| {
        text(format!("{}/{total}", index + 1))
            .font(TINY)
            .color(look.muted)
    });
    // None of its words may go: a glob keeps its stars, and a tag is its letters.
    let asks = question_words::whole(&question.question);
    let words = look
        .typeset(tables::markdown(&asks, false).html_as_text(true), &asks)
        .key(match side {
            Some(_) => "side-question-text",
            None => "question-text",
        })
        .style(look.markdown.clone())
        .selectable(true)
        .build(&look.kit);
    row()
        .items_start()
        .gap(8.0)
        .py(4.0)
        .child(col().grow(1.0).min_w(0.0).child(words))
        .children(count)
        .children(close)
}

/// The server did not take the answer.
pub(crate) fn refused(look: &Look, error: &str) -> El {
    col()
        .role("alert")
        .child(text(error).font(TINY).color(look.failed).wrap())
}

/// Nobody is there who would hear an answer.
pub(crate) fn unheard(look: &Look, words: &'static str) -> El {
    text(words).font(TINY).color(look.waiting).wrap()
}

/// What tells the buttons of a side chat's question from those of every other one, also from the same
/// one in the pill.
pub(crate) fn named_beside(asked: &Asked, index: usize) -> String {
    format!("side:{}", named(asked, index))
}

/// A button that answers the question `name` of `side`, or that of the thread. That one comes in the
/// pill, which has to have stood still. `act` is told when it is, and whether it was a key. In a side
/// chat it does nothing once another question is asked there than the one it was drawn for.
fn answering(
    button: El,
    name: &str,
    side: Option<&str>,
    act: impl Fn(&mut Main, (Millis, bool), &mut Tx) + 'static,
) -> El {
    let of = side.map(|thread| (thread.to_owned(), name.to_owned()));
    let act = keys::answers_question(side.map(str::to_owned), move |app, by_key, tx| {
        let now = app.time();
        let asks = |main: &Main| {
            of.as_ref().is_none_or(|(thread, name)| {
                let asked = main.side_asked(thread);
                asked.is_some_and(|(asked, ask, ..)| named_beside(asked, ask.index) == *name)
            })
        };
        if let Some(main) = app.main_mut()
            && asks(main)
        {
            act(main, (now, by_key), tx);
        }
    });
    match side {
        Some(_) => button.on_press(act),
        None => button.on_press(pill_view::once_still(act)),
    }
}

/// Whose the request in the pill is, the way to the others that wait, and the way to the thread;
/// none for the only one of the open thread.
pub(crate) fn whose(look: &Look, main: &Main, shown: &Asks) -> Option<El> {
    let child = main.pill_ask_of(shown);
    let what = match shown.waits.about {
        About::Approval => "approval",
        About::Card => "request",
        _ => "question",
    };
    if child.is_none() && shown.count < 2 {
        return None;
    }
    let step = |key: &'static str, label: &'static str, sign, back: bool| {
        let button = IconButton::new(sign, label)
            .help(label)
            .size(Square::Micro)
            .variant(Variant::GhostMuted)
            .icon_size(12.0)
            .build(look.paint())
            .key(key);
        reached(button).on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.turn_ask(back);
            }
        })
    };
    let steps = (shown.count > 1).then(|| {
        row()
            .items_center()
            .gap(2.0)
            .child(step(
                "ask-before",
                "Previous request",
                &icons::CHEVRON_LEFT,
                true,
            ))
            .child(
                text(format!("{} of {}", shown.at + 1, shown.count))
                    .font(TINY)
                    .color(look.muted),
            )
            .child(step("ask-after", "Next request", &icons::CHEVRON, false))
    });
    let open = child.as_ref().map(|child| {
        let thread = child.thread.clone();
        let words = match shown.waits.about {
            About::Asked => "Open question",
            _ => "Open",
        };
        let button = Link::new(words)
            .name(format!("{words}: {}", child.title))
            .tone(Tone::Muted)
            .font(TINY_MEDIUM)
            .build(look.paint())
            .key("open-child");
        reached(button).on_press(move |app: &mut App, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return;
            };
            let beside = main.subagent_is_shown(&thread);
            main.open_subagent(&thread);
            // Open beside already, nothing more comes: the keyboard goes there.
            if beside {
                // Its field, or where it takes no messages the way back to the subagents.
                let key = match main.writes_beside(&thread) {
                    true => format!("{SIDE_FIELD}{thread}"),
                    false => "agent-back".to_owned(),
                };
                let surface = Surface::Side(thread.clone()).id();
                let pane = (main.thread_id()).and_then(|open| main.pane_showing(open, &surface));
                // Of that pane: another one may have the same.
                match pane {
                    Some(pane) => {
                        main.in_pane(pane, |main| pane_view::focus(main, tx, &key));
                    }
                    None => pane_view::focus(main, tx, &key),
                }
            }
        })
    });
    let words = match &child {
        Some(child) => child.title.clone(),
        None if shown.waits.about == About::ForUser => "For you to do".to_owned(),
        None => format!("This thread's {what}"),
    };
    Some(
        row()
            .key("asks-for")
            .items_center()
            .gap(6.0)
            .children(child.map(|_| icon(&icons::AGENT, 13.0).color(look.muted)))
            .child(
                text(words)
                    .font(TINY)
                    .color(look.muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .children(steps)
            .children(open),
    )
}

/// One of a few answers that stand side by side, equally wide; its words are its caller's.
pub(crate) fn equal(look: &Look, label: &str, off: bool, dense: f32) -> El {
    row()
        .label(label)
        .aria_disabled(off)
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .min_h(27.0)
        .px(8.0)
        .py(4.0)
        .center()
        .radius(10.0)
        .fill(look.text.alpha(dense))
        .opacity(if off { 0.5 } else { 1.0 })
}

/// The choices of a question, in the pill or over the message field of a side chat.
pub(crate) struct Choices<'a> {
    pub look: &'a Look,
    /// What tells its buttons from those of every other question.
    pub name: &'a str,
    pub question: &'a Question,
    pub answer: &'a requests::Answer,
    pub side: Option<&'a str>,
    /// Whether the digits are typed in the answer's field, if the choices say theirs.
    pub badges: Option<bool>,
    pub off: bool,
    /// Why a press on one cannot send it now. They keep the keyboard then.
    pub away: Option<&'static str>,
}

impl Choices<'_> {
    /// None for a question that has only the answer of one's own.
    pub(crate) fn draw(&self) -> Option<El> {
        (!self.question.options.is_empty()).then(|| {
            let choices = match is_compact(self.question) {
                true => self.side_by_side(),
                false => self.listed(),
            };
            let key = match self.side {
                Some(_) => "side-choices",
                None => "choices",
            };
            choices.key(key).role("group").label("Choices")
        })
    }

    fn key(&self, index: usize) -> String {
        choice_key(self.side, index)
    }

    fn picks(&self, button: El, index: usize, value: String) -> El {
        let button = keys::comes(reached(button), format!("{}:{index}", self.name));
        let side = self.side.map(str::to_owned);
        answering(
            button,
            self.name,
            self.side,
            move |main, (now, by_key), _| {
                match &side {
                    Some(thread) => main.side_pick(thread, &value, now),
                    None => main.pick(&value, now),
                }
                if by_key {
                    main.follow_pick();
                }
            },
        )
    }

    /// A choice that is switched off. In a side chat it keeps the keyboard, so that one sees where
    /// that is until the card goes or the server refuses the answer.
    fn keeps(&self, button: El) -> El {
        match (self.away, self.side) {
            (Some(why), _) => reached(button).help(why),
            (None, Some(_)) => reached(button),
            (None, None) => button,
        }
    }

    fn is_off(&self) -> bool {
        self.off || self.away.is_some()
    }

    /// A few short choices, equally wide.
    fn side_by_side(&self) -> El {
        let (look, off) = (self.look, self.is_off());
        let options = self.question.options.iter().enumerate();
        let buttons = options.map(|(index, choice)| {
            let value = requests::value_of(choice).to_owned();
            let selected = requests::is_selected(self.question, self.answer, &value);
            let dense = if selected { 0.19 } else { 0.07 };
            let button = equal(look, &choice.label, off, dense)
                .key(self.key(index))
                .role("radio")
                .checked(selected)
                .child(
                    text(choice.label.as_str())
                        .font(TINY_MEDIUM)
                        .color(look.text)
                        .wrap(),
                );
            match off {
                true => self.keeps(button),
                false => self.picks(button.hover_fill(look.text.alpha(0.19)), index, value),
            }
        });
        row().gap(6.0).children(buttons)
    }

    /// One under the other, each with its mark and the key that chooses it.
    fn listed(&self) -> El {
        let (look, off) = (self.look, self.is_off());
        let many = self.question.multi_select == Some(true);
        let options = self.question.options.iter().enumerate();
        let rows = options.map(|(index, choice)| {
            let value = requests::value_of(choice).to_owned();
            let selected = requests::is_selected(self.question, self.answer, &value);
            let words = col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(choice.label.as_str())
                        .font(SMALL)
                        .color(look.text)
                        .wrap(),
                )
                .children(
                    described(choice)
                        .map(|words| text(words).font(TINY).color(look.muted).wrap().max_lines(3)),
                );
            // Its room stays while the keys are typed elsewhere, as in the settings over the thread:
            // the words would break differently, and the card have another height.
            let badge = match self.badges {
                Some(in_field) => badge(index, in_field).map(|keys| keycap(look, keys)),
                None => badge(index, false).map(|_| el().size(KEYCAP, KEYCAP).shrink_by(0.0)),
            };
            let line = row()
                .key(self.key(index))
                .role(if many { "checkbox" } else { "radio" })
                .label(choice.label.as_str())
                .checked(selected)
                .aria_disabled(off)
                .px(8.0)
                .py(6.0)
                .gap(10.0)
                .items_start()
                .radius(8.0)
                .opacity(if off { 0.5 } else { 1.0 });
            let line = if selected {
                line.fill(look.text.alpha(0.065))
            } else {
                line
            };
            let line = line
                .child(mark(look, many, selected))
                .child(words)
                .children(badge);
            match off {
                true => self.keeps(line),
                false => self.picks(line.hover_fill(look.text.alpha(0.04)), index, value),
            }
        });
        col().gap(2.0).children(rows)
    }
}

/// The key of the choice at `index`.
fn choice_key(side: Option<&str>, index: usize) -> String {
    match side {
        Some(_) => format!("side-choice:{index}"),
        None => format!("choice:{index}"),
    }
}

/// Round marks where one is chosen, square ones where several can be.
fn mark(look: &Look, many: bool, selected: bool) -> El {
    let ring = el().size(16.0, 16.0).shrink_by(0.0).center();
    match (many, selected) {
        (true, true) => ring
            .radius(5.0)
            .fill(look.text)
            .child(icon(&icons::CHECK, 11.0).color(look.panel)),
        (true, false) => ring.radius(5.0).border(1.0, look.text.alpha(0.35)),
        (false, true) => ring
            .radius(8.0)
            .border(1.0, look.text)
            .child(el().size(8.0, 8.0).radius(4.0).fill(look.text)),
        (false, false) => ring.radius(8.0).border(1.0, look.text.alpha(0.35)),
    }
}

/// The way back, the field and the button that goes on; nothing where a press on a choice is all
/// there is to do.
#[expect(clippy::too_many_arguments, reason = "the parts of one question")]
fn own_answer(
    look: &Look,
    main: &Main,
    asked: &Asked,
    ask: &Ask,
    question: &Question,
    answer: &requests::Answer,
    name: &str,
    off: bool,
) -> Option<El> {
    let takes_words = question.allow_custom_answer != Some(false);
    let many = question.multi_select == Some(true);
    if !takes_words && !many && ask.index == 0 {
        return None;
    }
    let last = ask.index + 1 >= asked.questions.len();
    let still = ask.responding || main.dictating_answer();
    let previous = (ask.index > 0).then(|| previous(look, name, None, still));
    let field = takes_words.then(|| own_field(look, main, OWN, placeholder(question), off));
    let speaks = takes_words
        .then(|| dictation_view::answer_button(look, main, !ask.responding))
        .flatten();
    let place = main.answer_place();
    let held = { place.as_ref() }.is_some_and(|place| main.keys_block_at(place).is_some());
    let (thread, of_one) = (
        main.asked_in_pill()?.0,
        (!last).then_some(question.id.as_str()),
    );
    let given = main.answer_is_given(thread, &asked.request, question, answer);
    let away = main.no_answer_now().filter(|_| last);
    let waits = away.or_else(|| main.answer_waits(thread, &asked.request, of_one));
    let ready = given && waits.is_none() && !off && !held;
    let send = (takes_words || many).then(|| {
        let why = waits.filter(|_| given || away.is_some());
        goes_on(look, [ask.responding, last], ready, why, name, None)
    });
    let attached = "Attach files to the answer";
    let after = speaks.into_iter().chain(send);
    let line = own_line(look, main, previous, field, attached, off, after);
    // What is over it comes and goes: a press or the caret in it is not lost by that.
    Some(line.key("answer-line"))
}

/// What the field for an answer of one's own is called, and what stands in it while it is empty.
pub(crate) const OWN: &str = "Your answer";

pub(crate) fn placeholder(question: &Question) -> &'static str {
    match (question.options.is_empty(), question.allow_custom_answer) {
        (true, _) => "Type an answer…",
        (false, Some(false)) => "Choose an option above",
        (false, _) => "Or type an answer…",
    }
}

/// The way back to the question before. `still`: not now.
pub(crate) fn previous(look: &Look, name: &str, side: Option<&str>, still: bool) -> El {
    let label = "Previous question";
    let button = IconButton::new(&icons::CHEVRON_LEFT, label)
        .help(label)
        .variant(Variant::GhostMuted)
        .icon_size(16.0)
        .unavailable(still)
        .build(look.paint())
        .key(match side {
            Some(_) => "side-previous",
            None => "previous",
        })
        // In the middle of a field of one line, which is 32 high.
        .my(2.0);
    let button = reached(button);
    if still {
        return button;
    }
    let Some(thread) = side.map(str::to_owned) else {
        return button.on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.previous();
            }
        });
    };
    answering(button, name, side, move |main, (_, by_key), _| {
        main.side_previous(&thread);
        // At the first question it is gone: the keyboard stays in the side chat.
        let first = { main.side_asked(&thread) }.is_some_and(|(_, ask, ..)| ask.index == 0);
        if by_key && first {
            main.follow_pick();
        }
    })
}

/// The button that goes on to the next question, or sends the answers after the last one. `why` it
/// does not yet.
pub(crate) fn goes_on(
    look: &Look,
    [responding, last]: [bool; 2],
    ready: bool,
    why: Option<&'static str>,
    name: &str,
    side: Option<&str>,
) -> El {
    let label = if last {
        "Submit answer"
    } else {
        "Next question"
    };
    let shows = match (responding, last) {
        (true, _) => look.spinner(14.0, look.panel),
        (_, true) => icon(&icons::SEND, 16.0).color(look.panel),
        _ => text("Next").font(TINY_MEDIUM).color(look.panel).mx(12.0),
    };
    own_send(look, label, shows, ready, why, name, side)
}

/// The field for one's own words in the pill: the answer to a question, or what is said about
/// something the user has to do.
pub(crate) fn own_field(
    look: &Look,
    main: &Main,
    label: &'static str,
    placeholder: &'static str,
    off: bool,
) -> El {
    let pane = main.pane();
    let field = TextArea::new(&main.answer_field)
        .label(label)
        .placeholder(placeholder)
        .plain()
        .width(None)
        .auto_grow(1, 4)
        .disabled(off)
        .on_edit(move |app: &mut App| app.text_in(pane, |pane| Some(&mut pane.answer_field)))
        .on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            // It leaves the field, and stops no turn.
            let leaves = event.key == Key::Escape && event.mods == Mods::default();
            if leaves {
                tx.blur();
            }
            let files = app.main().and_then(Main::answer_files);
            leaves
                || files.is_some_and(|files| composer::paste(app, event, &files))
                || event.key == Key::Enter && enter(app, event, tx)
        })
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.write_own();
            }
        })
        // A key is kept out of this field too.
        .on_input_paste(|app: &mut App, content: &ClipboardContent, _: &mut Tx| {
            let formatted = words_of(content);
            let content = formatted.as_ref().unwrap_or(content);
            let Some(main) = app.main_mut() else {
                return false;
            };
            if let Some(files) = main.answer_files()
                && (files_of(main, content, &files) || picture_of(main, content, &files))
            {
                return true;
            }
            if main.paste_answer_keys(content.text()) {
                return true;
            }
            // The field would find no words on the clipboard.
            if formatted.is_some() {
                main.answer_field.insert(content.text());
                main.write_own();
            }
            formatted.is_some()
        })
        .on_submit(|app: &mut App, tx: &mut Tx| returned(app, tx))
        .build(&look.field)
        .prose()
        .data(Mask::Written)
        .key(ANSWER);
    col()
        .grow(1.0)
        .min_w(0.0)
        .min_h(32.0)
        .justify_center()
        .radius(12.0)
        .fill(
            look.text
                .alpha(if main.pill.answering { 0.08 } else { 0.05 }),
        )
        .on_focus_within_change(|app: &mut App, within: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.pill.answering = within;
                if within {
                    main.write_own();
                }
            }
        })
        .child(field)
}

/// The round button that sends those words, or goes on to the next question. `why` it does not yet.
pub(crate) fn own_send(
    look: &Look,
    label: &'static str,
    shows: El,
    ready: bool,
    why: Option<&'static str>,
    name: &str,
    side: Option<&str>,
) -> El {
    let key = match side {
        Some(_) => "side-answer",
        None => "answer",
    };
    let button = reached(row().key(key).role("button"))
        .label(label)
        .help(why.unwrap_or(label))
        .aria_disabled(!ready)
        .h(32.0)
        .min_w(32.0)
        .shrink_by(0.0)
        .center()
        .radius(16.0)
        .fill(look.text)
        .opacity(if ready { 1.0 } else { 0.4 })
        .child(shows);
    let button = keys::comes(button, format!("{name}:{key}"));
    if !ready {
        return button;
    }
    let of = side.map(str::to_owned);
    answering(button, name, side, move |main, _, tx| match &of {
        Some(thread) => main.side_advance(thread),
        None => go_on(main, tx),
    })
}

/// Sends what is in the field, or goes on to the next question.
fn go_on(main: &mut Main, tx: &mut Tx) {
    match main.to_do_in_pill() {
        Some((request, _)) => main.say_about(&request, tx),
        None => main.advance(),
    }
}

/// The field with what stands beside it, and over it what is heard, the keys that wait and the
/// files. `attached` is what the button for those says.
pub(crate) fn own_line(
    look: &Look,
    main: &Main,
    before: Option<El>,
    field: Option<El>,
    attached: &'static str,
    off: bool,
    after: impl IntoIterator<Item = El>,
) -> El {
    let (files, place) = (main.answer_files(), main.answer_place());
    let strip = { files.as_ref() }.and_then(|files| attachments::low(look, main, files));
    let secrets = { place.as_ref() }.and_then(|place| pasted_view::view(look, main, place));
    let line = row()
        .key("own-answer")
        .items_end()
        .gap(4.0)
        .pt(4.0)
        .children(before)
        .child(field.unwrap_or_else(|| el().grow(1.0)))
        .children(files.map(|files| attach(look, files, attached, off)))
        .children(after);
    let heard = dictation_view::answer_preview(look, main);
    col()
        .gap(4.0)
        .children(heard)
        .children(secrets)
        .children(strip)
        .child(line)
}

/// The button for files that go with the answer.
fn attach(look: &Look, into: String, name: &'static str, off: bool) -> El {
    let button = IconButton::new(&icons::ATTACH, name)
        .help(name)
        .size(Square::Lg)
        .icon_size(16.0)
        .disabled(off)
        .build(look.paint())
        .key("answer-attach")
        .shrink_by(0.0)
        .preserve_focus_on_press(true);
    if off {
        return button;
    }
    button
        .on_press(move |app: &mut App, tx: &mut Tx| composer::pick_files_for(app, tx, into.clone()))
}

/// Return in the answer's field, as the "Send shortcut" says. True when the field is not to do its
/// own thing with it, which is to go on at Return and to break the line at Shift.
fn enter(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let (command, shift) = (event.mods.cmd, event.mods.shift);
    match main.answer_return_does(command, shift) {
        Return::Line if shift => false,
        Return::Line => {
            main.answer_field.insert("\n");
            main.write_own();
            true
        }
        Return::Send { .. } if !command && !shift => false,
        Return::Send { .. } => {
            returned(app, tx);
            true
        }
    }
}

/// Return in the answer's field: on to the next question, or what is written is sent. Not a key that
/// repeats, nor one that was meant for what was there before.
fn returned(app: &mut App, tx: &mut Tx) {
    let (clock, wait) = (tx.clock(), tx.double_click_interval());
    if tx.key_repeat() {
        return;
    }
    if let Some(main) = app.main_mut()
        && main.question_settled(None, clock, wait)
    {
        go_on(main, tx);
    }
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
    let choice = choice_key(side, chosen);
    let (side, none) = (side.map(str::to_owned), question.options.is_empty());
    let takes_words = question.allow_custom_answer != Some(false);
    let mark = el()
        .key(format!("asked:{}:{index}", asked.request))
        .absolute(0.0, 0.0)
        .size(0.0, 0.0);
    mark.on_mount(move |app: &mut App, tx: &mut Tx| {
        let clock = tx.clock();
        let Some(main) = app.main_mut() else {
            return;
        };
        let picked = main.question_seen(side.as_deref(), clock);
        let typed = side.is_none() && std::mem::take(&mut main.pill.typed_on);
        let gone = |key: &str| key.contains("choice:") || key == ANSWER || key == "side-previous";
        let free = tx.focused().is_none_or(gone) || side.is_some() && pane_view::is_nowhere(tx);
        if !free || !(picked || typed) {
            return;
        }
        if side.is_none() && takes_words && (typed || none) {
            pane_view::focus_now(main, tx, ANSWER, true);
        } else if !none {
            pane_view::focus_now(main, tx, &choice, true);
        } else if let Some(thread) = &side {
            pane_view::focus_now(main, tx, &format!("{SIDE_FIELD}{thread}"), true);
        }
    })
}

/// From the row of a question that waits to where it is answered. `beside`: the thread of the row, where
/// that is shown beside another one. What waits there stands over its own field, which then has the
/// keyboard; only one that takes no messages is answered in the pill of the thread it runs under, or on a
/// page without that, in its card.
pub(crate) fn go_to(main: &mut Main, request: &str, beside: Option<&str>, tx: &mut Tx) {
    let key = match beside {
        Some(thread) if main.writes_beside(thread) => format!("{SIDE_FIELD}{thread}"),
        Some(_) if main.covered() || !main.waits_in_pill(request) => "side-choice:0".to_owned(),
        _ => {
            main.go_to_ask(request);
            to_pill(main, tx);
            return;
        }
    };
    main.question_reached(beside, tx.clock());
    pane_view::focus(main, tx, &key);
}

/// The keyboard goes to what waits in the pill, which stands open already most of the time: into
/// the field for an answer, or else on the pill's own line. Never on something that answers.
pub(crate) fn to_pill(main: &mut Main, tx: &mut Tx) {
    main.question_reached(None, tx.clock());
    let writes = |question: &Question| question.allow_custom_answer != Some(false);
    let field = { main.asks() }
        .is_some_and(|(_, ask, question)| !ask.responding && writes(question))
        || main.to_do_ask().is_some();
    pane_view::focus(main, tx, if field { ANSWER } else { "pill-line" });
}

/// The question is gone, and in a side chat the field is the message's again. In the pill another
/// one may have taken its place.
pub(crate) fn left(app: &mut App, side: Option<&str>, tx: &mut Tx) {
    if let Some(main) = app.main_mut()
        && (side.is_some() || main.asks().is_none())
    {
        main.question_left(side, tx.clock());
    }
}

/// [`left`] for the card `name` of a question in a side chat.
pub(crate) fn left_beside(app: &mut App, thread: &str, name: &str, tx: &mut Tx) {
    left(app, Some(thread), tx);
    gone_beside(app, thread, name, tx);
}

/// The card `name` ([`keys::hands_on_nothing`]) has gone from a side chat, whose field then has the
/// keyboard that was on it.
pub(crate) fn gone_beside(app: &mut App, thread: &str, name: &str, tx: &mut Tx) {
    let on_card = app.answering.as_deref() == Some(name);
    if let Some(main) = app.main_mut() {
        main.compose_beside(thread, on_card, tx);
    }
}

/// The question `index` of a request, as [`keys::comes`] tells its buttons from the next one's.
pub(crate) fn named(asked: &Asked, index: usize) -> String {
    format!("{}:{index}", asked.request)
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

/// The side of a keycap with one digit.
const KEYCAP: f32 = 20.0;

fn keycap(look: &Look, keys: String) -> El {
    Keys::new([keys]).build(look.paint()).key("badge")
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
    let question: Vec<String> = if asked.questions.is_empty() {
        let given = asked.given.iter();
        given
            .map(|(question, _)| question_words::line(question))
            .collect()
    } else {
        let asked = asked.questions.iter();
        asked
            .map(|one| question_words::line(&one.question))
            .collect()
    };
    let question = on_a_line(question.iter().map(String::as_str));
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
    let Key::Text(typed) = &event.key else {
        return false;
    };
    let Some(digit) = digit_of(typed) else {
        return false;
    };
    // It may be one of a secret whose card has just gone.
    let gone = |main: &Main| main.secrets.gone_under_hand();
    if tx.focused().is_none() && app.main().is_some_and(gone) {
        return false;
    }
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
    let answers = tx.focus_within(ANSWER)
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
        Key::Text(typed) => typed.as_str(),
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

/// The choice a digit is for: of the question whose field or card has the keyboard. Of a side chat's
/// or of none while the keyboard is there ([`Main::side_has_keyboard`]).
fn chosen(main: &Main, digit: usize) -> Option<Option<String>> {
    if let Some(thread) = main.side_has_keyboard() {
        let (_, ask, question, _) = main.side_asked(thread)?;
        return digit_choice(question, digit).filter(|_| !ask.responding);
    }
    let (_, ask, question) = main.asks_in_sight()?;
    if ask.responding || main.dictating_answer() {
        return None;
    }
    // The answer of one's own has its field, and no digit.
    digit_choice(question, digit).filter(Option::is_some)
}

/// Whether the question that waits takes `typed` as one of its digits.
pub(crate) fn takes_digit(main: &Main, typed: &str) -> bool {
    digit_of(typed).is_some_and(|digit| chosen(main, digit).is_some())
}

/// Whether `typed` is a digit pressed again so soon that it was meant for the question before the
/// one that has just come, which has no such choice: it is no word of the message.
pub(crate) fn repeats_digit(main: &mut Main, typed: &str, tx: &Tx) -> bool {
    let (clock, wait) = (tx.clock(), tx.double_click_interval());
    digit_of(typed).is_some()
        && main.asks_in_sight().is_some()
        && !main.question_settled(None, clock, wait)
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
        (Some(value), Some(thread)) => {
            main.side_pick(&thread, &value, now);
            // The choice that has the keyboard may not be there in the next question.
            if tx
                .focused()
                .is_some_and(|key| key.starts_with("side-choice:"))
            {
                main.follow_pick();
            }
        }
        (Some(value), None) => main.pick(&value, now),
        (None, Some(thread)) => {
            main.side_write_own(&thread);
            pane_view::focus_now(main, tx, &format!("side-field-{thread}"), true);
        }
        (None, None) => {}
    }
    true
}

#[cfg(test)]
mod tests {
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
