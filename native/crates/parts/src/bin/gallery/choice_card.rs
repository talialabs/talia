//! A choice that is a card, alone and two beside each other.

use rune::{El, col, el, icon, row, text};
use talia_native_parts::button::{Button, Size};
use talia_native_parts::choice_card::{
    ChoiceCard, framed, one_of, picture_card, picture_inside, pictures, two_across,
};
use talia_native_parts::values;

use super::{LOOKS, Look, PIECE, Part, Story, Then, piece, story};
use crate::{CHEVRON, Gallery};

#[derive(Clone, Copy)]
struct Card {
    on: bool,
    off: bool,
    long: bool,
}

impl Part for Card {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let (words, about) = if self.long {
            (
                "A name too long to stand on one line",
                "What it does takes more words than there is room for beside the tick",
            )
        } else {
            ("Claude", "Two accounts")
        };
        let card = ChoiceCard::new(words, self.on)
            .about(about)
            .label(PIECE)
            .before(icon(&CHEVRON, 16.0).color(paint.words))
            .disabled(self.off)
            .build(paint);
        col().padding(8.0).w_full().child(card)
    }
}

/// Three of them, two to a line: the last is as wide as the others.
#[derive(Clone, Copy)]
struct Across;

impl Part for Across {
    fn draw(self, page: &Gallery) -> El {
        let cards = [("Claude", true), (PIECE, false), ("Hermes Agent", false)];
        let cards = cards.map(|(words, on)| {
            let card = ChoiceCard::new(words, on).build(page.paint());
            card.key(words)
        });
        let around = one_of("Which app?", two_across(cards));
        col().padding(8.0).w_full().child(around)
    }
}

/// Three with a large picture, in a line of this room.
#[derive(Clone, Copy)]
struct Pictured {
    room: f32,
}

impl Part for Pictured {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let wide = picture_inside(picture_card(3, self.room));
        let cards = [("System", true), (PIECE, false), ("Dark", false)];
        let cards = cards.map(|(words, on)| {
            let picture = el().size(wide, wide * 0.6).radius(values::CONTROL);
            let card = ChoiceCard::new(words, on).above(picture.fill(paint.line));
            let card = if on { card.about("Default") } else { card };
            card.build(paint).key(words)
        });
        let around = one_of("Appearance", pictures(3, self.room, cards));
        col().padding(8.0).w_full().child(around)
    }
}

/// One with a button of its own under what is pressed to choose it.
#[derive(Clone, Copy)]
struct Framed {
    on: bool,
}

impl Part for Framed {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let face = col()
            .key(PIECE)
            .label(PIECE)
            .padding(10.0)
            .gap(6.0)
            .child(el().h(60.0).radius(values::CONTROL).fill(paint.line))
            .child(text("Grove").color(paint.words));
        let own = Button::new("Copy").size(Size::Compact).build(paint);
        let rest = row().padding(8.0).child(own.key("copy"));
        let card = framed(paint, self.on, face, [rest]);
        col().padding(8.0).w_full().child(card)
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    const CARD: (f32, f32) = (220.0, 72.0);
    let card = |on, off, long| piece(Card { on, off, long });
    for (value, on) in [("off", false), ("on", true)] {
        for (name, look) in LOOKS {
            let name = format!("choice-card-{value}-{name}");
            stories.push(story(name, CARD, card(on, false, false), Then::Still(look)));
        }
    }
    for (value, on) in [("off", false), ("on", true)] {
        for (name, look) in LOOKS {
            let name = format!("choice-card-framed-{value}-{name}");
            let of = piece(Framed { on });
            stories.push(story(name, (240.0, 180.0), of, Then::Still(look)));
        }
    }
    let rest = || Then::Still(Look::Rest);
    let off = card(false, true, false);
    stories.push(story("choice-card-disabled", CARD, off, rest()));
    let long = card(true, false, true);
    stories.push(story("choice-card-long-rest", (200.0, 160.0), long, rest()));
    for (name, wide) in [("", 440.0), ("-narrow", 320.0)] {
        let name = format!("choice-card-two{name}-rest");
        stories.push(story(name, (wide, 120.0), piece(Across), rest()));
    }
    for (name, room, high) in [("", 560.0, 170.0), ("-narrow", 340.0, 130.0)] {
        for (look_name, look) in LOOKS {
            let name = format!("choice-card-pictures{name}-{look_name}");
            let size = (room + 16.0, high);
            stories.push(story(
                name,
                size,
                piece(Pictured { room }),
                Then::Still(look),
            ));
        }
    }
}
