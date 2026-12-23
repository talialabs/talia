//! The banked reset credits under the limits, and the question before one is used.

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM};
use crate::sign_in_view::{button, words};

pub fn card(look: &Look, main: &Main) -> Option<El> {
    let offers = main.credit_offers();
    let said = main.credit_said();
    if offers.is_empty() && said.is_none() {
        return None;
    }
    let locked = main.credit_locked();
    let off = locked.is_some();
    let lines = offers.into_iter().enumerate().map(|(at, offer)| {
        let asked = main.credit_asked() == Some(&offer);
        let id = offer.input.to_string();
        let managed = main.credit_managed(&offer);
        let held = main.credit_held(&offer);
        let off = off || managed.is_some() || held.is_some();
        let line = col().key(format!("credit:{id}")).gap(6.0).child(
            row()
                .gap(12.0)
                .items_center()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(offer.who.clone()).font(SMALL_MEDIUM).color(look.title))
                        .child(words(look, offer.summary.clone()))
                        .children(managed.map(|why| words(look, why)))
                        .children(held.map(|why| {
                            words(look, why.to_owned()).key(format!("credit-held:{at}"))
                        })),
                )
                .children((!asked).then(|| {
                    let offer = offer.clone();
                    button(
                        look,
                        &format!("use-credit:{at}"),
                        offer.action,
                        ButtonVariant::Outline,
                        off,
                        move |main: &mut Main| main.ask_credit(offer.clone()),
                    )
                })),
        );
        line.children(asked.then(|| {
            col()
                .gap(6.0)
                .child(
                    text(format!(
                        "Use a reset credit? {}: {}",
                        offer.who, offer.about
                    ))
                    .font(SMALL)
                    .color(look.text)
                    .wrap(),
                )
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            Button::new("Use credit")
                                .variant(ButtonVariant::Submit)
                                .disabled(off)
                                .on_press(|app: &mut App| {
                                    let now = app.time();
                                    if let Some(main) = app.main_mut() {
                                        main.use_credit(now);
                                    }
                                })
                                .build(&look.kit)
                                .key(format!("confirm-credit:{id}")),
                        )
                        .child(button(
                            look,
                            "keep-credit",
                            "Cancel",
                            ButtonVariant::Ghost,
                            false,
                            Main::keep_credit,
                        )),
                )
        }))
    });
    let again = main.credit_unsure().then(|| {
        row().child(
            Button::new("Read the limits again")
                .variant(ButtonVariant::Outline)
                .on_press(|app: &mut App| {
                    let now = app.time();
                    if let Some(main) = app.main_mut() {
                        main.refresh_limits(now, false);
                    }
                })
                .build(&look.kit)
                .key("read-limits-again"),
        )
    });
    Some(
        col()
            .key("reset-credits")
            .padding(16.0)
            .gap(12.0)
            .radius(10.0)
            .border(1.0, look.line)
            .fill(look.card)
            .child(text("Reset credits").font(SMALL_MEDIUM).color(look.text))
            .children(lines.collect::<Vec<_>>())
            .children(said.map(|said| words(look, said.to_owned()).key("credit-said")))
            .children(locked.map(|why| words(look, why).key("credit-locked")))
            .children(again),
    )
}
