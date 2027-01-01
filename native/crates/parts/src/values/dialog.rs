// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/dialog.py.
//! A dialog, and a question.

/// The black over the window behind a dialog.
///
/// `apps/web/src/index.css:3121`
pub const SCRIM: f32 = 0.302;
// e0a9bf97ebb9

/// The same, in a dark window.
///
/// `apps/web/src/index.css:3263`
pub const SCRIM_DARK: f32 = 0.6;
// e758573e1354

/// It comes and goes, with the ground behind it.
///
/// `refurnish, apps/web/src/components/ui/dialog-styles.ts:11`
pub const DIALOG: f32 = 0.2;
// 74331dc9ed1f

/// How small it is before it comes, and after it went.
///
/// `refurnish, apps/web/src/components/ui/dialog-styles.ts:11`
pub const DIALOG_SMALLER: f32 = 0.98;
// 0ac21ba7ebd2

/// How wide a dialog is, unless its place says otherwise.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:173`
pub const DIALOG_WIDE: f32 = 480.0;
// b21f825d1322

/// How wide a question is.
///
/// `refurnish, apps/web/src/components/ui/alert-dialog.tsx:69`
pub const QUESTION_WIDE: f32 = 400.0;
// 7787b8f44d5a

/// Its corner: `rounded-2xl`, which is `--radius` and 8.
///
/// `refurnish, apps/web/src/index.css:1339`
pub const DIALOG_ROUND: f32 = 16.0;
// da747413273a

/// How far it keeps inside the window.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:127`
pub const DIALOG_MARGIN: f32 = 16.0;
// 2597fa2a7c92

/// The room around what is in it.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:235`
pub const DIALOG_PAD: f32 = 16.0;
// 3227dfd8967d

/// Between its heading and the words under it.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:235`
pub const DIALOG_GAP: f32 = 6.0;
// ac53584b1e30

/// Under the heading, where a body comes.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:235`
pub const DIALOG_UNDER: f32 = 8.0;
// 7b58cdca3990

/// Over a body under a heading.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:294`
pub const DIALOG_OVER: f32 = 4.0;
// 2d56cdbb639d

/// Between the pieces of a body.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:294`
pub const DIALOG_APART: f32 = 16.0;
// 37494611e6fb

/// A body that goes on fades out over this much of its edge.
///
/// `refurnish, apps/web/src/components/ui/scroll-area.tsx:72`
pub const DIALOG_FADE: f32 = 24.0;
// 88f4a5d8caf7

/// Over and under the buttons in its foot.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:255`
pub const DIALOG_FOOT: f32 = 12.0;
// 52dd74bf2529

/// Under a body whose foot has no line over it.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:294`
pub const DIALOG_BARE_UNDER: f32 = 4.0;
// 9fa131b4867d

/// Over the buttons of such a foot; under them is the room of the card.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:256`
pub const DIALOG_BARE_OVER: f32 = 8.0;
// 43e9c59d207a

/// Between those buttons.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:254`
pub const DIALOG_FOOT_GAP: f32 = 8.0;
// e7e1e2ef92a0

/// The cross, from the top and from the side.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:187`
pub const DIALOG_CROSS: f32 = 8.0;
// 5510f6eb8bbf

/// The size of its heading, `text-title`.
///
/// `refurnish, apps/web/src/index.css:3066`
pub const DIALOG_TITLE: f32 = 15.0;
// 92fb1b21a628

/// How high a line of the heading is.
///
/// `refurnish, apps/web/src/index.css:3067`
pub const DIALOG_TITLE_LINE: f32 = 20.0;
// 2375258ced36

/// The size of the words under it, `text-body`.
///
/// `refurnish, apps/web/src/index.css:3064`
pub const DIALOG_WORDS: f32 = 13.0;
// 01792d810e92

/// How high a line of those words is.
///
/// `refurnish, apps/web/src/index.css:3065`
pub const DIALOG_WORDS_LINE: f32 = 18.0;
// 3402e8d34fce

/// The words of a question scroll when they are higher than this.
///
/// `refurnish, apps/web/src/components/ui/alert-dialog.tsx:137`
pub const QUESTION_HIGH: f32 = 384.0;
// 5f594b81398c
