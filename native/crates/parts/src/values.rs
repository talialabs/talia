// Written by native/scripts/part-values. Not to be changed by hand.
//! The named values the parts are built from, read out of the web app's code; refurnish
//! (MIT) lies on top. Behind each stands where it is from. The colours are the app's own.

use rune::{Curve, Easing};

/// The web app's commit they were read at.
pub const WEB: &str = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";

// Times, in seconds.

/// What moves in its place: a row of a list.
///
/// `apps/web/src/components/Sidebar.motion.ts:1`
pub const SHIFT: f32 = 0.15;

/// The rows of a list give way to the one on the pointer.
///
/// `dnd-kit sortable 10.0.0, sortable.esm.js:378`
pub const WAY: f32 = 0.2;

/// A transition that names no time of its own.
///
/// `Tailwind 4.3.3, theme.css:492`
pub const USUAL: f32 = 0.15;

/// The knob of a switch.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:29`
pub const KNOB: f32 = 0.15;

/// What folds open and shut.
///
/// `apps/web/src/components/ui/collapsible.tsx:39`
pub const UNFOLD: f32 = 0.2;

/// A message over the window comes and goes.
///
/// `apps/web/src/components/ui/toast.tsx:721`
pub const SLIDE: f32 = 0.5;

/// The offer to undo fades in and out.
///
/// `apps/web/src/components/sidebar/SidebarThreadUndoNotice.tsx:87`
pub const OFFER: f32 = 0.2;

/// A control under the pointer.
///
/// `refurnish, apps/web/src/index.css:3098`
pub const HOVER: f32 = 0.1;

/// Something that opens beside what opened it.
///
/// `refurnish, apps/web/src/index.css:3099`
pub const OPEN: f32 = 0.16;

// A list whose rows come and go.

/// The part of the time in which a row that leaves is still seen.
///
/// `apps/web/src/components/Sidebar.motion.ts:3`
pub const GONE: f32 = 0.4;

/// The part of the time after which a row that comes is seen.
///
/// `apps/web/src/components/Sidebar.motion.ts:4`
pub const HERE: f32 = 0.6;

/// How far, at most, a row comes down or goes down that has none above it to go with.
///
/// `apps/web/src/components/Sidebar.motion.ts:2`
pub const DROP: f32 = 40.0;

/// A row that would slide further than this many rows fades out and in instead.
///
/// `apps/web/src/components/Sidebar.motion.ts:5`
pub const FAR: f32 = 1.5;

/// So many rows come and go with a movement at once.
///
/// `apps/web/src/components/Sidebar.motion.ts:7`
pub const MOST: usize = 40;

// How much of the words' colour is mixed into a fill: in a light window, in a dark one.

/// Under the pointer.
///
/// `refurnish, apps/web/src/index.css:3086`
pub const FILL_HOVER: f32 = 0.06;

/// Held down.
///
/// `refurnish, apps/web/src/index.css:3087`
pub const FILL_ACTIVE: f32 = 0.1;

/// Under the pointer, in a dark window.
///
/// `refurnish, apps/web/src/index.css:3102`
pub const FILL_HOVER_DARK: f32 = 0.08;

/// Held down, in a dark window.
///
/// `refurnish, apps/web/src/index.css:3103`
pub const FILL_ACTIVE_DARK: f32 = 0.12;

// How much is seen of a filled button under the pointer, and of the red behind what destroys.

/// A filled button under the pointer.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:52`
pub const FILLED_HOVER: f32 = 0.88;

/// The red behind what destroys, under the pointer.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:56`
pub const RED_HOVER: f32 = 0.1;

/// The same, held down.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:56`
pub const RED_ACTIVE: f32 = 0.16;

/// The amber behind a warning's button.
///
/// `refurnish, apps/web/src/index.css:1393`
pub const WARNING_REST: f32 = 0.08;

/// The same, in a dark window.
///
/// `refurnish, apps/web/src/index.css:1447`
pub const WARNING_REST_DARK: f32 = 0.16;

/// The same amber, under the pointer and held down.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:78`
pub const WARNING_HOVER: f32 = 0.16;

