//! The named values the parts are built from, those of refurnish (`apps/web/src/index.css`) but for
//! its colours. A length is in points, a time in seconds.

use rune::{Curve, Easing};

/// A control under the pointer (`--duration-hover`).
pub const HOVER: f32 = 0.1;
/// Something that opens beside what opened it (`--duration-open`).
pub const OPEN: f32 = 0.16;
/// What moves in its place: a row, a knob, a pane (`duration-150`).
pub const MOVE: f32 = 0.15;
/// A dialog, and what folds open (`duration-200`).
pub const UNFOLD: f32 = 0.2;

/// The small corner of what lies in a menu or a field, up to that of a dialog (`--radius-*`).
pub const CORNER_SMALL: f32 = 4.0;
pub const CORNER_MEDIUM: f32 = 6.0;
/// A control and a row (`--control-radius`).
pub const CORNER: f32 = 8.0;
/// What floats: a menu, a popover, a card.
pub const CORNER_FLOAT: f32 = 12.0;
pub const CORNER_DIALOG: f32 = 16.0;

/// A button, a field and a row of a menu (`--control-height`), and a row of a list.
pub const CONTROL: f32 = 28.0;
pub const ROW: f32 = 32.0;

/// A switch: its track and knob, the small and the tiny one's, and how far the knob keeps from the edge.
pub const SWITCH: [f32; 2] = [30.0, 18.0];
pub const SWITCH_KNOB: f32 = 14.0;
pub const SWITCH_SMALL: [f32; 2] = [26.0, 16.0];
pub const SWITCH_SMALL_KNOB: f32 = 12.0;
pub const SWITCH_TINY: [f32; 2] = [22.0, 14.0];
pub const SWITCH_TINY_KNOB: f32 = 10.0;
pub const SWITCH_EDGE: f32 = 2.0;
/// The side of a checkbox.
pub const CHECKBOX: f32 = 16.0;
/// How much is seen of a control that cannot be used.
pub const DIMMED: f32 = 0.64;

/// `ease-out`, as the browser has it.
#[must_use]
pub fn out(time: f32) -> Curve {
    Curve::tween(time, Easing::EASE_OUT)
}

/// `ease-in-out`.
#[must_use]
pub fn in_out(time: f32) -> Curve {
    Curve::tween(time, Easing::EASE_IN_OUT)
}

/// Tailwind's own curve, which a transition without another has.
#[must_use]
pub fn even(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.4, 0.0, 0.2, 1.0))
}

/// `ease`, which a transition written by hand without a curve has.
#[must_use]
pub fn ease(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.25, 0.1, 0.25, 1.0))
}
