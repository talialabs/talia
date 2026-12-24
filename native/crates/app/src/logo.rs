//! talia's mark and its drawn name: the files of `docs/design/logo` as they are, so there is no other
//! drawing of them to keep in step.

use rune::{El, Icon, el, icon, row};

use crate::look::Look;

macro_rules! drawings {
    ($($name:ident $file:literal)*) => {$(
        static $name: Icon = Icon::svg(
            concat!("talia-logo-", $file),
            include_str!(concat!("../../../../docs/design/logo/", $file, ".svg")),
        );
    )*};
}

drawings! {
    MARK "mark"
    MARK_DARK "mark-dark"
    OPEN "mark-open"
    OPEN_DARK "mark-open-dark"
    NAME "name-ja"
    NAME_DARK "name-ja-dark"
}

/// `assets/icon.svg`, as `native/scripts/mac-icon` drew it.
#[cfg(target_os = "linux")]
const ICON: &[u8] = include_bytes!("../../../icon/talia.iconset/icon_256x256.png");

/// A part of a drawing in its own units: left, top, width, height.
type Part = [f32; 4];

/// The mark, closed or open: both files draw it in the same place.
const MARK_PART: Part = [0.0, 0.0, 64.0, 64.0];
/// The name with タリア under it, without the room that the file leaves around them.
const NAME_PART: Part = [-17.5, -6.0, 153.1, 74.0];

/// This part of a drawing, so high; what the file has around it lies outside the element.
fn part(drawing: &'static Icon, [left, top, wide, high]: Part, height: f32) -> El {
    let scale = height / high;
    let [x, y, w, h] = drawing.view_box().unwrap_or([left, top, wide, high]);
    // An icon is drawn in the middle of a square.
    let square = w.max(h);
    let (x, y) = (x - (square - w) / 2.0, y - (square - h) / 2.0);
    el().size(wide * scale, height)
        .child(icon(drawing, square * scale).absolute((x - left) * scale, (y - top) * scale))
}

/// The mark, for a list too narrow for the logo. Its cut is open while agents work.
pub(crate) fn mark(look: &Look, height: f32, open: bool) -> El {
    let drawing = match (open, look.kit.dark) {
        (false, false) => &MARK,
        (false, true) => &MARK_DARK,
        (true, false) => &OPEN,
        (true, true) => &OPEN_DARK,
    };
    part(drawing, MARK_PART, height).key(if open { "mark-open" } else { "mark" })
}

/// The logo: the name as it is drawn, with タリア under it.
pub(crate) fn name(look: &Look, height: f32) -> El {
    let drawing = if look.kit.dark { &NAME_DARK } else { &NAME };
    part(drawing, NAME_PART, height).key("name")
}

/// The logo over the title of a first screen.
pub(crate) fn large(look: &Look) -> El {
    named(row().key("logo").child(name(look, 64.0)))
}

/// The logo of the About page.
pub(crate) fn whole(look: &Look) -> El {
    named(row().key("logo").child(name(look, 80.0)))
}

/// The app's icon on its windows, for a Linux desktop without the package's desktop entry. A Mac has
/// it from the bundle.
#[cfg(target_os = "linux")]
pub(crate) fn window_icon() {
    // It fails only for a file that is no picture, which a test would have found.
    let _ = rune::set_app_icon(ICON);
}

/// One picture for a screen reader: talia.
pub(crate) fn named(picture: El) -> El {
    picture.role("img").label("talia")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn the_window_icon_is_a_picture() {
        rune::set_app_icon(ICON).expect("a picture");
    }

    #[test]
    fn every_drawing_says_where_it_lies() {
        for drawing in [&MARK, &MARK_DARK, &OPEN, &OPEN_DARK, &NAME, &NAME_DARK] {
            assert!(drawing.view_box().is_some(), "{}", drawing.name);
        }
    }
}
