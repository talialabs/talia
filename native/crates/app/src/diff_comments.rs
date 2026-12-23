//! The cards of comments under the lines of the diff and beneath a file, and the diff's tray
//! (`DiffCommentAnnotation`, `DiffReviewTray`).

use std::borrow::Cow;

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::diff::Annotation;
use rune_kit::{Button, ButtonVariant, ControlSize, TextArea};
use serde_json::Value;
use talia_native_client::review::Record;
use talia_native_client::{quotes, review};

use crate::app::review::{WRITING, Writing};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};

/// The key of the field a comment is written in.
pub const FIELD: &str = "diff-comment";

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
pub fn card(app: &App, mark: &Annotation, dark: bool) -> El {
    let look = app.look(dark);
    let Some(main) = app.main() else {
        return col();
    };
    if mark.id == WRITING {
        return main
            .writing_line_comment()
            .map_or_else(col, |writing| field(look, writing));
    }
    main.line_comment(&mark.id)
        .map_or_else(col, |record| kept(look, record))
}

/// A comment that is in the message, with its bin.
fn kept(look: &Look, record: &Record) -> El {
    let id = record.context_id.clone();
    let delete = row()
        .key(format!("comment-delete:{id}"))
        .role("button")
        .focusable(true)
        .label("Delete comment")
        .size(22.0, 22.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.delete_line_comment(&id);
            }
        })
        .child(icon(&icons::TRASH, 13.0).color(look.muted));
    card_of(look)
        .key(format!("diff-comment:{}", record.context_id))
        .child(
            head(look, &record.range_label)
                .child(col().grow(1.0))
                .child(delete),
        )
        .child(text(&record.text).font(SMALL).color(look.text).wrap())
}

/// What stands beneath a file: its comments, and the one being written. The editor has no room
/// between its lines, so they are not under them.
pub(crate) fn of_file(app: &App, main: &Main, path: &str, dark: bool) -> Option<El> {
    let look = app.look(dark);
    let kept: Vec<El> = main
        .file_comments(path)
        .into_iter()
        .map(|record| kept(look, record))
        .collect();
    let writing = main.writing_line_comment();
    if kept.is_empty() && writing.is_none() {
        return None;
    }
    Some(
        col()
            .key("file-comments")
            .max_h(260.0)
            .scroll(ScrollSpec::default())
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .children(kept)
            .children(writing.map(|writing| field(look, writing))),
    )
}

fn field(look: &Look, writing: &Writing) -> El {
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
        .on_edit(|app: &mut App| {
            match &mut app.screen {
                Screen::Main(main) => main.line_comment_field(),
                Screen::Pairing(_) => None,
            }
            .unwrap_or(&mut app.nowhere)
        })
        .build(&look.kit)
        .key(FIELD);
    let done = button("Done", ButtonVariant::Contrast, empty)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.add_line_comment(false);
            }
        })
        .build(&look.kit)
        .key("comment-done");
    let keys = if cfg!(target_os = "macos") {
        "⌘ + Enter to send"
    } else {
        "Ctrl + Enter to send"
    };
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

/// The words of a sent message with each link to its context as the chip said it.
#[must_use]
pub fn labelled(words: &str) -> Cow<'_, str> {
    let links = quotes::context_links(words);
    if links.is_empty() {
        return words.into();
    }
    let mut out = String::with_capacity(words.len());
    let mut at = 0;
    for link in links {
        out.push_str(&words[at..link.range.start]);
        out.push_str(&link.name());
        at = link.range.end;
    }
    out.push_str(&words[at..]);
    out.into()
}

/// The comments a sent message took along, each in a card of its own.
pub fn sent(look: &Look, context: &Value) -> Vec<El> {
    let cards = review::sent(context).into_iter().enumerate();
    cards
        .map(|(index, record)| {
            let said = (!record.text.is_empty())
                .then(|| text(record.text).font(SMALL).color(look.text).wrap());
            col()
                .key(format!("sent-comment:{index}"))
                .role("article")
                .label(format!("Comment on {}", record.label))
                .max_w_frac(0.8)
                .px(12.0)
                .py(8.0)
                .gap(4.0)
                .radius(10.0)
                .border(1.0, look.line)
                .child(text(record.label).font(TINY).color(look.muted))
                .children(said)
        })
        .collect()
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
