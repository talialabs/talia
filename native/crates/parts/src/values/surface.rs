// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/surface.py.
//! A surface that changes its size: the pill above the composer.

use rune::{Curve, Easing};

/// Its width glides; so does the way it comes from.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:52`
pub const GROW_WIDE: f32 = 0.26;
// f4f817fa7a6d

/// Its height glides.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:58`
pub const GROW_HIGH: f32 = 0.24;
// 58e07646c8d8

/// Its corner turns.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:59`
pub const GROW_CORNER: f32 = 0.22;
// 0bf53b6bf985

/// It fades in.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:55`
pub const SURFACE_SEEN: f32 = 0.15;
// 212ff6dbf347

/// It goes.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:68`
pub const SURFACE_GONE: f32 = 0.14;
// a1c25023a502

/// How far below its place it comes from and goes to.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:64`
pub const SURFACE_LOWER: f32 = 3.0;
// d142b3188d17

/// How small it is there.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:64`
pub const SURFACE_SMALLER: f32 = 0.94;
// ba32b60a9330

/// What is new in it fades in.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:388`
pub const NEW: f32 = 0.18;
// e19195f3f9ed

/// How far below its place what is new comes from.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:394`
pub const NEW_LOWER: f32 = 2.0;
// d8167f262210

/// A surface that changes its size.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:52`
#[must_use]
pub fn glide(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.2, 0.8, 0.2, 1.0))
}
// 28909c1a8469
