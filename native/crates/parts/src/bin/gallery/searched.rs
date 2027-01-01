//! A list with a search field.

use rune::{El, col};
use talia_native_parts::menu::Row;
use talia_native_parts::searched::{Choice, Hears, Search, Searched};
use talia_native_parts::{Paint, popover, select};

use super::{Look, PIECE, Part, Story, Then, piece, story};
use crate::{CHEVRON, Gallery};

/// Nothing in the gallery waits for a list to close.
impl Hears for Gallery {
    fn list_is_open(&mut self, _: bool) {}
}

/// What is typed, and whether a row has more than its words.
#[derive(Clone, Copy)]
struct List {
    typed: &'static str,
    long: bool,
    said: bool,
}

impl Part for List {
    fn draw(self, page: &Gallery) -> El {
        list_of(page.paint(), self)
    }
}

fn list_of(paint: Paint, of: List) -> El {
    let name = if of.long {
        "A harbour with a name too long to stand whole in a row"
    } else {
        "Harbour"
    };
    let choices = vec![
        Choice::new("harbour", Row::choice(name, false).icon(&CHEVRON)),
        Choice::new(
            "fog",
            Row::choice("Fog signal", true).icon(&CHEVRON).ticked(),
        ),
        Choice::new(
            "lamp",
            Row::choice("Lamp room", false)
                .icon(&CHEVRON)
                .second("/home/keeper/code/lamp-room"),
        ),
        Choice::new(
            "tides",
            Row::choice("Tides", false).icon(&CHEVRON).detail("Offline"),
        ),
        Choice::new(
            "off",
            Row::choice("Foghorn", false).icon(&CHEVRON).off("Away"),
        ),
    ];
    let list = Searched::new("list", "What to open", choices, |page: &mut Gallery| {
        &mut page.search
    })
    .hint("Search places")
    .wide(260.0);
    let list = if of.said {
        list.said("Showing 5 of 9 places")
    } else {
        list
    };
    let list = list.build(paint, &Search::of(of.typed), PIECE);
    let button = select::button(paint, "Fog signal", true, false).key(PIECE);
    col()
        .padding(8.0)
        .w_full()
        .items_start()
        .child(button.label("What to open"))
        .child(popover::layer())
        .child(popover::float("floated", list))
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    const LIST: (f32, f32) = (280.0, 300.0);
    let list = |typed, long, said| List { typed, long, said };
    // The last is lower than the list, which scrolls in it.
    for (name, size, part) in [
        ("searched-rest", LIST, list("", false, false)),
        ("searched-typed", LIST, list("fog", false, false)),
        ("searched-none", LIST, list("zebra", false, false)),
        ("searched-said", LIST, list("", false, true)),
        ("searched-long", LIST, list("", true, false)),
        ("searched-narrow", (180.0, 300.0), list("", true, false)),
        ("searched-low", (280.0, 150.0), list("", false, false)),
    ] {
        stories.push(story(name, size, piece(part), Then::Still(Look::Rest)));
    }
}
