//! The box that changes its size, at the foot of the window.

use super::{Look, Story, Then, moves, story, told};
use crate::{Gallery, Shown};

pub(super) fn stories(stories: &mut Vec<Story>) {
    const WIDE: (f32, f32) = (480.0, 240.0);
    let filled = |face: Option<(&'static str, [f32; 2])>| {
        move |page: &mut Gallery| {
            page.shown = Shown::Surface;
            page.face = face.map(|(words, size)| (words.to_owned(), size));
        }
    };
    let small = Some(("Working 3s", [116.0, 32.0]));
    let wide = Some(("Check the charts", [352.0, 32.0]));
    let tall = Some(("npm run db:reset", [352.0, 168.0]));
    for (name, size, face) in [
        ("surface-small-rest", WIDE, small),
        ("surface-wide-rest", WIDE, wide),
        ("surface-tall-rest", WIDE, tall),
        // A window narrower than what is in it.
        ("surface-wide-narrow-rest", (260.0, 240.0), wide),
    ] {
        stories.push(story(name, size, filled(face), Then::Still(Look::Rest)));
    }
    for (name, from, to, middle) in [
        ("surface-comes", None, small, 75.0),
        ("surface-grows-wide", small, wide, 100.0),
        ("surface-grows-high", wide, tall, 100.0),
        ("surface-goes", small, None, 50.0),
    ] {
        let act = told(move |page, tx| {
            page.fill(to.map(|(words, size)| (words.to_owned(), size)), tx);
        });
        stories.push(story(name, WIDE, filled(from), moves(act, middle)));
    }
}
