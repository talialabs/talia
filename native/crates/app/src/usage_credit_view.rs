//! The question before a banked reset credit is used (`ResetCreditDialog`), and what came of it.

use rune::{Color, El, Tx, col, el, row, text};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::usage_credit::Told;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};
use crate::sign_in_view::{button, words};

/// "Use credit". Of quick presses on "Use reset", however many, none is one on it, wherever it
/// comes up. Nor is a key right after the question came up, which it may do by itself.
fn confirm(app: &mut App, tx: &mut Tx) {
    let (clock, double) = (tx.clock(), tx.double_click_interval());
    let main = app.main();
    let stood = main.is_some_and(|main| main.credit_question_stood(clock, double));
    let followed = tx.press_point().is_some() && app.presses.follows();
    if stood && !followed {
        app.use_credit();
    }
}

/// Over the page. "Cancel" has the keyboard, so that a second press of the key that asked says no.
pub fn question(app: &App, look: &Look, main: &Main) -> Option<El> {
    const TITLED: &str = "Use a reset credit?";
    let offer = main.credit_asked()?;
    let why_not = app.credit_why_not(offer);
    let cancel = button(
        look,
        "keep-credit",
        "Cancel",
        Variant::Secondary,
        false,
        Main::keep_credit,
    );
    // The same instance id is on several machines.
    let confirm = Button::new("Use credit")
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(why_not.is_some())
        .build(look.paint())
        .on_press(confirm)
        .key(format!("confirm-credit:{}:{}", offer.machine, offer.input));
    let card = col()
        .key("reset-credit")
        .role("alertdialog")
        .label(TITLED)
        .max_w(420.0)
        .w_full()
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.credit_question_shown(tx.clock());
            }
        })
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_credit();
            }
        })
        .child(text(TITLED).font(TITLE).color(look.text).wrap())
        .child(text(offer.who.as_str()).font(SMALL).color(look.text).wrap())
        .child(words(look, offer.about.as_str()))
        .children(why_not.map(|why| words(look, why)))
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(cancel.press_on_return().autofocus())
                .child(confirm.press_on_return()),
        );
    Some(
        col()
            .key("reset-credit-question")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .px(16.0)
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    )
}

/// Under the bar the credit was used from.
pub fn told(look: &Look, one: &Told) -> El {
    words(look, one.words.as_str())
        .key(format!("credit-told:{}", one.machine))
        .role("status")
        .label(one.words.as_str())
}
