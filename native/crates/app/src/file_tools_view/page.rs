//! An HTML file as the page it is, which the server's browser draws.

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::browser::Tab;

use crate::app::file_tools::At;
use crate::app::{App, Main};
use crate::browser_view;
use crate::look::{Look, SMALL, TINY, TITLE};

/// What stands in the head where the server has no browser.
pub(super) fn unsupported(look: &Look) -> El {
    text("Source only: the server has no browser")
        .key("file-page-unsupported")
        .font(TINY)
        .color(look.muted)
}

pub(super) fn view(look: &Look, main: &Main, path: &str, can_save: bool) -> El {
    match main.file_page(path) {
        Some(At::Tab(tab)) => match main.browser_tab(tab) {
            // The browser's own words are about a development server.
            Some(Tab {
                failure: Some(failure),
                ..
            }) => said(
                look,
                "This file is unavailable.",
                Some(&failure.description),
                Some("Try again"),
            ),
            // A page that went to an empty one has nothing to go back with.
            Some(tab) if !tab.url.is_empty() => {
                let live = main.page.live.as_ref().filter(|live| live.tab == tab.id);
                col()
                    .key("file-page")
                    .grow(1.0)
                    .min_h(0.0)
                    .child(browser_view::page(look, main, tab, live, can_save))
            }
            _ => said(look, "The preview was closed.", None, Some("Open it again")),
        },
        Some(At::Failed(why)) => said(
            look,
            "This file is unavailable.",
            Some(why),
            Some("Try again"),
        ),
        Some(At::Opening) => said(look, "Opening the preview…", None, None),
        None => {
            let editing = main.editing(path);
            let waits = editing.is_some_and(|one| one.is_unsaved() || one.is_writing());
            let words = if waits {
                "The page is drawn once the file is saved."
            } else {
                "Opening the preview…"
            };
            said(look, words, None, None)
        }
    }
}

/// Words in the middle of the room for the page.
fn said(look: &Look, words: &'static str, why: Option<&str>, again: Option<&'static str>) -> El {
    let why = why.map(|why| text(why.to_owned()).font(SMALL).color(look.muted).wrap());
    let again = again.map(|words| {
        let button = Button::new(words)
            .variant(ButtonVariant::Neutral)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.draw_file_page_again();
                }
            })
            .build(&look.kit)
            .key("file-page-again");
        row().child(button)
    });
    col()
        .key("file-page-words")
        .role("status")
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(8.0)
        .px(24.0)
        .child(text(words).font(TITLE).color(look.text).wrap())
        .children(why)
        .children(again)
}
