//! A picture opened over the window (`ExpandedImageDialog`): a bar with what can be done with it,
//! the picture with the zoom of a file's picture, and tiles of the others.

use rune::{
    Color, CopyImageError, El, FileDialogOptions, Icon, Key, KeyEvent, ScrollSpec, SurfaceFit, Tx,
    col, el, icon, row, text,
};
use talia_native_client::pictures::{self, Named};

use crate::app::drawing::Drawing;
use crate::app::file_tools::Zoomed;
use crate::app::notices::Notice;
use crate::app::viewer::{Open, Origin};
use crate::app::{App, Main};
use crate::attachments;
use crate::look::{Look, SMALL, TINY};
use crate::{draw_view, file_tools_view, icons, pane_view};

const TILE: (f32, f32) = (56.0, 36.0);
const GONE: &str = "Image unavailable. The file may have been moved or deleted.";

/// The viewer, whose presses act in the pane it was opened from.
pub fn view(look: &Look, main: &Main) -> Option<El> {
    let pane = main.viewer()?.pane;
    let drawn = main.with_pane(pane, |main| dialog(look, main))??;
    Some(pane_view::own(pane, drawn))
}

fn dialog(look: &Look, main: &Main) -> Option<El> {
    let open = main.viewer()?;
    let entry = open.entry();
    Some(
        col()
            .key("preview")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .padding(32.0)
            .gap(10.0)
            .fill(Color::BLACK.alpha(0.85))
            .role("dialog")
            .modal(true, |app: &mut App| {
                if let Some(main) = app.main_mut()
                    && !main.escape_drawing()
                {
                    main.close_viewer();
                }
            })
            .on_key_preview(keys)
            // Only a press beside everything closes, and not while a drawing would be lost.
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut()
                    && main.drawing().is_none()
                {
                    main.close_viewer();
                }
            })
            .child(bar(look, main, open))
            .children(snap_shot(look, main, open))
            .child(match &open.drawing {
                Some(drawing) => draw_view::stage(look, open, drawing).key("drawing-stage"),
                None => stage(main, open).key(format!("stage-{}", open.at)),
            })
            .children((open.entries.len() > 1).then(|| strip(look, open)))
            .label(format!("Expanded image preview: {}", entry.name)),
    )
}

/// What a snapshot of the message being written says about itself, whole: it goes to the agent.
fn snap_shot(look: &Look, main: &Main, open: &Open) -> Option<El> {
    let Origin::Draft(bytes) = &open.entry().origin else {
        return None;
    };
    let source = main.draft_source(bytes)?;
    let (app, title) = attachments::named(source);
    let data = match attachments::accessibility_data(source) {
        Some(data) => col()
            .gap(6.0)
            .child(
                col()
                    .key("snap-shot-data")
                    .role("group")
                    .label("Accessibility data")
                    .w_full()
                    .max_h(160.0)
                    .scroll(ScrollSpec::default())
                    .focusable(true)
                    .child(text(data).font(TINY).color(look.muted).wrap()),
            )
            // Upstream keeps what was read when the picture is drawn on; so does this, and says so.
            .child(
                text("Drawing on the picture does not remove anything from this text.")
                    .font(TINY)
                    .color(look.muted)
                    .wrap(),
            ),
        None => col().child(
            text("The app or capture backend did not provide verified accessibility data.")
                .key("snap-shot-no-data")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        ),
    };
    Some(
        col()
            .key("snap-shot-source")
            .w_full()
            .padding(10.0)
            .radius(12.0)
            .fill(look.panel)
            .on_press(|_: &mut App| {})
            .child(text(app).font(SMALL).color(look.text))
            .child(text(title).font(SMALL).color(look.muted).wrap())
            .child(data),
    )
}

fn close(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.close_viewer();
    }
}

/// The arrows go to the next picture, unless they are wanted to look around a large one.
fn keys(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    if main.drawing().is_some() {
        return draw_view::keys(main, event);
    }
    let Some(open) = main.viewer() else {
        return false;
    };
    let large = (open.tile().full.as_ref()).is_some_and(|full| full.shown.overflows());
    let by = match event.key {
        Key::Left => -1,
        Key::Right => 1,
        _ => return false,
    };
    if large || open.entries.len() < 2 || event.mods.cmd || event.mods.alt || event.mods.ctrl {
        return false;
    }
    main.step_picture(by);
    true
}

