//! A line of a list, with a count and a button that comes where it is.

use rune::{El, col, el, row, text};
use talia_native_parts::values::{CONTROL, CONTROL_HIGH, ROW_HIGH};
use talia_native_parts::{Paint, list};

use super::fold::folds;
use super::offer::offer_line;
use super::{Act, LOOKS, PIECE, Part, Story, Then, moves, piece, story};
use crate::{Gallery, SMALL, TITLE};

/// The room of a line, and one that is too narrow for long words.
pub(super) const WIDE: (f32, f32) = (260.0, 48.0);
pub(super) const NARROW: (f32, f32) = (160.0, 48.0);

/// A line of a list, which shows what it has for the pointer while the pointer is on it.
pub(super) fn line_of(paint: Paint<'_>, name: &str) -> El {
    row()
        .key(name.to_owned())
        .w_full()
        .h(ROW_HIGH)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(CONTROL)
        .hover_fill(paint.hover)
        .focusable(true)
        .child(
            text(name.to_owned())
                .font(SMALL)
                .color(paint.words)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// The count at the end of a line, and the button that comes where it is.
fn corner(paint: Paint<'_>) -> El {
    let count = text("3").font(SMALL).color(paint.muted);
    let button = el()
        .size(CONTROL_HIGH, CONTROL_HIGH)
        .radius(CONTROL)
        .center()
        .role("button")
        .label("New")
        .hover_fill(paint.hover)
        .child(text("+").font(TITLE).color(paint.muted));
    el().w(CONTROL_HIGH)
        .h(CONTROL_HIGH)
        .child(list::under(row().h(CONTROL_HIGH).center()).child(count))
        .child(list::over(row().absolute(0.0, 0.0)).child(button))
}

#[derive(Clone, Copy)]
struct Line {
    long: bool,
}

impl Part for Line {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let name = if self.long {
            "A line with a name too long to stand whole beside what is at its end"
        } else {
            "Point at this line"
        };
        let line = line_of(paint, name).role("button").label(PIECE);
        col().padding(8.0).w_full().child(line.child(corner(paint)))
    }
}

/// What folds, what a row shows under the pointer, and the offer to undo.
#[derive(Clone, Copy)]
pub struct Every;

impl Part for Every {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let long = "A folder that is open, with a name too long to stand whole on its line";
        col()
            .padding(8.0)
            .gap(4.0)
            .child(folds(paint, "A folder that is shut", false))
            .child(folds(paint, long, true))
            .child(line_of(paint, "Point at this line").child(corner(paint)))
            .child(offer_line(paint))
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    for (width, size) in [("", WIDE), ("-narrow", NARROW)] {
        for long in [false, true] {
            let words = if long { "-long" } else { "" };
            for (look_name, look) in LOOKS {
                stories.push(story(
                    format!("line{words}{width}-{look_name}"),
                    size,
                    piece(Line { long }),
                    Then::Still(look),
                ));
            }
        }
    }
    for (name, act) in [
        ("line-pointer-comes", Act::PointerComes),
        ("line-pointer-goes", Act::PointerGoes),
        ("line-press", Act::Press),
        ("line-release", Act::Release),
    ] {
        let line = Line { long: false };
        stories.push(story(name, WIDE, piece(line), moves(act, 75.0)));
    }
}
