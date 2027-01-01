// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/choices.py.
//! A few choices side by side: one of them in a track, or several as chips.

/// The corner of the track.
///
/// `apps/web/src/components/ui/toggle-group.tsx:36`
pub const SEGMENTS: f32 = 9.0;
// d6dfebfe5eb1

/// Between two of them, and around them with the track's line.
///
/// `apps/web/src/components/ui/toggle-group.tsx:36`
pub const SEGMENT_GAP: f32 = 2.0;
// 8a55fe1079f8

/// One of them, in a track as high as a button.
///
/// `apps/web/src/components/ui/toggle.tsx:23`
pub const SEGMENT_HIGH: f32 = 24.0;
// ec47ff779482

/// Beside its words, without its line.
///
/// `apps/web/src/components/ui/toggle.tsx:23`
pub const SEGMENT_PAD: f32 = 10.0;
// 50db364caa47

/// How much nearer to the edge a sign stands than words.
///
/// `apps/web/src/components/ui/toggle.tsx:7`
pub const SEGMENT_SIGN: f32 = 2.0;
// 0625448185e7

/// How much of the input colour the track has.
///
/// `refurnish, apps/web/src/components/ui/toggle-group.tsx:33`
pub const SEGMENT_TRACK: f32 = 0.4;
// 75999f5bd2a3

/// How much of the chosen one's ground another has under the pointer.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_OVER: f32 = 0.55;
// a6352d517b07

/// In a dark window: how much of the input colour.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_OVER_DARK: f32 = 0.32;
// fa56d0d9806c

/// The same of the chosen one.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_ON_DARK: f32 = 0.72;
// a30339eea750

/// The shadow of the chosen one, `shadow-xs`: how far down.
///
/// `Tailwind 4.3.3, theme.css:407`
pub const SEGMENT_DOWN: f32 = 1.0;
// 41ad7690196b

/// How soft.
///
/// `Tailwind 4.3.3, theme.css:407`
pub const SEGMENT_SOFT: f32 = 2.0;
// 4dbe21de0b9e

/// And how dark.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_INK: f32 = 0.1;
// 9d3d658ea062

/// Between two chips.
///
/// `apps/web/src/components/ui/toggle-group.tsx:38`
pub const CHIP_GAP: f32 = 4.0;
// 516da2a386c7

/// Beside the words of a chip, with its line.
///
/// `apps/web/src/components/ui/toggle.tsx:24`
pub const CHIP_PAD: f32 = 6.0;
// c175e395805b
