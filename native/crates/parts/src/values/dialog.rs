// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/dialog.py.
//! A dialog, and a question.

/// The black over the window behind a dialog.
///
/// `apps/web/src/index.css:3121`
pub const SCRIM: f32 = 0.302;
// 8d59ef393485

/// The same, in a dark window.
///
/// `apps/web/src/index.css:3263`
pub const SCRIM_DARK: f32 = 0.6;
// d06c67a34f04

/// It comes and goes, with the ground behind it.
///
/// `refurnish, apps/web/src/components/ui/dialog-styles.ts:11`
pub const DIALOG: f32 = 0.2;
// 4301230068b0

/// How small it is before it comes, and after it went.
///
/// `refurnish, apps/web/src/components/ui/dialog-styles.ts:11`
pub const DIALOG_SMALLER: f32 = 0.98;
// db6a0c1f9046

/// How wide a dialog is, unless its place says otherwise.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:173`
pub const DIALOG_WIDE: f32 = 480.0;
// 2a90422811ee

/// How wide a question is.
///
/// `refurnish, apps/web/src/components/ui/alert-dialog.tsx:69`
pub const QUESTION_WIDE: f32 = 400.0;
// 0815b1b67c39

/// Its corner: `rounded-2xl`, which is `--radius` and 8.
///
/// `refurnish, apps/web/src/index.css:1339`
pub const DIALOG_ROUND: f32 = 16.0;
// 728e0858a1a3

/// How far it keeps inside the window.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:127`
pub const DIALOG_MARGIN: f32 = 16.0;
// cd21cb2c5f44

/// The room around what is in it.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:235`
pub const DIALOG_PAD: f32 = 16.0;
// 2a83db3e7962

/// Between its heading and the words under it.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:235`
pub const DIALOG_GAP: f32 = 6.0;
// af8d261e0ef7

/// Under the heading, where a body comes.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:235`
pub const DIALOG_UNDER: f32 = 8.0;
// ce6bf1ad72b4

/// Over a body under a heading.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:294`
pub const DIALOG_OVER: f32 = 4.0;
// 645416a611cd

/// Between the pieces of a body.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:294`
pub const DIALOG_APART: f32 = 16.0;
// 96aab6bf39bb

/// A body that goes on fades out over this much of its edge.
///
/// `refurnish, apps/web/src/components/ui/scroll-area.tsx:72`
pub const DIALOG_FADE: f32 = 24.0;
// b115f6524553

/// Over and under the buttons in its foot.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:255`
pub const DIALOG_FOOT: f32 = 12.0;
// e23ec9f26011

/// Between those buttons.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:254`
pub const DIALOG_FOOT_GAP: f32 = 8.0;
// 378f04597544

/// The cross, from the top and from the side.
///
/// `refurnish, apps/web/src/components/ui/dialog.tsx:187`
pub const DIALOG_CROSS: f32 = 8.0;
// 17dd11bf0e1e

/// The size of its heading, `text-title`.
///
/// `refurnish, apps/web/src/index.css:3066`
pub const DIALOG_TITLE: f32 = 15.0;
// 8fb7939b4760

/// How high a line of the heading is.
///
/// `refurnish, apps/web/src/index.css:3067`
pub const DIALOG_TITLE_LINE: f32 = 20.0;
// 6a38d16d8c1e

/// The size of the words under it, `text-body`.
///
/// `refurnish, apps/web/src/index.css:3064`
pub const DIALOG_WORDS: f32 = 13.0;
// da7edc407a9f

/// How high a line of those words is.
///
/// `refurnish, apps/web/src/index.css:3065`
pub const DIALOG_WORDS_LINE: f32 = 18.0;
// e15268f4a43a

/// The words of a question scroll when they are higher than this.
///
/// `refurnish, apps/web/src/components/ui/alert-dialog.tsx:137`
pub const QUESTION_HIGH: f32 = 384.0;
// 109124a001c6
