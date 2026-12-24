//! A page an agent showed, at its place in the answer, and enlarged over the window (the web app's
//! `HtmlRenderFrame` and `HtmlRenderDialog`). This computer draws it (`own_page_view`); a page it
//! cannot draw is a picture the server made.

use rune::{Color, El, ScrollSpec, SurfaceFit, Tx, col, el, icon, text};
use talia_native_client::html::{self, Page, Why};

use crate::app::App;
use crate::app::html::{Drawn, Place, Size, Spot, State, ZOOM, zoomed_width};
use crate::icons;
use crate::live_html_view;
use crate::look::{Look, SMALL};
use crate::{own_page_view, page_look};

/// The widest a page is drawn enlarged, as in the web app.
const LARGE: f32 = 1144.0;

/// Tells [`Main`](crate::app::Main) how wide the picture has to be, when the element is laid out.
fn measured(
    element: El,
    look: &Look,
    page: &Page,
    spot: Spot,
    dark: bool,
    zoomed: Option<(f32, u32)>,
) -> El {
    let page = page.clone();
    let background = rgb(look.panel);
    element.on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a window's width and scale"
        )]
        // The large view's element is as wide as the page is drawn, not as it is laid out.
        let (width, zoom) = match zoomed {
            Some((card, zoom)) => (zoomed_width(card, zoom), zoom.max(100)),
            None => (
                (rect[2].round().max(0.0) as u32).clamp(html::WIDTHS.0, html::WIDTHS.1),
                100,
            ),
        };
        let size = Size {
            width,
            scale: ((tx.scale() * zoom as f32 / 100.0).ceil() as u32).clamp(1, 2),
            dark,
            background,
        };
        if rect[2] >= 1.0
            && let Some(main) = app.main_mut()
        {
            main.page_sized(spot, &page, size);
        }
    })
}

/// Tells [`Main`](crate::app::Main) when a strip comes onto the screen, which is when its picture
/// is asked for, and when it leaves it or is not there any more. The slot stays while what is in
/// it changes.
fn seen(element: El, page: &Page, spot: Spot, strip: u32) -> El {
    let page = page.clone();
    let attachment = page.attachment.clone();
    col()
        .key(format!("slot-{strip}"))
        .w_full()
        .child(element)
        .on_visible(move |app: &mut App, on: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.page_seen(spot, &page, strip, on);
            }
        })
        .on_unmount(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.page_gone(spot, &attachment, strip);
            }
        })
}

pub(crate) fn rgb(colour: Color) -> u32 {
    let [r, g, b, _] = page_look::bytes(colour).map(u32::from);
    r << 16 | g << 8 | b
}

/// The picture at the frame's width, as tall as it is.
fn drawn(page: &Page, strip: u32, picture: &Drawn) -> El {
    #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
    let ratio = picture.size.0.max(1) as f32 / picture.size.1.max(1) as f32;
    let label = if strip == 0 {
        page.title.clone()
    } else {
        format!("{}, part {}", page.title, strip + 1)
    };
    el().key(format!("strip-{strip}"))
        .w_full()
        .aspect_ratio(ratio)
        .role("img")
        .label(label)
        .pixels_fit(&picture.pixels, SurfaceFit::Fit)
}

/// What stands where the picture will, or why it will not.
fn line(look: &Look, page: &Page, failed: Option<&Why>, spot: Spot, strip: u32) -> El {
    let title = &page.title;
    let words = match failed {
        None | Some(Why::Ended) => format!("Loading {title}\u{2026}"),
        Some(Why::NoSuchRoute) => {
            format!("This server cannot draw pages, so {title} is not shown. Update it.")
        }
        Some(Why::Gone) => format!("{title} is not on the server any more."),
        Some(Why::Said(words)) => words.clone(),
        Some(Why::Failed) => format!("Unable to load {title}"),
    };
    let said = text(words).font(SMALL).color(look.muted).wrap();
    let room = col()
        .key(format!("wait-{strip}"))
        .w_full()
        .center()
        .gap(8.0)
        .child(said);
    if !matches!(failed, Some(Why::Failed | Why::Said(_))) {
        return room;
    }
    let attachment = page.attachment.clone();
    room.child(
        el().key("retry")
            .role("button")
            .focusable(true)
            .label(format!("Try loading {title} again"))
            .px(10.0)
            .h(28.0)
            .radius(8.0)
            .border(1.0, look.line)
            .center()
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.retry_page(spot, &attachment, strip);
                }
            })
            .child(text("Try again").font(SMALL).color(look.text)),
    )
}

