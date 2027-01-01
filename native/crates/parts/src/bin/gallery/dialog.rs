//! A dialog, and a question.

use rune::{El, Tx, col, text};
use talia_native_parts::button::{Button, Variant};
use talia_native_parts::dialog;

use super::{Look, Part, Setup, Story, Then, moves, piece, story, told};
use crate::{CHEVRON, Gallery, SMALL};

/// Asked before something is deleted.
#[derive(Clone, Copy)]
struct Question {
    open: bool,
    long: bool,
}

impl Part for Question {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let words = "It goes for good, and what was said in it. You cannot undo this. ";
        let act = dialog::Act::new("yes", "Delete it", |_: &mut Gallery, _: &mut Tx| {});
        let question = self.open.then(|| {
            let no = ("no", "Cancel");
            dialog::Question::new("over", "card", "Delete it?", |_: &mut Gallery| {}, no)
                .words(words.repeat(if self.long { 24 } else { 1 }))
                .act(act.variant(Variant::DestructiveOutline))
                .build(paint)
        });
        col().w_full().h_full().children(question)
    }
}

/// A question with a body, what went wrong, another button at the left, and at work.
#[derive(Clone, Copy)]
struct More;

impl Part for More {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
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
        col().w_full().h_full().child(question)
    }
}

/// Something to fill in, with a cross and a body that scrolls when it is long.
#[derive(Clone, Copy)]
struct Dialog {
    long: bool,
}

impl Part for Dialog {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let line = |at: usize| {
            let line = text(format!("Line {at} of what it is about")).font(SMALL);
            line.color(paint.words)
        };
        let button = |words: &str, variant| Button::new(words).variant(variant).build(paint);
        let dialog = dialog::Dialog::new("over", "card", "Rename it", |_: &mut Gallery| {})
            .words("It is called this everywhere.")
            .body((1..=if self.long { 24 } else { 2 }).map(line))
            .foot([
                button("Cancel", Variant::Secondary),
                button("Save", Variant::Default),
            ])
            .cross("cross", &CHEVRON)
            .build(paint);
        col().w_full().h_full().child(dialog)
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    const WIDE: (f32, f32) = (600.0, 360.0);
    const NARROW: (f32, f32) = (320.0, 360.0);
    const LOW: (f32, f32) = (600.0, 180.0);
    for (width, size) in [("", WIDE), ("-narrow", NARROW), ("-low", LOW)] {
        for long in [false, true] {
            let words = if long { "-long" } else { "" };
            let kinds: [(&str, Setup); 2] = [
                ("question", Box::new(piece(Question { open: true, long }))),
                ("dialog", Box::new(piece(Dialog { long }))),
            ];
            for (name, setup) in kinds {
                stories.push(story(
                    format!("{name}{words}{width}-rest"),
                    size,
                    setup,
                    Then::Still(Look::Rest),
                ));
            }
        }
    }
    stories.push(story(
        "question-more",
        WIDE,
        piece(More),
        Then::Still(Look::Rest),
    ));
    let of = |open| Question { open, long: false };
    for (name, from, to) in [
        ("question-comes", of(false), of(true)),
        ("question-goes", of(true), of(false)),
    ] {
        let act = told(move |page, tx| {
            tx.animated();
            page.show(to);
        });
        stories.push(story(name, WIDE, piece(from), moves(act, 100.0)));
    }
}
