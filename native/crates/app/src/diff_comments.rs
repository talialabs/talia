//! The cards of comments under the lines of the diff and of a file, and the diff's tray
//! (`DiffCommentAnnotation`, `DiffReviewTray`).

use rune::{Align, Cursor, El, Key, KeyEvent, ScrollSpec, Side, Tx, col, el, icon, row, text};
use rune_kit::diff::Annotation;
use rune_kit::{Button, ButtonVariant, ControlSize, TextArea};
use serde_json::Value;
use talia_native_client::review::{self, Record};

use crate::app::file_tools::Room;
use crate::app::review::{WRITING, Writing};
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::prose::Prose as _;
use crate::{composer, icons, pane_view};

/// The key of the field a comment is written in.
pub const FIELD: &str = "diff-comment";
/// The key of the card a chip of the message field opens.
pub const PEEK: &str = "comment-peek";
const MONO: rune::TextStyle = TINY.mono().lh(18.0);

fn button(words: &str, variant: ButtonVariant, off: bool) -> Button {
    Button::new(words)
        .variant(variant)
        .control_size(ControlSize::Small)
        .disabled(off)
}

fn action(look: &Look, key: &str, words: &str, variant: ButtonVariant, run: fn(&mut Main)) -> El {
    button(words, variant, false)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                run(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
}

fn card_of(look: &Look) -> El {
    col()
        .mx(8.0)
        .my(8.0)
        .padding(10.0)
        .gap(8.0)
        .radius(10.0)
        .border(1.0, look.line)
        .fill(look.raised)
}

/// Comments written here are the reader's own.
fn head(look: &Look, range: &str) -> El {
    row()
        .gap(8.0)
        .items_center()
        .child(text("You").font(SMALL_MEDIUM).color(look.text))
        .child(text(range).font(TINY).color(look.muted))
}

/// What stands under a line.
pub fn card(look: &Look, main: &Main, mark: &Annotation) -> El {
    if mark.id == WRITING {
        return main
            .writing_line_comment()
            .map_or_else(col, |writing| field(look, main, writing));
    }
    main.line_comment(&mark.id)
        .map_or_else(col, |record| kept(look, record))
}

/// A comment that is in the message: a tinted strip, whose bin shows under the pointer.
fn kept(look: &Look, record: &Record) -> El {
    let id = record.context_id.clone();
    let delete = row()
        .key(format!("comment-delete:{id}"))
        .role("button")
        .focusable(true)
        .label("Delete comment")
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .group_opacity(0.0, 1.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.delete_line_comment(&id);
            }
        })
        .child(icon(&icons::TRASH, 13.0).color(look.muted));
    row()
        .key(format!("diff-comment:{}", record.context_id))
        .hover_group()
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(10.0)
        .border_sides([0.0, 0.0, 0.0, 2.0], look.link.alpha(0.55))
        .fill(look.link.alpha(0.05))
        .child(
            el().h(24.0)
                .center()
                .child(icon(&icons::COMMENT, 14.0).color(look.link.alpha(0.7))),
        )
        .child(
            text(&record.text)
                .font(SMALL)
                .color(look.text)
                .wrap()
                .min_w(0.0)
                .grow(1.0)
                .py(2.0),
        )
        .child(delete)
}

/// What stands in a room between the lines of a file: a comment, or the one being written.
pub(crate) fn in_room(look: &Look, main: &Main, room: &Room) -> El {
    let card = match &room.comment {
        Some(id) => main.line_comment(id).map(|record| kept(look, record)),
        None => { main.writing_line_comment() }.map(|writing| field(look, main, writing)),
    };
    let key = room.key.clone();
    // Free of the room's height, so that it says its own.
    let own = col()
        .key("measured")
        .absolute(0.0, 0.0)
        .w(main.room_width())
        .on_layout_tx(move |app: &mut App, [_, _, _, height], tx: &mut Tx| {
            if !{ app.main_mut() }.is_some_and(|main| main.measured(&key, height)) {
                tx.live_only();
            }
        })
        .children(card);
    let name = room.comment.as_deref().unwrap_or("new");
    col()
        .key(format!("room:{name}"))
        .w_full()
        .h_full()
        .child(own)
}

/// "+" beside a line of a file, as beside one of the diff.
pub(crate) fn plus(look: &Look, path: &str, line: usize) -> El {
    let number = u32::try_from(line + 1).unwrap_or(u32::MAX);
    let path = path.to_owned();
    row()
        .key("comment-line")
        .role("button")
        .label(format!("Comment on line {number}"))
        .size(16.0, 16.0)
        .center()
        .radius(4.0)
        .fill(look.kit.c.info.icon)
        .cursor(Cursor::Pointer)
        .child(icon(&icons::PLUS, 12.0).color(look.kit.c.white))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.start_file_comment(&path, number, number);
                pane_view::focus(main, tx, FIELD);
            }
        })
}

