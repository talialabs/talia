// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/control.py.
//! What every control has: how much of the words' colour is mixed into its fill under the pointer and held
//! down, the ring of the keyboard, and how much is seen of one that is switched off.

/// A transition that names no time of its own.
///
/// `Tailwind 4.3.3, theme.css:492`
pub const USUAL: f32 = 0.15;
// fb3fbfbd01d4

/// A control under the pointer.
///
/// `refurnish, apps/web/src/index.css:3098`
pub const HOVER: f32 = 0.1;
// ee271ea2c9c2

/// Under the pointer.
///
/// `refurnish, apps/web/src/index.css:3086`
pub const FILL_HOVER: f32 = 0.06;
// 3155e49b1492

/// Held down.
///
/// `refurnish, apps/web/src/index.css:3087`
pub const FILL_ACTIVE: f32 = 0.1;
// b8bc12280764

/// Under the pointer, in a dark window.
///
/// `refurnish, apps/web/src/index.css:3102`
pub const FILL_HOVER_DARK: f32 = 0.08;
// 8c4aa4996c61

/// Held down, in a dark window.
///
/// `refurnish, apps/web/src/index.css:3103`
pub const FILL_ACTIVE_DARK: f32 = 0.12;
// 5991b24d8bdf

/// The ring around what the keyboard is at: how wide.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:14`
pub const RING: f32 = 2.0;
// d70058be2982

/// How much of the words' colour that ring has.
///
/// `refurnish, apps/web/src/index.css:3093`
pub const FOCUS_INK: f32 = 0.45;
// 151de6f45c5f

/// A control that is switched off.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:14`
pub const DIMMED: f32 = 0.64;
// f5135eda77b7
