//! Buttons, with words and as an icon alone.

use rune::{El, col, row, text};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

use super::{Act, LOOKS, Look, PIECE, Part, Story, Then, alone, moves, piece, story};
use crate::{CHEVRON, Gallery, SMALL};

/// Each kind of button, with the name its pictures have.
const VARIANTS: [(&str, Variant); 7] = [
    ("default", Variant::Default),
    ("secondary", Variant::Secondary),
    ("outline", Variant::Outline),
    ("ghost", Variant::Ghost),
    ("ghost-muted", Variant::GhostMuted),
    ("destructive", Variant::Destructive),
    ("destructive-outline", Variant::DestructiveOutline),
];
const SIZES: [Size; 7] = [
    Size::Micro,
    Size::Xs,
    Size::Compact,
    Size::Sm,
    Size::Default,
    Size::Lg,
    Size::Xl,
];
const SQUARES: [Square; 6] = [
    Square::Tiny,
    Square::Micro,
    Square::Xs,
    Square::Sm,
    Square::Lg,
    Square::Xl,
];

#[derive(Clone, Copy)]
struct Words {
    variant: Variant,
    words: &'static str,
    on: bool,
    disabled: bool,
}

impl Part for Words {
    fn draw(self, page: &Gallery) -> El {
        let button = Button::new(self.words)
            .variant(self.variant)
            .icon(&CHEVRON)
            .on(self.on)
            .disabled(self.disabled);
        alone(button.build(page.paint()).label(PIECE))
    }
}

#[derive(Clone, Copy)]
struct Alone {
    variant: Variant,
}

impl Part for Alone {
    fn draw(self, page: &Gallery) -> El {
        let button = IconButton::new(&CHEVRON, PIECE).variant(self.variant);
        alone(button.build(page.paint()))
    }
}

/// Each kind plain, with an icon, with an arrow, on, switched off and at work, with words and as an
/// icon alone; under them each size.
#[derive(Clone, Copy)]
pub struct Every;

impl Part for Every {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let line = || row().gap(8.0).items_center();
        let kinds = VARIANTS.map(|(name, variant)| {
            let words = Button::new("Send it").variant(variant);
            let alone = IconButton::new(&CHEVRON, "Send it").variant(variant);
            let all = [
                words.clone(),
                words.clone().icon(&CHEVRON),
                words.clone().trailing(&CHEVRON),
                words.clone().on(true),
                words.clone().disabled(true),
                words.loading(true),
            ];
            let icons = [
                alone.clone(),
                alone.clone().on(true),
                alone.clone().disabled(true),
                alone.loading(true),
            ];
            let named = text(name).font(SMALL).color(paint.muted).w(120.0);
            line()
                .child(named)
                .children(all.map(|one| one.build(paint)))
                .children(icons.map(|one| one.build(paint)))
        });
        let words = Button::new("Send it")
            .variant(Variant::Secondary)
            .icon(&CHEVRON);
        let sizes = SIZES.map(|size| words.clone().size(size).build(paint));
        let alone = IconButton::new(&CHEVRON, "Send it").variant(Variant::Secondary);
        let squares = SQUARES.map(|size| alone.clone().size(size).build(paint));
        col()
            .padding(16.0)
            .gap(10.0)
            .children(kinds)
            .child(line().children(sizes))
            .child(line().children(squares))
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    const BOX: (f32, f32) = (104.0, 44.0);
    let of = |variant, on, disabled| Words {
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
                piece(Alone { variant }),
                Then::Still(look),
            ));
        }
    }
    let long = Words {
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
            piece(Every),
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
