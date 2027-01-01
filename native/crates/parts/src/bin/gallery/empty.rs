//! What stands where there is nothing.

use rune::{El, col, el};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::empty::{Empty, GHOST, Tile};
use talia_native_parts::values;

use super::{Look, Part, Story, Then, piece, story};
use crate::{CHEVRON, Gallery};

/// A notice with two buttons, or a page with a ghost and two tiles.
#[derive(Clone, Copy)]
struct Nothing {
    page: bool,
    long: bool,
}

impl Part for Nothing {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let button = |words: &str, variant| Button::new(words).variant(variant).build(paint);
        let title = if self.long {
            "No lamp is lit in any of the lighthouses that were asked about it"
        } else {
            "No lamps are lit"
        };
        let empty = if self.page {
            let ghost = GHOST.map(|seen| {
                let fill = paint.muted.alpha(0.15);
                el().h(40.0)
                    .radius(values::CONTROL)
                    .fill(fill)
                    .opacity(seen)
            });
            let light = Button::new("Light one")
                .variant(Variant::Secondary)
                .size(Size::Xs)
                .build(paint);
            let tiles = [
                Tile::new(
                    &CHEVRON,
                    "By hand",
                    "With the switch at the foot of the stairs.",
                )
                .action(light),
                Tile::new(&CHEVRON, "By itself", "At dusk, and in fog."),
            ];
            Empty::page(col().gap(1.0).children(ghost), title)
                .tiles("tiles", tiles.map(|tile| tile.build(paint)))
        } else {
            Empty::notice(&CHEVRON, title)
        };
        let buttons = [
            button("Show all", Variant::Secondary),
            button("Check again", Variant::Ghost),
        ];
        empty
            .words("Light one, and it stands here with the others of the coast.")
            .actions("buttons", buttons)
            .build(paint)
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    for (name, page, high) in [("notice", false, 270.0), ("page", true, 480.0)] {
        for (size_name, wide, more) in [("", 480.0, 0.0), ("-narrow", 300.0, 120.0)] {
            for long in [false, true] {
                let words = if long { "-long" } else { "" };
                stories.push(story(
                    format!("empty-{name}{words}{size_name}-rest"),
                    (wide, high + if page { more } else { 0.0 }),
                    piece(Nothing { page, long }),
                    Then::Still(Look::Rest),
                ));
            }
        }
    }
}
