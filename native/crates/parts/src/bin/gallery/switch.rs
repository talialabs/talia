//! The switch.

use rune::El;
use talia_native_parts::switch::{Size, Switch};

use super::{LOOKS, Look, PIECE, Part, Story, Then, alone, moves, piece, story, turn};
use crate::Gallery;

#[derive(Clone, Copy)]
struct Turns {
    size: Size,
    on: bool,
    mixed: bool,
    disabled: bool,
}

impl Part for Turns {
    fn draw(self, page: &Gallery) -> El {
        let part = Switch::new(self.on)
            .size(self.size)
            .mixed(self.mixed)
            .disabled(self.disabled)
            .build(page.paint())
            .label(PIECE);
        if self.disabled {
            return alone(part);
        }
        alone(part.on_press(move |page: &mut Gallery| {
            page.show(Self {
                on: !self.on,
                ..self
            });
        }))
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    const SMALL_BOX: (f32, f32) = (56.0, 36.0);
    let sizes = [
        ("usual", Size::Usual),
        ("small", Size::Small),
        ("tiny", Size::Tiny),
    ];
    for (called, size) in sizes {
        let of = move |on, mixed, disabled| Turns {
            size,
            on,
            mixed,
            disabled,
        };
        for (value, on, mixed) in [
            ("off", false, false),
            ("on", true, false),
            ("mixed", false, true),
        ] {
            for (look_name, look) in LOOKS {
                let name = format!("switch-{called}-{value}-{look_name}");
                stories.push(story(
                    name,
                    SMALL_BOX,
                    piece(of(on, mixed, false)),
                    Then::Still(look),
                ));
            }
            for (look_name, look) in [
                ("disabled", Look::Rest),
                ("disabled-pointer", Look::Pointer),
            ] {
                let name = format!("switch-{called}-{value}-{look_name}");
                stories.push(story(
                    name,
                    SMALL_BOX,
                    piece(of(on, mixed, true)),
                    Then::Still(look),
                ));
            }
        }
        let (off, on) = (of(false, false, false), of(true, false, false));
        for (name, from, to) in [("turns-on", off, on), ("turns-off", on, off)] {
            stories.push(story(
                format!("switch-{called}-{name}"),
                SMALL_BOX,
                piece(from),
                moves(turn(to), 50.0),
            ));
        }
    }
}