fn field(look: &Look, main: &Main, writing: &Writing) -> El {
    let place = main.writing_key().unwrap_or_default();
    let range = writing.range_label();
    let empty = writing.text.text.trim().is_empty();
    let area = TextArea::new(&writing.text)
        .label(format!("Comment on lines {range}"))
        .placeholder("Add a comment…")
        .width(None)
        .auto_grow(2, 8)
        // Return begins a line; with ⌘ or Ctrl it is "Done".
        .return_inserts_newline(true)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.add_line_comment(false);
            }
        })
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let escape = event.key == Key::Escape;
            if let Some(main) = app.main_mut().filter(|_| escape) {
                main.cancel_line_comment();
            }
            escape
        })
        .on_edit(move |app: &mut App| {
            match &mut app.screen {
                Screen::Main(main) => main.line_comment_field(&place),
                Screen::Pairing(_) => None,
            }
            .unwrap_or(&mut app.nowhere)
        })
        .build(&look.kit)
        .prose()
        .key(FIELD);
    let done = button("Done", ButtonVariant::Contrast, empty)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.add_line_comment(false);
            }
        })
        .build(&look.kit)
        .key("comment-done");
    let keys = send_keys();
    let foot = row()
        .gap(6.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .child(text(keys).font(TINY).color(look.muted)),
        )
        .child(action(
            look,
            "comment-cancel",
            "Cancel",
            ButtonVariant::Ghost,
            Main::cancel_line_comment,
        ))
        .child(action(
            look,
            "comment-quote",
            "Quote",
            ButtonVariant::Neutral,
            |main| {
                main.add_line_comment(true);
            },
        ))
        .child(done);
    card_of(look)
        .key("diff-comment-new")
        .child(head(look, range))
        .child(area)
        .child(foot)
}

/// The chord that presses a comment box's button, said inside it (`PullRequestSubmitKeyHint`).
pub(crate) const SUBMIT_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd+enter"
} else {
    "ctrl+enter"
};

/// The keys that send a comment on lines, under its box (`DiffCommentAnnotation`).
pub(crate) fn send_keys() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘ + Enter to send"
    } else {
        "Ctrl + Enter to send"
    }
}

/// What a comment is about: the file, its lines, what it says and the quoted lines
/// (`UserMessageReviewCommentCard`).
pub fn details(look: &Look, record: &Record) -> Vec<El> {
    let mut about = record.range_label.clone();
    if !record.section_title.is_empty() {
        about = format!("{about}\n{}", record.section_title);
    }
    let path = (!record.file_path.is_empty()).then(|| {
        text(record.file_path.clone())
            .font(SMALL_MEDIUM)
            .color(look.text)
            .wrap_anywhere()
    });
    let about = (!about.is_empty()).then(|| text(about).font(TINY).color(look.muted).wrap());
    let said = (!record.text.is_empty()).then(|| {
        text(record.text.clone())
            .font(SMALL)
            .color(look.text)
            .wrap()
            .selectable(true)
    });
    let lines = record.quoted();
    let quoted = (!lines.is_empty()).then(|| {
        let lines = lines.into_iter().map(|line| {
            let colour = match line.sign {
                '+' => Some(look.added),
                '-' => Some(look.removed),
                _ => None,
            };
            let number = line.number.map(|number| {
                col()
                    .w(34.0)
                    .items_end()
                    .child(text(number.to_string()).font(MONO).color(look.faint))
            });
            let sign = text(line.sign.to_string())
                .font(MONO)
                .color(colour.unwrap_or(look.faint));
            let words = col().grow(1.0).min_w(0.0).child(
                text(line.text)
                    .font(MONO)
                    .color(look.text)
                    .wrap_anywhere()
                    .selectable(true),
            );
            let row = row()
                .gap(8.0)
                .px(8.0)
                .children(number)
                .child(sign)
                .child(words);
            match colour {
                Some(colour) => row.fill(colour.alpha(0.12)),
                None => row,
            }
        });
        col()
            .key("quoted")
            .role("group")
            .label("Quoted lines")
            .max_h(256.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .py(4.0)
            .radius(8.0)
            .fill(look.code)
            .children(lines)
    });
    [path, about, said, quoted].into_iter().flatten().collect()
}

/// The comments a sent message took along, each in a card of its own.
pub fn sent(look: &Look, context: &Value) -> Vec<El> {
    let cards = review::sent(context).into_iter().enumerate();
    cards
        .map(|(index, record)| {
            col()
                .key(format!("sent-comment:{index}"))
                .role("article")
                .label(format!("Comment on {}", record.label))
                .w_frac(0.8)
                .px(12.0)
                .py(8.0)
                .gap(4.0)
                .radius(10.0)
                .border(1.0, look.line)
                .children(details(look, &record))
        })
        .collect()
}

/// The card of a comment's chip in the message field, over the point it was pressed at.
pub fn peek(look: &Look, main: &Main) -> Vec<El> {
    let Some((record, [x, y])) = main.peeked_line_comment() else {
        return Vec::new();
    };
    let close = |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.quotes.peek = None;
            pane_view::focus_now(main, tx, composer::FIELD, false);
        }
    };
    let scrim = el()
        .key("comment-peek-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_press(close);
    let panel = col()
        .key(PEEK)
        .role("dialog")
        .label(format!("Review comment, {}", record.label))
        .focusable(true)
        .anchored_rect([x, y, 0.0, 0.0], Side::Top, Align::Start, 10.0)
        .w(440.0)
        .padding(12.0)
        .gap(6.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        // The keyboard stays in it until Escape or a press outside closes it.
        .modal_tx(true, close)
        .children(details(look, record));
    vec![scrim, panel]
}

/// "N comments added to the composer", with "Undo" and "Keep reviewing".
pub fn tray(look: &Look, main: &Main) -> Option<El> {
    let count = main.added_line_comments();
    let words = match count {
        0 => return None,
        1 => "1 comment added to the composer".to_owned(),
        _ => format!("{count} comments added to the composer"),
    };
    let buttons = row()
        .gap(8.0)
        .child(action(
            look,
            "comment-undo",
            "Undo",
            ButtonVariant::Neutral,
            Main::undo_line_comments,
        ))
        .child(col().grow(1.0))
        .child(action(
            look,
            "comment-keep",
            "Keep reviewing",
            ButtonVariant::Neutral,
            Main::keep_reviewing,
        ));
    Some(
        card_of(look)
            .key("diff-tray")
            .role("status")
            .child(text(words).font(SMALL).color(look.text).wrap())
            .child(buttons),
    )
}
