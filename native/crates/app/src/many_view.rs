//! What "Allow retry" asks before the same words may go to a model again: the web app's confirm.

use rune::{Color, El, Tx, col, el, row, text};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::{App, Main};
use crate::keys;
use crate::look::{Look, TITLE};

const ASKED: &str = "The previous request may already be running. Check its thread first. Allow \
                     another send that could create a duplicate thread?";

fn button(look: &Look, key: &str, label: &str, variant: Variant, press: fn(&mut Main)) -> El {
    Button::new(label)
        .variant(variant)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(keys::meant(move |app: &mut App, tx: &mut Tx| {
            let Some(main) = app.main_mut() else { return };
            if main.takes_retry_answer(tx.clock(), tx.double_click_interval()) {
                press(main);
            }
        }))
        .key(key.to_owned())
        .press_on_return()
}

pub fn question(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    if !main.asks_retry() {
        return;
    }
    let look = &app.look(dark);
    let card = col()
        .key("retry-question")
        .role("alertdialog")
        .label(ASKED)
        .w(420.0)
        .max_w_full()
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.retry_question_shown(tx.clock());
            }
        })
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_guard();
            }
        })
        .child(text(ASKED).font(TITLE).color(look.text).wrap())
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(
                    button(
                        look,
                        "retry-cancel",
                        "Cancel",
                        Variant::Secondary,
                        Main::keep_guard,
                    )
                    .autofocus(),
                )
                .child(button(
                    look,
                    "retry-confirm",
                    "Confirm",
                    Variant::Default,
                    Main::allow_retry,
                )),
        );
    layer.push(
        col()
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .px(16.0)
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}
