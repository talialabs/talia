//! A field that a press opened takes the keyboard as it appears, as the web app's `autoFocus`
//! does: without it what is typed goes to the button beside it, and a space presses that. Every
//! such field is opened through here. A new field's caret already stands after what is in it.
//! (Rune's `autofocus` speaks to dialogs alone.)

use rune::{El, Tx};

use crate::app::comment_help::Field;
use crate::app::{App, Main};
use crate::pane_view;

/// `field`, which is, or holds, the element keyed `key`, on a page in a pane: beside another pane
/// with the same page the key is there twice.
pub(crate) fn opened_in_pane(field: El, key: impl Into<String>) -> El {
    let key = key.into();
    field.on_mount(move |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            pane_view::focus_now(main, tx, &key, false);
        }
    })
}

/// The same for a field of a comment on a pull request, which stands in a list that makes its rows
/// anew as they are scrolled to: the keyboard is taken only as the press opens it.
pub(crate) fn opened_once_in_pane(field: El, which: Field, key: impl Into<String>) -> El {
    let key = key.into();
    field.on_mount(move |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut()
            && main.pull_field_appeared(which)
        {
            pane_view::focus_now(main, tx, &key, false);
        }
    })
}

/// The same in what lies over the window: the settings, and a page's list that is mounted at the
/// window's root. Such a list is in no pane, so that a search in its page's pane does not find it.
pub(crate) fn opened(field: El, key: impl Into<String>) -> El {
    let key = key.into();
    field.on_mount(move |_: &mut App, tx: &mut Tx| tx.focus(key.clone(), false))
}

/// Gives the keyboard to the row `key` of a menu, in the press that opens it: the keys begin
/// there. `pane` is the screen whose pane the menu is drawn in, and none for one that is mounted at
/// the window's root or lies over it.
///
/// Every menu that takes the keyboard as it opens is opened through here, not by [`opened`]: a row
/// shows its mark, and takes Return and Space, only when the keyboard came by keys, and only the
/// press knows that.
pub(crate) fn menu_opened(pane: Option<&Main>, tx: &mut Tx, key: &str) {
    let ring = tx.by_keys();
    match pane {
        Some(main) => pane_view::focus_when_shown(main, tx, key, ring),
        None => tx.focus_when_shown(key, ring),
    }
}
