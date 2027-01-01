//! A line that folds.

use rune::{El, col};
use talia_native_parts::{Paint, fold};

use super::line::{NARROW, WIDE, line_of};
use super::{LOOKS, Look, PIECE, Part, Story, Then, moves, piece, story, turn};
use crate::{CHEVRON, Gallery};

/// A line that folds, with its chevron.
pub(super) fn folds(paint: Paint<'_>, name: &str, open: bool) -> El {
    let chevron = fold::chevron(&CHEVRON, 12.0, paint.muted, open);
    line_of(paint, name).expanded(open).child(chevron)
}

#[derive(Clone, Copy)]
struct Fold {
    open: bool,
    long: bool,
}

impl Part for Fold {
    fn draw(self, page: &Gallery) -> El {
        let name = if self.long {
            "A folder with a name too long to stand whole on its line"
        } else {
            "A folder"
        };
        let line = folds(page.paint(), name, self.open);
        let line = line.role("button").label(PIECE);
        col().padding(8.0).w_full().child(line)
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    for (width, size) in [("", WIDE), ("-narrow", NARROW)] {
        for long in [false, true] {
            let words = if long { "-long" } else { "" };
            for (look_name, look) in LOOKS {
                stories.push(story(
                    format!("fold-shut{words}{width}-{look_name}"),
                    size,
                    piece(Fold { open: false, long }),
                    Then::Still(look),
                ));
            }
            stories.push(story(
                format!("fold-open{words}{width}-rest"),
                size,
                piece(Fold { open: true, long }),
                Then::Still(Look::Rest),
            ));
        }
    }
    let of = |open| Fold { open, long: false };
    for (name, from, to) in [
        ("fold-opens", of(false), of(true)),
        ("fold-shuts", of(true), of(false)),
    ] {
        stories.push(story(name, WIDE, piece(from), moves(turn(to), 75.0)));
    }
}
