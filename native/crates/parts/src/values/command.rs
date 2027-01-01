// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/command.py.
//! A dialog with a search field and its rows, as the command palette.

/// How wide it is: `max-w-xl`.
///
/// `Tailwind 4.3.3, theme.css:339`
pub const COMMAND_WIDE: f32 = 576.0;
// d8e9dd4d7af5

/// The most it takes of the window.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:49`
pub const COMMAND_HIGH: f32 = 420.0;
// 676ab0aab628

/// How far it keeps from the window's sides.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:52`
pub const COMMAND_MARGIN: f32 = 16.0;
// 6783815820d0

/// How far down it stands, of the window's height.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:52`
pub const COMMAND_DOWN: f32 = 0.25;
// c8b42695317c

/// And at least so much, over it and under it.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:52`
pub const COMMAND_LEAST: f32 = 0.1;
// fd1659718259

/// Left and right of the field.
///
/// `refurnish, apps/web/src/index.css:148`
pub const COMMAND_SIDE: f32 = 8.0;
// 6c3bc0459b82

/// Over and under it.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:195`
pub const COMMAND_OVER: f32 = 6.0;
// 1aeadfd37fa2

/// How high the field is.
///
/// `refurnish, apps/web/src/components/ui/input.tsx:26`
pub const COMMAND_FIELD: f32 = 30.0;
// da949a43d2d4

/// How far its words stand from its left end, where the sign is.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:199`
pub const COMMAND_WORDS: f32 = 33.0;
// c770128b5ad6

/// That sign.
///
/// `refurnish, apps/web/src/components/ui/autocomplete.tsx:32`
pub const COMMAND_SIGN: f32 = 16.0;
// 915859e8ed78

/// How far from the left end it stands.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:195`
pub const COMMAND_SIGN_LEFT: f32 = 10.0;
// 875a9011bbde

/// How much is seen of it.
///
/// `refurnish, apps/web/src/components/ui/autocomplete.tsx:32`
pub const COMMAND_SIGN_SEEN: f32 = 0.8;
// 9b7af32a9f0b

/// The size of what is typed, `text-body`.
///
/// `refurnish, apps/web/src/index.css:3064`
pub const COMMAND_TEXT: f32 = 13.0;
// e28f8f3d9b24

/// Around the rows.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:214`
pub const COMMAND_LIST: f32 = 8.0;
// cda52fa97342

/// The line of a row's words, at least.
///
/// `refurnish, apps/web/src/components/ui/picker-row-content.tsx:26`
pub const COMMAND_ROW: f32 = 20.0;
// 94414b37b87f

/// Over and under it.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:281`
pub const COMMAND_ROW_HIGH: f32 = 6.0;
// e7b44e4bc0e6

/// Left and right in a row, and of a heading.
///
/// `refurnish, apps/web/src/components/ui/autocomplete.tsx:128`
pub const COMMAND_ROW_SIDE: f32 = 8.0;
// 6d7ab7333d11

/// Between its sign, its words and what is at its end.
///
/// `refurnish, apps/web/src/components/ui/picker-row-content.tsx:22`
pub const COMMAND_GAP: f32 = 8.0;
// 78429eaa6cd3

/// How high a line of its words is.
///
/// `refurnish, apps/web/src/index.css:3065`
pub const COMMAND_LINE: f32 = 18.0;
// 075ba3e80c3d

/// The size of the words under them, `text-xs`.
///
/// `Tailwind 4.3.3, theme.css:347`
pub const COMMAND_SECOND: f32 = 12.0;
// e3d8c62f363c

/// How high a line of those is.
///
/// `Tailwind 4.3.3, theme.css:348`
pub const COMMAND_SECOND_LINE: f32 = 16.0;
// daf65ef5643a

/// How much of the words' colour the marked row has as its ground.
///
/// `refurnish, apps/web/src/index.css:1867`
pub const COMMAND_LIT: f32 = 0.09;
// 046c30c5331d

/// Over and under the heading of some rows.
///
/// `refurnish, apps/web/src/components/ui/autocomplete.tsx:149`
pub const COMMAND_HEAD: f32 = 6.0;
// a477c52a21b0

/// Its size, `text-meta`.
///
/// `refurnish, apps/web/src/index.css:3062`
pub const COMMAND_HEAD_TEXT: f32 = 11.0;
// 782b7ddadfbd

/// How high a line of it is.
///
/// `refurnish, apps/web/src/index.css:3063`
pub const COMMAND_HEAD_LINE: f32 = 16.0;
// f00ae0fe4344

/// Between the rows of one heading and the next heading.
///
/// `refurnish, apps/web/src/components/ui/autocomplete.tsx:142`
pub const COMMAND_APART: f32 = 6.0;
// c6fb364a7a11

/// Over and under the words in place of the rows.
///
/// `refurnish, apps/web/src/components/CommandPaletteResults.tsx:44`
pub const COMMAND_NONE: f32 = 40.0;
// 48209921939b

/// Left and right in the foot.
///
/// `refurnish, apps/web/src/index.css:149`
pub const COMMAND_FOOT_SIDE: f32 = 16.0;
// 07999ca62790

/// Over and under what is in it.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:312`
pub const COMMAND_FOOT_HIGH: f32 = 10.0;
// 989fdfd8a182

/// The words beside its keys.
///
/// `Tailwind 4.3.3, theme.css:349`
pub const COMMAND_FOOT_TEXT: f32 = 14.0;
// 3d6c0ee3d92f

/// How high a line in it is.
///
/// `Tailwind 4.3.3, theme.css:350`
pub const COMMAND_FOOT_LINE_HIGH: f32 = 20.0;
// ded2285ebacf

/// How much of the words' colour its ground has.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:312`
pub const COMMAND_FOOT_GROUND: f32 = 0.025;
// 6caf7d96ff74

/// And the line over it.
///
/// `refurnish, apps/web/src/components/ui/command.tsx:312`
pub const COMMAND_FOOT_EDGE: f32 = 0.07;
// 89d33004aec6
