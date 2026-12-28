//! A font in the File tab: a sample drawn with it.

use rune::{El, ScrollSpec, SurfaceFit, col, el, row, text};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::file_tools::Key;
use crate::app::file_tools::font::{SAMPLE, Shown};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY};

pub(super) fn view(look: &Look, main: &Main, key: &Key) -> El {
    match main.font_shown(key) {
        Shown::Loading => said(look, "Loading...".to_owned()),
        Shown::Not(why, again) => {
            let title = text("No preview for this file")
                .font(SMALL)
                .color(look.text);
            let again = again.then(|| {
                let key = key.clone();
                let button = Button::new("Try again")
                    .variant(Variant::Outline)
                    .size(Size::Xs)
                    .build(look.paint())
                    .key("font-again")
                    .on_press(move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.font_again(&key);
                        }
                    });
                row().pt(8.0).child(button)
            });
            col()
                .key("font")
                .grow(1.0)
                .center()
                .px(24.0)
                .gap(4.0)
                .child(title)
                .child(
                    text(format!("{why} Save it to open in another app."))
                        .font(TINY)
                        .color(look.muted)
                        .wrap(),
                )
                .children(again)
        }
        Shown::Sample(pixels) => {
            let (width, height) = SAMPLE;
            let sample = el()
                .role("img")
                .label("Font preview")
                .size(width, height)
                .max_w_full()
                .pixels_fit(pixels, SurfaceFit::Fit);
            col()
                .key("font")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .px(16.0)
                .py(16.0)
                .items_center()
                .child(sample)
        }
    }
}

fn said(look: &Look, words: String) -> El {
    col()
        .key("font")
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}