/// The same, in a dark window.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:78`
pub const WARNING_HOVER_DARK: f32 = 0.24;

// Corners, by what has them.

/// A key, and a checkbox.
///
/// `apps/web/src/index.css:1051`
pub const KBD: f32 = 4.0;

/// A badge.
///
/// `apps/web/src/index.css:1052`
pub const BADGE: f32 = 5.0;

/// A row in a panel, and a chip.
///
/// `apps/web/src/index.css:1053`
pub const CHIP: f32 = 6.0;

/// One of several beside each other, and a tooltip.
///
/// `apps/web/src/index.css:1054`
pub const ITEM: f32 = 7.0;

/// A button, a field, and a row of a menu.
///
/// `apps/web/src/index.css:119`
pub const CONTROL: f32 = 8.0;

/// A card, a menu, and what else floats.
///
/// `apps/web/src/index.css:1056`
pub const CARD: f32 = 12.0;

/// A dialog, and a pane.
///
/// `apps/web/src/index.css:1065`
pub const PANE: f32 = 14.0;

// Heights and sizes, in points.

/// A button, a field, and a row of a menu.
///
/// `refurnish, apps/web/src/index.css:3094`
pub const CONTROL_HIGH: f32 = 28.0;

/// A row of a list.
///
/// `refurnish, apps/web/src/index.css:3095`
pub const ROW_HIGH: f32 = 32.0;

/// A switch is this and 2 high; its knob is 2 smaller.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:17`
pub const THUMB: f32 = 16.0;

/// The same of a small switch.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:16`
pub const THUMB_SMALL: f32 = 14.0;

/// How far a popover stands from what opened it.
///
/// `apps/web/src/components/ui/popover.tsx:49`
pub const GAP: f32 = 4.0;

/// The same of the small one in the head of the diff.
///
/// `refurnish, apps/web/src/components/DiffPanel.tsx:1707`
pub const THUMB_TINY: f32 = 12.0;

/// The room around the knob of a switch.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:14`
pub const SWITCH_EDGE: f32 = 2.0;

/// The side of a checkbox.
///
/// `refurnish, apps/web/src/components/ui/checkbox.tsx:6`
pub const CHECKBOX: f32 = 16.0;

/// The ring around what the keyboard is at: how wide.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:14`
pub const RING: f32 = 2.0;

/// How much of the words' colour that ring has.
///
/// `refurnish, apps/web/src/index.css:3093`
pub const FOCUS_INK: f32 = 0.45;

/// The mark in a checkbox.
///
/// `refurnish, apps/web/src/components/ui/checkbox.tsx:37`
pub const CHECK_ICON: f32 = 12.0;

/// How much of the input colour an unticked box is filled with in a dark window.
///
/// `refurnish, apps/web/src/components/ui/checkbox.tsx:6`
pub const CHECK_DARK: f32 = 0.32;

/// How much white the track of a switch that is off has in a dark window.
///
/// `refurnish, apps/web/src/index.css:1440`
pub const INPUT_DARK: f32 = 0.11;

// How much of a thing is seen.

/// A control that is switched off.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:14`
pub const DIMMED: f32 = 0.64;

/// The knob of a switch that is on for some.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:31`
pub const MIXED: f32 = 0.7;

// A surface that changes its size: the pill above the composer.

/// Its width glides; so does the way it comes from.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:52`
pub const GROW_WIDE: f32 = 0.26;

/// Its height glides.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:58`
pub const GROW_HIGH: f32 = 0.24;

/// Its corner turns.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:59`
pub const GROW_CORNER: f32 = 0.22;

/// It fades in.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:55`
pub const SURFACE_SEEN: f32 = 0.15;

/// It goes.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:68`
pub const SURFACE_GONE: f32 = 0.14;

/// How far below its place it comes from and goes to.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:64`
pub const SURFACE_LOWER: f32 = 3.0;

/// How small it is there.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:64`
pub const SURFACE_SMALLER: f32 = 0.94;

/// What is new in it fades in.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:388`
pub const NEW: f32 = 0.18;

/// How far below its place what is new comes from.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:394`
pub const NEW_LOWER: f32 = 2.0;

