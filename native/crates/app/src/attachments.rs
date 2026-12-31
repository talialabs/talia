//! What goes with the message being written: pictures as small tiles, other files as rows
//! (`ComposerAttachmentStrip.tsx`).

use std::sync::Arc;

use rune::{
    Color, El, ImageMenu, Pixels, ScrollSpec, SurfaceFit, Transition, Tx, col, el, icon, row, text,
};
use serde_json::Value;
use talia_native_client::attached::bytes;
use talia_native_client::places::files::{File, Upload};
use talia_native_client::raw_audio::voice_duration;
use talia_native_client::send::Picture;
use talia_native_parts::values;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{BODY, Look, TINY};
use crate::recording_view;

/// The side of a picture's tile.
const TILE: f32 = 64.0;
/// A snapshot's is larger, to say what it is of (`SNAP_SHOT_ATTACHMENT_FRAME_CLASS`).
const SHOT: (f32, f32) = (208.0, 112.0);
const REMOVE: f32 = 18.0;
const DETAILS: f32 = 40.0;

/// The files the edited queued message carries: each can be taken off, and put back while the
/// edit is open.
pub fn kept(look: &Look, main: &Main) -> Option<El> {
    let all = main.edited_attachments();
    if all.is_empty() {
        return None;
    }
    let rows = all.into_iter().map(|(file, removed)| {
        let id = file.id.clone();
        let name = file.label().to_owned();
        let (verb, sign) = match removed {
            true => ("Restore", &icons::UNDO),
            false => ("Remove", &icons::CLOSE),
        };
        let said = match removed {
            true => "Removed when saved".to_owned(),
            false => file.facts(),
        };
        let button = el()
            .key(format!("kept-{id}"))
            .role("button")
            .focusable(true)
            .label(format!("{verb} {name}"))
            .size(24.0, 24.0)
            .radius(6.0)
            .center()
            .hover_fill(look.hover)
            .child(icon(sign, 14.0).color(look.muted))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_edited_attachment(&id);
                }
            });
        row()
            .role("listitem")
            .label(name.clone())
            .h(34.0)
            .pl(10.0)
            .pr(4.0)
            .gap(8.0)
            .items_center()
            .radius(values::CONTROL)
            .fill(look.code)
            .child(
                text(name)
                    .font(TINY)
                    .color(if removed { look.muted } else { look.text })
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(text(said).font(TINY).color(look.muted))
            .child(button)
    });
    Some(
        col()
            .key("kept")
            .role("list")
            .label("Files of the queued message")
            .px(14.0)
            .pt(12.0)
            .gap(4.0)
            .children(rows),
    )
}

