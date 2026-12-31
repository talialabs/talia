//! Every part in every state it can be in, one picture each, and each change between two states at
//! its start, its middle and its end. `tools/parts-video/pictures.mjs` compares them with the
//! approved ones; `parts-gallery --scene piece` is not needed, the pictures are the gallery.

use std::error::Error;
use std::path::Path;

use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};
use rune::{Align, El, Side, Tx, col, el, icon, row, text};
use rune_kit::Checkbox;
use serde_json::{Value, json};
use talia_native_parts::button::{Button, IconButton, Variant};
use talia_native_parts::choice_card::ChoiceCard;
use talia_native_parts::choices::{Chips, Choice, Segmented};
use talia_native_parts::group::{self, Group};
use talia_native_parts::link::{Link, Tone};
use talia_native_parts::menu::{self, Row};
use talia_native_parts::popover::{self, At};
use talia_native_parts::switch::{Size, Switch};
use talia_native_parts::{Paint, checkbox, dialog, select, values};

use super::{
    Gallery, MESSAGES, RATE, SCALE, SMALL, SWITCH, Shown, THREADS, VARIANTS, asked, host, line_of,
    offer_line,
};

/// The name of what the pointer and the keyboard go to.
const PIECE: &str = "piece";

/// What stands alone in a picture.
#[derive(Clone, Copy, Default)]
pub enum Piece {
    #[default]
    None,
    Switch {
        size: Size,
        on: bool,
        mixed: bool,
        disabled: bool,
    },
    Checkbox {
        on: bool,
        mixed: bool,
        disabled: bool,
    },
    Button {
        variant: Variant,
        words: &'static str,
        on: bool,
        disabled: bool,
    },
    Icon {
        variant: Variant,
    },
    Link {
        tone: Tone,
        words: &'static str,
        disabled: bool,
    },
    /// The box of a row that is itself the checkbox.
    Mark {
        on: bool,
    },
    /// A line of a list with a count, and a button where the count is once the pointer is there.
    Line {
        long: bool,
    },
    /// A line that folds.
    Fold {
        open: bool,
        long: bool,
    },
    Offer {
        shown: bool,
    },
    /// Three segments, the one in the middle on or not. `fill`: as wide as the window.
    Segments {
        on: bool,
        off: bool,
        fill: bool,
    },
    Chips {
        on: bool,
        off: bool,
    },
    Card {
        on: bool,
        off: bool,
        long: bool,
    },
    /// Asked before something is deleted.
    Question {
        open: bool,
        long: bool,
    },
    /// A question with a body, what went wrong, another button at the left, and at work.
    More,
    /// Something to fill in, with a cross and a body that scrolls when it is long.
    Dialog {
        long: bool,
    },
    /// A heading with a button at its right, words under it, and a card with two rows.
    Group {
        long: bool,
    },
    /// The select of the settings, with a line around it.
    Outlined {
        disabled: bool,
    },
    /// The button of a select, and its list while that is open.
    Select {
        open: bool,
        disabled: bool,
        long: bool,
    },
    /// A menu with every kind of row. The pointer and the keyboard go to one of them.
    Menu {
        at: Of,
        long: bool,
    },
}

/// The kinds of a menu's row.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Of {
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
    let glyph = &super::CHEVRON;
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