// A tooltip.

/// How long the pointer rests before it opens.
///
/// `Base UI 1.9.0, tooltip/utils/constants.mjs:1`
pub const TIP_WAIT: f32 = 0.6;

/// For this long after one closed, the next opens at once.
///
/// `Base UI 1.9.0, tooltip/provider/TooltipProvider.mjs:18`
pub const TIP_AGAIN: f32 = 0.4;

/// Between it and what it names.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:157`
pub const TIP_GAP: f32 = 4.0;

/// How far it keeps inside the window.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:17`
pub const TIP_MARGIN: f32 = 5.0;

/// The widest it grows before its words wrap.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:192`
pub const TIP_WIDE: f32 = 320.0;

/// Beside its words.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:201`
pub const TIP_PAD_WIDE: f32 = 8.0;

/// Over and under its words.
///
/// `refurnish, apps/web/src/components/ui/tooltip.tsx:201`
pub const TIP_PAD_HIGH: f32 = 4.0;

/// Its corner: `rounded-md`, which is `--radius` less 2.
///
/// `refurnish, apps/web/src/index.css:1339`
pub const TIP_ROUND: f32 = 6.0;

/// The size of its words, `text-meta`.
///
/// `refurnish, apps/web/src/index.css:3062`
pub const TIP_TEXT: f32 = 11.0;

/// Its lines are this much of the size apart, `leading-snug`.
///
/// `Tailwind 4.3.3, theme.css:392`
pub const TIP_LEADING: f32 = 1.375;

/// A keycap, and its least width.
///
/// `refurnish, apps/web/src/components/ui/kbd.tsx:16`
pub const KEY_HIGH: f32 = 20.0;

/// Beside what a keycap says.
///
/// `refurnish, apps/web/src/components/ui/kbd.tsx:16`
pub const KEY_PAD: f32 = 4.0;

/// Between two keycaps.
///
/// `refurnish, apps/web/src/components/ui/kbd.tsx:16`
pub const KEY_GAP: f32 = 4.0;

/// How much of the words' colour a keycap's ground is.
///
/// `refurnish, apps/web/src/components/ui/kbd.tsx:19`
pub const KEY_GROUND: f32 = 0.07;

// A menu, and the list of a select.

/// Between the edge of the panel and its rows.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:80`
pub const MENU_PAD: f32 = 4.0;

/// The least width of a menu.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:74`
pub const MENU_WIDE: f32 = 160.0;

/// Left and right in a row.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:156`
pub const MENU_ROW_PAD: f32 = 8.0;

/// Over and under the words of a row, which grows with them.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:156`
pub const MENU_ROW_HIGH: f32 = 4.0;

/// Between the icon, the words and what is at the end of a row.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:156`
pub const MENU_GAP: f32 = 8.0;

/// The icon of a row, and the column of its tick.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:156`
pub const MENU_ICON: f32 = 16.0;

/// How much is seen of that icon.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:156`
pub const MENU_ICON_SEEN: f32 = 0.8;

/// The size of a row's words, `text-body`.
///
/// `refurnish, apps/web/src/index.css:3064`
pub const MENU_TEXT: f32 = 13.0;

/// The size of a heading and of the keys at the end, `text-meta`.
///
/// `refurnish, apps/web/src/index.css:3062`
pub const MENU_HEAD_TEXT: f32 = 11.0;

/// How far the keys at the end stand apart, as a part of their size.
///
/// `Tailwind 4.3.3, theme.css:389`
pub const MENU_KEYS_APART: f32 = 0.1;

/// Beside the line between two groups.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:327`
pub const MENU_RULE_SIDE: f32 = 8.0;

/// Over and under that line.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:327`
pub const MENU_RULE_HIGH: f32 = 4.0;

/// Left and right in the button of a select.
///
/// `refurnish, apps/web/src/components/ui/select.tsx:40`
pub const SELECT_PAD: f32 = 10.0;

/// Between its words and its arrow.
///
/// `refurnish, apps/web/src/components/ui/select.tsx:24`
pub const SELECT_GAP: f32 = 8.0;

