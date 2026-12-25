//! A picture or a diagram opened over the window (`ExpandedImageDialog`): a bar with what can be
//! done with it, as wide as the picture under it, and tiles of the others.

use rune::{
    ClipboardContent, ClipboardImage, Color, CopyImageError, Cursor, Drag, El, FileDialogOptions,
    Icon, Key, KeyEvent, MagnifyEvent, Phase, ScrollPos, ScrollSpec, SurfaceFit, Tx, col, el, icon,
    row, text,
};
use talia_native_client::pictures::{self, Named};

use crate::app::drawing::Drawing;
use crate::app::notices::Notice;
use crate::app::viewer::{AREA, Drawn, Open, Origin, Room, STILL, Zoom};
use crate::app::{App, Main};
use crate::attachments;
use crate::dialogs;
use crate::diff_stat::grouped;
use crate::look::{Look, SMALL, TINY};
use crate::{code_blocks_view, draw_view, icons, pane_view};

const TILE: (f32, f32) = (56.0, 36.0);
/// The least width of the bar, and the size of what stands for a picture that is not there.
const BAR: f32 = 576.0;
const STATE: (f32, f32) = (512.0, 192.0);
/// The diagram that is drawn aside to be copied.
const COPIED: &str = "diagram-picture";
const GONE: &str = "Image unavailable. The file may have been moved or deleted.";

/// The viewer, whose presses act in the pane it was opened from.
pub fn view(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let pane = main.viewer()?.pane;
    let drawn = main.with_pane(pane, |main| dialog(look, main, window))??;
    Some(pane_view::own(pane, drawn))
}

fn dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let open = main.viewer()?;
    let entry = open.entry();
    let room = Room::of(window);
    let drawn = open.drawn(room);
    let frame = drawn.map_or(STATE.0.min(room.wide), |drawn| drawn.frame[0]);
    let wide = frame.max(BAR.min(room.wide));
    let copied = match &entry.origin {
        Origin::Diagram { source, .. } => code_blocks_view::diagram(look, source, 1.0),
        _ => None,
    };
    Some(
        col()
            .key("preview")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .fill(Color::BLACK.alpha(0.85))
            .role("dialog")
            .on_layout_tx(move |app: &mut App, _, tx: &mut Tx| {
                tx.live_only();
                if let Some(main) = app.main_mut() {
                    main.viewed_in(room);
                }
            })
            .modal(true, |app: &mut App| {
                if let Some(main) = app.main_mut()
                    && !main.escape_drawing()
                {
                    main.close_viewer();
                }
            })
            .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
                keys(app, event, room, tx)
            })
            // Only a press beside everything closes, and not while a drawing would be lost.
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut()
                    && main.drawing().is_none()
                {
                    main.close_viewer();
                }
            })
            .child(
                col()
                    .key("viewer")
                    // Not a button (a press gives a plain group that role): its press only keeps
                    // the one beside everything from closing.
                    .role("region")
                    .gap(10.0)
                    .items_center()
                    .on_press(|_: &mut App| {})
                    .child(match &open.drawing {
                        // The tools may be wider than the picture, up to the window's width.
                        Some(drawing) => drawing_bar(look, open, drawing)
                            .min_w(wide)
                            .max_w(window.0 * 0.92),
                        None => bar(look, main, open, drawn, room, window.0 >= 640.0).w(wide),
                    })
                    .children(snap_shot(look, main, open).map(|said| said.w(wide)))
                    .child(match (&open.drawing, drawn) {
                        (Some(drawing), Some(drawn)) => col()
                            .key("drawing-stage")
                            .size(drawn.frame[0], drawn.frame[1])
                            .child(draw_view::stage(look, open, drawing)),
                        _ => stage(look, main, open, drawn, room).key(format!("stage-{}", open.at)),
                    })
                    .children((open.entries.len() > 1).then(|| strip(look, open).w(wide))),
            )
            .children(copied.map(|one| one.key(COPIED).absolute(-20_000.0, 0.0).a11y_hidden()))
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

/// The arrows move an enlarged picture, and go to the next one where there is nothing to move.
fn keys(app: &mut App, event: &KeyEvent, room: Room, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    if main.drawing().is_some() {
        return draw_view::keys(main, event);
    }
    let Some(open) = main.viewer() else {
        return false;
    };
    let many = open.entries.len() > 1;
    let by = match event.key {
        Key::Left => [-1.0, 0.0],
        Key::Right => [1.0, 0.0],
        Key::Up => [0.0, -1.0],
        Key::Down => [0.0, 1.0],
        _ => return false,
    };
    if event.mods.cmd || event.mods.alt || event.mods.ctrl {
        return false;
    }
    if main.step_viewed(room, by, tx) {
        return true;
    }
    if !many || by[0] == 0.0 {
        return false;
    }
    main.step_picture(if by[0] < 0.0 { -1 } else { 1 });
    true
}

