//! The pictures and files of a sent message, above its words and at the same side, as in the web
//! app (`TimelineUserMessageRow`).

use std::collections::HashMap;

use rune::{Color, El, SurfaceFit, col, el, icon, row, text};
use talia_native_client::attached::{Attached, bytes};

use crate::app::App;
use crate::app::conversation::Loaded;
use crate::icons;
use crate::look::{BODY, Look, TINY};

/// The box several pictures share, and a file's card.
const WIDTH: f32 = 256.0;
const LONE_HEIGHT: f32 = 192.0;
const LONE_SIDE: f32 = 24.0;
const RADIUS: f32 = 16.0;

/// The pictures, then the cards of the files.
pub fn above(look: &Look, attached: &[Attached], loaded: &HashMap<String, Loaded>) -> Vec<El> {
    let (pictures, files): (Vec<_>, Vec<_>) = attached.iter().partition(|one| one.picture);
    let shown = match pictures.as_slice() {
        [] => None,
        [one] => Some(lone(look, one, loaded.get(&one.id))),
        many => Some(shared(look, many, loaded)),
    };
    shown
        .into_iter()
        .chain(files.iter().map(|file| card(look, file)))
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
    pressed(one, el())
        .w(shown_width)
        .max_w_full()
        .aspect_ratio(shown_width / shown_height)
        .radius(RADIUS)
        .border(1.0, look.line)
        .pixels_fit(&picture.pixels, SurfaceFit::Fit)
}

/// Several share one rounded shape, split by hairlines.
fn shared(look: &Look, many: &[&Attached], loaded: &HashMap<String, Loaded>) -> El {
    let tile = |one: &Attached| match loaded.get(&one.id) {
        Some(Loaded::Ready(picture)) => {
            pressed(one, el()).pixels_fit(&picture.pixels, SurfaceFit::Fill)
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

/// Opens the picture over the window.
fn pressed(one: &Attached, box_: El) -> El {
    let id = one.id.clone();
    box_.key(format!("picture:{}", one.id))
        .role("button")
        .focusable(true)
        .label(format!("Preview {}", one.name))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.preview_picture(&id);
            }
        })
}

fn card(look: &Look, file: &Attached) -> El {
    row()
        .w(WIDTH)
        .max_w_full()
        .px(8.0)
        .py(8.0)
        .gap(12.0)
        .items_center()
        .radius(RADIUS)
        .fill(look.bubble)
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
                .child(
                    text(file.name.as_str())
                        .font(BODY)
                        .color(look.text)
                        .truncate(),
                )
                .child(text(bytes(file.size)).font(TINY).color(look.muted)),
        )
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
            .px(32.0)
            .py(32.0)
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
            .child(
                el().w_full()
                    .h_full()
                    .pixels_fit(&picture.pixels, SurfaceFit::Fit),
            )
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
