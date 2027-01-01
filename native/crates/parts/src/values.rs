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

/// A key in a control or in what floats, and a checkbox.
///
/// `apps/web/src/index.css:1051`
pub const KBD: f32 = 4.0;

/// A badge, and a key that stands by itself.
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

/// A button, a field, a well with an address or a text in it, and a row of a menu.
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

/// The word "new" at a model.
///
/// `apps/web/src/index.css:1050`
pub const MODEL_TAG: f32 = 3.0;

/// The corner of a message that touches the next one.
///
/// `apps/web/src/index.css:1064`
pub const JOINED: f32 = 4.0;

/// A small card: a row that is a card itself, a card in a card, a notice.
///
/// `apps/web/src/index.css:1062`
pub const ROW_CARD: f32 = 10.0;

/// What fills a card inside its line.
///
/// `apps/web/src/index.css:1058`
pub const CARD_INNER: f32 = 11.0;

/// A row in a list inside a card.
///
/// `apps/web/src/index.css:1060`
pub const CARD_ROW: f32 = 4.0;

/// A small picture inside a card.
///
/// `apps/web/src/index.css:1061`
pub const CARD_PICTURE: f32 = 3.0;

/// The icon of a project, where it is large.
///
/// `apps/web/src/index.css:1071`
pub const PROJECT_ICON: f32 = 9.0;

/// The card with a thread's details.
///
/// `apps/web/src/index.css:1070`
pub const DETAILS: f32 = 20.0;

/// What Tailwind's sizes go by. By itself it is `rounded-lg`.
///
/// `apps/web/src/index.css:2907`
pub const BASE: f32 = 10.0;

/// The tray around the message field, `rounded-2xl`.
///
/// `apps/web/src/index.css:1044`
pub const TRAY: f32 = 18.0;

/// The message field in its tray.
///
/// `apps/web/src/index.css:1067`
pub const COMPOSER: f32 = 17.0;

/// What sends, in the message field.
///
/// `apps/web/src/index.css:1068`
pub const COMPOSER_PILL: f32 = 9.0;

// The size of words by what they are for, at a desktop's width. `look.rs` makes its styles of them.

/// The title of a page that stands alone.
///
/// `apps/web/src/index.css:203`
pub const TEXT_TITLE: f32 = 22.0;

/// The title of a card that stands alone, as the one to sign in.
///
/// `apps/web/src/components/ui/standalone-page.tsx:82`
pub const TEXT_HEADING: f32 = 18.0;

/// The title of a dialog.
///
/// `apps/web/src/components/ui/dialog.tsx:332`
pub const TEXT_DIALOG: f32 = 15.0;

/// The name of a thing: a setting, a card, a row.
///
/// `apps/web/src/index.css:205`
pub const TEXT_LABEL: f32 = 14.0;

/// What is read.
///
/// `apps/web/src/index.css:206`
pub const TEXT_BODY: f32 = 14.0;

/// What is pressed or chosen, and what explains a setting.
///
/// `apps/web/src/index.css:825`
pub const TEXT_CONTROL: f32 = 13.0;

/// What stands beside: a time, a branch, a count.
///
/// `apps/web/src/index.css:207`
pub const TEXT_META: f32 = 12.0;

/// A badge, and the smallest words that are read.
///
/// `apps/web/src/index.css:208`
pub const TEXT_CAPTION: f32 = 11.0;

/// A small badge.
///
/// `apps/web/src/index.css:209`
pub const TEXT_MICRO: f32 = 10.0;

/// A letter or a number on an icon.
///
/// `apps/web/src/index.css:811`
pub const TEXT_LETTER: f32 = 8.0;

/// The weight of words that are read.
///
/// `Tailwind 4.3.3, theme.css:377`
pub const NORMAL: f32 = 400.0;

/// Of a name and of what is pressed.
///
/// `Tailwind 4.3.3, theme.css:378`
pub const MEDIUM: f32 = 500.0;

/// Of a title.
///
/// `Tailwind 4.3.3, theme.css:379`
pub const STRONG: f32 = 600.0;

