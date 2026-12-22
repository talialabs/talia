//! The message field. While a turn runs, a message goes into it; the round button then stops it
//! unless there is something to send.

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::TextArea;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::Access;

use talia_native_client::requests::Reply;

use crate::app::{App, Main, Screen};
use crate::look::{COLUMN, COLUMN_PAD, Look, TINY, TINY_MEDIUM};
use crate::{ask, icons};

pub const FIELD: &str = "message";

pub fn view(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let is_there = main.thread_id().is_some();
    let field = TextArea::new(&main.draft)
        .label("Message")
        .placeholder(placeholder(main))
        .plain()
        .width(None)
        .auto_grow(1, 10)
        .disabled(!is_there || !takes_text(main))
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => &mut main.draft,
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.send(tx);
            }
        })
        .build(&look.kit)
        .key(FIELD);
    let notice = main.notice.as_ref().map(|notice| {
        row()
            .key("notice")
            .role("alert")
            .px(14.0)
            .py(8.0)
            .child(text(notice.as_str()).font(TINY).color(look.failed).wrap())
    });
    col().items_center().px(COLUMN_PAD).pb(18.0).pt(6.0).child(
        col()
            .key("composer")
            .w_full()
            .max_w(COLUMN)
            .radius(18.0)
            .fill(look.raised)
            .box_shadow(look.raised_shadow)
            .children(ask::panel(look, main))
            .children(notice)
            .child(
                row()
                    .pl(6.0)
                    .pr(8.0)
                    .py(8.0)
                    .gap(8.0)
                    .items_end()
                    .child(col().grow(1.0).min_w(0.0).child(field))
                    .child(action(look, main)),
            )
            .child(footer(look, main)),
    )
}

/// What the empty field says.
fn placeholder(main: &Main) -> &'static str {
    let asked = main.question().zip(main.ask());
    if let Some(question) = asked.and_then(|(asked, ask)| asked.questions.get(ask.index)) {
        return match question {
            question if question.allow_custom_answer == Some(false) => "Choose an option above",
            question if question.options.is_empty() => "Type your answer",
            _ => "Type your own answer, or leave this blank to use the selected option",
        };
    }
    let waiting = main
        .approvals()
        .find(|one| one.waiting.reply != Reply::Lost);
    match waiting.map(|one| one.waiting.reply) {
        Some(Reply::LiveFeedback) => "Send feedback to decline this request",
        Some(_) => "Send a message to decline and redirect the agent",
        None if main.is_running() => "Add to what it is doing",
        None => "Ask anything",
    }
}

fn takes_text(main: &Main) -> bool {
    let asked = main.question().zip(main.ask());
    let question = asked.and_then(|(asked, ask)| asked.questions.get(ask.index));
    question.is_none_or(|question| question.allow_custom_answer != Some(false))
}

fn action(look: &Look, main: &Main) -> El {
    // While a question is asked, its own buttons answer; the round one still stops the turn.
    let has_text = !main.draft.text.trim().is_empty();
    let connected = matches!(main.view.connection, Connection::Connected { .. });
    if main.is_running() && !has_text {
        return round(look, "stop", "Stop", &icons::STOP, true).on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.stop();
            }
        });
    }
    let can = has_text && connected;
    let send = round(look, "send", "Send", &icons::SEND, can);
    if can {
        send.on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.send(tx);
            }
        })
    } else {
        send
    }
}

fn round(look: &Look, key: &str, name: &str, sign: &'static rune::Icon, on: bool) -> El {
    let (fill, ink) = if on {
        (look.text, look.raised)
    } else {
        (look.code, look.muted)
    };
    el().key(key)
        .role("button")
        .label(name)
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .fill(fill)
        .child(icon(sign, 16.0).color(ink))
}

/// What the next message will run with. Choosing it here comes later.
fn footer(look: &Look, main: &Main) -> El {
    let part = |sign: Option<&'static rune::Icon>, words: &str| {
        row()
            .gap(5.0)
            .items_center()
            .children(sign.map(|sign| icon(sign, 13.0).color(look.muted)))
            .child(text(words).font(TINY_MEDIUM).color(look.muted))
    };
    let line = row()
        .h(30.0)
        .px(16.0)
        .gap(18.0)
        .items_center()
        .justify_end();
    let Some(thread) = main.thread_row() else {
        return line;
    };
    let access = match thread.access {
        Access::Full => part(Some(&icons::OPEN_ACCESS), "Full access"),
        Access::Auto => part(Some(&icons::GUARDED), "Auto"),
        Access::Edits => part(Some(&icons::GUARDED), "Accepts edits"),
        Access::Supervised => part(Some(&icons::GUARDED), "Asks first"),
    };
    line.children(
        { thread.branch.as_deref() }.map(|branch| part(Some(&icons::BRANCH), branch).shrink()),
    )
    .child(part(None, &thread.model))
    .child(access)
}
