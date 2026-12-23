//! The banked reset credits under the limits, and the question before one is used.

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM};
use crate::opened::opened;
use crate::sign_in_view::{button, words};

pub fn card(app: &App, look: &Look, main: &Main) -> Option<El> {
    let offers = app.credit_offers();
    let machines = app.usage_machines();
    let chosen = || machines.iter().filter(|one| one.chosen);
    let several = chosen().count() > 1;
    let said: Vec<(&str, &str)> = chosen()
        .filter_map(|one| Some((one.label.as_str(), one.main?.credit_said()?)))
        .collect();
    if offers.is_empty() && said.is_empty() {
        return None;
    }
    let mut locked: Option<String> = None;
    let lines = offers.into_iter().enumerate().map(|(at, offer)| {
        let asked = main.credit_asked() == Some(&offer);
        // The same instance id is on several machines.
        let id = format!("{}:{}", offer.machine, offer.input);
        let managed = app.credit_managed(&offer);
        let held = app.credit_held(&offer);
        let not_now = app.credit_off(&offer);
        let off = not_now.is_some() || managed.is_some() || held.is_some();
        locked = locked.take().or(not_now);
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
                    Button::new(offer.action)
                        .variant(ButtonVariant::Outline)
                        .disabled(off)
                        .on_press(move |app: &mut App| app.ask_credit(offer.clone()))
                        .build(&look.kit)
                        .key(format!("use-credit:{at}"))
                })),
        );
        line.children(asked.then(|| {
            // As the web app's dialog: "Cancel" stands first and has the keyboard, so that a
            // second press of the key that asked says no.
            let cancel = button(
                look,
                "keep-credit",
                "Cancel",
                ButtonVariant::Ghost,
                false,
                Main::keep_credit,
            )
            .press_on_return();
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
                        .child(opened(cancel, "keep-credit"))
                        .child(
                            Button::new("Use credit")
                                .variant(ButtonVariant::Submit)
                                .disabled(off)
                                .on_press(App::use_credit)
                                .build(&look.kit)
                                .key(format!("confirm-credit:{id}"))
                                .press_on_return(),
                        ),
                )
        }))
    });
    let lines: Vec<El> = lines.collect();
    let again = app.credit_unsure().then(|| {
        row().key("read-again").child(
            Button::new("Read the limits again")
                .variant(ButtonVariant::Outline)
                .on_press(|app: &mut App| {
                    let now = app.time();
                    app.refresh_all_limits(now);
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
            .children(lines)
            .children(said.into_iter().map(|(label, said)| {
                let said = if several {
                    format!("{label}: {said}")
                } else {
                    said.to_owned()
                };
                words(look, said).key(format!("credit-said:{label}"))
            }))
            .children(locked.map(|why| words(look, why).key("credit-locked")))
            .children(again),
    )
}
