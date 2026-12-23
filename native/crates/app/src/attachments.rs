//! What goes with the message being written: pictures as small tiles, other files as rows
//! (`ComposerAttachmentStrip.tsx`).

use std::sync::Arc;

use rune::{Color, El, ImageMenu, SurfaceFit, Tx, col, el, icon, row, text};
use talia_native_client::attached::bytes;
use talia_native_client::places::files::{File, Upload};
use talia_native_client::send::Picture;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{BODY, Look, TINY};

/// The side of a picture's tile.
const TILE: f32 = 64.0;
const REMOVE: f32 = 18.0;

/// The tiles, then the rows; nothing when there is nothing attached.
pub fn view(look: &Look, main: &Main, thread: &str) -> Option<El> {
    let (pictures, files) = (main.pictures_for(thread), main.files_for(thread));
    if pictures.is_empty() && files.is_empty() {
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
    let rows = (!files.is_empty()).then(|| {
        col()
            .key("files")
            .role("list")
            .label("Attached files")
            .gap(4.0)
            .children(files.iter().map(|file| line(look, thread, file)))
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
    let image = el().size(TILE, TILE).center().fill(look.code);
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
    // The viewer, where it is drawn on, is for the pictures of the thread's own message.
    let image = if main.thread_id() != Some(thread) {
        image
    } else {
        image
            .key("open-picture")
            .role("button")
            .focusable(true)
            .label(format!("Preview {}", picture.name))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_draft_picture(index);
                }
            })
    };
    let remove = el()
        .key("remove-picture")
        .absolute(TILE - REMOVE - 4.0, 4.0)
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
    el().key(format!("picture-{index}"))
        .on_hover_change(move |app: &mut App, on: bool, _: &mut Tx| {
            if on && let Some(main) = app.main_mut() {
                main.arm_attached(&of);
            }
        })
        .role("listitem")
        .label(picture.name.as_str())
        .size(TILE, TILE)
        .child(image.clip_rounded(8.0))
        .child(remove)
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
