//! What can be done with an open file: editing, rendered forms, finding, comments, downloading: what is drawn.

use rune::{El, MagnifyEvent, ScrollSpec, SurfaceFit, Tx, col, el, icon, row, text};
use rune_kit::Markdown;
use talia_native_client::file_tools::{self, Form, markdown};

use crate::app::conversation::Opened;
use crate::app::file_tools::{MAX_ZOOM, MIN_ZOOM, Picture, Shown, Zoomed};
use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::diff_stat::grouped;
use crate::look::{Look, SMALL, TINY};
use crate::{code_blocks_view, icons};

/// The room a picture is fitted into.
const AREA: &str = "picture-area";

/// What stands behind the path in the head of the File tab: the choice between the rendered form
/// and the source.
pub fn head(look: &Look, main: &Main, path: &str) -> Vec<El> {
    if file_tools::form(path) != Form::Markdown {
        return Vec::new();
    }
    vec![views(
        look,
        path,
        main.renders_markdown(path),
        ["Show rendered markdown", "Show markdown source"],
    )]
}

/// The two ways of looking at a file, one of which is on.
fn views(look: &Look, path: &str, rendered: bool, labels: [&'static str; 2]) -> El {
    let choice = |id: &'static str, words: &'static str, label: &'static str, on: bool| {
        let path = path.to_owned();
        let one = row()
            .key(id)
            .role("button")
            .focusable(true)
            .label(label)
            .checked(on)
            .h(22.0)
            .px(8.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.set_markdown_rendered(&path, id == "view-rendered");
                }
            })
            .child(
                text(words)
                    .font(TINY)
                    .color(if on { look.text } else { look.muted }),
            );
        if on { one.fill(look.hover) } else { one }
    };
    let [show, source] = labels;
    row()
        .key("file-view")
        .role("group")
        .label("File view")
        .gap(2.0)
        .child(choice("view-rendered", "Preview", show, rendered))
        .child(choice("view-source", "Source", source, !rendered))
}

/// What the File tab holds when it is not the listing of the file's lines.
pub fn body(app: &App, main: &Main, path: &str, dark: bool) -> Option<El> {
    let look = app.look(dark);
    match file_tools::form(path) {
        Form::Picture => Some(picture(look, main, path)),
        Form::Markdown if main.renders_markdown(path) => match main.opened_file(path)? {
            Opened::Ready {
                text, truncated, ..
            } => Some(rendered(look, main, path, text, *truncated)),
            _ => None,
        },
        _ => None,
    }
}

