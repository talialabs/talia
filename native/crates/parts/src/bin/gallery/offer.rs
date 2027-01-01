//! The offer to undo.

use rune::{El, col, row, text};
use talia_native_parts::values::ROW_HIGH;
use talia_native_parts::{Paint, notice};

use super::{Look, Part, Story, Then, moves, piece, story, told};
use crate::{Gallery, SMALL};

pub(super) fn offer_line(paint: Paint<'_>) -> El {
    notice::offer(row().key("offer"))
        .h(ROW_HIGH)
        .px(8.0)
        .items_center()
        .child(text("Settled · Undo").font(SMALL).color(paint.words))
}

#[derive(Clone, Copy)]
struct Offer {
    shown: bool,
}

impl Part for Offer {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let under = text("The list under it").font(SMALL).color(paint.muted);
        col()
            .padding(8.0)
            .w_full()
            .children(self.shown.then(|| offer_line(paint)))
            .child(under)
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    const WIDE: (f32, f32) = (260.0, 72.0);
    const NARROW: (f32, f32) = (160.0, 72.0);
    let (gone, here) = (Offer { shown: false }, Offer { shown: true });
    for (width, size) in [("", WIDE), ("-narrow", NARROW)] {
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
            page.show(to);
        });
        stories.push(story(name, WIDE, piece(from), moves(act, 100.0)));
    }
}
