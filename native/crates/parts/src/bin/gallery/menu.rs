//! A menu, and a select with its list.

use rune::{Align, El, Side, col, el};
use talia_native_parts::menu::{self, Row};
use talia_native_parts::popover::{self, At};
use talia_native_parts::{Paint, select};

use super::{LOOKS, Look, PIECE, Part, Story, Then, moves, piece, story, turn};
use crate::{CHEVRON, Gallery};

/// The kinds of a menu's row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    Action,
    Destroys,
    Off,
    On,
    NotOn,
    Chosen,
    NotChosen,
}

const KINDS: [(&str, Of); 7] = [
    ("action", Of::Action),
    ("destroys", Of::Destroys),
    ("off", Of::Off),
    ("check-on", Of::On),
    ("check-off", Of::NotOn),
    ("choice-on", Of::Chosen),
    ("choice-off", Of::NotChosen),
];

/// Under the element with this key.
fn under(anchor: &str) -> At {
    At {
        anchor: anchor.into(),
        side: Side::Bottom,
        align: Align::Start,
    }
}

fn select_of(paint: Paint, open: bool, disabled: bool, long: bool) -> El {
    let chosen = if long {
        "A choice with a name too long to stand whole in the button"
    } else {
        "Newest first"
    };
    let button = select::button(paint, chosen, open, disabled)
        .key("opener")
        .label(PIECE);
    let list = open.then(|| {
        let rows = [(chosen, true), ("Oldest first", false), ("By name", false)];
        let rows = rows.map(|(words, on)| Row::choice(words, on).build(paint).key(words));
        menu::menu::<Gallery>(paint, under("opener"), 640.0, rows).key("list")
    });
    col()
        .padding(8.0)
        .w_full()
        .items_start()
        .child(button)
        .child(popover::layer())
        .child(popover::float("floated", list))
}

fn menu_of(paint: Paint, marked: Of, long: bool) -> El {
    let glyph = &CHEVRON;
    let away = if long {
        "Take away what has a name too long for the menu"
    } else {
        "Take away"
    };
    let one = |of: Of, row: Row| {
        let row = row.build(paint).key(format!("{}", of as u8));
        if of == marked { row.label(PIECE) } else { row }
    };
    let rows = [
        menu::heading(paint, "What to do").key("heading"),
        one(Of::Action, Row::new("Keep it").icon(glyph).keys("⌘K")),
        Row::new("Snooze")
            .inset()
            .detail("18:00")
            .build(paint)
            .key("detail"),
        one(Of::Destroys, Row::new(away).destroys().icon(glyph)),
        one(
            Of::Off,
            Row::new("Not now").icon(glyph).off("The server is away"),
        ),
        Row::new("Ask a question")
            .icon(glyph)
            .second("Opens a thread that knows which one you mean.")
            .build(paint)
            .key("second"),
        Row::new("Harbour")
            .before(el().size(16.0, 16.0).radius(8.0).fill(paint.input))
            .build(paint)
            .key("own"),
        Row::new("Bug")
            .icon_in(glyph, paint.red)
            .build(paint)
            .key("coloured"),
        menu::separator(paint).key("line"),
        one(Of::On, Row::check("Wrap lines", true)),
        one(Of::NotOn, Row::check("Whole files", false)),
        menu::separator(paint).key("second-line"),
        one(Of::Chosen, Row::choice("Newest first", true)),
        one(Of::NotChosen, Row::choice("Oldest first", false)),
    ];
    let panel = menu::menu::<Gallery>(paint, under("opener"), 640.0, rows).key("panel");
    col()
        .padding(8.0)
        .w_full()
        .child(el().key("opener").size(1.0, 1.0))
        .child(popover::layer())
        .child(popover::float("floated", [panel]))
}

/// The button of a select, and its list while that is open.
#[derive(Clone, Copy)]
struct Select {
    open: bool,
    disabled: bool,
    long: bool,
}

impl Part for Select {
    fn draw(self, page: &Gallery) -> El {
        select_of(page.paint(), self.open, self.disabled, self.long)
    }
}

/// A menu with every kind of row. The pointer and the keyboard go to one of them.
#[derive(Clone, Copy)]
struct Menu {
    at: Of,
    long: bool,
}

impl Part for Menu {
    fn draw(self, page: &Gallery) -> El {
        menu_of(page.paint(), self.at, self.long)
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    const BUTTON: (f32, f32) = (200.0, 44.0);
    const LIST: (f32, f32) = (240.0, 150.0);
    const MENU: (f32, f32) = (280.0, 480.0);
    let select = |open, disabled, long| Select {
        open,
        disabled,
        long,
    };
    for (look_name, look) in LOOKS {
        stories.push(story(
            format!("select-{look_name}"),
            BUTTON,
            piece(select(false, false, false)),
            Then::Still(look),
        ));
    }
    for (name, size, part) in [
        ("select-disabled", BUTTON, select(false, true, false)),
        ("select-long", BUTTON, select(false, false, true)),
        ("select-open", LIST, select(true, false, false)),
        ("select-open-long", LIST, select(true, false, true)),
    ] {
        stories.push(story(name, size, piece(part), Then::Still(Look::Rest)));
    }
    for (name, at) in KINDS {
        for (look_name, look) in [("pointer", Look::Pointer), ("keys", Look::Keys)] {
            stories.push(story(
                format!("menu-{name}-{look_name}"),
                MENU,
                piece(Menu { at, long: false }),
                Then::Still(look),
            ));
        }
    }
    // The last is lower than the menu, which scrolls in it.
    for (name, size, long) in [
        ("menu-rest", MENU, false),
        ("menu-long", MENU, true),
        ("menu-narrow", (180.0, 520.0), true),
        ("menu-low", (280.0, 160.0), false),
    ] {
        let at = Of::Action;
        stories.push(story(
            name,
            size,
            piece(Menu { at, long }),
            Then::Still(Look::Rest),
        ));
    }
    let (shut, open) = (select(false, false, false), select(true, false, false));
    for (name, from, to) in [("select-opens", shut, open), ("select-shuts", open, shut)] {
        stories.push(story(name, LIST, piece(from), moves(turn(to), 50.0)));
    }
}
