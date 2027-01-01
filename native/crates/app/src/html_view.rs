//! A page an agent showed, at its place in the answer, and enlarged over the window (the web app's
//! `HtmlRenderFrame` and `HtmlRenderDialog`). This computer draws it (`own_page_view`).

use rune::{Color, El, ScrollSpec, col, el, icon, text};
use talia_native_client::html::Page;
use talia_native_parts::button::{Button, IconButton, Variant};
use talia_native_parts::values;

use crate::app::App;
use crate::app::html::{Place, Spot, State, ZOOM, zoomed_width};
use crate::app::own_page::Failed;
use crate::icons;
use crate::live_html_view;
use crate::look::{Look, SMALL};
use crate::own_page_view::Fit;
use crate::{own_page_view, page_look};

/// The widest a page is drawn enlarged, as in the web app.
const LARGE: f32 = 1144.0;

pub(crate) fn rgb(colour: Color) -> u32 {
    let [r, g, b, _] = page_look::bytes(colour).map(u32::from);
    r << 16 | g << 8 | b
}

fn words(look: &Look, said: String) -> El {
    text(said).font(SMALL).color(look.muted).wrap()
}

/// What stands where a page could not be drawn.
fn failed(look: &Look, page: &Page, why: Failed) -> El {
    let title = &page.title;
    let said = match why {
        Failed::Unread => format!("{title} could not be loaded."),
        Failed::Undrawn => format!("{title} could not be drawn."),
    };
    let attachment = page.attachment.clone();
    let again = Button::new("Try again")
        .variant(Variant::Outline)
        .build(look.paint())
        .key("retry")
        .label(format!("Try loading {title} again"))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.retry_page(&attachment);
            }
        });
    col()
        .key("page-failed")
        .w_full()
        .center()
        .gap(8.0)
        .py(16.0)
        .child(words(look, said))
        .child(again)
}

/// What of a page is not as in a browser, below it.
pub(crate) fn lacks(look: &Look, page: &Page, state: &State) -> Option<El> {
    let why = state.own.lacks(&page.attachment)?;
    let said = format!("Not all of this page can be shown here: {why}.");
    let said = words(look, said);
    Some(col().key("page-lacks").w_full().pt(4.0).child(said))
}

/// The row of a page in the conversation.
#[must_use]
pub fn row(look: &Look, page: &Page, state: &State, spot: Spot, dark: bool) -> El {
    if let Some(why) = state.own.failed(&page.attachment) {
        return col().w_full().pb(12.0).child(failed(look, page, why));
    }
    let room = own_page_view::room(look, page, state, spot);
    let page_here = own_page_view::frame(look, page, spot, state, dark, room, Fit::Place);
    let shown = state.own.get(spot, &page.attachment);
    let is_there = shown.is_some_and(|shown| !shown.strips.is_empty());
    let mut frame = col()
        .key("own-page")
        .w_full()
        .hover_group_pointer()
        .child(page_here);
    if is_there {
        frame = frame.child(enlarge(look, page, spot));
    }
    let lacks = lacks(look, page, state);
    col().w_full().pb(12.0).child(frame).children(lacks)
}

/// "Open full screen", at the far corner, away from where a page begins. It lies over the page, so
/// it is there only while the mouse is.
fn enlarge(look: &Look, page: &Page, spot: Spot) -> El {
    let large = page.clone();
    let pane = spot.pane;
    let open = IconButton::new(&icons::MAXIMIZE, format!("Open {} full screen", page.title))
        .icon_size(14.0)
        .help("Open full screen")
        .build(look.paint())
        .key("enlarge")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.enlarge_page(pane, large.clone());
            }
        });
    // A page has any colour: the button is seen on each by a ground and a line of its own.
    let open = el()
        .key("ground")
        .size(28.0, 28.0)
        .radius(values::CONTROL)
        .fill(look.raised)
        .border(1.0, look.line)
        .group_opacity(0.0, 1.0)
        .child(open);
    rune::row()
        .key("corner")
        .absolute(0.0, 8.0)
        .w_full()
        .px(8.0)
        .justify_end()
        .child(open)
}

fn zoom_button(key: &str, label: &str, shown: &str, on: bool, to: u32) -> El {
    let button = el()
        .key(key.to_owned())
        .h(28.0)
        .min_w(28.0)
        .px(6.0)
        .radius(8.0)
        .center()
        .role("button")
        .label(label.to_owned())
        .child(text(shown.to_owned()).font(SMALL).color(if on {
            Color::WHITE
        } else {
            Color::WHITE.alpha(0.4)
        }));
    if !on {
        return button.disabled(true);
    }
    button.focusable(true).on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.zoom_page(to);
        }
    })
}

/// The enlarged page over the window.
#[must_use]
pub fn dialog(app: &App, main: &crate::app::Main, dark: bool, window: (f32, f32)) -> Option<El> {
    let (page, pane) = main.enlarged_page()?;
    let spot = Spot {
        pane,
        place: Place::Dialog,
    };
    let look = app.look(dark);
    let width = (window.0 * 0.92 - 32.0).clamp(1.0, LARGE);
    let height = (window.1 - 140.0).max(120.0);
    // The page is laid out this wide and drawn `zoom` percent of that.
    let zoom = main.page_zoom();
    #[expect(clippy::cast_precision_loss, reason = "a width and a small percentage")]
    let drawn = zoomed_width(width, zoom) as f32 * zoom as f32 / 100.0;
    let frame = col()
        .key(if dark { "large-dark" } else { "large-light" })
        .w(drawn.min(width));
    let fit = Fit::Card(width, zoom);
    let room = height.min(400.0);
    let frame = match main.html.own.failed(&page.attachment) {
        Some(why) => frame.child(failed(look, page, why)),
        None => {
            let here = own_page_view::frame(look, page, spot, &main.html, dark, room, fit);
            frame.child(here).children(lacks(look, page, &main.html))
        }
    };
    let close = el()
        .key("close-page")
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Close full screen")
        .help("Close full screen")
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_page_dialog();
            }
        })
        .child(icon(&icons::CLOSE, 16.0).color(Color::WHITE));
    let head = rune::row()
        .key("head")
        .w(width + 32.0)
        .gap(12.0)
        .items_center()
        .child(
            text(page.title.clone())
                .font(SMALL)
                .color(Color::WHITE)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(zoom_button(
            "zoom-out",
            "Zoom out",
            "−",
            zoom > ZOOM.0,
            zoom.saturating_sub(ZOOM.2),
        ))
        .child(zoom_button(
            "zoom-reset",
            "Reset zoom",
            &format!("{zoom}%"),
            true,
            100,
        ))
        .child(zoom_button(
            "zoom-in",
            "Zoom in",
            "+",
            zoom < ZOOM.1,
            zoom + ZOOM.2,
        ))
        .child(close);
    let card = col()
        .key(live_html_view::LARGE_SCROLL)
        .w(width + 32.0)
        .max_h(height)
        .padding(16.0)
        .radius(values::CARD)
        .fill(look.panel)
        .items_center()
        .scroll(ScrollSpec::default())
        .child(frame);
    Some(
        col()
            .key("page-dialog")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .gap(8.0)
            .fill(Color::BLACK.alpha(0.8))
            .role("dialog")
            .label(format!("Expanded {} preview", page.title))
            .modal(true, |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_page_dialog();
                }
            })
            .child(head)
            .child(card),
    )
}