/// The keys of the picture itself.
fn zoom_keys(app: &mut App, event: &KeyEvent, room: Room, tx: &mut Tx) -> bool {
    if event.mods.cmd || event.mods.alt || event.mods.ctrl {
        return false;
    }
    let how = match &event.key {
        Key::Enter => Zoom::Press,
        Key::Text(typed) => match typed.as_str() {
            " " => Zoom::Press,
            "+" | "=" => Zoom::In,
            "-" => Zoom::Out,
            "0" => Zoom::Fit,
            _ => return false,
        },
        _ => return false,
    };
    // A held key does not go to and fro.
    let held = matches!(how, Zoom::Press) && tx.key_repeat();
    if let Some(main) = app.main_mut().filter(|_| !held) {
        main.zoom_viewed(room, how, None, tx);
    }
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

/// The size in the bar: smaller, back to fitted, larger, and the picture's own.
fn zoom_well(look: &Look, drawn: Drawn, room: Room) -> El {
    let one = |key: &'static str, label: String, sign: El, on: bool, how: Zoom| {
        let one = el()
            .key(key)
            .role("button")
            .focusable(true)
            .label(label.as_str())
            .help(label)
            .h(24.0)
            .min_w(24.0)
            .px(5.0)
            .radius(6.0)
            .center()
            .child(sign);
        // It keeps the keyboard at its end: the arrows still go through the pictures.
        if !on {
            return one
                .aria_disabled(true)
                .opacity(0.4)
                .on_press(|_: &mut App| {});
        }
        one.hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.zoom_viewed(room, how, None, tx);
                }
            })
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "shares of pictures"
    )]
    let percent = format!("{}%", (drawn.scale * 100.0).round() as u64);
    let words = |words: &str| {
        text(words)
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
    };
    let sign = |of| icon(of, 12.0).color(look.muted);
    let (closer, back) = (drawn.can_zoom_in(), drawn.can_zoom_out());
    // Offered for a picture that is larger than the room.
    let own = drawn.zoom / drawn.scale > 1.0;
    row()
        .key("zoom")
        .h(28.0)
        .px(2.0)
        .items_center()
        .radius(8.0)
        .fill(look.strip)
        .child(one(
            "zoom-out",
            "Zoom out".to_owned(),
            sign(&icons::MINUS),
            back,
            Zoom::Out,
        ))
        .child(one(
            "zoom-fit",
            format!("Zoom {percent}, reset to fit"),
            row().min_w(32.0).justify_center().child(words(&percent)),
            back,
            Zoom::Fit,
        ))
        .child(one(
            "zoom-in",
            "Zoom in".to_owned(),
            sign(&icons::PLUS),
            closer,
            Zoom::In,
        ))
        .children(own.then(|| {
            one(
                "zoom-actual",
                "Actual image size".to_owned(),
                words("1:1"),
                (drawn.scale - 1.0).abs() > 0.001,
                Zoom::Own,
            )
        }))
}

