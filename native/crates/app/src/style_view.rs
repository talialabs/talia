//! The picker of the setting "Style" (`SurfaceStylePreview.tsx`): a card per style, each with the
//! two buttons the web app shows, drawn in it.

use rune::{El, col, el, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::appearance::{self, Style};

use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::settings_page::{CONTENT, heading};

const BETWEEN: f32 = 12.0;

pub(crate) fn section(look: &Look, main: &Main) -> El {
    let chosen = appearance::style(main.device());
    let width = (CONTENT - 2.0 * BETWEEN) / 3.0;
    let rows = Style::ALL.chunks(3).enumerate().map(|(at, styles)| {
        row()
            .key(format!("style-row-{at}"))
            .gap(BETWEEN)
            .children(styles.iter().map(|one| card(look, *one, chosen, width)))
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

fn card(look: &Look, style: Style, chosen: Style, width: f32) -> El {
    let on = style == chosen;
    let kit = look.sample(style);
    // Only to be looked at: the card is what is pressed.
    let sample = row()
        .inert()
        .h(96.0)
        .items_center()
        .justify_center()
        .gap(8.0)
        .fill(look.panel)
        .child(
            Button::new("Approve")
                .variant(ButtonVariant::Contrast)
                .build(&kit),
        )
        .child(Button::new("Button").build(&kit));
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
        .radius(12.0)
        .clip_rounded(12.0)
        .border(1.0, if on { look.muted } else { look.line })
        .fill(look.raised)
        .child(sample)
        .child(name)
        .on_press(move |app: &mut App| {
            app.set_look(appearance::SURFACE_STYLE, style.value().into());
        })
}
