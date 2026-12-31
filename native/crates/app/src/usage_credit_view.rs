//! The question before a banked reset credit is used (`ResetCreditDialog`), and what came of it.

use rune::{El, Tx, col};
use talia_native_parts::dialog::Question;

use crate::app::usage_credit::Told;
use crate::app::{App, Main};
use crate::keys::act_after;
use crate::look::Look;
use crate::sign_in_view::words;

/// Whether "Use credit" may be pressed. Of quick presses on "Use reset", however many, none is one on
/// it, wherever it comes up. Nor is a key right after the question came up.
fn may_use(app: &App, tx: &Tx) -> bool {
    let (clock, double) = (tx.clock(), tx.double_click_interval());
    let main = app.main();
    let stood = main.is_some_and(|main| main.credit_question_stood(clock, double));
    let followed = tx.press_point().is_some() && app.presses.follows();
    stood && !followed
}

/// Over the page. "Cancel" has the keyboard, so that a second press of the key that asked says no.
pub fn question(app: &App, look: &Look, main: &Main) -> Option<El> {
    let offer = main.credit_asked()?;
    let why_not = app.credit_why_not(offer);
    let is_off = why_not.is_some();
    let keep = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.keep_credit();
        }
    };
    // The same instance id is on several machines.
    let key = format!("confirm-credit:{}:{}", offer.machine, offer.input);
    let confirm = act_after(&key, "Use credit", may_use, |app, _| app.use_credit());
    let about = col()
        .key("reset-credit-about")
        .gap(6.0)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.credit_question_shown(tx.clock());
            }
        })
        .child(words(look, offer.who.as_str()).color(look.text))
        .child(words(look, offer.about.as_str()))
        .children(why_not.map(|why| words(look, why)));
    Some(
        Question::new(
            "reset-credit-question",
            "reset-credit",
            "Use a reset credit?",
            keep,
            ("keep-credit", "Cancel"),
        )
        .by_itself(main.credit_question_came())
        .body([about])
        .act(confirm.disabled(is_off))
        .build(look.paint()),
    )
}

/// Under the bar the credit was used from.
pub fn told(look: &Look, one: &Told) -> El {
    words(look, one.words.as_str())
        .key(format!("credit-told:{}", one.machine))
        .role("status")
        .label(one.words.as_str())
}
