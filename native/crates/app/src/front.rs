//! What is in front of the window, read from what is drawn: a dialog need not be named anywhere
//! for the keys of the thread and of the list to stop acting on what lies behind it.

use rune::El;

use crate::app::App;
use crate::app::beside::Block;

/// The dialog in front, as last drawn. Rune holds the keyboard in every element that is modal, so
/// every dialog is one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, PartialOrd, Ord)]
pub enum Front {
    #[default]
    Nothing,
    /// A dialog the command palette can open over.
    Dialog,
    /// A dialog that is drawn over the palette's place.
    Above,
    /// An `alertdialog`: until it is answered no command runs (`blockConfirmationShortcut` in the
    /// web app's `dispatcher.ts`).
    Question,
}

/// What is drawn as a dialog and is asked for by its own state, since commands work in it: the
/// palette, two pages, and the theme editor, which stands beside the thread as in the web app.
/// One that is forgotten here blocks more keys, not fewer.
const ASKED_ELSEWHERE: [&str; 4] = ["palette", "settings", "usage", "theme-editor"];

/// The window's child after which its dialogs lie over the palette.
pub(crate) const PALETTE_PLACE: &str = "presses";

/// Tells every server on the window what is in front of it.
pub(crate) fn seen(app: &App, drawn: &El) {
    let front = of(drawn);
    let Some(main) = app.main() else { return };
    main.front.set(front);
    for block in app.blocks(main) {
        if let Block::Open(_, main) = block {
            main.front.set(front);
        }
    }
}

fn of(window: &El) -> Front {
    let mut front = Front::Nothing;
    let mut above = false;
    look(window, false, &mut front);
    for child in &window.children {
        above |= child.key.as_deref() == Some(PALETTE_PLACE);
        walk(child, above, &mut front);
    }
    front
}

fn walk(el: &El, above: bool, front: &mut Front) {
    look(el, above, front);
    for child in &el.children {
        walk(child, above, front);
    }
}

fn look(el: &El, above: bool, front: &mut Front) {
    let rare = el.handlers.get().and_then(|hot| hot.rare_get());
    if rare.is_none_or(|rare| rare.modal.is_none()) {
        return;
    }
    let one = match el.role_name() {
        // A list that is open is modal too. `keys::uncovered` asks for those.
        "menu" | "listbox" | "tree" | "grid" | "treegrid" => return,
        _ if (el.key.as_deref()).is_some_and(|key| ASKED_ELSEWHERE.contains(&key)) => return,
        "alertdialog" => Front::Question,
        // What is being written in it is not left for the palette. It may be another server's
        // dialog, which the shown one does not know of.
        _ if el.key.as_deref() == Some("add-dialog") => Front::Above,
        _ if above => Front::Above,
        _ => Front::Dialog,
    };
    *front = one.max(*front);
}