/// [`view`] where the button that sends stands below it: with many files it scrolls, so that the
/// button stays in sight. Two lines of pictures, in a low pane one.
pub(crate) fn low(look: &Look, main: &Main, thread: &str) -> Option<El> {
    let one = TILE + 14.0;
    let (wide, high) = main.navigate.size;
    // Not laid out yet.
    let most = if wide > 0.0 { high * 0.25 } else { f32::MAX };
    let strip = view(look, main, thread)?;
    let held = col()
        .key("attached-held")
        .max_h(most.clamp(one, one + TILE + 8.0))
        .shrink_by(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(strip.shrink_by(0.0));
    Some(held)
}

/// The tiles, then the rows; nothing when there is nothing attached.
pub fn view(look: &Look, main: &Main, thread: &str) -> Option<El> {
    let (pictures, files) = (main.pictures_for(thread), main.files_for(thread));
    // The chip of a file in the words says what its row would, but for the reason it did not arrive.
    let rows = files.iter().filter_map(|file| {
        // A voice message is a player, any other file a row.
        match voice_duration(&file.name, file.mime, file.bytes.len()) {
            Some(total) => Some(recording_view::chip(look, main, thread, file, total)),
            None if !matches!(file.upload, Upload::Failed(_))
                && main.stands_in_words(thread, file) =>
            {
                None
            }
            None => Some(line(look, thread, file)),
        }
    });
    let rows: Vec<El> = rows.collect();
    if pictures.is_empty() && rows.is_empty() {
        return None;
    }
    let tiles = pictures.iter().enumerate();
    let tiles = tiles.map(|(index, picture)| tile(look, main, thread, index, picture));
    let strip = (!pictures.is_empty()).then(|| {
        row()
            .key("pictures")
            .role("list")
            .label("Attached pictures")
            .flex_wrap()
            .gap(8.0)
            .children(tiles)
    });
    let rows = (!rows.is_empty()).then(|| {
        col()
            .key("files")
            .role("list")
            .label("Attached files")
            .gap(4.0)
            .children(rows)
    });
    Some(
        col()
            .key("attached")
            .px(14.0)
            .pt(12.0)
            .gap(8.0)
            .children(strip)
            .children(rows),
    )
}

fn tile(look: &Look, main: &Main, thread: &str, index: usize, picture: &Picture) -> El {
    let in_thread = thread.to_owned();
    let shown = main.thumbnail(picture);
    let (width, height) = picture.source.as_ref().map_or((TILE, TILE), |_| SHOT);
    let image = el().size(width, height).center().fill(look.code);
    let image = match shown {
        Some(pixels) => image.pixels_fit(pixels, SurfaceFit::Fill),
        None => image.child(icon(&icons::PICTURE, 16.0).color(look.muted)),
    };
    // Its right-click menu, with "Copy Image", ready once the pointer is on it.
    let image = match main.armed_attached(&picture.bytes) {
        Some(ready) => image.image_menu(ImageMenu::new(ready)),
        None => image,
    };
    let of = Arc::clone(&picture.bytes);
    let shown_of = in_thread.clone();
    let image = image
        .key("open-picture")
        .role("button")
        .focusable(true)
        .label(format!("Preview {}", picture.name))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_draft_picture(&shown_of, index);
            }
        });
    let remove = el()
        .key("remove-picture")
        .absolute(width - REMOVE - 4.0, 4.0)
        .role("button")
        .focusable(true)
        .label(format!("Remove {}", picture.name))
        .size(REMOVE, REMOVE)
        .radius(5.0)
        .center()
        .fill(Color::BLACK.alpha(0.55))
        .child(icon(&icons::CLOSE, 12.0).color(Color::WHITE))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.detach(&in_thread, index);
            }
        });
    // A snapshot just taken comes into its place (`starting:scale-95 starting:opacity-0`).
    let source = picture.source.as_deref();
    let arrives = source.is_some_and(|source| main.snapshot_arrives(source));
    let tile = el()
        .key(format!("picture-{index}"))
        .on_hover_change(move |app: &mut App, on: bool, _: &mut Tx| {
            if on && let Some(main) = app.main_mut() {
                main.arm_attached(&of);
            }
        })
        .role("listitem")
        .label(picture.name.as_str())
        .size(width, height)
        .child(image.clip_rounded(8.0))
        .children(source.map(|source| {
            let icon = main.snapshot_icon(source);
            details(source, icon, opens_data(source, thread, index))
        }))
        .child(remove);
    if arrives {
        let from = Transition::scale(0.95);
        tile.transition(Transition::asymmetric(from, Transition::none()))
    } else {
        tile
    }
}

/// The mark that says whether the window's words go along, seen on the tile
/// (`SnapShotContentsButton`). A press opens them above the picture.
fn opens_data(source: &Value, thread: &str, index: usize) -> El {
    let (glyph, said) = if accessibility_data(source).is_some() {
        (&icons::TEXT_LINES, "View accessibility data")
    } else {
        (&icons::PICTURE, "No accessibility data")
    };
    let thread = thread.to_owned();
    el().key("snap-shot-mark")
        .role("button")
        .focusable(true)
        .label(said)
        .size(16.0, 16.0)
        .radius(4.0)
        .center()
        .fill(Color::WHITE.alpha(0.2))
        .hover_fill(Color::WHITE.alpha(0.35))
        .child(icon(glyph, 11.0).color(Color::WHITE))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_draft_picture(&thread, index);
            }
        })
}

