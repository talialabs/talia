//! The picker of the setting "Style" (`SurfaceStylePreview.tsx`): a card per style, each with the
//! two buttons the web app shows, drawn in it.

use rune::{El, col, el, row, text};
use talia_native_client::appearance::{self, Style};
use talia_native_parts::Paint;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::settings_page::heading;

const BETWEEN: f32 = 12.0;

/// Under this the cards stand two across, as the web app's do in a narrow window.
const THREE: f32 = 520.0;

pub(crate) fn section(look: &Look, main: &Main, column: f32) -> El {
    let chosen = appearance::style(main.device());
    let across = if column < THREE { 2 } else { 3 };
    let width = (column - (across - 1) as f32 * BETWEEN) / across as f32;
    let rows = Style::ALL.chunks(across).enumerate().map(|(at, styles)| {
        let cards = styles.iter();
        row()
            .key(format!("style-row-{at}"))
            .gap(BETWEEN)
            .children(cards.map(|one| card(look, *one, chosen, width, across == 2)))
    });
    col()
        .key("appearance-style")
        .gap(10.0)
        .child(heading(look, "Style"))
        .child(
            col()
                .role("radiogroup")
                .label("Style")
                .gap(BETWEEN)
                .children(rows),
        )
}

fn card(look: &Look, style: Style, chosen: Style, width: f32, narrow: bool) -> El {
    let on = style == chosen;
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
    let name = row()
        .h(36.0)
        .px(12.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(text(style.name()).font(SMALL_MEDIUM).color(look.text))
        .child(el().grow(1.0))
        .children(
            (style == Style::default()).then(|| text("Default").font(TINY).color(look.faint)),
        );
    col()
        .key(format!("style-{}", style.value()))
        .role("radio")
        .focusable(true)
        .label(style.name())
        .checked(on)
        .w(width)
        .padding(1.0)
        .radius(values::CARD)
        .clip_rounded(values::CARD)
        .border(1.0, if on { look.muted } else { look.line })
        .fill(look.raised)
        .child(sample)
        .child(name)
        .on_press(move |app: &mut App| {
            app.set_look(appearance::SURFACE_STYLE, style.value().into());
        })
}
