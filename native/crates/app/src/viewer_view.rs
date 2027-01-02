//! A picture or a diagram opened over the window (`ExpandedImageDialog`): its name and a few
//! buttons over it, a round arrow at each side where there are others, and what else can be done
//! with it in the menu of a right press.

use rune::{
    ClipboardContent, ClipboardImage, Color, CopyImageError, Cursor, Drag, El, FileDialogOptions,
    Icon, Key, KeyEvent, MagnifyEvent, Phase, PointerPress, ScrollPos, ScrollSpec, SurfaceFit, Tx,
    col, el, icon, row, text,
};
use talia_native_parts::button::{IconButton, Variant};
use talia_native_parts::values;

use crate::app::drawing::Drawing;
use crate::app::notices::Notice;
use crate::app::viewer::{AREA, Drawn, Open, Origin, Room, STILL, Zoom};
use crate::app::{App, Main};
use crate::attachments;
use crate::dialogs;
use crate::late::{self, What};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::pressed_words;
use crate::{code_blocks_view, draw_view, icons, media, pane_view};

/// The least width of the bar, and the size of what stands for a picture that is not there.
const BAR: f32 = 224.0;
const STATE: (f32, f32) = (512.0, 192.0);
/// The diagram that is drawn aside to be copied.
const COPIED: &str = "diagram-picture";

/// The viewer, whose presses act in the pane it was opened from.
pub fn view(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let pane = main.viewer_shown()?.pane;
    let drawn = main.with_pane(pane, |main| dialog(look, main, window))??;
    Some(pane_view::own(pane, drawn))
}

fn dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let open = main.viewer()?;
    let entry = open.entry();
    let room = Room::of(window);
    let drawn = open.drawn(room);
    let coming = || main.viewed_meanwhile().filter(|_| !open.tile().failed());
    let frame = { drawn.or_else(|| coming().map(|(_, own)| Drawn::fitted(own, room))) }
        .map_or(STATE.0.min(room.wide), |drawn| drawn.frame[0]);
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
                    .gap(8.0)
                    .items_center()
                    .on_press(|_: &mut App| {})
                    .on_secondary_press(menu)
                    .child(match &open.drawing {
                        // The tools may be wider than the picture, up to the window's width.
                        Some(drawing) => drawing_bar(look, open, drawing, window.0 * 0.92)
                            .min_w(wide)
                            .max_w(window.0 * 0.92),
                        None => bar(main, open).w(wide),
                    })
                    .children(snap_shot(look, main, open).map(|said| said.w(wide)))
                    .children(unreached(main, open).map(|said| said.w(wide)))
                    .child(match (&open.drawing, drawn) {
                        (Some(drawing), Some(drawn)) => col()
                            .key("drawing-stage")
                            .size(drawn.frame[0], drawn.frame[1])
                            .child(draw_view::stage(look, open, drawing)),
                        _ => stage(look, main, open, drawn, room).key(format!("stage-{}", open.at)),
                    }),
            )
            .children(arrows(open, window))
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
            .radius(values::CARD)
            .fill(look.panel)
            .on_press(|_: &mut App| {})
            .child(text(app).font(SMALL).color(look.text))
            .child(text(title).font(SMALL).color(look.muted).wrap())
            .child(data),
    )
}

/// Said over what is here of a picture whose file could not be got now.
fn unreached(main: &Main, open: &Open) -> Option<El> {
    if !open.tile().unreached() {
        return None;
    }
    let words = format!(
        "{} is not reached, so the original is not here yet.",
        main.machine_name()
    );
    let again = pressed_words::act("Try again")
        .build(Look::new(true).paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.view_again();
            }
        })
        .key("look-again");
    let said = text(words).font(SMALL).color(Color::WHITE).wrap();
    Some(
        row()
            .key("not-reached")
            .role("alert")
            .gap(12.0)
            .padding(8.0)
            .items_center()
            .radius(12.0)
            .fill(Color::BLACK.alpha(0.65))
            .on_press(|_: &mut App| {})
            .child(said.min_w(0.0).grow(1.0))
            .child(again),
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
    IconButton::new(sign, label)
        .variant(Variant::GhostMuted)
        .icon_size(14.0)
        .help(label)
        .build(look.paint())
        .key(key)
}

