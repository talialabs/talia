//! A checkbox (`components/ui/checkbox.tsx`). It is `rune-kit`'s [`rune_kit::Checkbox`], which
//! takes its size, corner and colours from the kit: they are set here, once, for every box.

use rune::{Color, El, el, icon};
use rune_kit::{CheckboxColors, Kit};

use crate::Paint;
use crate::values::{CHECKBOX, KBD};

/// Gives the kit's boxes their look: filled with `words` and the mark in `ground` when ticked, the
/// `ground` inside a `line` when not.
pub fn dress(kit: &mut Kit, words: Color, ground: Color, line: Color) {
    kit.metrics.checkbox = Some(CheckboxColors {
        fill: words,
        border: words,
        mark: ground,
        unchecked_fill: Some(ground),
        unchecked_border: Some(line),
        size: CHECKBOX,
        radius: KBD,
        border_width: 1.0,
    });
}

/// The box alone, for a row that is itself the checkbox (`CheckboxMark`): the row says what it is.
#[must_use]
pub fn mark(paint: Paint, on: bool) -> El {
    let square = el()
        .size(CHECKBOX, CHECKBOX)
        .radius(KBD)
        .center()
        .a11y_hidden();
    if on {
        // As large as the mark in the kit's own box.
        let tick = icon(paint.kit.glyph.check, 10.0).color(paint.ground);
        square.fill(paint.words).child(tick)
    } else {
        square.fill(paint.ground).border(1.0, paint.line)
    }
}
