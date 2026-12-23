//! The cards of comments under the lines of the diff, and the tray beneath it
//! (`DiffCommentAnnotation`, `DiffReviewTray`).

use rune::{El, Key, KeyEvent, Tx, col, icon, row, text};
use rune_kit::diff::Annotation;
use rune_kit::{Button, ButtonVariant, ControlSize, TextArea};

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
            .writing_comment()
            .map_or_else(col, |writing| field(look, writing));
    }
    let Some(record) = main.comment(&mark.id) else {
        return col();
    };
    let id = mark.id.clone();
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
                main.delete_comment(&id);
            }
        })
        .child(icon(&icons::TRASH, 13.0).color(look.muted));
    card_of(look)
        .key(format!("diff-comment:{}", mark.id))
        .child(
            head(look, &record.range_label)
                .child(col().grow(1.0))
                .child(delete),
        )
        .child(text(&record.text).font(SMALL).color(look.text).wrap())
}

fn field(look: &Look, writing: &Writing) -> El {
    let range = writing.range_label();
    let empty = writing.text.text.trim().is_empty();
    let area = TextArea::new(&writing.text)
        .label(format!("Comment on lines {range}"))
        .placeholder("Add a comment…")
        .width(None)
        .auto_grow(2, 8)
        .on_edit(|app: &mut App| {
            match &mut app.screen {
                Screen::Main(main) => main.comment_field(),
                Screen::Pairing(_) => None,
            }
            .unwrap_or(&mut app.nowhere)
        })
        .build(&look.kit)
        .key(FIELD);
    let done = button("Done", ButtonVariant::Contrast, empty)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.add_comment(false);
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
            Main::cancel_comment,
        ))
        .child(action(
            look,
            "comment-quote",
            "Quote",
            ButtonVariant::Neutral,
            |main| {
                main.add_comment(true);
            },
        ))
        .child(done);
    card_of(look)
        .key("diff-comment-new")
        .on_key(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            match event.key {
                Key::Escape => main.cancel_comment(),
                Key::Enter if event.mods.cmd || event.mods.ctrl => main.add_comment(false),
                _ => return false,
            }
            true
        })
        .child(head(look, range))
        .child(area)
        .child(foot)
}

/// "N comments added to the composer", with "Undo" and "Keep reviewing".
pub fn tray(look: &Look, main: &Main) -> Option<El> {
    let count = main.added_comments();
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
            Main::undo_comments,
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