/// Its arrow.
///
/// `refurnish, apps/web/src/components/ui/select.tsx:66`
pub const SELECT_ARROW: f32 = 14.0;

/// How much is seen of the arrow.
///
/// `refurnish, apps/web/src/components/ui/select.tsx:66`
pub const SELECT_ARROW_SEEN: f32 = 0.7;

/// The arrow is this much nearer to the edge.
///
/// `refurnish, apps/web/src/components/ui/select.tsx:66`
pub const SELECT_PULL: f32 = 4.0;

/// The least width of that button.
///
/// `refurnish, apps/web/src/components/ui/select.tsx:33`
pub const SELECT_WIDE: f32 = 144.0;

// A button.

/// An icon in a button is drawn this much nearer to what is on its two sides.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:9`
pub const ICON_PULL: f32 = 2.0;

// How small something is before it comes, and after it went.

/// A popover and a tooltip.
///
/// `apps/web/src/components/ui/popover.tsx:109`
pub const SMALLER: f32 = 0.98;

/// The shadow under what floats, in a light window: how far down, how soft, how much
/// smaller than what throws it, and how dark.
///
/// `refurnish, apps/web/src/index.css:3097`
pub const FLOAT: [f32; 4] = [8.0, 24.0, -12.0, 0.24];

/// The shadow under what floats, in a dark window: how far down, how soft, how much
/// smaller than what throws it, and how dark.
///
/// `refurnish, apps/web/src/index.css:3097`
pub const FLOAT_DARK: [f32; 4] = [12.0, 32.0, -12.0, 0.7];

/// The browser's `ease-out`, which movement written in code has.
///
/// `apps/web/src/components/Sidebar.motion.ts:1`
#[must_use]
pub fn out(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.0, 0.0, 0.58, 1.0))
}

/// The browser's `ease`, which a transition written by hand without a curve has.
///
/// `refurnish, apps/web/src/components/ui/switch.tsx:29`
#[must_use]
pub fn ease(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.25, 0.1, 0.25, 1.0))
}

/// The class `ease-out`, which is another curve than the browser's.
///
/// `Tailwind 4.3.3, theme.css:435`
#[must_use]
pub fn quick(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.0, 0.0, 0.2, 1.0))
}

/// The class `ease-in-out`, and a transition that names no curve.
///
/// `Tailwind 4.3.3, theme.css:493`
#[must_use]
pub fn even(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.4, 0.0, 0.2, 1.0))
}

/// What is drawn in from an edge.
///
/// `apps/web/src/index.css:845`
#[must_use]
pub fn drawer(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.32, 0.72, 0.0, 1.0))
}

/// A message over the window.
///
/// `apps/web/src/components/ui/toast.tsx:721`
#[must_use]
pub fn slide(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.22, 1.0, 0.36, 1.0))
}

/// A surface that changes its size.
///
/// `refurnish, apps/web/src/components/chat/ComposerActivityPill.css:52`
#[must_use]
pub fn glide(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.2, 0.8, 0.2, 1.0))
}

/// The dash of a checkbox, on a square of 24.
///
/// `refurnish, apps/web/src/components/ui/checkbox.tsx:48`
pub const DASH: &str = r#"<path d="M5.252 12h13.496" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>"#;

/// The tick of a checkbox, on a square of 24.
///
/// `refurnish, apps/web/src/components/ui/checkbox.tsx:63`
pub const TICK: &str = r#"<path d="M5.252 12.7 10.2 18.63 18.748 5.37" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>"#;

/// The track of a switch that is off, and the edge of a box, in a light window.
///
/// `Tailwind 4.3.3, theme.css:241` (zinc-300)
pub const INPUT: &str = "#d4d4d8";

/// The ground of a button that destroys, in a light window.
///
/// `refurnish, apps/web/src/index.css:1371` (red-500)
pub const RED: &str = "#fb2c36";

/// The ground of a button that destroys, in a dark window.
///
/// `refurnish, apps/web/src/index.css:1435` (red-500)
pub const RED_DARK: &str = "#fb414a";

/// The box of a button of one size, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonBox {
    pub high: f32,
    /// Left and right of the words.
    pub pad: f32,
    pub gap: f32,
    pub corner: f32,
    pub icon: f32,
    pub words: f32,
}

