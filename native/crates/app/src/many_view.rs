//! What "Allow retry" asks before the same words may go to a model again: the web app's confirm.

use rune::{El, Tx};
use talia_native_parts::dialog::{Act, Question};

use crate::app::{App, Main};
use crate::keys;

const ASKED: &str = "The previous request may already be running. Check its thread first. Allow \
                     another send that could create a duplicate thread?";

/// A press of one of its buttons, once a double click would be over.
fn answer(press: fn(&mut Main)) -> impl Fn(&mut App, &mut Tx) + 'static {
    keys::meant(move |app: &mut App, tx: &mut Tx| {
        let Some(main) = app.main_mut() else { return };
        if main.takes_retry_answer(tx.clock(), tx.double_click_interval()) {
            press(main);
        }
    })
}

pub fn question(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    if !main.asks_retry() {
        return;
    }
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.keep_guard();
        }
    };
    let no = ("retry-cancel", "Cancel", answer(Main::keep_guard));
    layer.push(
        Question::new("retry-over", "retry-question", ASKED, close, no)
            .act(Act::new(
                "retry-confirm",
                "Confirm",
                answer(Main::allow_retry),
            ))
            .shown(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.retry_question_shown(tx.clock());
                }
            })
            .build(app.look(dark).paint()),
    );
}
