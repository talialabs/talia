//! The steps of a window that has several.

use rune::{El, col};
use talia_native_parts::steps::{Inks, Step, steps};

use super::{LOOKS, Look, PIECE, Part, Story, Then, piece, story};
use crate::{Gallery, color};

/// Three of them, and the first is what the pointer and the keyboard go to.
#[derive(Clone, Copy)]
struct Three {
    now: usize,
    /// Those behind the present one cannot be gone to yet.
    in_order: bool,
    long: bool,
}

const USUAL: Three = Three {
    now: 1,
    in_order: false,
    long: false,
};

impl Part for Three {
    fn draw(self, page: &Gallery) -> El {
        // Those of the app's `Look`.
        let inks = if page.dark {
            [color("#5ed56b"), color("#97b2ff")]
        } else {
            [color("#006a0f"), color("#002dcc")]
        };
        let [done, now] = inks;
        let last = if self.long {
            "Configuration of what the lighthouse keeps"
        } else {
            "Config"
        };
        let all = [PIECE, "Identity", last].into_iter().enumerate();
        let all = all.map(|(at, name)| {
            Step::new(format!("step-{at}"), name)
                .disabled(self.in_order && at > self.now)
                .on_press(|_: &mut Gallery| ())
        });
        let all = steps(page.paint(), Inks { done, now }, "steps", self.now, all);
        col().padding(8.0).w_full().child(all)
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    for (name, look) in LOOKS {
        stories.push(story(
            format!("steps-{name}"),
            (320.0, 40.0),
            piece(USUAL),
            Then::Still(look),
        ));
    }
    let others = [
        ("first", Three { now: 0, ..USUAL }, (320.0, 40.0)),
        ("last", Three { now: 2, ..USUAL }, (320.0, 40.0)),
        (
            "in-order",
            Three {
                now: 0,
                in_order: true,
                ..USUAL
            },
            (320.0, 40.0),
        ),
        (
            "narrow-long",
            Three {
                long: true,
                ..USUAL
            },
            (220.0, 100.0),
        ),
    ];
    for (name, part, room) in others {
        stories.push(story(
            format!("steps-{name}"),
            room,
            piece(part),
            Then::Still(Look::Rest),
        ));
    }
}
