//! "Restore device defaults": the button, and the question before anything is put back
//! (`RestoreDeviceDefaultsButton`, `ConfirmDialogHost`).

use std::fmt::Write as _;

use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant};

use crate::app::{App, Main};
use crate::icons;
use crate::keys;
use crate::look::{Look, SMALL, TITLE};

/// Cannot be pressed where everything is as it starts. In a narrow window it is its sign alone, as
/// in the web app (`labelBreakpoint="md"`).
pub(crate) fn button(look: &Look, app: &App, main: &Main, sign: bool) -> El {
    let none = app.restore_lines(main).is_empty();
    if sign {
        let button = el()
            .key("restore-defaults")
            .size(28.0, 28.0)
            .radius(7.0)
            .center()
            .role("button")
            .focusable(true)
            .label("Restore device defaults")
            .help(if none {
                "Device settings already use their defaults."
            } else {
                "Restore device defaults"
            })
            .child(icon(&icons::RESET, 14.0).color(look.muted));
        return if none {
            button.disabled(true).opacity(0.4)
        } else {
            button
                .hover_fill(look.hover)
                .on_press(|app: &mut App| app.ask_to_restore())
        };
    }
    Button::new("Restore device defaults")
        .variant(ButtonVariant::Ghost)
        .leading_with(|color| icon(&icons::RESET, 14.0).color(color))
        .disabled(none)
        .help(if none {
            "Device settings already use their defaults."
        } else {
            "Restore device defaults"
        })
        .on_press(|app: &mut App| app.ask_to_restore())
        .build(&look.kit)
        .key("restore-defaults")
}

pub(crate) fn question(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(asked) = main.restore_asked() else {
        return;
    };
    let look = &app.look(dark);
    let mut said = format!("This will reset: {}.", asked.lines.join(", "));
    if !asked.on.is_empty() {
        let on = crate::preferences_view::listed(&asked.on);
        let _ = write!(said, " Settings of the environments are reset on {on}.");
    }
    let card = col()
        .key("restore-question")
        .role("alertdialog")
        .label("Restore default settings?")
        .w(420.0)
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.restore_shown(tx.clock());
            }
        })
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_settings();
            }
        })
        .child(
            text("Restore default settings?")
                .font(TITLE)
                .color(look.text),
        )
        .child(text(said).font(SMALL.lh(18.0)).color(look.muted).wrap())
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                // It has the keyboard when the question opens, so that Return says no.
                .child(
                    answer(
                        look,
                        "restore-cancel",
                        "Cancel",
                        ButtonVariant::Neutral,
                        |app| {
                            if let Some(main) = app.main_mut() {
                                main.keep_settings();
                            }
                        },
                    )
                    .autofocus(),
                )
                .child(answer(
                    look,
                    "restore-confirm",
                    "Confirm",
                    ButtonVariant::Danger,
                    App::restore_defaults,
                )),
        );
    layer.push(
        col()
            .key("restore-over")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}

fn answer(
    look: &Look,
    key: &'static str,
    label: &'static str,
    variant: ButtonVariant,
    press: fn(&mut App),
) -> El {
    Button::new(label)
        .variant(variant)
        .on_press(keys::meant(move |app: &mut App, tx: &mut Tx| {
            let (clock, double) = (tx.clock(), tx.double_click_interval());
            let answers = |main: &Main| main.restore_takes_an_answer(clock, double);
            if app.main().is_some_and(answers) {
                press(app);
            }
        }))
        .build(&look.kit)
        .key(key)
        .press_on_return()
}
