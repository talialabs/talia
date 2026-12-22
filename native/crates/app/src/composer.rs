//! The message field. While a turn runs, a message goes into it; the round button then stops it
//! unless there is something to send.

use rune::{El, FileDialogOptions, Key, KeyEvent, Tx, col, el, icon, row, text};
use rune_kit::TextArea;
use talia_native_client::connection::State as Connection;
use talia_native_client::send::Picture;
use talia_native_client::thread::Queued;

use talia_native_client::requests::Reply;

use crate::app::{App, Main, Screen};
use crate::field::Menu;
use crate::look::{COLUMN, COLUMN_PAD, Look, TINY, TINY_MEDIUM};
use crate::{ask, choose, icons, limits, mentions};

pub const FIELD: &str = "message";

/// Gives the message field the keyboard, as the web app does when a thread is opened
/// (`useFocusComposerOnThreadOpen`).
pub fn focus(tx: &mut Tx) {
    tx.focus_when_shown(FIELD, false);
}

pub fn view(app: &App, main: &Main, dark: bool, details: bool) -> El {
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
        .on_key_preview(key)
        .on_input_selection(typed)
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
    // The card has the branches' list while it is there.
    let elsewhere = details && main.menu() == Some(Menu::Branch);
    let written = col()
        .radius(18.0)
        .fill(look.raised)
        .box_shadow(look.raised_shadow)
        .children(crate::failed::strip(look, main))
        .children(limits::notice(look, main, app.now))
        .children(queue(look, main))
        .children(pictures(look, main))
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
                .child(attach(look, is_there))
                .child(action(look, main)),
        )
        .children(choose::menu(look, main).filter(|_| !elsewhere));
    // The web app's field stands 4 points left of the conversation's words.
    col()
        .items_center()
        .pl(COLUMN_PAD)
        .pr(COLUMN_PAD + 8.0)
        .pb(18.0)
        .pt(6.0)
        .child(
            col()
                .key("composer")
                .w_full()
                .max_w(COLUMN)
                .radius(18.0)
                .fill(look.strip)
                .box_shadow(look.raised_shadow)
                .on_drop_files(|app: &mut App, paths, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.attach_files(paths);
                    }
                })
                .child(written)
                .child(choose::line(look, main, details))
                .children(main.suggestions().map(|shown| mentions::view(look, &shown)))
                .on_key(choose::key),
        )
}

/// The field's text or caret changed.
fn typed(app: &mut App, _: &mut Tx) {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.typed(now);
    }
}

/// The keys the field does not take as text: those of an open list, the other way of sending, and
/// pasting a picture.
fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(main) = app.main_mut()
        && main.suggestion_key(event, tx)
    {
        return true;
    }
    if !event.mods.cmd {
        return false;
    }
    let pasted = match &event.key {
        Key::Text(typed) if typed.eq_ignore_ascii_case("v") => (app.clipboard)(),
        Key::Enter => {
            let running = app.main().is_some_and(Main::is_running);
            if let Some(main) = app.main_mut().filter(|_| running) {
                main.send_as(tx, true);
                return true;
            }
            return false;
        }
        _ => return false,
    };
    // Text on the clipboard is the field's to paste.
    let Some((picture, main)) = pasted.zip(app.main_mut()) else {
        return false;
    };
    main.attach(picture);
    true
}

/// The messages that wait for the running turn to end.
fn queue(look: &Look, main: &Main) -> Option<El> {
    let thread = main.thread().filter(|thread| !thread.queued.is_empty())?;
    let running = main.is_running();
    let rows = thread.queued.iter().map(|one| queued(look, one, running));
    Some(
        col()
            .key("queue")
            .role("list")
            .label("Queued messages")
            .px(14.0)
            .pt(8.0)
            .gap(2.0)
            .children(rows),
    )
}

fn queued(look: &Look, one: &Queued, running: bool) -> El {
    let button = |key: &str, words: &str, steer: bool| {
        let run = one.run.clone();
        text(words)
            .key(key)
            .role("button")
            .focusable(true)
            .font(TINY_MEDIUM)
            .color(look.muted)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.queued(&run, steer);
                }
            })
    };
    let words = one.text.lines().next().unwrap_or_default();
    let words = match (words, one.attachments) {
        ("", pictures) => format!("{pictures} pictures"),
        (words, _) => words.to_owned(),
    };
    row()
        .key(one.run.clone())
        .role("listitem")
        .h(24.0)
        .gap(10.0)
        .items_center()
        .child(icon(&icons::QUEUE, 13.0).color(look.muted))
        .child(text(words).font(TINY).color(look.text).truncate().grow(1.0))
        .children(running.then(|| button("steer-queued", "Steer", true)))
        .child(button("remove-queued", "Remove", false))
}

/// The pictures that go with the next message.
fn pictures(look: &Look, main: &Main) -> Option<El> {
    let chips = main.pictures().iter().enumerate();
    let chips = chips.map(|(index, picture)| chip(look, index, picture));
    (!main.pictures().is_empty()).then(|| {
        row()
            .key("pictures")
            .role("list")
            .label("Attached pictures")
            .flex_wrap()
            .px(14.0)
            .pt(10.0)
            .gap(8.0)
            .children(chips)
    })
}

fn chip(look: &Look, index: usize, picture: &Picture) -> El {
    let size = picture.bytes.len().div_ceil(1024);
    let remove = el()
        .key("remove-picture")
        .role("button")
        .focusable(true)
        .label(format!("Remove {}", picture.name))
        .size(18.0, 18.0)
        .radius(5.0)
        .center()
        .child(icon(&icons::CLOSE, 12.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.detach(index);
            }
        });
    row()
        .key(format!("picture-{index}"))
        .role("listitem")
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(8.0)
        .fill(look.code)
        .child(icon(&icons::PICTURE, 14.0).color(look.muted))
        .child(
            text(picture.name.as_str())
                .font(TINY_MEDIUM)
                .color(look.text),
        )
        .child(text(format!("{size} KB")).font(TINY).color(look.muted))
        .child(remove)
}

fn attach(look: &Look, on: bool) -> El {
    let button = el()
        .key("attach")
        .role("button")
        .focusable(true)
        .label("Attach pictures")
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .child(icon(&icons::ATTACH, 16.0).color(look.muted));
    if !on {
        return button;
    }
    button.on_press(|_: &mut App, tx: &mut Tx| {
        tx.open_files(
            FileDialogOptions::default(),
            |app: &mut App, chosen, _: &mut Tx| {
                if let (Some(main), Ok(Some(paths))) = (app.main_mut(), chosen) {
                    main.attach_files(&paths);
                }
            },
        );
    })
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
    let has_text = !main.draft.text.trim().is_empty() || !main.pictures().is_empty();
    let connected = matches!(main.view.connection, Connection::Connected { .. });
    if main.is_running() && !has_text {
        return round(look, "stop", "Stop", &icons::STOP, true).on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.stop();
            }
        });
    }
    let can = has_text && connected;
    // Into the turn that runs, as the web app sends by default.
    let (name, sign) = if main.is_running() {
        ("Steer message", &icons::STEER)
    } else {
        ("Send", &icons::SEND)
    };
    let send = round(look, "send", name, sign, can);
    let send = if main.is_running() {
        send.help("Ctrl or ⌘ with Return queues it instead")
    } else {
        send
    };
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
