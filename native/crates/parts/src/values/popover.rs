// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/popover.py.
//! What floats beside what opened it.

/// Something that opens beside what opened it.
///
/// `refurnish, apps/web/src/index.css:3099`
pub const OPEN: f32 = 0.16;
// e67fafa65665

/// How far a popover stands from what opened it.
///
/// `apps/web/src/components/ui/popover.tsx:49`
pub const GAP: f32 = 4.0;
// e1232a89b79f

/// How small a popover and a tooltip are before they come, and after they went.
///
/// `apps/web/src/components/ui/popover.tsx:109`
pub const SMALLER: f32 = 0.98;
// 6761248d1f62

/// The shadow under what floats, in a light window: how far down, how soft, how much
/// smaller than what throws it, and how dark.
///
/// `refurnish, apps/web/src/index.css:3097`
pub const FLOAT: [f32; 4] = [8.0, 24.0, -12.0, 0.24];
// ace679e47e51

/// The shadow under what floats, in a dark window: how far down, how soft, how much
/// smaller than what throws it, and how dark.
///
/// `refurnish, apps/web/src/index.css:3097`
pub const FLOAT_DARK: [f32; 4] = [12.0, 32.0, -12.0, 0.7];
// 3c151376b1e7
