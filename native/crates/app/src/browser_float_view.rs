//! The browser floating over the chat (`ThreadPreviewMiniPlayer.tsx`): the page, the dot with
//! its buttons at the top right, and the eight places it is sized by.

use rune::{Cursor, Drag, El, Icon, Phase, Tx, col, el, icon, row};
use talia_native_client::browser_float::Edge;
use talia_native_client::devices::Platform;

use crate::app::devices::DeviceTab;
use crate::app::{App, Main};
use crate::icons;
use crate::look::Look;
use crate::{browser_view, devices_view};

const RADIUS: f32 = 12.0;
/// How far a corner reaches, and how thick an edge is.
const CORNER: f32 = 16.0;
const SIDE: f32 = 8.0;

/// In the browser's address row.
pub fn float_button(look: &Look, tab: &str) -> El {
    let tab = tab.to_owned();
    el().key("browser-float-button")
        .role("button")
        .label("Float preview over chat")
        .focusable(true)
        .size(26.0, 26.0)
        .radius(7.0)
        .center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.float_browser(&tab);
            }
        })
        .child(icon(&icons::PIP, 15.0).color(look.muted))
}

/// Says how large the chat is. Under everything, and takes no press.
pub fn chat(column: f32) -> El {
    el().key("float-chat")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.float_chat(rect[2], rect[3], column);
            }
        })
}

/// What stands under the conversation, which says how high it is.
pub fn under(under: El) -> El {
    col().key("float-under").child(under).on_layout_tx(
        |app: &mut App, rect: [f32; 4], _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.float_under(rect[3]);
            }
        },
    )
}

/// A part that is dragged: the handle (`None`) or an edge.
fn grips(part: El, edge: Option<Edge>) -> El {
    part.on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
        let Some(main) = app.main_mut() else { return };
        match drag.phase {
            Phase::Down => main.grab_float(edge),
            Phase::Move => main.drag_float(drag.dx, drag.dy),
            Phase::Up => main.drop_float(),
        }
    })
}

fn handle(edge: Edge, width: f32, height: f32) -> El {
    let (right, bottom) = (width - CORNER, height - CORNER);
    let (x, y, w, h, cursor) = match edge {
        Edge::North => (0.0, 0.0, width, SIDE, Cursor::ResizeNs),
        Edge::South => (0.0, height - SIDE, width, SIDE, Cursor::ResizeNs),
        Edge::West => (0.0, 0.0, SIDE, height, Cursor::ResizeEw),
        Edge::East => (width - SIDE, 0.0, SIDE, height, Cursor::ResizeEw),
        Edge::NorthWest => (0.0, 0.0, CORNER, CORNER, Cursor::ResizeNwse),
        Edge::NorthEast => (right, 0.0, CORNER, CORNER, Cursor::ResizeNesw),
        Edge::SouthWest => (0.0, bottom, CORNER, CORNER, Cursor::ResizeNesw),
        Edge::SouthEast => (right, bottom, CORNER, CORNER, Cursor::ResizeNwse),
    };
    let part = el()
        .key(format!("float-{}", edge.name()))
        .absolute(x, y)
        .size(w, h)
        .cursor(cursor);
    grips(part, Some(edge))
}

fn button(
    look: &Look,
    key: &'static str,
    sign: &'static Icon,
    name: &'static str,
    press: fn(&mut Main),
) -> El {
    el().key(key)
        .role("button")
        .label(name)
        .focusable(true)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .child(icon(sign, 14.0).color(look.muted))
}

/// The dot that says where the buttons are; they come with the pointer.
fn pill(look: &Look, width: f32, recording: bool) -> El {
    let buttons = row()
        .gap(2.0)
        .padding(2.0)
        .radius(8.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .group_opacity(0.0, 1.0)
        .children(recording.then(|| {
            button(
                look,
                "float-stop-recording",
                &icons::STOP,
                "Stop recording",
                Main::stop_float_recording,
            )
        }))
        .child(button(
            look,
            "float-dock",
            &icons::PANEL_RIGHT,
            "Open preview in right panel",
            Main::dock_float,
        ))
        .child(button(
            look,
            "float-close",
            &icons::CLOSE,
            "Close floating preview",
            Main::close_float,
        ));
    let grip = grips(
        el().key("float-move")
            .role("button")
            .label("Move preview")
            .size(24.0, 24.0)
            .center()
            .cursor(Cursor::Grab)
            .child(el().size(8.0, 8.0).radius(4.0).fill(look.muted)),
        None,
    );
    row()
        .key("float-pill")
        .absolute(0.0, SIDE)
        .w(width)
        .pr(SIDE)
        .justify_end()
        .items_center()
        .gap(4.0)
        .child(buttons)
        .child(grip)
}

/// The player, where the pane's chat has room for it.
#[expect(clippy::cast_possible_truncation, reason = "points of a window")]
pub fn view(look: &Look, main: &Main, can_save: bool) -> Option<El> {
    let tab = main.floating_tab().and_then(|tab| main.browser_tab(tab));
    let device = main.floating_device();
    if tab.is_none() && device.is_none() {
        return None;
    }
    let frame = main.float_frame()?;
    let (x, y) = (frame.x as f32, frame.y as f32);
    let (width, height) = (frame.width as f32, frame.height as f32);
    let inside = match (tab, device) {
        (Some(tab), _) => {
            let live = main.page.live.as_ref().filter(|live| live.tab == tab.id);
            browser_view::page(look, main, tab, live, can_save)
        }
        (None, Some(tab)) => shown_device(look, main, tab, (width, height)),
        (None, None) => return None,
    };
    // An Android picture has black corners to be cut off (`resolveDeviceMiniPlayerCornerRadius`).
    let radius = if device.is_some_and(|tab| tab.platform == Platform::Android) {
        (width.min(height) * 0.14).round().max(RADIUS)
    } else {
        RADIUS
    };
    let page = col()
        .absolute(0.0, 0.0)
        .size(width, height)
        .radius(radius)
        .clip_rounded(radius)
        .fill(look.panel)
        .border(1.0, look.edge)
        // While it connects or has failed nothing inside takes a press, which would go on to what
        // lies under the preview.
        .hit()
        .preserve_focus_on_press(true)
        .on_press(|_: &mut App| {})
        .role("group")
        .child(inside);
    let name = if device.is_some() {
        "Floating device preview"
    } else {
        "Floating browser preview"
    };
    Some(
        el().key("browser-float")
            .role("region")
            .label(name)
            .absolute(x, y)
            .size(width, height)
            .radius(radius)
            .box_shadow(look.raised_shadow)
            .hover_group()
            .child(page)
            .children(Edge::ALL.map(|edge| handle(edge, width, height)))
            .child(pill(
                look,
                width,
                tab.is_some_and(|tab| main.page_recording_time(&tab.id).is_some()),
            )),
    )
}

fn shown_device(look: &Look, main: &Main, tab: &DeviceTab, size: (f32, f32)) -> El {
    let live = main.device.live.as_ref();
    let live = live.filter(|live| live.target == tab.target);
    match live.filter(|live| live.size.is_some()) {
        Some(live) => devices_view::screen(main, tab.platform, live, size),
        None => {
            let failed = live.and_then(|live| live.error.as_deref());
            let words = failed.unwrap_or("Connecting video…");
            devices_view::loading(look, &tab.name, &[], words)
        }
    }
}