fn disabled(one: El) -> El {
    one.aria_disabled(true).opacity(0.4).focusable(false)
}

/// A button over the dark ground, light on it whatever the theme is.
fn light(key: &'static str, label: &str, sign: &'static Icon) -> El {
    el().key(key)
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .size(32.0, 32.0)
        .radius(8.0)
        .center()
        .fill(Color::BLACK.alpha(0.65))
        .border(1.0, Color::WHITE.alpha(0.2))
        .hover_fill(Color::BLACK.alpha(0.8))
        .child(icon(sign, 16.0).color(Color::WHITE))
}

/// The name of what is shown, and its place among the others.
fn bar(main: &Main, open: &Open) -> El {
    let tile = open.tile();
    let count = open.entries.len();
    let name = &open.entry().name;
    let words = if count > 1 {
        format!("{name} ({}/{count})", open.at + 1)
    } else {
        name.clone()
    };
    // Only where there is a message field to add it to: the web app has it in a thread alone.
    let add = (!open.draft() && main.hands_off()).then(|| {
        let one = light("add-to-chat", "Add to chat", &icons::MESSAGE_PLUS);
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
    let draw = open.draft().then(|| {
        let one = light("draw-on-image", "Draw on image", &icons::PENCIL);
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
    row()
        .key("bar")
        .role("toolbar")
        .label(format!("{name} actions"))
        .gap(8.0)
        .items_center()
        .on_press(|_: &mut App| {})
        .child(
            text(words)
                .font(SMALL_MEDIUM)
                .color(Color::WHITE.alpha(0.9))
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        )
        .children(add)
        .children(draw)
        .child(light("close-preview", "Close image preview", &icons::CLOSE).on_press(close))
}

/// The way to the picture before and after, at the sides of the window.
fn arrows(open: &Open, (wide, high): (f32, f32)) -> Vec<El> {
    const SIZE: f32 = 36.0;
    // While something is drawn, the others wait for "Done" or "Cancel".
    if open.entries.len() < 2 || open.drawing.is_some() {
        return Vec::new();
    }
    // A narrow window has no room beside the picture.
    let (side, top) = if wide >= 640.0 {
        (wide * 0.04, (high - SIZE) / 2.0)
    } else {
        (12.0, high - SIZE - 12.0)
    };
    let arrow = |key: &'static str, label: &str, sign: &'static Icon, left: f32, by: isize| {
        el().key(key)
            .role("button")
            .focusable(true)
            .label(label)
            .help(label)
            .absolute(left, top)
            .size(SIZE, SIZE)
            .radius(SIZE / 2.0)
            .center()
            .hover_fill(Color::WHITE.alpha(0.1))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.step_picture(by);
                }
            })
            // The keyboard's way to the menu, too, when an arrow has it.
            .on_secondary_press(menu)
            .child(icon(sign, 20.0).color(Color::WHITE.alpha(0.9)))
    };
    let right = wide - side - SIZE;
    vec![
        arrow(
            "picture-before",
            "Previous media",
            &icons::CHEVRON_LEFT,
            side,
            -1,
        ),
        arrow("picture-after", "Next media", &icons::CHEVRON, right, 1),
    ]
}

/// What a right press on the picture offers (`MediaActions`).
fn menu(app: &mut App, at: PointerPress, _: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.open_viewed_menu(ask_where, copy, at);
    }
}

/// Takes what is shown to the clipboard.
fn copy(app: &mut App, tx: &mut Tx) {
    let Some(open) = app.main().and_then(Main::viewer) else {
        return;
    };
    if matches!(open.entry().origin, Origin::Diagram { .. }) {
        copy_diagram(app, tx);
        return;
    }
    let Some(image) = open.tile().full.as_ref().map(|full| full.image.clone()) else {
        return;
    };
    let server = app.shown_server().to_owned();
    tx.copy_image_then(&image, move |app: &mut App, copied, _: &mut Tx| {
        if let Some(main) = app.server_mut(&server) {
            tell_copied(main, copied);
        }
    });
}

