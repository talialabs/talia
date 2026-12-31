// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/list.py.
//! A list whose rows come and go.

use rune::{Curve, Easing};

/// What moves in its place: a row of a list.
///
/// `apps/web/src/components/Sidebar.motion.ts:1`
pub const SHIFT: f32 = 0.15;
// fa7cfa0a5a8f

/// The rows of a list give way to the one on the pointer.
///
/// `dnd-kit sortable 10.0.0, sortable.esm.js:378`
pub const WAY: f32 = 0.2;
// c7cbd4d03d10

/// The part of the time in which a row that leaves is still seen.
///
/// `apps/web/src/components/Sidebar.motion.ts:3`
pub const GONE: f32 = 0.4;
// 348a361ef662

/// The part of the time after which a row that comes is seen.
///
/// `apps/web/src/components/Sidebar.motion.ts:4`
pub const HERE: f32 = 0.6;
// e93b073bb393

/// How far, at most, a row comes down or goes down that has none above it to go with.
///
/// `apps/web/src/components/Sidebar.motion.ts:2`
pub const DROP: f32 = 40.0;
// 3ee69a54564b

/// A row that would slide further than this many rows fades out and in instead.
///
/// `apps/web/src/components/Sidebar.motion.ts:5`
pub const FAR: f32 = 1.5;
// ed08fd1fe9ee

/// So many rows come and go with a movement at once.
///
/// `apps/web/src/components/Sidebar.motion.ts:7`
pub const MOST: usize = 40;
// a241181ea0b7

/// What is seen of a row that leaves: the first part of the list's movement.
///
/// `apps/web/src/components/Sidebar.motion.ts:3`
#[must_use]
pub fn leaving() -> Curve {
    Curve::tween(0.0399, Easing::cubic(0.0, 0.0, 0.4086, 0.4686))
}
// 0a0dfd67d8db

/// How long a row that comes is not seen yet, in seconds.
///
/// `apps/web/src/components/Sidebar.motion.ts:4`
pub const UNSEEN: f32 = 0.0637;
// 1077a6edd0bf

/// What is seen of a row that comes: the last part of the list's movement.
///
/// `apps/web/src/components/Sidebar.motion.ts:4`
#[must_use]
pub fn coming() -> Curve {
    Curve::tween(0.0863, Easing::cubic(0.3159, 0.5314, 0.684, 1.0))
}
// e9ed8fde1aec
