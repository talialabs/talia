//! The pictures and files of a sent message, above its words and at the same side, as in the web
//! app (`TimelineUserMessageRow`).

use std::collections::HashMap;

use rune::{Color, El, ImageMenu, SurfaceFit, Tx, col, el, icon, row, text};
use talia_native_client::attached::Attached;

use crate::app::App;
use crate::app::conversation::{Loaded, Picture};
use crate::app::notices::Notice;
use crate::icons;
use crate::look::{BODY, Look, TINY};

/// The box several pictures share, and a file's card.
const WIDTH: f32 = 256.0;
const LONE_HEIGHT: f32 = 192.0;
const LONE_SIDE: f32 = 24.0;
const RADIUS: f32 = 16.0;

/// Past this many files, a message shows one fewer and folds the rest (`USER_FILE_CARDS_FOLD_AT`).
const FOLD_AT: usize = 4;

/// What opens the rest of a message's files.
pub(crate) fn files_key(item: &str) -> String {
    format!("files:{item}")
}

/// The pictures, then the cards of the files. `all`: the folded ones too.
pub fn above(
    look: &Look,
    attached: &[Attached],
    loaded: &HashMap<String, Loaded>,
    item: &str,
    all: bool,
) -> Vec<El> {
    let (pictures, files): (Vec<_>, Vec<_>) = attached.iter().partition(|one| one.picture);
    let shown = match pictures.as_slice() {
        [] => None,
        [one] => Some(lone(look, one, loaded.get(&one.id))),
        many => Some(shared(look, many, loaded)),
    };
    let folds = files.len() > FOLD_AT;
    let first = if folds && !all {
        FOLD_AT - 1
    } else {
        files.len()
    };
    let hidden = files.len() - first;
    let toggle = folds.then(|| {
        let words = if all {
            "Show less".to_owned()
        } else {
            format!("Show {hidden} more")
        };
        let key = files_key(item);
        row()
            .key("more-files")
            .role("button")
            .focusable(true)
            .label(words.as_str())
            .expanded(all)
            .h(24.0)
            .px(8.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .child(text(words).font(TINY).color(look.muted))
            .on_press(move |app: &mut App, tx: &mut Tx| crate::rows::toggle(app, tx, &key))
    });
    shown
        .into_iter()
        .chain(files.iter().take(first).map(|file| card(look, file)))
        .chain(toggle)
        .collect()
}

/// A lone picture keeps its own shape.
fn lone(look: &Look, one: &Attached, loaded: Option<&Loaded>) -> El {
    let Some(Loaded::Ready(picture)) = loaded else {
        return waiting(look, one, loaded)
            .size(WIDTH, LONE_HEIGHT)
            .radius(RADIUS);
    };
    let (width, height) = picture.natural;
    let shown_height = height.min(LONE_HEIGHT);
    let shown_width = (shown_height * width / height).max(LONE_SIDE.min(width));
    let shown = pressed(one, el())
        .w(shown_width)
        .max_w_full()
        .aspect_ratio(shown_width / shown_height)
        .radius(RADIUS)
        .border(1.0, look.line)
        .pixels_fit(&picture.pixels, SurfaceFit::Fit);
    copyable(shown, picture)
}

/// Several share one rounded shape, split by hairlines.
fn shared(look: &Look, many: &[&Attached], loaded: &HashMap<String, Loaded>) -> El {
    let tile = |one: &Attached| match loaded.get(&one.id) {
        Some(Loaded::Ready(picture)) => {
            let shown = pressed(one, el()).pixels_fit(&picture.pixels, SurfaceFit::Fill);
            copyable(shown, picture)
        }
        other => waiting(look, one, other),
    };
    let half = (WIDTH - 1.0) / 2.0;
    let line = |height: f32| row().h(height).gap(1.0);
    let body = match many {
        [first, second] => line(154.0)
            .child(tile(first).w(half).h(154.0))
            .child(tile(second).w(half).h(154.0)),
        [first, second, third] => line(154.0).child(tile(first).w(153.0).h(154.0)).child(
            col()
                .gap(1.0)
                .child(tile(second).size(102.0, 76.5))
                .child(tile(third).size(102.0, 76.5)),
        ),
        _ => col().gap(1.0).children(many.chunks(2).map(|pair| {
            match pair {
                [first, second] => line(77.0)
                    .child(tile(first).size(half, 77.0))
                    .child(tile(second).size(half, 77.0)),
                last => line(77.0).children(last.iter().map(|one| tile(one).size(WIDTH, 77.0))),
            }
        })),
    };
    el().w(WIDTH)
        .fill(look.text.alpha(0.09))
        .clip_rounded(RADIUS)
        .child(body)
}

/// Its name, until it is there or when it cannot be got.
fn waiting(look: &Look, one: &Attached, loaded: Option<&Loaded>) -> El {
    let words = match loaded {
        Some(Loaded::Gone) => one.name.as_str(),
        _ => "",
    };
    el().center()
        .px(8.0)
        .fill(look.raised)
        .label(one.name.as_str())
        .child(text(words).font(TINY).color(look.muted).truncate())
}

/// Its right-click menu, with "Copy Image".
fn copyable(shown: El, picture: &Picture) -> El {
    match &picture.copyable {
        Some(image) => shown.image_menu(ImageMenu::new(image)),
        None => shown,
    }
}

/// Makes the picture ready for that menu when the pointer or the keys come to it.
fn arm(id: String) -> impl Fn(&mut App, bool, &mut Tx) {
    move |app, on, _| {
        if on && let Some(main) = app.main_mut() {
            main.arm_picture(&id);
        }
    }
}

/// Opens the picture over the window.
fn pressed(one: &Attached, box_: El) -> El {
    let id = one.id.clone();
    box_.key(format!("picture:{}", one.id))
        .role("button")
        .focusable(true)
        .label(format!("Preview {}", one.name))
        .on_hover_change(arm(one.id.clone()))
        .on_focus_change(arm(one.id.clone()))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.preview_picture(&id);
            }
        })
}

