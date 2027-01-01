//! A list whose rows come, go and move.

use super::{Look, Story, Then, moves, story, told};
use crate::{Gallery, Shown};

pub(super) fn stories(stories: &mut Vec<Story>) {
    const WIDE: (f32, f32) = (272.0, 432.0);
    const NARROW: (f32, f32) = (200.0, 432.0);
    let rows = |names: &'static str| {
        move |page: &mut Gallery| {
            page.shown = Shown::List;
            page.rows = names.chars().map(String::from).collect();
        }
    };
    let long = |page: &mut Gallery| {
        for lines in page.words.values_mut() {
            lines[1] = format!("{} {} {}", lines[1], lines[1], lines[1]);
        }
    };
    for (width, size) in [("", WIDE), ("-narrow", NARROW)] {
        stories.push(story(
            format!("list{width}-rest"),
            size,
            rows("abcde"),
            Then::Still(Look::Rest),
        ));
        stories.push(story(
            format!("list-long{width}-rest"),
            size,
            move |page: &mut Gallery| {
                rows("abcde")(page);
                long(page);
            },
            Then::Still(Look::Rest),
        ));
    }
    for (name, from, to) in [
        ("list-row-leaves", "abcde", "abde"),
        ("list-row-comes", "abde", "abcde"),
        ("list-row-to-top", "abcde", "dabce"),
    ] {
        let act = told(move |page, tx| {
            page.change(to.chars().map(String::from).collect(), tx);
        });
        stories.push(story(name, WIDE, rows(from), moves(act, 75.0)));
    }
}