/// Of a letter on an icon.
///
/// `Tailwind 4.3.3, theme.css:380`
pub const BOLD: f32 = 700.0;

// Heights and sizes, in points.

/// A button, a field, and a row of a menu.
///
/// `refurnish, apps/web/src/index.css:3094`
pub const CONTROL_HIGH: f32 = 28.0;

/// A row of a list.
///
/// `refurnish, apps/web/src/index.css:3095`
pub const ROW_HIGH: f32 = 32.0;

/// A badge.
///
/// `apps/web/src/components/ui/badge.tsx:16`
pub const BADGE_HIGH: f32 = 18.0;

/// A badge in a row of small words.
///
/// `apps/web/src/components/ui/badge.tsx:19`
pub const BADGE_LOW: f32 = 16.0;

/// A badge beside a title.
///
/// `apps/web/src/components/ui/badge.tsx:17`
pub const BADGE_TALL: f32 = 22.0;

/// Beside what a badge says, its line counted in.
///
/// `apps/web/src/components/ui/badge.tsx:16`
pub const BADGE_PAD: f32 = 4.0;

/// The same of the one beside a title.
///
/// `apps/web/src/components/ui/badge.tsx:17`
pub const BADGE_PAD_TALL: f32 = 6.0;

/// Between its icon and its words.
///
/// `apps/web/src/components/ui/badge.tsx:8`
pub const BADGE_GAP: f32 = 4.0;

/// The widest a label from outside grows before it is cut.
///
/// `apps/web/src/components/pullRequest/pullRequestPresentation.tsx:89`
pub const BADGE_WIDE: f32 = 160.0;

/// One step of room between and around things. The usual ones are 1, 1.5, 2, 3 and 4 of it.
///
/// `Tailwind 4.3.3, theme.css:325`
pub const STEP: f32 = 4.0;

/// An icon in a badge and beside small words.
///
/// `apps/web/src/components/ui/badge.tsx:8`
pub const SIGN_SMALL: f32 = 12.0;

/// The usual icon, as the arrow of a select.
///
/// `apps/web/src/components/ui/select.tsx:91`
pub const SIGN: f32 = 14.0;

/// An icon by itself, as the one of a menu's search field.
///
/// `apps/web/src/components/ui/menu.tsx:142`
pub const SIGN_LARGE: f32 = 16.0;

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

// How much colour a badge has: its ground, and its words where they are mixed.

/// The black over the ground, of a badge that says nothing by its colour.
///
/// `apps/web/src/index.css:3069`
pub const BADGE_GROUND: f32 = 0.0431;

/// The white over it, in a dark window.
///
/// `apps/web/src/index.css:3215`
pub const BADGE_GROUND_DARK: f32 = 0.0706;

/// Of the usual words in the muted ones of a badge, which stand on grey.
///
/// `apps/web/src/index.css:1684`
pub const BADGE_LIFT: f32 = 0.35;

/// Of the colour of its words, behind them.
///
/// `apps/web/src/components/ui/badge.tsx:43`
pub const BADGE_TINT: f32 = 0.102;

/// The same, in a dark window.
///
/// `apps/web/src/components/ui/badge.tsx:43`
pub const BADGE_TINT_DARK: f32 = 0.122;

/// Of the colour somebody gave a label, behind its words.
///
/// `apps/web/src/components/ui/badge.tsx:45`
pub const LABEL_TINT: f32 = 0.08;

/// The same, in a dark window.
///
/// `apps/web/src/components/ui/badge.tsx:45`
pub const LABEL_TINT_DARK: f32 = 0.12;

/// Of that colour in the label's words, which are else the usual ones.
///
/// `apps/web/src/components/ui/badge.tsx:45`
pub const LABEL_INK: f32 = 0.3;

/// The same, in a dark window.
///
/// `apps/web/src/components/ui/badge.tsx:45`
pub const LABEL_INK_DARK: f32 = 0.45;

/// How much is seen of a badge's icon.
///
/// `apps/web/src/components/ui/badge.tsx:8`
pub const BADGE_SIGN: f32 = 0.8;