fn bar(look: &Look, main: &Main, open: &Open, drawn: Option<Drawn>, room: Room, roomy: bool) -> El {
    let tile = open.tile();
    let count = (open.entries.len() > 1).then(|| {
        text(format!("{}/{}", open.at + 1, open.entries.len()))
            .font(TINY)
            .color(look.muted)
            .font_features([(*b"tnum", 1)])
    });
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "sizes of pictures"
    )]
    let size = tile.full.as_ref().filter(|_| roomy).map(|full| {
        let (width, height) = full.shown.natural;
        text(format!(
            "{} \u{d7} {}",
            grouped(width as u64),
            grouped(height as u64)
        ))
        .font(TINY)
        .color(look.faint)
        .font_features([(*b"tnum", 1)])
    });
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
    let zoom = drawn
        .filter(|_| roomy)
        .map(|drawn| zoom_well(look, drawn, room));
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
    let copy = match (&open.entry().origin, tile.full.as_ref()) {
        (Origin::Diagram { .. }, _) => copy.on_press(copy_diagram),
        (_, Some(full)) => {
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
        (_, None) => disabled(copy),
    };
    let save = button(look, "save-image", "Save image", &icons::DOWNLOAD);
    let save = if tile.file.is_some() {
        save.on_press(|app: &mut App, tx: &mut Tx| ask_where(app, tx))
    } else {
        disabled(save)
    };
    let back = button(look, "close-preview", "Close image preview", &icons::BACK)
        .fill(look.hover)
        .on_press(close);
    titled(look, open, back)
        .children(count)
        .children(size)
        .child(el().grow(1.0))
        .children(draw)
        .children(add)
        .children(zoom)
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
        .min_h(40.0)
        .px(6.0)
        .gap(8.0)
        .items_center()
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

/// Takes the picture of a diagram to the clipboard.
fn copy_diagram(app: &mut App, tx: &mut Tx) {
    let server = app.shown_server().to_owned();
    tx.capture_subtree(COPIED, move |app: &mut App, taken, tx| {
        let picture = taken.and_then(|pixels| {
            let (width, height, rgba) = pixels.to_rgba().ok_or("no pixels")?;
            let png =
                rune::encode_png_rgba8(width, height, &rgba).map_err(|error| error.to_string())?;
            ClipboardImage::from_png(png).ok_or_else(|| "too large".to_owned())
        });
        let Some(main) = app.server_mut(&server) else {
            return;
        };
        match picture {
            Ok(picture) => {
                tx.copy_rich(ClipboardContent::new(String::new()).with_image(picture));
                main.notify(Notice::success("Image copied"));
            }
            Err(error) => {
                main.notify(Notice::error("Could not copy image").text(error));
            }
        }
    });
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
    let options = FileDialogOptions {
        title: "Save image".to_owned(),
        file_name: Some(name),
        ..FileDialogOptions::default()
    };
    dialogs::save(tx, options, move |app, path| {
        // The picture is here already: whatever its pane shows by now, it is saved and told.
        if let Some(main) = app.main_mut() {
            main.save_picture_to(&path, bytes);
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

/// What stands where a picture is not there.
fn said(words: &str, room: Room) -> El {
    col()
        .w(STATE.0.min(room.wide))
        .h(STATE.1)
        .center()
        .padding(24.0)
        .radius(12.0)
        .fill(Color::BLACK)
        .border(1.0, Color::WHITE.alpha(0.15))
        .child(text(words).font(SMALL).color(Color::WHITE).wrap())
}

fn stage(look: &Look, main: &Main, open: &Open, drawn: Option<Drawn>, room: Room) -> El {
    let tile = open.tile();
    match (&tile.full, drawn) {
        (Some(full), Some(drawn)) => {
            let [width, height] = drawn.size;
            let picture = el()
                .key("picture")
                .role("img")
                .label(&open.entry().name)
                .size(width, height)
                .min_w(width)
                .min_h(height);
            let picture = match &open.entry().origin {
                Origin::Diagram { source, .. } => {
                    picture.children(code_blocks_view::diagram(look, source, drawn.scale))
                }
                _ => picture.pixels_fit(full.shown.moving_or_still(), SurfaceFit::Fill),
            };
            let area = zoomable(open, drawn, room).child(picture);
            col()
                .size(drawn.frame[0], drawn.frame[1])
                .fill(look.panel)
                .radius(12.0)
                .clip_rounded(12.0)
                .child(area)
        }
        _ if tile.failed() => said(
            match &open.entry().origin {
                Origin::Named { source, .. } => {
                    let cwd = main.thread_row().map(|row| row.cwd.as_str());
                    if matches!(pictures::named(source, cwd), Named::Web(_)) {
                        "This image could not be loaded."
                    } else {
                        GONE
                    }
                }
                _ => GONE,
            },
            room,
        )
        .role("alert"),
        _ => said("Loading image\u{2026}", room).role("status"),
    }
}

/// What the picture is seen through: a press brings it closer or back, a pinch changes its size,
/// and an enlarged one is moved with the pointer.
fn zoomable(open: &Open, drawn: Drawn, room: Room) -> El {
    let pane = open.pane;
    let act = |app: &mut App, act: &mut dyn FnMut(&mut Main)| {
        if let Some(main) = app.main_mut() {
            act(main);
        }
    };
    col()
        .key(AREA)
        .role("region")
        .focusable(true)
        .label(format!("{}, zoomable image", open.entry().name))
        .size(drawn.frame[0], drawn.frame[1])
        .scroll_xy()
        .cursor(if drawn.can_zoom_out() {
            Cursor::Grab
        } else {
            Cursor::ZoomIn
        })
        .on_press(move |app: &mut App, tx: &mut Tx| {
            act(app, &mut |main| {
                if let Some(at) = main.take_viewed_press() {
                    main.zoom_viewed(room, Zoom::Press, Some(at), tx);
                } else if tx.press_point().is_none() {
                    // Pressed without a pointer, as a screen reader does.
                    main.zoom_viewed(room, Zoom::Press, None, tx);
                }
            });
        })
        .on_drag(move |app: &mut App, drag: &mut Drag, tx: &mut Tx| {
            let by = [drag.dx, drag.dy];
            act(app, &mut |main| match drag.phase {
                Phase::Down => main.press_viewed([drag.x, drag.y], drag.clicks > 1),
                Phase::Move if !drag.touch => main.drag_viewed(room, by, tx),
                Phase::Move => {}
                Phase::Up => {
                    main.release_viewed(by[0].abs() <= STILL && by[1].abs() <= STILL);
                }
            });
        })
        .on_magnify(move |app: &mut App, event: MagnifyEvent, tx: &mut Tx| {
            let how = Zoom::By(1.0 + event.delta);
            act(app, &mut |main| {
                main.zoom_viewed(room, how, Some([event.x, event.y]), tx);
            });
            true
        })
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| zoom_keys(app, event, room, tx))
        // The walk that gives handlers their pane does not reach this one.
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            pane_view::act_in(app, pane, |app| {
                act(app, &mut |main| main.viewed_moved(at.offset));
            });
            tx.live_only();
        })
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
        .h(TILE.1 + 8.0)
        .padding(2.0)
        .gap(8.0)
        .justify_center()
        .scroll_x()
        .on_press(|_: &mut App| {})
        .children(tiles)
}
