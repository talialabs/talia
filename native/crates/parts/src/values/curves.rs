// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/curves.py.
//! Curves that more than one part has.

use rune::{Curve, Easing};

/// The browser's `ease-out`, which movement written in code has.
///
/// `apps/web/src/components/Sidebar.motion.ts:1`
#[must_use]
pub fn out(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.0, 0.0, 0.58, 1.0))
}
// 153e026d76a9

/// The browser's `ease`, which a transition written by hand without a curve has.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:29`
#[must_use]
pub fn ease(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.25, 0.1, 0.25, 1.0))
}
// c286fbf932ca

/// The class `ease-out`, which is another curve than the browser's.
///
/// `Tailwind 4.3.3, theme.css:435`
#[must_use]
pub fn quick(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.0, 0.0, 0.2, 1.0))
}
// 4e4baf2d97d7

/// The class `ease-in-out`, and a transition that names no curve.
///
/// `Tailwind 4.3.3, theme.css:493`
#[must_use]
pub fn even(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.4, 0.0, 0.2, 1.0))
}
// fa8008df6abc

/// What is drawn in from an edge.
///
/// `apps/web/src/index.css:845`
#[must_use]
pub fn drawer(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.32, 0.72, 0.0, 1.0))
}
// 7f84469370a0
