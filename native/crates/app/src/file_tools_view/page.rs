//! An HTML file as the page it is, which this computer draws.

use rune::{El, ScrollSpec, col, el, row, text};
use talia_native_client::html::Page;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::file_tools::At;
use crate::app::html::{Place, Spot};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};
use crate::own_page_view::Fit;
use crate::web_engine::tab::{Tabs, Unfit};
use crate::{browser_here_view, html_view, own_page_view};

/// How tall a page stands before it is laid out.
const ROOM: f32 = 400.0;

pub(super) fn view(look: &Look, main: &Main, path: &str, dark: bool) -> El {
    match main.file_page(path) {
        Some(At::Page(name)) if main.html.own.failed(name).is_some() => {
            let words = "This file could not be drawn.";
            col()
                .key("file-page")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(said(look, words, None, Some("Try again")))
                .children(boxless(look, main))
        }
        Some(At::Page(name)) => {
            let spot = Spot {
                pane: main.pane(),
                place: Place::File,
            };
            let page = Page {
                attachment: name.clone(),
                title: path.rsplit('/').next().unwrap_or(path).to_owned(),
                height: 0,
                heights: Vec::new(),
                thread: String::new(),
            };
            let drawn = own_page_view::frame(look, &page, spot, &main.html, dark, ROOM, Fit::Place);
            let room = col()
                .key("file-page-room")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(drawn);
            let lacks = html_view::lacks(look, &page, &main.html);
            col()
                .key("file-page")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(room)
                .children(lacks.map(|lacks| lacks.px(12.0).pb(8.0)))
                .children(boxless(look, main))
        }
        Some(At::Web) => {
            let place = el()
                .key(crate::web_engine::KEY)
                .role("document")
                .label("Preview")
                .w_full()
                .grow(1.0)
                .min_h(0.0);
            match main.file_web() {
                Some(web) => web.draw(place),
                None => place,
            }
        }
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

/// That the app draws the page itself on a computer whose web engine has no sandbox. Why, and what the person can do, when
/// they want to know: it is under every page, and that takes half of a low window.
fn boxless(look: &Look, main: &Main) -> Option<El> {
    let tabs = main.tabs_run_here();
    if matches!(&tabs, Tabs::Not(unfit) if !unfit.is_boxless) {
        return None;
    }
    let is_open = main.tells_page();
    let words = |unfit: &Unfit| {
        let why = &unfit.why;
        format!(
            "This computer's web engine would run it only inside a sandbox, which keeps it away from \
             your files. {why}"
        )
    };
    let more = browser_here_view::boxless(look, &tabs, words)?;
    let toggle = Button::new(if is_open { "Show less" } else { "What to do" })
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .expanded(is_open)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_tells_page();
            }
        })
        .key("file-page-why");
    let words = "talia draws this page itself: no internet, and some scripts may not work.";
    let words = text(words).font(SMALL).color(look.text);
    let line = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(words.shrink().min_w(0.0).wrap())
        .child(toggle);
    let note = col()
        .key("file-page-boxless")
        .role("status")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0);
    Some(note.child(line).children(is_open.then_some(more)))
}

/// Words in the middle of the room for the page.
fn said(look: &Look, words: &'static str, why: Option<&str>, again: Option<&'static str>) -> El {
    let why = why.map(|why| text(why.to_owned()).font(SMALL).color(look.muted).wrap());
    let again = again.map(|words| {
        let button = Button::new(words)
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.draw_file_page_again();
                }
            })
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
