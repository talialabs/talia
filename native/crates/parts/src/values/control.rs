// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/control.py.
//! What every control has: how much of the words' colour is mixed into its fill under the pointer and held
//! down, the ring of the keyboard, and how much is seen of one that is switched off.

/// A transition that names no time of its own.
///
/// `Tailwind 4.3.3, theme.css:492`
pub const USUAL: f32 = 0.15;
// 6ea653d79eb9

/// A control under the pointer.
///
/// `refurnish, apps/web/src/index.css:3098`
pub const HOVER: f32 = 0.1;
// 1886752cd1bd

/// Under the pointer.
///
/// `refurnish, apps/web/src/index.css:3086`
pub const FILL_HOVER: f32 = 0.06;
// 0591a2ecd19f

/// Held down.
///
/// `refurnish, apps/web/src/index.css:3087`
pub const FILL_ACTIVE: f32 = 0.1;
// b964c86f8017

/// Under the pointer, in a dark window.
///
/// `refurnish, apps/web/src/index.css:3102`
pub const FILL_HOVER_DARK: f32 = 0.08;
// bedd4464748e

/// Held down, in a dark window.
///
/// `refurnish, apps/web/src/index.css:3103`
pub const FILL_ACTIVE_DARK: f32 = 0.12;
// 02d0560634f5

/// The ring around what the keyboard is at: how wide.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:14`
pub const RING: f32 = 2.0;
// 9be31edd434a

/// How much of the words' colour that ring has.
///
/// `refurnish, apps/web/src/index.css:3093`
pub const FOCUS_INK: f32 = 0.45;
// 4b0d7d7c13c1

/// A control that is switched off.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:14`
pub const DIMMED: f32 = 0.64;
// 748429f7b8d2