// How much of a thing is seen.

/// The black over the window behind a dialog.
///
/// `apps/web/src/index.css:3121`
pub const SCRIM: f32 = 0.302;

/// The same, in a dark window.
///
/// `apps/web/src/index.css:3263`
pub const SCRIM_DARK: f32 = 0.6;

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

/// The arrow of a row that opens another list is this much nearer to the edge.
///
/// `refurnish, apps/web/src/components/ui/menu.tsx:388`
pub const MENU_LEADS_PULL: f32 = 2.0;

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

// A few choices side by side: one of them in a track, or several as chips.

/// The corner of the track.
///
/// `apps/web/src/components/ui/toggle-group.tsx:36`
pub const SEGMENTS: f32 = 9.0;

/// Between two of them, and around them with the track's line.
///
/// `apps/web/src/components/ui/toggle-group.tsx:36`
pub const SEGMENT_GAP: f32 = 2.0;

/// One of them, in a track as high as a button.
///
/// `apps/web/src/components/ui/toggle.tsx:23`
pub const SEGMENT_HIGH: f32 = 24.0;

/// Beside its words, without its line.
///
/// `apps/web/src/components/ui/toggle.tsx:23`
pub const SEGMENT_PAD: f32 = 10.0;

/// How much of the input colour the track has.
///
/// `refurnish, apps/web/src/components/ui/toggle-group.tsx:33`
pub const SEGMENT_TRACK: f32 = 0.4;

/// How much of the chosen one's ground another has under the pointer.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_OVER: f32 = 0.55;

/// In a dark window: how much of the input colour.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_OVER_DARK: f32 = 0.32;

/// The same of the chosen one.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_ON_DARK: f32 = 0.72;

/// The shadow of the chosen one, `shadow-xs`: how far down.
///
/// `Tailwind 4.3.3, theme.css:407`
pub const SEGMENT_DOWN: f32 = 1.0;

/// How soft.
///
/// `Tailwind 4.3.3, theme.css:407`
pub const SEGMENT_SOFT: f32 = 2.0;

/// And how dark.
///
/// `refurnish, apps/web/src/components/ui/toggle.tsx:32`
pub const SEGMENT_INK: f32 = 0.1;

/// Between two chips.
///
/// `apps/web/src/components/ui/toggle-group.tsx:38`
pub const CHIP_GAP: f32 = 4.0;

/// Beside the words of a chip, with its line.
///
/// `apps/web/src/components/ui/toggle.tsx:24`
pub const CHIP_PAD: f32 = 6.0;

// A card that is one choice.

/// How high it is at least.
///
/// `apps/web/src/components/settings/AddProviderInstanceDialog.tsx:124`
pub const CHOICE_HIGH: f32 = 44.0;

/// Between its sign, its words and its tick.
///
/// `apps/web/src/components/settings/AddProviderInstanceDialog.tsx:124`
pub const CHOICE_GAP: f32 = 10.0;

/// Beside what is in it.
///
/// `apps/web/src/components/settings/AddProviderInstanceDialog.tsx:124`
pub const CHOICE_PAD_WIDE: f32 = 12.0;

/// Over and under it.
///
/// `apps/web/src/components/settings/AddProviderInstanceDialog.tsx:124`
pub const CHOICE_PAD_HIGH: f32 = 8.0;

// A dialog, and a question.

/// It comes and goes, with the ground behind it.
///
/// `refurnish, apps/web/src/components/ui/dialog-styles.ts:11`
pub const DIALOG: f32 = 0.2;

/// How small it is before it comes, and after it went.
///
/// `refurnish, apps/web/src/components/ui/dialog-styles.ts:11`
pub const DIALOG_SMALLER: f32 = 0.98;

/// How wide a dialog is, unless its place says otherwise.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:173`
pub const DIALOG_WIDE: f32 = 480.0;

/// How wide a question is.
///
/// `refurnish, apps/web/src/components/ui/alert-dialog.tsx:69`
pub const QUESTION_WIDE: f32 = 400.0;

