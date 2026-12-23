//! A page an agent showed, at its place in the answer, and enlarged over the window (the web app's
//! `HtmlRenderFrame` and `HtmlRenderDialog`). It is a picture the server drew: links and hovering
//! in it do nothing.

use rune::{Color, El, Pixels, ScrollSpec, SurfaceFit, Tx, col, el, icon, text};
use talia_native_client::html::{self, Page, Why};

use crate::app::App;
use crate::app::html::{Shot, Size, State};
use crate::icons;
use crate::look::{COLUMN, Look, SMALL};

/// The widest a page is drawn enlarged, as in the web app.
const LARGE: f32 = 1144.0;

/// Tells [`Main`](crate::app::Main) how wide the picture has to be, when the element is laid out.
fn measured(element: El, look: &Look, page: &Page, large: bool, dark: bool) -> El {
    let page = page.clone();
    let background = rgb(look.panel);
    element.on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a window's width and scale"
        )]
        let size = Size {
            width: (rect[2].round().max(0.0) as u32).clamp(html::WIDTHS.0, html::WIDTHS.1),
            scale: (tx.scale().ceil() as u32).clamp(1, 2),
            dark,
            background,
        };
        if rect[2] >= 1.0
            && let Some(main) = app.main_mut()
        {
            main.page_wanted(&page, large, size);
        }
    })
}

fn rgb(colour: Color) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped first"
    )]
    let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u32;
    byte(colour.r) << 16 | byte(colour.g) << 8 | byte(colour.b)
}

/// The picture at the frame's width, as tall as it is.
fn drawn(page: &Page, pixels: &Pixels, size: (u32, u32)) -> El {
    #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
    let ratio = size.0.max(1) as f32 / size.1.max(1) as f32;
    el().key("picture")
        .w_full()
        .aspect_ratio(ratio)
        .role("img")
        .label(page.title.clone())
        .pixels_fit(pixels, SurfaceFit::Fit)
}

/// What stands where the picture will, or why it will not.
fn line(look: &Look, page: &Page, shot: Option<&Shot>, large: bool) -> El {
    let title = &page.title;
    let failed = shot.and_then(|shot| shot.failed);
    let words = match failed {
        None => format!("Loading {title}\u{2026}"),
        Some(Why::NoSuchRoute) => {
            format!("This server cannot draw pages, so {title} is not shown. Update it.")
        }
        Some(Why::Gone) => format!("{title} is not on the server any more."),
        Some(Why::Failed) => format!("Unable to load {title}"),
    };
    let said = text(words).font(SMALL).color(look.muted).wrap();
    let room = col().key("line").w_full().center().gap(8.0).child(said);
    if failed != Some(Why::Failed) {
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
                    main.retry_page(&attachment, large);
                }
            })
            .child(text("Try again").font(SMALL).color(look.text)),
    )
}

/// The row of a page in the conversation.
#[must_use]
pub fn row(look: &Look, page: &Page, state: &State, dark: bool) -> El {
    let shot = state.shot(&page.attachment, false);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the column's width"
    )]
    let room = html::frame_height(page, COLUMN as u32) as f32;
    // Another element in the other theme, so that it is measured, and so asked for, again.
    let frame = col()
        .key(if dark { "page-dark" } else { "page-light" })
        .w_full();
    let frame = measured(frame, look, page, false, dark);
    let frame = match shot.and_then(|shot| shot.drawn.as_ref()) {
        Some(picture) => {
            let large = page.clone();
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
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.enlarge_page(large.clone());
                    }
                })
                .child(icon(&icons::MAXIMIZE, 14.0).color(look.muted));
            // At the far corner, away from where a page begins.
            let corner = rune::row()
                .key("corner")
                .absolute(0.0, 8.0)
                .w_full()
                .px(8.0)
                .justify_end()
                .child(open);
            frame
                .child(drawn(page, &picture.pixels, picture.size))
                .child(corner)
        }
        None => frame.child(line(look, page, shot, false).h(room)),
    };
    col().w_full().pb(12.0).child(frame)
}

/// The enlarged page over the window.
#[must_use]
pub fn dialog(app: &App, main: &crate::app::Main, dark: bool, window: (f32, f32)) -> Option<El> {
    let page = main.enlarged_page()?;
    let look = app.look(dark);
    let shot = main.html.shot(&page.attachment, true);
    let width = (window.0 * 0.92 - 32.0).clamp(1.0, LARGE);
    let height = (window.1 - 140.0).max(120.0);
    let frame = col()
        .key(if dark { "large-dark" } else { "large-light" })
        .w(width);
    let frame = measured(frame, look, page, true, dark);
    let frame = match shot.and_then(|shot| shot.drawn.as_ref()) {
        Some(picture) => frame.child(drawn(page, &picture.pixels, picture.size)),
        None => frame.child(line(look, page, shot, true).h(height.min(400.0))),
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
        .child(close);
    let card = col()
        .key("card")
        .w(width + 32.0)
        .max_h(height)
        .padding(16.0)
        .radius(12.0)
        .fill(look.panel)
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
