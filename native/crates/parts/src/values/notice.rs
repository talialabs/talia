// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/notice.py.
//! A message over the window, and the offer to undo.

use rune::{Curve, Easing};

/// A message over the window comes and goes.
///
/// `apps/web/src/components/ui/toast.tsx:721`
pub const SLIDE: f32 = 0.5;
// 523bbc9cbb47

/// The offer to undo fades in and out.
///
/// `apps/web/src/components/sidebar/SidebarThreadUndoNotice.tsx:87`
pub const OFFER: f32 = 0.2;
// bea8625c25e3

/// A message over the window.
///
/// `apps/web/src/components/ui/toast.tsx:721`
#[must_use]
pub fn slide(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.22, 1.0, 0.36, 1.0))
}
// 3e31996855c2
