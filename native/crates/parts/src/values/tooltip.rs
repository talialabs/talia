// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/tooltip.py.
//! A tooltip.

/// How long the pointer rests before it opens.
///
/// `Base UI 1.9.0, tooltip/utils/constants.mjs:1`
pub const TIP_WAIT: f32 = 0.6;
// 0ce40a02ffa0

/// For this long after one closed, the next opens at once.
///
/// `Base UI 1.9.0, tooltip/provider/TooltipProvider.mjs:18`
pub const TIP_AGAIN: f32 = 0.4;
// 3601a49971fd

/// Between it and what it names.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:157`
pub const TIP_GAP: f32 = 4.0;
// 24083946e60f

/// How far it keeps inside the window.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:17`
pub const TIP_MARGIN: f32 = 5.0;
// 7757688e949b

/// The widest it grows before its words wrap.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:192`
pub const TIP_WIDE: f32 = 320.0;
// d45fdd87f0c8

/// Beside its words.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:201`
pub const TIP_PAD_WIDE: f32 = 8.0;
// 81e99126fd41

/// Over and under its words.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:201`
pub const TIP_PAD_HIGH: f32 = 4.0;
// d4c012e4307a

/// Its corner: `rounded-md`, which is `--radius` less 2.
///
/// `refurnish, apps/web/src/index.css:1339`
pub const TIP_ROUND: f32 = 6.0;
// 08e76524295a

/// The size of its words, `text-meta`.
///
/// `refurnish, apps/web/src/index.css:3062`
pub const TIP_TEXT: f32 = 11.0;
// 166f0d5d29b7

/// Its lines are this much of the size apart, `leading-snug`.
///
/// `Tailwind 4.3.3, theme.css:392`
pub const TIP_LEADING: f32 = 1.375;
// 9229a15f10fc
