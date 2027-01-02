//! A font in the File tab: a sample drawn with it.

use rune::{El, ScrollSpec, SurfaceFit, col, el, text};

use super::again;
use crate::app::Main;
use crate::app::file_tools::Key;
use crate::app::file_tools::font::{SAMPLE, Shown};
use crate::look::{Look, SMALL, TINY};

pub(super) fn view(look: &Look, main: &Main, key: &Key) -> El {
    match main.font_shown(key) {
        Shown::Loading => said(look, "Loading...".to_owned()),
        Shown::Failed(told) => {
            let (of, still) = (key.clone(), key.clone());
            let press = move |main: &mut Main| main.font_again(&of);
            let offers = move |main: &Main| matches!(main.font_shown(&still), Shown::Failed(_));
            let again = again(look, &told, ("font-again", "font"), press, offers);
            said(look, told.words).children(again)
        }
        Shown::Not(why) => {
            let title = text("No preview for this file")
                .font(SMALL)
                .color(look.text);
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
