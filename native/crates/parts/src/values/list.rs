// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/list.py.
//! A list whose rows come and go.

use rune::{Curve, Easing};

/// What moves in its place: a row of a list.
///
/// `apps/web/src/components/Sidebar.motion.ts:1`
pub const SHIFT: f32 = 0.15;
// e32c63985633

/// The rows of a list give way to the one on the pointer.
///
/// `dnd-kit sortable 10.0.0, sortable.esm.js:378`
pub const WAY: f32 = 0.2;
// 04d83a042a58

/// The part of the time in which a row that leaves is still seen.
///
/// `apps/web/src/components/Sidebar.motion.ts:3`
pub const GONE: f32 = 0.4;
// a77e5ea68b46

/// The part of the time after which a row that comes is seen.
///
/// `apps/web/src/components/Sidebar.motion.ts:4`
pub const HERE: f32 = 0.6;
// b08724c14187

/// How far, at most, a row comes down or goes down that has none above it to go with.
///
/// `apps/web/src/components/Sidebar.motion.ts:2`
pub const DROP: f32 = 40.0;
// cb6467bef221

/// A row that would slide further than this many rows fades out and in instead.
///
/// `apps/web/src/components/Sidebar.motion.ts:5`
pub const FAR: f32 = 1.5;
// 5cb20f0b8e3d

/// So many rows come and go with a movement at once.
///
/// `apps/web/src/components/Sidebar.motion.ts:7`
pub const MOST: usize = 40;
// e6e00d4c294f

/// What is seen of a row that leaves: the first part of the list's movement.
///
/// `apps/web/src/components/Sidebar.motion.ts:3`
#[must_use]
pub fn leaving() -> Curve {
    Curve::tween(0.0399, Easing::cubic(0.0, 0.0, 0.4086, 0.4686))
}
// 3e42d42620bc

/// How long a row that comes is not seen yet, in seconds.
///
/// `apps/web/src/components/Sidebar.motion.ts:4`
pub const UNSEEN: f32 = 0.0637;
// 36885af3f08c

/// What is seen of a row that comes: the last part of the list's movement.
///
/// `apps/web/src/components/Sidebar.motion.ts:4`
#[must_use]
pub fn coming() -> Curve {
    Curve::tween(0.0863, Easing::cubic(0.3159, 0.5314, 0.684, 1.0))
}
// e0fb1df62432