/// The box of an icon alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonSquare {
    pub high: f32,
    pub corner: f32,
    pub icon: f32,
}

/// A few words in a row of text.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:35`
pub const BUTTON_MICRO: ButtonBox = ButtonBox {
    high: 20.0,
    pad: 6.0,
    gap: 6.0,
    corner: 4.0,
    icon: 12.0,
    words: 11.0,
};

/// A small button.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:44`
pub const BUTTON_XS: ButtonBox = ButtonBox {
    high: 24.0,
    pad: 8.0,
    gap: 6.0,
    corner: 8.0,
    icon: 14.0,
    words: 13.0,
};

/// In a narrow place.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:18`
pub const BUTTON_COMPACT: ButtonBox = ButtonBox {
    high: 28.0,
    pad: 8.0,
    gap: 6.0,
    corner: 6.0,
    icon: 16.0,
    words: 13.0,
};

/// The usual height, with the icon nearer to its words.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:38`
pub const BUTTON_SM: ButtonBox = ButtonBox {
    high: 28.0,
    pad: 10.0,
    gap: 6.0,
    corner: 8.0,
    icon: 16.0,
    words: 13.0,
};

/// The usual button.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:19`
pub const BUTTON_DEFAULT: ButtonBox = ButtonBox {
    high: 28.0,
    pad: 10.0,
    gap: 8.0,
    corner: 8.0,
    icon: 16.0,
    words: 13.0,
};

/// A large one.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:33`
pub const BUTTON_LG: ButtonBox = ButtonBox {
    high: 32.0,
    pad: 12.0,
    gap: 8.0,
    corner: 8.0,
    icon: 16.0,
    words: 13.0,
};

/// The largest.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:43`
pub const BUTTON_XL: ButtonBox = ButtonBox {
    high: 36.0,
    pad: 14.0,
    gap: 8.0,
    corner: 8.0,
    icon: 16.0,
    words: 15.0,
};

/// An icon alone, the smallest.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:24`
pub const BUTTON_ICON_TINY: ButtonSquare = ButtonSquare {
    high: 16.0,
    corner: 8.0,
    icon: 16.0,
};

/// An icon alone in a row of text.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:23`
pub const BUTTON_ICON_MICRO: ButtonSquare = ButtonSquare {
    high: 20.0,
    corner: 4.0,
    icon: 16.0,
};

/// An icon alone, small.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:30`
pub const BUTTON_ICON_XS: ButtonSquare = ButtonSquare {
    high: 24.0,
    corner: 8.0,
    icon: 14.0,
};

/// An icon alone, as high as the usual button.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:25`
pub const BUTTON_ICON_SM: ButtonSquare = ButtonSquare {
    high: 28.0,
    corner: 8.0,
    icon: 16.0,
};

/// An icon alone, as high as a large button.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:20`
pub const BUTTON_ICON: ButtonSquare = ButtonSquare {
    high: 32.0,
    corner: 8.0,
    icon: 16.0,
};

/// The largest icon alone.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:21`
pub const BUTTON_ICON_LG: ButtonSquare = ButtonSquare {
    high: 36.0,
    corner: 8.0,
    icon: 16.0,
};

/// What is seen of a row that leaves: the first part of the list's movement.
///
/// `apps/web/src/components/Sidebar.motion.ts:3`
#[must_use]
pub fn leaving() -> Curve {
    Curve::tween(0.0399, Easing::cubic(0.0, 0.0, 0.4086, 0.4686))
}

/// How long a row that comes is not seen yet, in seconds.
///
/// `apps/web/src/components/Sidebar.motion.ts:4`
pub const UNSEEN: f32 = 0.0637;

/// What is seen of a row that comes: the last part of the list's movement.
///
/// `apps/web/src/components/Sidebar.motion.ts:4`
#[must_use]
pub fn coming() -> Curve {
    Curve::tween(0.0863, Easing::cubic(0.3159, 0.5314, 0.684, 1.0))
}
// 98415693bd9de3fb350eff9b70c5a319640109298b7e56a10e5a237db42efd72
