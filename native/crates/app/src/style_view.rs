//! The picker of the setting "Style" (`SurfaceStylePreview.tsx`): a card per style, each with the
//! two buttons the web app shows, drawn in it.

use rune::{El, col, row};
use talia_native_client::appearance::{self, Style};
use talia_native_parts::Paint;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::choice_card::{ChoiceCard, one_of, pictures};
use talia_native_parts::group::Group;
use talia_native_parts::values;

use crate::app::{App, Main};
use crate::look::Look;

/// Under this the cards stand two across, as the web app's do in a narrow window.
const THREE: f32 = 520.0;

pub(crate) fn section(look: &Look, main: &Main, column: f32) -> El {
    let chosen = appearance::style(main.device());
    let across = if column < THREE { 2 } else { 3 };
    let cards = { Style::ALL.iter() }.map(|one| card(look, *one, chosen, across == 2));
    // An arrow only goes: a choice draws the whole app anew.
    let cards = one_of("Style", pictures(across, column, cards)).no_focus_follows();
    Group::new("Style", cards)
        .build(look.paint())
        .key("appearance-style")
}

fn card(look: &Look, style: Style, chosen: Style, narrow: bool) -> El {
    let kit = look.sample(style);
    let paint = Paint {
        kit: &kit,
        styled: style != Style::default(),
        ..look.paint()
    };
    // Only to be looked at: the card is what is pressed.
    let sample = if narrow { col() } else { row() };
    let sample = sample
        .inert()
        .h(96.0)
        .items_center()
        .justify_center()
        .gap(8.0)
        .radius(values::CONTROL)
        .fill(look.panel)
        .child(
            Button::new("Approve")
                .variant(Variant::Default)
                .size(Size::Xs)
                .build(paint),
        )
        .child(
            Button::new("Button")
                .variant(Variant::Secondary)
                .size(Size::Xs)
                .build(paint),
        );
    let card = ChoiceCard::new(style.name(), style == chosen)
        .label(style.name())
        .above(sample);
    let card = if style == Style::default() {
        card.about("Default")
    } else {
        card
    };
    card.on_press(move |app: &mut App| {
        app.set_look(appearance::SURFACE_STYLE, style.value().into());
    })
    .build(look.paint())
    .key(format!("style-{}", style.value()))
}
