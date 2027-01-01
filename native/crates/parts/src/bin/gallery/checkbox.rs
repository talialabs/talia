//! The checkbox, and its box in a row that is itself the checkbox.

use rune::{El, row};
use rune_kit::Checkbox;
use talia_native_parts::checkbox;

use super::{LOOKS, Look, PIECE, Part, Story, Then, alone, moves, piece, story, turn};
use crate::Gallery;

#[derive(Clone, Copy)]
struct Ticks {
    on: bool,
    mixed: bool,
    disabled: bool,
}

impl Part for Ticks {
    fn draw(self, page: &Gallery) -> El {
        let part = Checkbox::new(self.on)
            .indeterminate(self.mixed)
            .disabled(self.disabled)
            .label(PIECE)
            .hide_label()
            .on_toggle(move |page: &mut Gallery| {
                page.show(Self {
                    on: !self.on,
                    ..self
                });
            });
        alone(part.build(&page.kit))
    }
}

#[derive(Clone, Copy)]
struct Mark {
    on: bool,
}

impl Part for Mark {
    fn draw(self, page: &Gallery) -> El {
        let mark = checkbox::mark(page.paint(), self.on);
        alone(row().role("button").label(PIECE).child(mark))
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    const BOX: (f32, f32) = (40.0, 36.0);
    for (value, on, mixed) in [
        ("off", false, false),
        ("on", true, false),
        ("mixed", true, true),
    ] {
        let of = move |disabled| Ticks {
            on,
            mixed,
            disabled,
        };
        for (look_name, look) in LOOKS {
            let name = format!("checkbox-{value}-{look_name}");
            stories.push(story(name, BOX, piece(of(false)), Then::Still(look)));
        }
        for (look_name, look) in [
            ("disabled", Look::Rest),
            ("disabled-pointer", Look::Pointer),
        ] {
            let name = format!("checkbox-{value}-{look_name}");
            stories.push(story(name, BOX, piece(of(true)), Then::Still(look)));
        }
    }
    for (value, on) in [("off", false), ("on", true)] {
        let name = format!("mark-{value}");
        stories.push(story(
            name,
            BOX,
            piece(Mark { on }),
            Then::Still(Look::Rest),
        ));
    }
    let of = |on| Ticks {
        on,
        mixed: false,
        disabled: false,
    };
    for (name, from, to) in [("ticked", false, true), ("unticked", true, false)] {
        stories.push(story(
            format!("checkbox-{name}"),
            BOX,
            piece(of(from)),
            moves(turn(of(to)), 50.0),
        ));
    }
}
