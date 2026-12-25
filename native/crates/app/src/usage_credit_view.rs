//! The question before a banked reset credit is used (`ResetCreditDialog`), and what came of it.

use rune::{Color, El, col, el, row, text};
use rune_kit::{Button, ButtonVariant};

use crate::app::usage_credit::Told;
use crate::app::{App, Main};
use crate::keys;
use crate::look::{Look, SMALL, TITLE};
use crate::sign_in_view::{button, words};

/// Over the page. "Cancel" has the keyboard, so that a second press of the key that asked says no,
/// and the second press of a double click on "Use reset" is not heard here.
pub fn question(app: &App, look: &Look, main: &Main) -> Option<El> {
    const TITLED: &str = "Use a reset credit?";
    let offer = main.credit_asked()?;
    let off = app.credit_why_not(offer).is_some();
    let cancel = button(
        look,
        "keep-credit",
        "Cancel",
        ButtonVariant::Neutral,
        false,
        Main::keep_credit,
    );
    // The same instance id is on several machines.
    let confirm = Button::new("Use credit")
        .variant(ButtonVariant::Submit)
        .disabled(off)
        .on_press(keys::meant(|app: &mut App, _| app.use_credit()))
        .build(&look.kit)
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
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_credit();
            }
        })
        .child(text(TITLED).font(TITLE).color(look.text).wrap())
        .child(text(offer.who.as_str()).font(SMALL).color(look.text).wrap())
        .child(words(look, offer.about.as_str()))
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