/// A press previews it; the button beside saves it.
fn card(look: &Look, file: &Attached) -> El {
    let label = file.label();
    let (id, name) = (file.id.clone(), file.name.clone());
    let face = row()
        .key("preview")
        .role("button")
        .focusable(true)
        .label(format!("Preview {label}"))
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .items_center()
        .radius(10.0)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_attachment(&id, &name);
            }
        })
        .child(
            el().size(36.0, 36.0)
                .radius(8.0)
                .center()
                .fill(look.hover)
                .child(icon(&icons::FILE, 16.0).color(look.muted)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(label).font(BODY).color(look.text).truncate())
                .child(text(file.facts()).font(TINY).color(look.muted)),
        );
    let (id, name, shown) = (file.id.clone(), file.name.clone(), label.to_owned());
    let save = el()
        .key("download")
        .role("button")
        .focusable(true)
        .label(format!("Download {label}"))
        .size(26.0, 26.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            let folder = app.downloads.clone();
            let Some(main) = app.main_mut() else { return };
            match folder {
                Some(folder) => main.download_attachment(folder, &id, &name),
                None => main.notify(
                    Notice::error(format!("Could not download {shown}"))
                        .text("There is no folder for downloads."),
                ),
            }
        })
        .child(icon(&icons::DOWNLOAD, 14.0).color(look.muted));
    row()
        .key(format!("file-card:{}", file.id))
        .w(WIDTH)
        .max_w_full()
        .padding(8.0)
        .gap(4.0)
        .items_center()
        .radius(RADIUS)
        .fill(look.bubble)
        .child(face)
        .child(save)
}

/// The opened picture, over everything. A press or Escape puts it away.
pub fn preview(look: &Look, main: &crate::app::Main) -> Option<El> {
    let (name, picture) = main.previewed()?;
    Some(
        el().key("preview")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .padding(32.0)
            .fill(Color::BLACK.alpha(0.8))
            .role("dialog")
            .label(name)
            .modal(true, |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_preview();
                }
            })
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_preview();
                }
            })
            .child(copyable(
                el().w_full()
                    .h_full()
                    .pixels_fit(&picture.pixels, SurfaceFit::Fit),
                picture,
            ))
            .child(
                el().absolute(12.0, 36.0)
                    .key("close-preview")
                    .size(28.0, 28.0)
                    .radius(8.0)
                    .center()
                    .role("button")
                    .focusable(true)
                    .label("Close preview")
                    .on_press(|app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.close_preview();
                        }
                    })
                    .child(icon(&icons::CLOSE, 16.0).color(look.muted)),
            ),
    )
}