/// The pictures of a page under one another, with room for those that are not here. `room` is the
/// height while the page's is not known.
fn strips(look: &Look, page: &Page, spot: Spot, state: &State, room: f32) -> Vec<El> {
    let Some(stack) = state.stack(spot, &page.attachment) else {
        let wait = line(look, page, None, spot, 0).h(room);
        return vec![seen(wait, page, spot, 0)];
    };
    let mut rows: Vec<El> = (0..)
        .zip(&stack.strips)
        .map(|(strip, one)| {
            let element = match (one.drawn, one.height) {
                (Some(picture), _) => drawn(page, strip, picture),
                (None, Some(height)) => {
                    #[expect(clippy::cast_precision_loss, reason = "a width and a height")]
                    let ratio = stack.width as f32 / height.max(1) as f32;
                    line(look, page, one.failed, spot, strip).aspect_ratio(ratio)
                }
                (None, None) => line(look, page, one.failed, spot, strip).h(room),
            };
            seen(element, page, spot, strip)
        })
        .collect();
    if stack.cut {
        let words = "The page goes on below this. The rest is not shown here.";
        let said = text(words).font(SMALL).color(look.muted).wrap();
        rows.push(col().key("cut").w_full().center().py(8.0).child(said));
    }
    rows
}

/// The row of a page in the conversation.
#[must_use]
pub fn row(look: &Look, page: &Page, state: &State, spot: Spot, dark: bool) -> El {
    if state.own.draws(&page.attachment) {
        let room = own_page_view::room(look, page, state);
        let frame = own_page_view::frame(look, page, spot, state, dark, room, None);
        let shown = state.own.get(spot, &page.attachment);
        let is_there = shown.is_some_and(|shown| !shown.strips.is_empty());
        let frame = col()
            .key("own-page")
            .w_full()
            .hover_group_pointer()
            .child(frame);
        return col().w_full().pb(12.0).child(if is_there {
            frame.child(enlarge(look, page, spot))
        } else {
            frame
        });
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the column's width"
    )]
    let room = html::frame_height(page, look.column as u32) as f32;
    // Another element in the other theme, so that it is measured, and so asked for, again.
    let frame = col()
        .key(if dark { "page-dark" } else { "page-light" })
        .hover_group_pointer()
        .w_full();
    let mut frame = measured(frame, look, page, spot, dark, None)
        .children(strips(look, page, spot, state, room));
    frame = live_html_view::wire(frame, look, page, spot, state);
    let came = state
        .stack(spot, &page.attachment)
        .is_some_and(|stack| stack.strips.iter().any(|one| one.drawn.is_some()));
    if came {
        frame = frame.child(enlarge(look, page, spot));
    }
    col().w_full().pb(12.0).child(frame)
}

/// "Open full screen", at the far corner, away from where a page begins. It lies over the page, so
/// it is there only while the mouse is.
fn enlarge(look: &Look, page: &Page, spot: Spot) -> El {
    let large = page.clone();
    let pane = spot.pane;
    let open = el()
        .key("enlarge")
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .fill(look.raised)
        .border(1.0, look.line)
        .role("button")
        .focusable(true)
        .label(format!("Open {} full screen", page.title))
        .help("Open full screen")
        .group_opacity(0.0, 1.0)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.enlarge_page(pane, large.clone());
            }
        })
        .child(icon(&icons::MAXIMIZE, 14.0).color(look.muted));
    rune::row()
        .key("corner")
        .absolute(0.0, 8.0)
        .w_full()
        .px(8.0)
        .justify_end()
        .child(open)
}

fn zoom_button(key: &str, label: &str, shown: &str, on: bool, card: f32, to: u32) -> El {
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
            main.zoom_page(to, card);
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
    let zoomed = Some((width, zoom));
    let room = height.min(400.0);
    let frame = if main.html.own.draws(&page.attachment) {
        let page = own_page_view::frame(look, page, spot, &main.html, dark, room, zoomed);
        frame.child(page)
    } else {
        let strips = strips(look, page, spot, &main.html, room);
        let frame = measured(frame, look, page, spot, dark, zoomed).children(strips);
        live_html_view::wire(frame, look, page, spot, &main.html)
    };
    let close = el()
        .key("close-page")
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Close full screen")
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
            width,
            zoom.saturating_sub(ZOOM.2),
        ))
        .child(zoom_button(
            "zoom-reset",
            "Reset zoom",
            &format!("{zoom}%"),
            true,
            width,
            100,
        ))
        .child(zoom_button(
            "zoom-in",
            "Zoom in",
            "+",
            zoom < ZOOM.1,
            width,
            zoom + ZOOM.2,
        ))
        .child(close);
    let card = col()
        .key(live_html_view::LARGE_SCROLL)
        .w(width + 32.0)
        .max_h(height)
        .padding(16.0)
        .radius(12.0)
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