fn said(look: &Look, words: &str) -> El {
    col()
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn picture(look: &Look, main: &Main, path: &str) -> El {
    match main.file_picture(path) {
        Some(Picture::Ready(shown)) => col()
            .grow(1.0)
            .min_h(0.0)
            .child(zoom_bar(look, &Zoomed::File(path.to_owned()), shown))
            .child(drawn(Zoomed::File(path.to_owned()), path, shown)),
        Some(Picture::Failed) => said(look, "Unable to load image."),
        _ => said(look, "Loading image\u{2026}"),
    }
}

/// The picture's own size, and how large it is shown.
pub(crate) fn zoom_bar(look: &Look, of: &Zoomed, shown: &Shown) -> El {
    let (width, height) = shown.natural;
    let scale = shown.scale();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "sizes and shares of pictures"
    )]
    let (width, height, percent) = (width as u64, height as u64, (scale * 100.0).round() as u64);
    let size = format!("{} \u{d7} {}", grouped(width), grouped(height));
    let button = |id: &'static str,
                  label: &'static str,
                  sign: El,
                  on: bool,
                  disabled: bool,
                  act: fn(&mut Main, &Zoomed)| {
        let of = of.clone();
        let one = el()
            .key(id)
            .role("button")
            .label(label)
            .checked(on)
            .size(24.0, 24.0)
            .radius(6.0)
            .center()
            .child(sign);
        if disabled {
            return one.aria_disabled(true).opacity(0.4);
        }
        let one = if on { one.fill(look.hover) } else { one };
        one.focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    act(main, &of);
                }
            })
    };
    let sign = |of| icon(of, 14.0).color(look.muted);
    let actual = text("1:1").font(TINY).color(look.muted);
    row()
        .key("zoom")
        .h(36.0)
        .px(12.0)
        .gap(4.0)
        .items_center()
        .child(text(size).font(TINY).color(look.muted).grow(1.0).truncate())
        .child(button(
            "zoom-out",
            "Zoom out",
            sign(&icons::MINUS),
            false,
            scale <= MIN_ZOOM,
            |main, of| main.zoom_picture(of, 1.0 / 1.25),
        ))
        .child(
            row()
                .w(44.0)
                .justify_center()
                .child(text(format!("{percent}%")).font(TINY).color(look.muted)),
        )
        .child(button(
            "zoom-in",
            "Zoom in",
            sign(&icons::PLUS),
            false,
            scale >= MAX_ZOOM,
            |main, of| main.zoom_picture(of, 1.25),
        ))
        .child(button(
            "zoom-fit",
            "Fit image",
            sign(&icons::SCAN),
            shown.zoom.is_none(),
            false,
            |main, of| main.set_picture_zoom(of, None),
        ))
        .child(button(
            "zoom-actual",
            "Actual image size",
            actual,
            shown.zoom == Some(1.0),
            false,
            |main, of| main.set_picture_zoom(of, Some(1.0)),
        ))
}

/// The picture in the middle of a room that scrolls both ways when it is larger.
pub(crate) fn drawn(of: Zoomed, label: &str, shown: &Shown) -> El {
    let (width, height) = shown.natural;
    let scale = shown.scale();
    let (measured, pinched) = (of.clone(), of);
    let picture = el()
        .key("picture")
        .role("img")
        .label(label)
        .size(width * scale, height * scale)
        .pixels_fit(&shown.pixels, SurfaceFit::Fill);
    col()
        .key(AREA)
        .grow(1.0)
        .min_h(0.0)
        .scroll_xy()
        .on_layout(move |app: &mut App, [_, _, width, height]| {
            if let Some(main) = app.main_mut() {
                main.picture_area(&measured, width, height);
            }
        })
        .on_magnify(move |app: &mut App, event: MagnifyEvent, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.zoom_picture(&pinched, 1.0 + event.delta);
            }
            true
        })
        .child(
            col()
                .min_w(width * scale + 32.0)
                .w_full()
                .min_h(height * scale + 32.0)
                .grow(1.0)
                .center()
                .padding(16.0)
                .child(picture),
        )
}

/// A Markdown file as a page.
fn rendered(look: &Look, main: &Main, path: &str, words: &str, truncated: bool) -> El {
    let key = format!("file-markdown:{path}");
    let words = markdown::masked(words);
    let from = path.to_owned();
    let pictures = main.page_pictures(path, &words);
    let page = Markdown::new(&*words)
        .key(key.clone())
        .style(look.markdown.clone())
        .selectable(true)
        .images(move |src| pictures.get(src).cloned())
        .on_link_tx(move |app: &mut App, url: &str, tx: &mut Tx| {
            let web = url.starts_with("http://") || url.starts_with("https://");
            let opened = web && tx.open_url(url).is_ok();
            if let (false, Some(main)) = (opened, app.main_mut())
                && (web || !main.open_file_link(url, &from))
            {
                main.notify(Notice::error("This link cannot be opened here").text(url));
            }
        });
    let page = code_blocks_view::frames(page, look, &key, &words, false, &main.code_blocks)
        .build(&look.kit);
    let note = truncated.then(|| {
        text("The file is large. Only its beginning is shown.")
            .font(TINY)
            .color(look.muted)
    });
    col()
        .key("rendered")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(col().px(16.0).py(8.0).gap(8.0).children(note).child(page))
}
