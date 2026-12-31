//! What "Allow retry" asks before the same words may go to a model again: the web app's confirm.

use rune::{El, Tx};
use talia_native_parts::dialog::Question;

use crate::app::{App, Main};
use crate::keys;

const ASKED: &str = "The previous request may already be running. Check its thread first. Allow \
                     another send that could create a duplicate thread?";

pub fn question(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    if !main.asks_retry() {
        return;
    }
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.keep_guard();
        }
    };
    let no = ("retry-cancel", "Cancel");
    let retry = |app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.allow_retry();
        }
    };
    layer.push(
        Question::new("retry-over", "retry-question", ASKED, close, no)
            .declines(keys::meant_for(Main::keep_guard))
            .act(keys::act("retry-confirm", "Confirm", retry))
            .build(app.look(dark).paint()),
    );
}
