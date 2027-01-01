// Written by native/scripts/part-values. Not to be changed by hand. Its list: part_values/button.py.
//! A button.

/// A filled button under the pointer.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:52`
pub const FILLED_HOVER: f32 = 0.88;
// 3e20e0fb6bef

/// The red behind what destroys, under the pointer.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:56`
pub const RED_HOVER: f32 = 0.1;
// b1f6b8d1388c

/// The same, held down.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:56`
pub const RED_ACTIVE: f32 = 0.16;
// 76aaf0042203

/// The amber behind a warning's button.
///
/// `refurnish, apps/web/src/index.css:1393`
pub const WARNING_REST: f32 = 0.08;
// 6ef13dfc7060

/// The same, in a dark window.
///
/// `refurnish, apps/web/src/index.css:1447`
pub const WARNING_REST_DARK: f32 = 0.16;
// c9535b1f5534

/// The same amber, under the pointer and held down.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:78`
pub const WARNING_HOVER: f32 = 0.16;
// 07f2edd5b081

/// The same, in a dark window.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:78`
pub const WARNING_HOVER_DARK: f32 = 0.24;
// 28c3e0c61755

/// An icon in a button is drawn this much nearer to what is on its two sides.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:9`
pub const ICON_PULL: f32 = 2.0;
// 15a91cacfd3f

/// The ground of a button that destroys, in a light window.
///
/// `refurnish, apps/web/src/index.css:1371` (red-500)
pub const RED: &str = "#fb2c36";
// 93a2bce6cda6

/// The ground of a button that destroys, in a dark window.
///
/// `refurnish, apps/web/src/index.css:1435` (red-500)
pub const RED_DARK: &str = "#fb414a";
// 565e3b662710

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
// a87d7de58c22

/// The box of an icon alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonSquare {
    pub high: f32,
    pub corner: f32,
    pub icon: f32,
}
// 8616fe36e869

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
// f661eea18da2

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
// 27dc34c5bcbe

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
// f4d4fba344c4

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
// 5879a0888eaa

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
// 406e703c7e8f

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
// e28ff4bcb7a1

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
// 811b2cf09933

/// An icon alone, the smallest.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:24`
pub const BUTTON_ICON_TINY: ButtonSquare = ButtonSquare {
    high: 16.0,
    corner: 8.0,
    icon: 16.0,
};
// 1d190b8085f3

/// An icon alone in a row of text.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:23`
pub const BUTTON_ICON_MICRO: ButtonSquare = ButtonSquare {
    high: 20.0,
    corner: 4.0,
    icon: 16.0,
};
// d0840bac8780

/// An icon alone, small.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:30`
pub const BUTTON_ICON_XS: ButtonSquare = ButtonSquare {
    high: 24.0,
    corner: 8.0,
    icon: 14.0,
};
// 0e81be917bd1

/// An icon alone, as high as the usual button.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:25`
pub const BUTTON_ICON_SM: ButtonSquare = ButtonSquare {
    high: 28.0,
    corner: 8.0,
    icon: 16.0,
};
// a03beb367f5d

/// An icon alone, as high as a large button.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:20`
pub const BUTTON_ICON: ButtonSquare = ButtonSquare {
    high: 32.0,
    corner: 8.0,
    icon: 16.0,
};
// c8cfbbdac466

/// The largest icon alone.
///
/// `refurnish, apps/web/src/components/ui/button.tsx:21`
pub const BUTTON_ICON_LG: ButtonSquare = ButtonSquare {
    high: 36.0,
    corner: 8.0,
    icon: 16.0,
};
// ddd0560043d5