fn button(look: &Look, key: &'static str, label: &str, sign: &'static Icon) -> El {
    el().key(key)
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
}

fn disabled(one: El) -> El {
    one.aria_disabled(true).opacity(0.4).focusable(false)
}

fn bar(look: &Look, main: &Main, open: &Open) -> El {
    let tile = open.tile();
    let count = (open.entries.len() > 1).then(|| {
        text(format!("{}/{}", open.at + 1, open.entries.len()))
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
    });
    if let Some(drawing) = &open.drawing {
        return drawing_bar(look, open, drawing);
    }
    let draw = open.draft().then(|| {
        let one = button(look, "draw-on-image", "Draw on image", &icons::PENCIL);
        if tile.full.is_none() {
            disabled(one)
        } else {
            one.on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.start_drawing();
                }
            })
        }
    });
    let zoom = (tile.full.as_ref()).map(|full| {
        file_tools_view::zoom_bar(look, &Zoomed::Viewer, &full.shown)
            .shrink()
            .min_w(0.0)
    });
    // Only where there is a message field to add it to: the web app has it in a thread alone.
    let add = (!open.draft() && main.hands_off()).then(|| {
        let one = button(look, "add-to-chat", "Add to chat", &icons::MESSAGE_PLUS);
        if tile.file.is_none() {
            disabled(one)
        } else {
            one.on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.attach_viewed();
                }
            })
        }
    });
    let copy = button(look, "copy-image", "Copy image", &icons::COPY);
    let copy = match tile.full.as_ref() {
        Some(full) => {
            let image = full.image.clone();
            copy.on_press(move |app: &mut App, tx: &mut Tx| {
                let server = app.shown_server().to_owned();
                tx.copy_image_then(&image, move |app: &mut App, copied, _: &mut Tx| {
                    if let Some(main) = app.server_mut(&server) {
                        tell_copied(main, copied);
                    }
                });
            })
        }
        None => disabled(copy),
    };
    let save = button(look, "save-image", "Save image", &icons::DOWNLOAD);
    let save = if tile.file.is_some() {
        save.on_press(|app: &mut App, tx: &mut Tx| ask_where(app, tx))
    } else {
        disabled(save)
    };
    let back = button(look, "close-preview", "Close image preview", &icons::BACK).on_press(close);
    titled(look, open, back)
        .children(count)
        .child(el().grow(1.0))
        .children(zoom)
        .children(draw)
        .children(add)
        .child(copy)
        .child(save)
        .children(elsewhere(look, main, open))
}

/// The bar's start: the way back and what is shown.
fn titled(look: &Look, open: &Open, back: El) -> El {
    let name = open.entry().name.as_str();
    row()
        .key("bar")
        .role("toolbar")
        .label(format!("{name} actions"))
        .w_full()
        .min_h(40.0)
        .px(6.0)
        .gap(6.0)
        .items_center()
        .flex_wrap()
        .radius(12.0)
        .fill(look.panel)
        .on_press(|_: &mut App| {})
        .child(back)
        .child(icon(&icons::PICTURE, 14.0).color(look.muted))
        .child(
            text(name)
                .font(SMALL)
                .color(look.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
}

/// While drawing, the bar holds the tools.
fn drawing_bar(look: &Look, open: &Open, drawing: &Drawing) -> El {
    let back =
        button(look, "close-preview", "Cancel drawing", &icons::BACK).on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.cancel_drawing();
            }
        });
    titled(look, open, back)
        .child(el().grow(1.0))
        .children(draw_view::tools(look, drawing))
}

pub(crate) fn tell_copied(main: &mut Main, copied: Result<(), CopyImageError>) {
    match copied {
        Ok(()) => {
            main.notify(Notice::success("Image copied"));
        }
        Err(error) => {
            main.notify(Notice::error("Could not copy image").text(error.to_string()));
        }
    }
}