/// Its corner: `rounded-2xl`, which is `--radius` and 8.
///
/// `refurnish, apps/web/src/index.css:1339`
pub const DIALOG_ROUND: f32 = 16.0;

/// How far it keeps inside the window.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:127`
pub const DIALOG_MARGIN: f32 = 16.0;

/// The room around what is in it.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:235`
pub const DIALOG_PAD: f32 = 16.0;

/// Between its heading and the words under it.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:235`
pub const DIALOG_GAP: f32 = 6.0;

/// Under the heading, where a body comes.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:235`
pub const DIALOG_UNDER: f32 = 8.0;

/// Over a body under a heading.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:294`
pub const DIALOG_OVER: f32 = 4.0;

/// Between the pieces of a body.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:294`
pub const DIALOG_APART: f32 = 16.0;

/// A body that goes on fades out over this much of its edge.
///
/// `refurnish, apps/web/src/components/ui/scroll-area.tsx:72`
pub const DIALOG_FADE: f32 = 24.0;

/// Over and under the buttons in its foot.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:255`
pub const DIALOG_FOOT: f32 = 12.0;

/// Between those buttons.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:254`
pub const DIALOG_FOOT_GAP: f32 = 8.0;

/// The cross, from the top and from the side.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:187`
pub const DIALOG_CROSS: f32 = 8.0;

/// The size of its heading, `text-title`.
///
/// `refurnish, apps/web/src/index.css:3066`
pub const DIALOG_TITLE: f32 = 15.0;

/// How high a line of the heading is.
///
/// `refurnish, apps/web/src/index.css:3067`
pub const DIALOG_TITLE_LINE: f32 = 20.0;

/// The size of the words under it, `text-body`.
///
/// `refurnish, apps/web/src/index.css:3064`
pub const DIALOG_WORDS: f32 = 13.0;

/// How high a line of those words is.
///
/// `refurnish, apps/web/src/index.css:3065`
pub const DIALOG_WORDS_LINE: f32 = 18.0;

/// The words of a question scroll when they are higher than this.
///
/// `refurnish, apps/web/src/components/ui/alert-dialog.tsx:137`
pub const QUESTION_HIGH: f32 = 384.0;

// A group of rows on a page of the settings.

/// The size of its heading.
///
/// `apps/web/src/components/settings/settingsShell.css:10`
pub const GROUP_TITLE: f32 = 16.0;

/// How high a line of the heading is.
///
/// `apps/web/src/index.css:820`
pub const GROUP_LINE: f32 = 20.32;

/// Between the heading and the words under it.
///
/// `apps/web/src/components/settings/settingsLayout.tsx:330`
pub const GROUP_UNDER: f32 = 4.0;

/// Between those and the card.
///
/// `apps/web/src/components/settings/settingsLayout.tsx:323`
pub const GROUP_GAP: f32 = 8.0;

/// Between two groups.
///
/// `apps/web/src/components/settings/settingsLayout.tsx:1137`
pub const GROUP_APART: f32 = 28.0;

/// The room at the sides of a row.
///
/// `apps/web/src/components/settings/settingsLayout.tsx:662`
pub const GROUP_WIDE: f32 = 16.0;

/// The room over and under what is in a row.
///
/// `apps/web/src/components/settings/settingsLayout.tsx:663`
pub const GROUP_HIGH: f32 = 12.0;

// Words alone that are pressed.

/// Between the icon and the words.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:113`
pub const LINK_GAP: f32 = 2.0;

/// The line under the words, from what the letters stand on.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:113`
pub const LINK_UNDER: f32 = 2.0;

/// The red words of one that destroys, until the pointer is there.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:123`
pub const LINK_RED: f32 = 0.8;

/// Between the words and the icon of one that opens a list to choose from.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:125`
pub const LINK_PICKER_GAP: f32 = 4.0;

/// The line under its words.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:125`
pub const LINK_PICKER_UNDER: f32 = 4.0;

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
// a3df5dcd5a42e08b9074827c37d0a443aa357ce774101da14306dc69522120b3