/// What a snapshot says about itself, which goes to the agent with it: the program's name and
/// the window's title (`SnapShotAttachmentDetails`).
fn details(source: &Value, icon: Option<Pixels>, opens: El) -> El {
    let (app, title) = named(source);
    let letter: String = app.chars().take(1).flat_map(char::to_uppercase).collect();
    let mark = el().size(28.0, 28.0).radius(6.0).center();
    let mark = match icon {
        Some(pixels) => mark
            .key("snap-shot-icon")
            .pixels_fit(&pixels, SurfaceFit::Fill),
        None => mark
            .fill(Color::WHITE.alpha(0.2))
            .child(text(letter).font(TINY).color(Color::WHITE)),
    };
    let named = row()
        .gap(6.0)
        .items_center()
        .child(
            text(app)
                .font(TINY)
                .color(Color::WHITE)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(opens);
    let words = col().grow(1.0).min_w(0.0).child(named).child(
        text(title)
            .font(TINY)
            .color(Color::WHITE.alpha(0.7))
            .truncate(),
    );
    row()
        .key("snap-shot-details")
        .absolute(0.0, SHOT.1 - DETAILS)
        .size(SHOT.0, DETAILS)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .fill(Color::BLACK.alpha(0.7))
        .child(mark)
        .child(words)
}

/// The window's text as a person reads what is sent: the elements as JSON, else the plain text
/// (`snapShotAccessibilityDetails`).
pub(crate) fn accessibility_data(source: &Value) -> Option<String> {
    if source["accessibility"]["format"] == "element-tree" {
        return serde_json::to_string_pretty(&source["accessibility"]).ok();
    }
    let flat = source["accessibility"]["text"]
        .as_str()
        .or_else(|| source["accessibleText"].as_str())?
        .trim();
    (!flat.is_empty()).then(|| flat.to_owned())
}

/// The program's name and the window's title of a snapshot.
pub(crate) fn named(source: &Value) -> (String, String) {
    let said = |name: &str| source[name].as_str().unwrap_or_default().to_owned();
    let title = Some(said("windowTitle")).filter(|title| !title.is_empty());
    (
        said("appName"),
        title.unwrap_or_else(|| "Captured window".to_owned()),
    )
}

fn line(look: &Look, thread: &str, file: &File) -> El {
    let (tag, retried, removed) = (file.tag, thread.to_owned(), thread.to_owned());
    let small = |key: String, name: String| {
        el().key(key)
            .role("button")
            .focusable(true)
            .label(name)
            .size(24.0, 24.0)
            .radius(6.0)
            .center()
            .hover_fill(look.hover)
    };
    let (said, color) = match &file.upload {
        Upload::UnderWay => ("Uploading...".to_owned(), look.muted),
        Upload::Done(_) => (bytes(file.size()), look.muted),
        Upload::Failed(why) => (why.clone(), look.failed),
    };
    let retry = matches!(file.upload, Upload::Failed(_)).then(|| {
        small(
            format!("retry-file-{tag}"),
            format!("Retry upload for {}", file.name),
        )
        .child(text("↻").font(BODY).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.retry_file(&retried, tag);
            }
        })
    });
    let remove = small(
        format!("remove-file-{tag}"),
        format!("Remove {}", file.name),
    )
    .child(icon(&icons::CLOSE, 12.0).color(look.muted))
    .on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.remove_file(&removed, tag);
        }
    });
    row()
        .key(format!("file-{tag}"))
        .role("listitem")
        .label(file.name.as_str())
        .h(34.0)
        .pl(10.0)
        .pr(4.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(look.text.alpha(0.03))
        .child(icon(&icons::FILE, 15.0).color(look.muted))
        .child(
            text(file.name.as_str())
                .font(BODY)
                .color(look.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(
            text(said)
                .font(TINY)
                .color(color)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(retry)
        .child(remove)
}