fn ask_where(app: &mut App, tx: &mut Tx) {
    let Some((name, bytes)) = app.main().and_then(Main::saved_picture) else {
        return;
    };
    // It was asked for on the server the picture is of, whichever has the keyboard by then.
    let asked = pane_view::Asked::from(app.main());
    let options = FileDialogOptions {
        title: "Save image".to_owned(),
        file_name: Some(name),
        ..FileDialogOptions::default()
    };
    tx.save_file(options, move |app: &mut App, chosen, _: &mut Tx| {
        if let Ok(Some(path)) = chosen {
            asked.there(app, |main| main.save_picture_to(&path, bytes));
        }
    });
}

/// Where else the picture can be looked at: the address it came from, or the file's tab.
fn elsewhere(look: &Look, main: &Main, open: &Open) -> Option<El> {
    let cwd = main.thread_row().map(|row| row.cwd.clone());
    let source = match &open.entry().origin {
        Origin::Named { source, .. } => pictures::named(source, cwd.as_deref()),
        Origin::Viewed { path, .. } => pictures::named(path, cwd.as_deref()),
        Origin::Hosted {
            address: Some(address),
            ..
        } => Named::Web(address.clone()),
        _ => return None,
    };
    match source {
        Named::Web(address) => Some(
            button(look, "open-original", "Open original", &icons::EXTERNAL).on_press(
                move |app: &mut App, tx: &mut Tx| {
                    if tx.open_url(&address).is_err()
                        && let Some(main) = app.main_mut()
                    {
                        main.notify(Notice::error("Could not open link"));
                    }
                },
            ),
        ),
        Named::File { path, .. } => {
            let cwd = cwd?;
            let inside = path.strip_prefix(cwd.trim_end_matches('/'))?;
            let href = inside.strip_prefix('/')?.to_owned();
            Some(
                button(look, "open-file", "Open in file viewer", &icons::EXTERNAL).on_press(
                    move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.close_viewer();
                            main.open_link(&href.replace('%', "%25").replace('#', "%23"));
                        }
                    },
                ),
            )
        }
        Named::Data(_) | Named::Blocked => None,
    }
}

fn said(words: &str) -> El {
    col()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .child(text(words).font(SMALL).color(Color::WHITE).wrap())
}

fn stage(main: &Main, open: &Open) -> El {
    let tile = open.tile();
    match &tile.full {
        Some(full) => col().grow(1.0).min_h(0.0).child(file_tools_view::drawn(
            Zoomed::Viewer,
            &open.entry().name,
            &full.shown,
        )),
        None if tile.failed() => said(match &open.entry().origin {
            Origin::Named { source, .. } => {
                let cwd = main.thread_row().map(|row| row.cwd.as_str());
                if matches!(pictures::named(source, cwd), Named::Web(_)) {
                    "This image could not be loaded."
                } else {
                    GONE
                }
            }
            _ => GONE,
        })
        .role("alert"),
        None => said("Loading image\u{2026}").role("status"),
    }
}

fn strip(look: &Look, open: &Open) -> El {
    let count = open.entries.len();
    let tiles = open.entries.iter().enumerate().map(|(index, entry)| {
        let shown = index == open.at;
        let one = el()
            .key(format!("tile-{index}"))
            .role("tab")
            .focusable(true)
            .checked(shown)
            .label(format!("{} ({}/{count})", entry.name, index + 1))
            .size(TILE.0, TILE.1)
            .min_w(TILE.0)
            .radius(8.0)
            .center()
            .fill(look.raised)
            .border(2.0, if shown { look.link } else { look.line })
            .opacity(if shown { 1.0 } else { 0.7 })
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.look_at(index);
                }
            });
        match &open.tiles[index].thumbnail {
            Some(pixels) => one.clip_rounded(8.0).pixels_fit(pixels, SurfaceFit::Fill),
            None => one.child(icon(&icons::PICTURE, 14.0).color(look.muted)),
        }
    });
    row()
        .key("tiles")
        .role("tablist")
        .label(if open.draft() {
            "Media in this message"
        } else {
            "Media in this thread"
        })
        .w_full()
        .h(TILE.1 + 8.0)
        .padding(2.0)
        .gap(8.0)
        .justify_center()
        .scroll_x()
        .on_press(|_: &mut App| {})
        .children(tiles)
}
