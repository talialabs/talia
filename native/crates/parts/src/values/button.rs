// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/button.py.
//! A button.

/// A filled button under the pointer.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:52`
pub const FILLED_HOVER: f32 = 0.88;
// fb55fa3d0c3c

/// The red behind what destroys, under the pointer.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:56`
pub const RED_HOVER: f32 = 0.1;
// bc9ec819ef6e

/// The same, held down.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:56`
pub const RED_ACTIVE: f32 = 0.16;
// 2140807ea57f

/// The amber behind a warning's button.
///
/// `refurnish, apps/web/src/index.css:1393`
pub const WARNING_REST: f32 = 0.08;
// 64146963f3e4

/// The same, in a dark window.
///
/// `refurnish, apps/web/src/index.css:1447`
pub const WARNING_REST_DARK: f32 = 0.16;
// 4d3635b2e282

/// The same amber, under the pointer and held down.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:78`
pub const WARNING_HOVER: f32 = 0.16;
// b4d292442dc1

/// The same, in a dark window.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:78`
pub const WARNING_HOVER_DARK: f32 = 0.24;
// 89ad5376b747

/// An icon in a button is drawn this much nearer to what is on its two sides.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:9`
pub const ICON_PULL: f32 = 2.0;
// 63485413d6c0

/// The ground of a button that destroys, in a light window.
///
/// `refurnish, apps/web/src/index.css:1371` (red-500)
pub const RED: &str = "#fb2c36";
// 4dd134061077

/// The ground of a button that destroys, in a dark window.
///
/// `refurnish, apps/web/src/index.css:1435` (red-500)
pub const RED_DARK: &str = "#fb414a";
// 00d42495bbd4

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
// 2ed032d4f0d6

/// The box of an icon alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonSquare {
    pub high: f32,
    pub corner: f32,
    pub icon: f32,
}
// ddb69dbd1c29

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
// 2380aab2e69c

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
// af2fa89ac4b1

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
// e0fb32a25d18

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
// b1baf16a07a0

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
// c5d27a3b371c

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
// 115fe9782c2a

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
// ceb1b45161ab

/// An icon alone, the smallest.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:24`
pub const BUTTON_ICON_TINY: ButtonSquare = ButtonSquare {
    high: 16.0,
    corner: 8.0,
    icon: 16.0,
};
// 73853afcd1be

/// An icon alone in a row of text.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:23`
pub const BUTTON_ICON_MICRO: ButtonSquare = ButtonSquare {
    high: 20.0,
    corner: 4.0,
    icon: 16.0,
};
// 0d72576a02f9

/// An icon alone, small.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:30`
pub const BUTTON_ICON_XS: ButtonSquare = ButtonSquare {
    high: 24.0,
    corner: 8.0,
    icon: 14.0,
};
// aaf97ad3a854

/// An icon alone, as high as the usual button.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:25`
pub const BUTTON_ICON_SM: ButtonSquare = ButtonSquare {
    high: 28.0,
    corner: 8.0,
    icon: 16.0,
};
// dc5dc0f494b3

/// An icon alone, as high as a large button.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:20`
pub const BUTTON_ICON: ButtonSquare = ButtonSquare {
    high: 32.0,
    corner: 8.0,
    icon: 16.0,
};
// fd3bffb2fe15

/// The largest icon alone.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:21`
pub const BUTTON_ICON_LG: ButtonSquare = ButtonSquare {
    high: 36.0,
    corner: 8.0,
    icon: 16.0,
};
// 43df0500a5d5
