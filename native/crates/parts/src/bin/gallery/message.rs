//! The messages over the window.

use super::{Look, Story, Then, moves, story, told};
use crate::{Gallery, Shown};

pub(super) fn stories(stories: &mut Vec<Story>) {
    const WIDE: (f32, f32) = (420.0, 280.0);
    const NARROW: (f32, f32) = (260.0, 280.0);
    let shown = |names: &'static [&'static str]| {
        move |page: &mut Gallery| {
            page.shown = Shown::Messages;
            page.messages = names.iter().map(|one| (*one).to_owned()).collect();
        }
    };
    for (width, size) in [("", WIDE), ("-narrow", NARROW)] {
        stories.push(story(
            format!("message{width}-rest"),
            size,
            shown(&["saved", "long"]),
            Then::Still(Look::Rest),
        ));
    }
    let tell = |names: &'static [&'static str]| {
        told(move |page, tx| {
            page.tell(names.iter().map(|one| (*one).to_owned()).collect(), tx);
        })
    };
    for (name, from, to) in [
        ("message-comes", &[][..], &["saved"][..]),
        (
            "message-comes-second",
            &["saved"][..],
            &["long", "saved"][..],
        ),
        (
            "message-leaves-one-of-two",
            &["long", "saved"][..],
            &["saved"][..],
        ),
        ("message-leaves-last", &["saved"][..], &[][..]),
    ] {
        stories.push(story(name, WIDE, shown(from), moves(tell(to), 150.0)));
    }
}
