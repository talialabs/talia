//! One of a few, or several of them: segments, chips and cards.

use rune::{El, col, icon, row};
use talia_native_parts::choice_card::ChoiceCard;
use talia_native_parts::choices::{Chips, Choice, Segmented};

use super::{LOOKS, Look, PIECE, Part, Setup, Story, Then, piece, story};
use crate::{CHEVRON, Gallery};

/// Three to choose from. The one in the middle is what the picture is of.
fn few(on: bool, off: bool) -> [Choice; 3] {
    [("Tokens", !on), (PIECE, on), ("Sessions", false)].map(|(words, on)| {
        let one = Choice::new(words, words, on);
        one.disabled(off && words == PIECE)
    })
}

/// Three segments, the one in the middle on or not. `fill`: as wide as the window.
#[derive(Clone, Copy)]
struct Segments {
    on: bool,
    off: bool,
    fill: bool,
}

impl Part for Segments {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let segments = Segmented::new("segments", "How to show it").choices(few(self.on, self.off));
        let segments = if self.fill { segments.fill() } else { segments };
        let line = row().w_full().child(segments.build(paint));
        col().padding(8.0).w_full().child(line)
    }
}

#[derive(Clone, Copy)]
struct Several {
    on: bool,
    off: bool,
}

impl Part for Several {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let chips = Chips::new("chips", "Days").choices(few(self.on, self.off));
        col().padding(8.0).w_full().child(chips.build(paint))
    }
}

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

pub(super) fn stories(stories: &mut Vec<Story>) {
    const BOX: (f32, f32) = (230.0, 44.0);
    const CARD: (f32, f32) = (220.0, 72.0);
    type Of = fn(bool, bool) -> Setup;
    let kinds: [(&str, (f32, f32), Of); 3] = [
        ("segments", BOX, |on, off| {
            let fill = false;
            Box::new(piece(Segments { on, off, fill }))
        }),
        ("chips", BOX, |on, off| Box::new(piece(Several { on, off }))),
        ("choice-card", CARD, |on, off| {
            let long = false;
            Box::new(piece(Card { on, off, long }))
        }),
    ];
    for (name, size, of) in kinds {
        for (value, on) in [("off", false), ("on", true)] {
            for (look_name, look) in LOOKS {
                stories.push(story(
                    format!("{name}-{value}-{look_name}"),
                    size,
                    of(on, false),
                    Then::Still(look),
                ));
            }
        }
        stories.push(story(
            format!("{name}-disabled"),
            size,
            of(false, true),
            Then::Still(Look::Rest),
        ));
    }
    let segments = |fill| Segments {
        on: true,
        off: false,
        fill,
    };
    let chips = Several {
        on: true,
        off: false,
    };
    let long = Card {
        on: true,
        off: false,
        long: true,
    };
    let shown: [(&str, (f32, f32), Setup); 4] = [
        (
            "segments-fill-rest",
            (320.0, 44.0),
            Box::new(piece(segments(true))),
        ),
        (
            "segments-narrow-rest",
            (150.0, 72.0),
            Box::new(piece(segments(false))),
        ),
        ("chips-narrow-rest", (150.0, 80.0), Box::new(piece(chips))),
        (
            "choice-card-long-rest",
            (200.0, 160.0),
            Box::new(piece(long)),
        ),
    ];
    for (name, size, setup) in shown {
        stories.push(story(name, size, setup, Then::Still(Look::Rest)));
    }
}