pub fn view(page: &Gallery) -> El {
    let paint = page.paint();
    let alone = col().padding(8.0).items_start();
    let part = match page.piece {
        Piece::None => return alone,
        Piece::Switch {
            size,
            on,
            mixed,
            disabled,
        } => {
            let part = Switch::new(on).size(size).mixed(mixed).disabled(disabled);
            let part = part.build(paint).label(PIECE);
            if disabled {
                part
            } else {
                part.on_press(|page: &mut Gallery| {
                    if let Piece::Switch { on, .. } = &mut page.piece {
                        *on = !*on;
                    }
                })
            }
        }
        Piece::Checkbox {
            on,
            mixed,
            disabled,
        } => Checkbox::new(on)
            .indeterminate(mixed)
            .disabled(disabled)
            .label(PIECE)
            .hide_label()
            .on_toggle(|page: &mut Gallery| {
                if let Piece::Checkbox { on, .. } = &mut page.piece {
                    *on = !*on;
                }
            })
            .build(&page.kit),
        Piece::Button {
            variant,
            words,
            on,
            disabled,
        } => Button::new(words)
            .variant(variant)
            .icon(&super::CHEVRON)
            .on(on)
            .disabled(disabled)
            .build(paint)
            .label(PIECE),
        Piece::Icon { variant } => IconButton::new(&super::CHEVRON, PIECE)
            .variant(variant)
            .build(paint),
        Piece::Link {
            tone,
            words,
            disabled,
        } => Link::new(words)
            .tone(tone)
            .icon(&super::CHEVRON)
            .disabled(disabled)
            .name(PIECE)
            .build(paint),
        Piece::Mark { on } => row()
            .role("button")
            .label(PIECE)
            .child(checkbox::mark(paint, on)),
        Piece::Line { long } => {
            let name = if long {
                "A line with a name too long to stand whole beside what is at its end"
            } else {
                "Point at this line"
            };
            return col().padding(8.0).w_full().child(
                line_of(paint, name)
                    .role("button")
                    .label(PIECE)
                    .child(super::corner(paint)),
            );
        }
        Piece::Fold { open, long } => {
            let name = if long {
                "A folder with a name too long to stand whole on its line"
            } else {
                "A folder"
            };
            let line = super::folds(paint, name, open).role("button").label(PIECE);
            return col().padding(8.0).w_full().child(line);
        }
        Piece::Segments { on, off, fill } => {
            let segments = Segmented::new("segments", "How to show it").choices(few(on, off));
            let segments = if fill { segments.fill() } else { segments };
            let line = row().w_full().child(segments.build(paint));
            return col().padding(8.0).w_full().child(line);
        }
        Piece::Chips { on, off } => {
            let chips = Chips::new("chips", "Days").choices(few(on, off));
            return col().padding(8.0).w_full().child(chips.build(paint));
        }
        Piece::Card { on, off, long } => {
            let (words, about) = if long {
                (
                    "A name too long to stand on one line",
                    "What it does takes more words than there is room for beside the tick",
                )
            } else {
                ("Claude", "Two accounts")
            };
            let card = ChoiceCard::new(words, on)
                .about(about)
                .label(PIECE)
                .before(icon(&super::CHEVRON, 16.0).color(paint.words))
                .disabled(off)
                .build(paint);
            return col().padding(8.0).w_full().child(card);
        }
        Piece::Offer { shown } => {
            let list = text("The list under it").font(SMALL).color(paint.muted);
            return col()
                .padding(8.0)
                .w_full()
                .children(shown.then(|| offer_line(paint)))
                .child(list);
        }
        Piece::Select {
            open,
            disabled,
            long,
        } => return select_of(paint, open, disabled, long),
        Piece::Menu { at, long } => return menu_of(paint, at, long),
        Piece::Question { open, long } => {
            let words = "It goes for good, and what was said in it. You cannot undo this. ";
            let act = dialog::Act::new("yes", "Delete it", |_: &mut Gallery, _: &mut Tx| {});
            let question = open.then(|| {
                let no = ("no", "Cancel");
                dialog::Question::new("over", "card", "Delete it?", |_: &mut Gallery| {}, no)
                    .words(words.repeat(if long { 24 } else { 1 }))
                    .act(act.variant(Variant::DestructiveOutline))
                    .build(paint)
            });
            return col().w_full().h_full().children(question);
        }
        Piece::More => {
            let act = dialog::Act::new("yes", "Delete it", |_: &mut Gallery, _: &mut Tx| {});
            let of = "What it is about";
            let more = Button::new("More").variant(Variant::Ghost).build(paint);
            let no = ("no", "Cancel");
            let question =
                dialog::Question::new("over", "card", "Delete it?", |_: &mut Gallery| {}, no)
                    .words("It goes for good.")
                    .body([text(of).font(SMALL).color(paint.words)])
                    .error(Some("It is still in use.".to_owned()))
                    .left(more)
                    .act(act.variant(Variant::DestructiveOutline).busy(true))
                    .build(paint);
            return col().w_full().h_full().child(question);
        }
        Piece::Group { long } => {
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
            let title = if long {
                "Everything about the lighthouse that is kept here"
            } else {
                "Lighthouse"
            };
            let add = Button::new("Add").variant(Variant::Secondary).build(paint);
            let card = group::card(paint, ["The lamp", "The foghorn"].map(row_of));
            let group = Group::new(title, card)
                .words(paint, "Kept on this machine.")
                .actions([add]);
            return col().padding(8.0).w_full().child(group.build(paint));
        }
        Piece::Outlined { disabled } => select::outlined(paint, "Whole", false, disabled),
        Piece::Dialog { long } => {
            let line = |at: usize| {
                let line = text(format!("Line {at} of what it is about")).font(SMALL);
                line.color(paint.words)
            };
            let button = |words: &str, variant| Button::new(words).variant(variant).build(paint);
            let dialog = dialog::Dialog::new("over", "card", "Rename it", |_: &mut Gallery| {})
                .words("It is called this everywhere.")
                .body((1..=if long { 24 } else { 2 }).map(line))
                .foot([
                    button("Cancel", Variant::Secondary),
                    button("Save", Variant::Default),
                ])
                .cross("cross", &super::CHEVRON)
                .build(paint);
            return col().w_full().h_full().child(dialog);
        }
    };
    alone.child(part)
}

