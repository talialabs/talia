//! The row of a pane's tabs when they do not all fit (the web app's `PaneTabs.tsx`): it scrolls
//! with the wheel and the trackpad, keeps the shown tab in sight, and has a button at each end
//! that hides something. How far it is scrolled is kept in `app/strip.rs`.

use rune::{
    DragAutoScroll, El, Icon, ScrollFade, ScrollPos, ScrollSource, Tx, WheelEvent, el, icon, row,
};

use crate::app::strip::END;
use crate::app::{App, Main};
use crate::look::Look;
use crate::{drag_view, icons, pane_view};

const TABS: &str = "tabs";
/// The buttons at the ends.
pub const BEFORE: &str = "tabs-before";
pub const AFTER: &str = "tabs-after";
/// How wide such a button is. Beyond it the tabs fade.
const BUTTON: f32 = 24.0;

/// The key of a tab, which no other pane has.
pub fn tab_key(id: &str) -> String {
    format!("thread-tab:{id}")
}

/// What is asked of a shown tab's element, so that it comes into sight when it is another one or
/// gets wider.
pub fn shown(id: &str, drawn: El) -> El {
    let id = id.to_owned();
    drawn.on_layout_tx(move |app: &mut App, [_, _, wide, _], tx: &mut Tx| {
        tx.live_only();
        let main = app.main_mut();
        if main.is_some_and(|main| main.shown_tab_drawn(&id, wide)) {
            tx.scroll_into_view(tab_key(&id));
        }
    })
}

/// The tabs, with what stands over their ends.
pub fn row_of(look: &Look, main: &Main, tabs: Vec<El>) -> El {
    let pane = main.pane();
    // Any of its tabs names the row, whose own key every pane has.
    let shown = main.tab_pane().and_then(|pane| pane.active.clone());
    let margin = main.strip().map_or(END, |strip| strip.margin());
    let [before, after] = main.strip().map_or([false; 2], |strip| strip.hides());
    // Nothing is seen of a tab under a button.
    let half = BUTTON / END;
    let fade = ScrollFade::strength(END).stops(&[(half, 0.0), (0.75, 0.5)]);
    let scroller = row()
        .key(TABS)
        .role("tablist")
        .label("Open tabs")
        .min_w(0.0)
        .shrink()
        .h(36.0)
        .scroll_x()
        .scroll_fade(fade.full_at(1.0))
        .scroll_margin(margin)
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            // The walk that gives handlers their pane does not reach this one.
            let looks = pane_view::act_in(app, pane, |app| moved(app, at, tx, shown.as_deref()));
            if !looks {
                tx.live_only();
            }
        });
    // Only a tab that hangs on the pointer takes the row along, not a press near its end.
    let scroller = if main.carried().is_some() {
        let drags = DragAutoScroll::new(END, DragAutoScroll::DEFAULT_MAX_SPEED);
        scroller.scroll_drag_auto_scroll(drags.on_pointer_drag(true))
    } else {
        scroller
    };
    row()
        .key("tab-row")
        .min_w(0.0)
        .shrink()
        .child(drag_view::strip(main, scroller.children(tabs)))
        .children(before.then(|| {
            end(look, BEFORE, "Previous tabs", &icons::CHEVRON_LEFT, false).pin(
                Some(0.0),
                Some(0.0),
                None,
                Some(0.0),
            )
        }))
        .children(after.then(|| {
            end(look, AFTER, "Next tabs", &icons::CHEVRON, true).pin(
                None,
                Some(0.0),
                Some(0.0),
                Some(0.0),
            )
        }))
}

/// A wheel that turns up or down over the row, or beside it, goes along it.
pub fn wheels(drawn: El) -> El {
    drawn.on_wheel(|app: &mut App, event: WheelEvent, tx: &mut Tx| {
        let hides = app.main().and_then(Main::strip).map(|strip| strip.hides());
        if event.touch || hides.is_none_or(|ends| ends == [false; 2]) {
            return false;
        }
        let mods = event.mods;
        if mods.ctrl || mods.cmd || mods.alt || mods.logo {
            return false;
        }
        let mut along = event;
        if event.dy.abs() > event.dx.abs() {
            along.dx = event.dy;
            along.ticks_x = event.ticks;
        }
        (along.dy, along.ticks) = (0.0, None);
        tx.forward_wheel_event_to(TABS, along);
        tx.live_only();
        true
    })
}

fn moved(app: &mut App, at: ScrollPos, tx: &mut Tx, shown: Option<&str>) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let still = at.source == ScrollSource::None;
    let moved = main.strip_moved(at.offset[0], at.max[0], at.viewport[0], still);
    if let Some(shown) = shown {
        if let Some(back) = moved.back {
            tx.scroll_to_x(tab_key(shown), back);
        } else if moved.reveals {
            tx.scroll_into_view(tab_key(shown));
        }
    }
    moved.looks || main.carried().is_some()
}

/// The button at an end.
fn end(look: &Look, key: &'static str, name: &str, sign: &'static Icon, on: bool) -> El {
    el().key(key)
        .role("button")
        .focusable(true)
        .label(name)
        .help(name)
        .w(BUTTON)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        // A wheel over it, and a tab that is held over it, move the row under it.
        .wheel_scrolls(TABS)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return;
            };
            let to = main.strip().map(|strip| strip.step(on));
            let first = main.tab_pane().and_then(|pane| pane.tabs.first());
            let (Some(to), Some(first)) = (to, first) else {
                return;
            };
            tx.scroll_to(tab_key(&first.id), to, 0.0);
            // This button goes away at the end. The keyboard is not left on nothing.
            let ends = main.strip().is_some_and(|strip| strip.is_end(to));
            if ends && tx.focused() == Some(key) {
                pane_view::focus(main, tx, if on { BEFORE } else { AFTER });
            }
        })
        .child(icon(sign, 14.0).color(look.muted))
}
