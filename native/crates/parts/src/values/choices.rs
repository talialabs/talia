// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/choices.py.
//! A few choices side by side: one of them in a track, or several as chips.

/// The corner of the track.
///
/// `apps/web/src/components/ui/toggle-group.tsx:36`
pub const SEGMENTS: f32 = 9.0;
// 12afbf1a4ad1

/// Between two of them, and around them with the track's line.
///
/// `apps/web/src/components/ui/toggle-group.tsx:36`
pub const SEGMENT_GAP: f32 = 2.0;
// d1273a7e1009

/// One of them, in a track as high as a button.
///
/// `apps/web/src/components/ui/toggle.tsx:23`
pub const SEGMENT_HIGH: f32 = 24.0;
// 41273cb67f57

/// Beside its words, without its line.
///
/// `apps/web/src/components/ui/toggle.tsx:23`
pub const SEGMENT_PAD: f32 = 10.0;
// 4a646bdec224

/// How much of the input colour the track has.
///
/// `refurnish, apps/web/src/components/ui/toggle-group.tsx:33`
pub const SEGMENT_TRACK: f32 = 0.4;
// 3ab58b426e10

/// How much of the chosen one's ground another has under the pointer.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_OVER: f32 = 0.55;
// 91c159f8e020

/// In a dark window: how much of the input colour.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_OVER_DARK: f32 = 0.32;
// d2911601d135

/// The same of the chosen one.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_ON_DARK: f32 = 0.72;
// e14efc3483b4

/// The shadow of the chosen one, `shadow-xs`: how far down.
///
/// `Tailwind 4.3.3, theme.css:407`
pub const SEGMENT_DOWN: f32 = 1.0;
// 13142e3caf25

/// How soft.
///
/// `Tailwind 4.3.3, theme.css:407`
pub const SEGMENT_SOFT: f32 = 2.0;
// 310e02d30254

/// And how dark.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_INK: f32 = 0.1;
// 0ccd35a3518c

/// Between two chips.
///
/// `apps/web/src/components/ui/toggle-group.tsx:38`
pub const CHIP_GAP: f32 = 4.0;
// 3ee5f1c688d8

/// Beside the words of a chip, with its line.
///
/// `apps/web/src/components/ui/toggle.tsx:24`
pub const CHIP_PAD: f32 = 6.0;
// 38c94ff19f30