/// Three to choose from. The one in the middle is what the picture is of.
fn few(on: bool, off: bool) -> [Choice; 3] {
    [("Tokens", !on), (PIECE, on), ("Sessions", false)].map(|(words, on)| {
        let one = Choice::new(words, words, on);
        one.disabled(off && words == PIECE)
    })
}

/// Where the pointer and the keyboard are when the picture is taken.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Rest,
    Pointer,
    Pressed,
    Keys,
}

type News = dyn Fn(&mut Gallery, &mut Tx);

/// What brings a change about.
enum Act {
    /// News of a server, or a timer: nobody did anything.
    Told(Box<News>),
    PointerComes,
    PointerGoes,
    /// The button goes down on the part and stays there.
    Press,
    /// It was down, and is let go.
    Release,
}

enum Then {
    Still(Look),
    /// Taken at once, after `middle` milliseconds and at rest.
    Moves {
        act: Act,
        middle: f64,
    },
}

struct Story {
    name: String,
    width: f32,
    height: f32,
    setup: Box<dyn Fn(&mut Gallery)>,
    /// Something in it turns for as long as it is seen, and asks for its frames.
    turns: bool,
    then: Then,
}

fn story(
    name: impl Into<String>,
    (width, height): (f32, f32),
    setup: impl Fn(&mut Gallery) + 'static,
    then: Then,
) -> Story {
    Story {
        name: name.into(),
        width,
        height,
        setup: Box::new(setup),
        turns: false,
        then,
    }
}

fn piece(piece: Piece) -> impl Fn(&mut Gallery) + 'static {
    move |page| {
        page.shown = Shown::Piece;
        page.piece = piece;
    }
}

fn told(change: impl Fn(&mut Gallery, &mut Tx) + 'static) -> Act {
    Act::Told(Box::new(change))
}

fn turn(to: Piece) -> Act {
    told(move |page, _| page.piece = to)
}

fn moves(act: Act, middle: f64) -> Then {
    Then::Moves { act, middle }
}

const LOOKS: [(&str, Look); 4] = [
    ("rest", Look::Rest),
    ("pointer", Look::Pointer),
    ("pressed", Look::Pressed),
    ("keys", Look::Keys),
];

