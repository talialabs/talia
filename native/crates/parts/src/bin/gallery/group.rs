//! A group of the settings, and the select that stands in its rows.

use rune::{El, col, row, text};
use talia_native_parts::button::{Button, Variant};
use talia_native_parts::group::{self, Group};
use talia_native_parts::{select, values};

use super::{LOOKS, Look, Part, Story, Then, alone, piece, story};
use crate::{Gallery, SMALL};

/// A heading with a button at its right, words under it, and a card with two rows.
#[derive(Clone, Copy)]
struct Rows {
    long: bool,
}

impl Part for Rows {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let row_of = |words: &str| {
            let words = text(words.to_owned()).font(SMALL).color(paint.words);
            let end = select::outlined(paint, "Whole", false, false);
            row()
                .px(values::GROUP_WIDE)
                .py(values::GROUP_HIGH)
                .gap(8.0)
                .items_center()
                .child(words.grow(1.0).min_w(0.0).wrap())
                .child(end)
        };
        let title = if self.long {
            "Everything about the lighthouse that is kept here"
        } else {
            "Lighthouse"
        };
        let add = Button::new("Add").variant(Variant::Secondary).build(paint);
        let card = group::card(paint, ["The lamp", "The foghorn"].map(row_of));
        let group = Group::new(title, card)
            .words(paint, "Kept on this machine.")
            .actions([add]);
        col().padding(8.0).w_full().child(group.build(paint))
    }
}

/// The select of the settings, with a line around it.
#[derive(Clone, Copy)]
struct Outlined {
    disabled: bool,
}

impl Part for Outlined {
    fn draw(self, page: &Gallery) -> El {
        alone(select::outlined(
            page.paint(),
            "Whole",
            false,
            self.disabled,
        ))
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    for (width, size) in [("", (420.0, 170.0)), ("-narrow", (260.0, 230.0))] {
        for long in [false, true] {
            let words = if long { "-long" } else { "" };
            stories.push(story(
                format!("group{words}{width}-rest"),
                size,
                piece(Rows { long }),
                Then::Still(Look::Rest),
            ));
        }
    }
    for (look_name, look) in LOOKS {
        stories.push(story(
            format!("select-outlined-{look_name}"),
            (180.0, 44.0),
            piece(Outlined { disabled: false }),
            Then::Still(look),
        ));
    }
    stories.push(story(
        "select-outlined-disabled",
        (180.0, 44.0),
        piece(Outlined { disabled: true }),
        Then::Still(Look::Rest),
    ));
}
