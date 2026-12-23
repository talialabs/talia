//! A field that a press opened takes the keyboard as it appears, as the web app's `autoFocus`
//! does: without it what is typed goes to the button beside it, and a space presses that. Every
//! such field is opened through here. A new field's caret already stands after what is in it.
//! (Rune's `autofocus` speaks to dialogs alone.)

use rune::{El, Tx};

use crate::app::App;

/// `field`, which is, or holds, the element keyed `key`.
pub(crate) fn opened(field: El, key: impl Into<String>) -> El {
    let key = key.into();
    field.on_mount(move |_: &mut App, tx: &mut Tx| tx.focus(key.clone(), false))
}