fn switches(stories: &mut Vec<Story>) {
    const SMALL_BOX: (f32, f32) = (56.0, 36.0);
    let sizes = [
        ("usual", Size::Usual),
        ("small", Size::Small),
        ("tiny", Size::Tiny),
    ];
    for (called, size) in sizes {
        let of = move |on, mixed, disabled| Piece::Switch {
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

fn buttons(stories: &mut Vec<Story>) {
    const BOX: (f32, f32) = (104.0, 44.0);
    let of = |variant, on, disabled| Piece::Button {
        variant,
        words: "Send it",
        on,
        disabled,
    };
    for (name, variant) in VARIANTS {
        for (look_name, look) in LOOKS {
            stories.push(story(
                format!("button-{name}-{look_name}"),
                BOX,
                piece(of(variant, false, false)),
                Then::Still(look),
            ));
        }
        for (look_name, on, disabled) in [("on", true, false), ("disabled", false, true)] {
            stories.push(story(
                format!("button-{name}-{look_name}"),
                BOX,
                piece(of(variant, on, disabled)),
                Then::Still(Look::Rest),
            ));
        }
    }
    for (name, variant) in [
        ("ghost", Variant::Ghost),
        ("ghost-muted", Variant::GhostMuted),
    ] {
        for (look_name, look) in LOOKS {
            stories.push(story(
                format!("icon-button-{name}-{look_name}"),
                (44.0, 44.0),
                piece(Piece::Icon { variant }),
                Then::Still(look),
            ));
        }
    }
    let long = Piece::Button {
        variant: Variant::Secondary,
        words: "What it does takes more words than there is room for",
        on: false,
        disabled: false,
    };
    for (name, size) in [("", (420.0, 44.0)), ("-narrow", (160.0, 44.0))] {
        stories.push(story(
            format!("button-long{name}-rest"),
            size,
            piece(long),
            Then::Still(Look::Rest),
        ));
    }
    stories.push(Story {
        turns: true,
        ..story(
            "button-all",
            (860.0, 460.0),
            |page| page.shown = Shown::Buttons,
            Then::Still(Look::Rest),
        )
    });
    let muted = of(Variant::GhostMuted, false, false);
    for (name, act) in [
        ("button-pointer-comes", Act::PointerComes),
        ("button-pointer-goes", Act::PointerGoes),
        ("button-press", Act::Press),
        ("button-release", Act::Release),
    ] {
        stories.push(story(name, BOX, piece(muted), moves(act, 50.0)));
    }
}

fn badges(stories: &mut Vec<Story>) {
    // In the narrow one only the label from outside gives way.
    for (name, room) in [
        ("badge-all", (560.0, 260.0)),
        ("badge-narrow", (260.0, 260.0)),
    ] {
        stories.push(story(
            name,
            room,
            |page| page.shown = Shown::Badges,
            Then::Still(Look::Rest),
        ));
    }
}

fn links(stories: &mut Vec<Story>) {
    const BOX: (f32, f32) = (104.0, 44.0);
    let of = |tone, words, disabled| Piece::Link {
        tone,
        words,
        disabled,
    };
    for (name, tone) in [
        ("default", Tone::Default),
        ("muted", Tone::Muted),
        ("destructive", Tone::Destructive),
        ("picker", Tone::Picker),
    ] {
        for (look_name, look) in LOOKS {
            stories.push(story(
                format!("link-{name}-{look_name}"),
                BOX,
                piece(of(tone, "Send it", false)),
                Then::Still(look),
            ));
        }
        stories.push(story(
            format!("link-{name}-disabled"),
            BOX,
            piece(of(tone, "Send it", true)),
            Then::Still(Look::Rest),
        ));
    }
    let long = "What it does takes more words than there is room for";
    stories.push(story(
        "link-long-narrow-pointer",
        (160.0, 44.0),
        piece(of(Tone::Default, long, false)),
        Then::Still(Look::Pointer),
    ));
}

fn boxes(stories: &mut Vec<Story>) {
    const BOX: (f32, f32) = (40.0, 36.0);
    for (value, on, mixed) in [
        ("off", false, false),
        ("on", true, false),
        ("mixed", true, true),
    ] {
        let of = move |disabled| Piece::Checkbox {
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
            piece(Piece::Mark { on }),
            Then::Still(Look::Rest),
        ));
    }
    let of = |on| Piece::Checkbox {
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

fn choices(stories: &mut Vec<Story>) {
    const BOX: (f32, f32) = (230.0, 44.0);
    const CARD: (f32, f32) = (220.0, 72.0);
    type Of = fn(bool, bool) -> Piece;
    let kinds: [(&str, (f32, f32), Of); 3] = [
        ("segments", BOX, |on, off| Piece::Segments {
            on,
            off,
            fill: false,
        }),
        ("chips", BOX, |on, off| Piece::Chips { on, off }),
        ("choice-card", CARD, |on, off| Piece::Card {
            on,
            off,
            long: false,
        }),
    ];
    for (name, size, of) in kinds {
        for (value, on) in [("off", false), ("on", true)] {
            for (look_name, look) in LOOKS {
                stories.push(story(
                    format!("{name}-{value}-{look_name}"),
                    size,
                    piece(of(on, false)),
                    Then::Still(look),
                ));
            }
        }
        stories.push(story(
            format!("{name}-disabled"),
            size,
            piece(of(false, true)),
            Then::Still(Look::Rest),
        ));
    }
    let segments = |fill| Piece::Segments {
        on: true,
        off: false,
        fill,
    };
    let chips = Piece::Chips {
        on: true,
        off: false,
    };
    let long = Piece::Card {
        on: true,
        off: false,
        long: true,
    };
    for (name, size, shown) in [
        ("segments-fill-rest", (320.0, 44.0), segments(true)),
        ("segments-narrow-rest", (150.0, 72.0), segments(false)),
        ("chips-narrow-rest", (150.0, 80.0), chips),
        ("choice-card-long-rest", (200.0, 160.0), long),
    ] {
        stories.push(story(name, size, piece(shown), Then::Still(Look::Rest)));
    }
}

fn lines(stories: &mut Vec<Story>) {
    const WIDE: (f32, f32) = (260.0, 48.0);
    const NARROW: (f32, f32) = (160.0, 48.0);
    for (width, size) in [("", WIDE), ("-narrow", NARROW)] {
        for long in [false, true] {
            let words = if long { "-long" } else { "" };
            for (look_name, look) in LOOKS {
                stories.push(story(
                    format!("line{words}{width}-{look_name}"),
                    size,
                    piece(Piece::Line { long }),
                    Then::Still(look),
                ));
                stories.push(story(
                    format!("fold-shut{words}{width}-{look_name}"),
                    size,
                    piece(Piece::Fold { open: false, long }),
                    Then::Still(look),
                ));
            }
            stories.push(story(
                format!("fold-open{words}{width}-rest"),
                size,
                piece(Piece::Fold { open: true, long }),
                Then::Still(Look::Rest),
            ));
        }
    }
    let line = Piece::Line { long: false };
    let pointed = [
        ("line-pointer-comes", Act::PointerComes),
        ("line-pointer-goes", Act::PointerGoes),
        ("line-press", Act::Press),
        ("line-release", Act::Release),
    ];
    for (name, act) in pointed {
        stories.push(story(name, WIDE, piece(line), moves(act, 75.0)));
    }
    let (shut, open) = (
        Piece::Fold {
            open: false,
            long: false,
        },
        Piece::Fold {
            open: true,
            long: false,
        },
    );
    stories.push(story(
        "fold-opens",
        WIDE,
        piece(shut),
        moves(turn(open), 75.0),
    ));
    stories.push(story(
        "fold-shuts",
        WIDE,
        piece(open),
        moves(turn(shut), 75.0),
    ));
    let (gone, here) = (Piece::Offer { shown: false }, Piece::Offer { shown: true });
    for (width, size) in [("", (260.0, 72.0)), ("-narrow", (160.0, 72.0))] {
        stories.push(story(
            format!("offer{width}-rest"),
            size,
            piece(here),
            Then::Still(Look::Rest),
        ));
    }
    for (name, from, to) in [("offer-comes", gone, here), ("offer-goes", here, gone)] {
        let act = told(move |page, tx| {
            tx.animated();
            page.piece = to;
        });
        stories.push(story(name, (260.0, 72.0), piece(from), moves(act, 100.0)));
    }
}

fn menus(stories: &mut Vec<Story>) {
    const BUTTON: (f32, f32) = (200.0, 44.0);
    const LIST: (f32, f32) = (240.0, 150.0);
    const MENU: (f32, f32) = (280.0, 480.0);
    let select = |open, disabled, long| Piece::Select {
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
                piece(Piece::Menu { at, long: false }),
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
            piece(Piece::Menu { at, long }),
            Then::Still(Look::Rest),
        ));
    }
    let (shut, open) = (select(false, false, false), select(true, false, false));
    for (name, from, to) in [("select-opens", shut, open), ("select-shuts", open, shut)] {
        stories.push(story(name, LIST, piece(from), moves(turn(to), 50.0)));
    }
}

fn surfaces(stories: &mut Vec<Story>) {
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

fn groups(stories: &mut Vec<Story>) {
    for (width, size) in [("", (420.0, 170.0)), ("-narrow", (260.0, 230.0))] {
        for long in [false, true] {
            let words = if long { "-long" } else { "" };
            stories.push(story(
                format!("group{words}{width}-rest"),
                size,
                piece(Piece::Group { long }),
                Then::Still(Look::Rest),
            ));
        }
    }
    for (look_name, look) in LOOKS {
        stories.push(story(
            format!("select-outlined-{look_name}"),
            (180.0, 44.0),
            piece(Piece::Outlined { disabled: false }),
            Then::Still(look),
        ));
    }
    stories.push(story(
        "select-outlined-disabled",
        (180.0, 44.0),
        piece(Piece::Outlined { disabled: true }),
        Then::Still(Look::Rest),
    ));
}

fn dialogs(stories: &mut Vec<Story>) {
    const WIDE: (f32, f32) = (600.0, 360.0);
    const NARROW: (f32, f32) = (320.0, 360.0);
    const LOW: (f32, f32) = (600.0, 180.0);
    for (width, size) in [("", WIDE), ("-narrow", NARROW), ("-low", LOW)] {
        for long in [false, true] {
            let words = if long { "-long" } else { "" };
            for (name, part) in [
                ("question", Piece::Question { open: true, long }),
                ("dialog", Piece::Dialog { long }),
            ] {
                stories.push(story(
                    format!("{name}{words}{width}-rest"),
                    size,
                    piece(part),
                    Then::Still(Look::Rest),
                ));
            }
        }
    }
    stories.push(story(
        "question-more",
        WIDE,
        piece(Piece::More),
        Then::Still(Look::Rest),
    ));
    let of = |open| Piece::Question { open, long: false };
    for (name, from, to) in [
        ("question-comes", of(false), of(true)),
        ("question-goes", of(true), of(false)),
    ] {
        let act = told(move |page, tx| {
            tx.animated();
            page.piece = to;
        });
        stories.push(story(name, WIDE, piece(from), moves(act, 100.0)));
    }
}

fn messages(stories: &mut Vec<Story>) {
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

fn threads(stories: &mut Vec<Story>) {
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

/// A second in few steps: each draws the window, which nobody looks at.
fn settle(stepper: &mut HeadlessStepper<Gallery>) -> Result<(), Box<dyn Error>> {
    for _ in 0..20 {
        stepper.step_by(0.05)?;
    }
    Ok(())
}

/// Where the middle of the part is.
fn middle_of(stepper: &HeadlessStepper<Gallery>) -> Result<(f32, f32), Box<dyn Error>> {
    let all = stepper.runtime().elements();
    let part = all
        .iter()
        .find(|one| one.label.as_deref() == Some(PIECE))
        .ok_or("no part to point at")?;
    let [x, y, wide, high] = part.rect;
    // Towards the start of a line, where no button of its own is.
    Ok((x + (wide / 2.0).min(24.0), y + high / 2.0))
}

/// Takes the pointer or the keyboard where the look wants it.
fn attend(stepper: &mut HeadlessStepper<Gallery>, look: Look) -> Result<(), Box<dyn Error>> {
    if look == Look::Rest {
        return Ok(());
    }
    if look == Look::Keys {
        let role = stepper
            .runtime()
            .elements()
            .iter()
            .find(|one| one.label.as_deref() == Some(PIECE))
            .map(|one| one.role.to_string())
            .ok_or("no part to go to")?;
        // Nothing to go to where the part is switched off: its picture stays that of rest.
        let _ = stepper.runtime_mut().try_focus_by_role(&role, PIECE);
        return Ok(());
    }
    let (x, y) = middle_of(stepper)?;
    stepper.runtime_mut().pointer_move(x, y);
    if look == Look::Pressed {
        settle(stepper)?;
        stepper.runtime_mut().pointer_down(x, y);
    }
    Ok(())
}

fn act(stepper: &mut HeadlessStepper<Gallery>, act: &Act) -> Result<(), Box<dyn Error>> {
    match act {
        Act::Told(change) => stepper.update(|page, tx| change(page, tx)),
        Act::PointerGoes => stepper.runtime_mut().pointer_leave(),
        Act::PointerComes | Act::Press | Act::Release => {
            let (x, y) = middle_of(stepper)?;
            let runtime = stepper.runtime_mut();
            match act {
                Act::Press => runtime.pointer_down(x, y),
                Act::Release => runtime.pointer_up(x, y),
                _ => runtime.pointer_move(x, y),
            }
        }
    }
    Ok(())
}

/// The picture of this moment, named for its moment and theme.
fn take(
    stepper: &mut HeadlessStepper<Gallery>,
    out: &Path,
    name: &str,
) -> Result<(), Box<dyn Error>> {
    let picture = stepper.read_rgba_buffer()?;
    let file = format!("{name}-{}x{}.rgba", picture.width, picture.height);
    std::fs::write(out.join(file), &picture.bytes)?;
    Ok(())
}

fn draw(story: &Story, dark: bool, out: &Path) -> Result<Vec<Value>, Box<dyn Error>> {
    let theme = if dark { "dark" } else { "light" };
    let size = (story.width, story.height);
    let config = HeadlessStepperConfig {
        size: Some(size),
        scale: SCALE,
        fps: RATE,
        dark,
        ..HeadlessStepperConfig::default()
    };
    let scenes = (
        super::scene(THREADS),
        super::scene(SWITCH),
        super::scene(MESSAGES),
    );
    let mut stepper = host(dark, scenes.0, scenes.1, scenes.2).headless_stepper(config)?;
    stepper.update(|page, _| (story.setup)(page));
    settle(&mut stepper)?;
    let mut names = Vec::new();
    let name = &story.name;
    match &story.then {
        Then::Still(look) => {
            attend(&mut stepper, *look)?;
            settle(&mut stepper)?;
            let called = format!("{name}.{theme}");
            take(&mut stepper, out, &called)?;
            names.push(called);
        }
        Then::Moves { act: what, middle } => {
            // What goes has to be there first.
            match what {
                Act::PointerGoes => attend(&mut stepper, Look::Pointer)?,
                Act::Release => attend(&mut stepper, Look::Pressed)?,
                Act::Press => attend(&mut stepper, Look::Pointer)?,
                Act::Told(_) | Act::PointerComes => {}
            }
            settle(&mut stepper)?;
            act(&mut stepper, what)?;
            stepper.step_by(0.0)?;
            let start = format!("{name}.start.{theme}");
            take(&mut stepper, out, &start)?;
            let mut at = 0.0;
            while at + 0.01 < *middle {
                stepper.step_by(1.0 / RATE)?;
                at += 1000.0 / RATE;
            }
            let half = format!("{name}.middle.{theme}");
            take(&mut stepper, out, &half)?;
            settle(&mut stepper)?;
            let end = format!("{name}.end.{theme}");
            take(&mut stepper, out, &end)?;
            names.extend([start, half, end]);
        }
    }
    let asked = asked(&mut stepper);
    Ok(names
        .into_iter()
        .map(|picture| json!({ "picture": picture, "width": story.width, "height": story.height, "asked": asked, "turns": story.turns }))
        .collect())
}

/// Every picture into `out`, and `states.json` with what was asked for at rest.
pub fn record(out: &Path, only: &str) -> Result<(), Box<dyn Error>> {
    let mut stories = Vec::new();
    switches(&mut stories);
    buttons(&mut stories);
    badges(&mut stories);
    links(&mut stories);
    boxes(&mut stories);
    choices(&mut stories);
    lines(&mut stories);
    menus(&mut stories);
    surfaces(&mut stories);
    dialogs(&mut stories);
    groups(&mut stories);
    messages(&mut stories);
    threads(&mut stories);
    std::fs::create_dir_all(out)?;
    let mut all = Vec::new();
    for story in stories.iter().filter(|one| one.name.starts_with(only)) {
        for dark in [false, true] {
            all.extend(draw(story, dark, out)?);
        }
    }
    if all.is_empty() {
        return Err(format!("no part's name begins with {only:?}").into());
    }
    std::fs::write(out.join("states.json"), Value::from(all).to_string())?;
    Ok(())
}