/// The bar's start: the way back and what is shown.
fn titled(look: &Look, open: &Open, back: El, folds: bool) -> El {
    let name = open.entry().name.as_str();
    let shown = text(name)
        .font(SMALL)
        .color(look.text)
        .truncate()
        .shrink()
        .min_w(0.0);
    row()
        .key("bar")
        .role("toolbar")
        .label(format!("{name} actions"))
        .min_h(40.0)
        .px(6.0)
        .gap(8.0)
        .items_center()
        .radius(values::CARD)
        .fill(look.panel)
        .on_press(|_: &mut App| {})
        .child(back)
        .child(icon(&icons::PICTURE, 14.0).color(look.muted))
        .child(if folds {
            shown.grow(1.0).flex_basis(0.0).min_w(60.0)
        } else {
            shown
        })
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
/// In a window with `room` for less than all its tools beside each other they break into lines.
fn drawing_bar(look: &Look, open: &Open, drawing: &Drawing, room: f32) -> El {
    const WHOLE: f32 = 740.0;
    let folds = room < WHOLE;
    let back =
        button(look, "close-preview", "Cancel drawing", &icons::BACK).on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.cancel_drawing();
            }
        });
    let bar = titled(look, open, back, folds)
        .child(el().grow(if folds { 0.0 } else { 1.0 }))
        .children(draw_view::tools(look, drawing));
    if folds {
        bar.w(room).flex_wrap().justify_end().py(6.0)
    } else {
        bar
    }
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
        .child(media::stands(
            text(words).font(SMALL).color(Color::WHITE).wrap(),
        ))
}

/// Why the picture cannot be shown, in the words its place in the thread has.
fn failed(main: &Main, open: &Open, room: Room) -> El {
    let what = What::Image(&open.entry().name);
    // It stands on black whatever the theme is.
    let dark = Look::new(true);
    let told = { main.viewed_stand() }.and_then(|stand| late::told(what, &stand));
    let (words, retry) = told.map_or_else(Default::default, |told| (told.words, told.retry));
    let retry = retry.map(|asked| {
        late::retry(dark.paint(), what, asked, Main::view_again).on_focus_change(
            |app: &mut App, has: bool, tx: &mut Tx| {
                // Also where it is not nowhere: Rune gives it to the next button when this one goes.
                let Some(main) = app.main().filter(|main| !has && main.viewer().is_some()) else {
                    return;
                };
                match main.viewed_stand() {
                    // It was lost with the connection.
                    None if main.viewer().is_some_and(|open| open.tile().unreached()) => {
                        tx.focus_when_shown_in("preview", "look-again", true);
                    }
                    // The picture, as soon as it is there.
                    None => tx.focus_when_shown_in("preview", AREA, true),
                    Some(stand) => {
                        if stand.away || stand.why.is_some_and(|why| !why.again) {
                            tx.focus_when_shown_in("preview", "close-preview", true);
                        }
                    }
                }
            },
        )
    });
    said(&words, room).gap(12.0).children(retry).role("alert")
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
            let area = media::stands(zoomable(open, drawn, room)).child(picture);
            col()
                .size(drawn.frame[0], drawn.frame[1])
                .fill(look.panel)
                .radius(values::CARD)
                .clip_rounded(values::CARD)
                .child(area)
        }
        _ if tile.failed() => failed(main, open, room),
        _ => match main.viewed_meanwhile() {
            // As large as the file will be, which takes its place.
            Some((pixels, own)) => {
                let [width, height] = Drawn::fitted(own, room).size;
                let coming = media::stands(el()).key("picture-coming");
                let coming = if tile.unreached() {
                    coming.role("img").label(&open.entry().name)
                } else {
                    coming.role("status").label("Loading image\u{2026}")
                };
                let coming = coming
                    .size(width, height)
                    .radius(12.0)
                    .pixels_fit(pixels, SurfaceFit::Fill);
                // The stage gets a key of its own.
                col().child(coming)
            }
            None if tile.unreached() => said("The image is not loaded.", room),
            None => said("Loading image\u{2026}", room).role("status"),
        },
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
