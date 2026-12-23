//! The little window of "Panel animations" (`PanelAnimationsPreview`): a sidebar, a conversation
//! and a side pane at half the web app's drawing. A press shuts the panels or opens them, in the
//! time that is chosen; nothing in it moves otherwise.

use rune::{El, Tx, col, el, row};

use crate::app::{App, Main};
use crate::look::Look;

const W: f32 = 112.0;
const H: f32 = 64.0;
const GAP: f32 = 4.0;
const SIDEBAR: f32 = 28.0;
const SIDE_PANE: f32 = 30.0;
const PANE_HEIGHT: f32 = H - GAP * 2.0;
const TAB_ROW: f32 = 8.0;

/// A line of writing that is only its stroke.
fn bar(look: &Look, wide: f32, strength: f32) -> El {
    el().w(wide)
        .h(2.0)
        .radius(1.0)
        .fill(look.text.alpha(strength))
}

/// A pane's tab, joined to the pane under it.
fn tab(look: &Look, wide: f32) -> El {
    row()
        .size(wide, TAB_ROW)
        .px(3.0)
        .gap(3.0)
        .items_center()
        .corners([3.0, 3.0, 0.0, 0.0])
        .fill(look.raised)
        .child(el().size(3.0, 3.0).radius(1.5).fill(look.text.alpha(0.4)))
        .child(bar(look, wide - 12.0, 0.35))
}

fn sidebar(look: &Look, shut: bool) -> El {
    let dots = (0..3).map(|_| el().size(4.0, 4.0).radius(2.0).fill(look.text.alpha(0.25)));
    let lines = [10.0, 7.0, 8.5, 6.0].map(|wide| bar(look, wide, 0.2));
    col()
        .key("sidebar")
        .absolute(if shut { GAP - SIDEBAR } else { 0.0 }, 0.0)
        .size(SIDEBAR - GAP, H)
        .px(6.0)
        .py(6.0)
        .gap(5.0)
        .opacity(if shut { 0.0 } else { 1.0 })
        .child(row().gap(3.0).children(dots))
        .child(el().w_full().h(8.0).radius(4.0).fill(look.text.alpha(0.12)))
        .children(lines)
        .child(el().grow(1.0))
        .child(el().w_full().h(8.0).radius(2.0).fill(look.text.alpha(0.1)))
}

fn side_pane(look: &Look, shut: bool) -> El {
    let open = W - GAP - SIDE_PANE;
    let lines = [18.0, 22.0, 14.0, 20.0, 12.0].map(|wide| bar(look, wide, 0.14));
    col()
        .key("side-pane")
        .absolute(if shut { open + SIDE_PANE + GAP } else { open }, GAP)
        .size(SIDE_PANE, PANE_HEIGHT)
        .opacity(if shut { 0.0 } else { 1.0 })
        .child(tab(look, 20.0))
        .child(
            col()
                .w_full()
                .h(PANE_HEIGHT - TAB_ROW)
                .padding(4.0)
                .gap(4.0)
                .corners([0.0, 5.0, 5.0, 5.0])
                .fill(look.raised)
                .children(lines),
        )
}

/// The conversation's pane: from the sidebar to the side pane, or alone across the window.
fn conversation(look: &Look, shut: bool) -> [El; 4] {
    let (left, right) = if shut {
        (GAP, W - GAP)
    } else {
        (SIDEBAR, W - GAP - SIDE_PANE - GAP)
    };
    let wide = right - left;
    let surface = col()
        .key("chat")
        .absolute(left, GAP + TAB_ROW)
        .size(wide, PANE_HEIGHT - TAB_ROW)
        .corners([0.0, 5.0, 5.0, 5.0])
        .fill(look.raised);
    let said = col()
        .key("said")
        .absolute(left + 6.0, GAP + TAB_ROW + 8.0)
        .gap(4.0)
        .child(bar(look, 28.0, 0.14))
        .child(bar(look, 22.0, 0.11))
        .child(bar(look, 24.0, 0.11));
    let field = row()
        .key("composer")
        .absolute(left + GAP, GAP + PANE_HEIGHT - GAP - 10.0)
        .size(wide - GAP * 2.0, 10.0)
        .px(2.0)
        .items_center()
        .justify_end()
        .radius(4.0)
        .fill(look.text.alpha(0.04))
        .border(1.0, look.line)
        .child(el().size(5.0, 5.0).radius(2.5).fill(look.text.alpha(0.6)));
    [
        surface,
        tab(look, 24.0).key("chat-tab").absolute(left, GAP),
        said,
        field,
    ]
}

pub(crate) fn view(look: &Look, main: &Main) -> El {
    let shut = main.motion_preview_shut();
    el().key("panel-animation-preview")
        .size(W, H)
        .clip_rounded(6.0)
        .fill(look.window)
        .border(1.0, look.line)
        .role("button")
        .focusable(true)
        .label("Replay panel animation preview")
        .child(sidebar(look, shut))
        .children(conversation(look, shut))
        .child(side_pane(look, shut))
        .on_press(|app: &mut App, tx: &mut Tx| app.replay_panel_animation(tx))
}
