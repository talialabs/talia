//! A select (`components/ui/select.tsx`): a button that shows what is chosen, and a list under it.
//! The list is a [`menu`](crate::menu) of choices, whose rows and panel look the same in the web app.

use rune::{El, Icon, icon, row, text};

use crate::Paint;
use crate::menu::font;
use crate::values::{
    CONTROL, CONTROL_HIGH, DIMMED, HOVER, MENU_TEXT, RING, SELECT_ARROW, SELECT_ARROW_SEEN,
    SELECT_GAP, SELECT_PAD, SELECT_PULL, SELECT_WIDE, even,
};

/// The button. Its place sets its key, its name, what a press does and whether its list is open to
/// what reads the screen aloud (`expanded`); `open` is only the look.
#[must_use]
pub fn button(paint: Paint, words: impl Into<String>, open: bool, disabled: bool) -> El {
    let [rest, held] = paint.grounds();
    let words = text(words.into())
        .font(font(paint, MENU_TEXT, 400.0))
        .color(paint.words);
    let arrow = icon(&ARROW, SELECT_ARROW)
        .color(paint.muted)
        .opacity(SELECT_ARROW_SEEN)
        .mr(-SELECT_PULL);
    let ease = even(HOVER);
    let button = row()
        .role("button")
        .min_h(CONTROL_HIGH)
        .min_w(SELECT_WIDE)
        .px(SELECT_PAD)
        .gap(SELECT_GAP)
        .radius(CONTROL)
        .items_center()
        .fill(if open { held } else { rest })
        .child(words.truncate().min_w(0.0).grow(1.0))
        .child(arrow);
    if disabled {
        return button.disabled(true).opacity(DIMMED);
    }
    button
        .focusable(true)
        .hover_fill(held)
        .hover_motion(ease, ease)
        .focus_ring(RING, -RING, paint.ring())
}

/// Points down.
static ARROW: Icon = Icon {
    name: "parts-select-arrow",
    view: 16.0,
    body: r#"<path d="M4.25 6.25L8 10l3.75-3.75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
