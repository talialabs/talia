//! A select (`components/ui/select.tsx`): a button that shows what is chosen, and a list under it.
//! The list is a [`menu`](crate::menu) of choices, whose rows and panel look the same in the web app.

use rune::{Color, El, Icon, icon, row, text};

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

/// Puts something before its words and something after them, as the sign of a branch and what is said
/// of it.
#[must_use]
pub fn holds(mut button: El, before: Option<El>, after: Option<El>) -> El {
    let mut words: Vec<El> = std::mem::take(&mut button.children).into_iter().collect();
    let arrow = words.pop();
    let all = before.into_iter().chain(words).chain(after).chain(arrow);
    button.children(all)
}

/// The same with a line around it and no ground: the one of the settings, as on the web, where every
/// select of a page has a line.
#[must_use]
pub fn outlined(paint: Paint, words: impl Into<String>, open: bool, disabled: bool) -> El {
    let [over, held] = paint.grounds();
    let button = button(paint, words, open, disabled);
    let button = button.fill(if open { held } else { Color::TRANSPARENT });
    let button = if disabled {
        button
    } else {
        button.hover_fill(if open { held } else { over })
    };
    line(paint, button)
}

/// That line, its corner and its height, for the button of a select that rune-kit made. Those of the
/// settings are its own until their lists are a [`menu`](crate::menu).
#[must_use]
pub fn line(paint: Paint, button: El) -> El {
    button
        .h(paint.kit.text_size(CONTROL_HIGH))
        // Wider than its words, the arrow stands at the end.
        .justify_between()
        .radius(CONTROL)
        .border(1.0, paint.line)
}

/// Points down.
static ARROW: Icon = Icon {
    name: "parts-select-arrow",
    view: 16.0,
    body: r#"<path d="M4.25 6.25L8 10l3.75-3.75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
