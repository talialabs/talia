//! What is in front of the window, read from what is drawn: a dialog need not be named anywhere
//! for the keys of the thread and of the list to stop acting on what lies behind it.

use rune::El;
use talia_native_parts::popover;

use crate::app::{App, Main};
use crate::keys::{BESIDE, HOVERS, LAYERS};
use crate::warnings_view;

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
/// palette, a page, and the theme editor, which stands beside the thread as in the web app.
/// One that is forgotten here blocks more keys, not fewer.
const ASKED_ELSEWHERE: [&str; 3] = ["palette", "usage", "theme-editor"];

/// Dialogs that are drawn in their page, under the row or in the place they are about. In the web
/// app they lie over the window (`SnapShotSetupDialog.tsx`) or over the page (`LabsWarning`).
const IN_THE_PAGE: [&str; 2] = ["snap-shot-setup", "labs-warning"];

/// The list of a choice in the page of the browser. As what the page asks (`BESIDE`), it lies in
/// the page and not over the window (`ServerBrowserSurface.tsx`: none of them is modal).
const OPTIONS: &str = "browser-options";

/// The searches kept under the empty field: a part of the sidebar and no layer, as its results are.
const SEARCHES: &str = "recent-searches";

/// The window's child after which its dialogs lie over the palette.
pub(crate) const PALETTE_PLACE: &str = "presses";

/// Tells every server on the window what is in front of it.
pub(crate) fn seen(app: &App, drawn: &El) {
    let front = of(drawn);
    let Some(main) = app.main() else { return };
    // The rows of a conversation are drawn after this, with the list that one of them can open.
    let listed = lists(drawn)
        || app
            .on_screen(main)
            .any(|(_, main)| warnings_view::is_open(main));
    let tell = |main: &Main| {
        main.front.set(front);
        main.listed_over.set(listed);
    };
    for (_, main) in app.on_screen(main) {
        tell(main);
    }
}

/// Whether a menu, a list or a dialog lies over the window, whoever has the keyboard: what
/// `TYPE_TO_FOCUS_FLOATING_LAYER_SELECTOR` finds in the web app. A card under the pointer is none.
fn lists(el: &El) -> bool {
    let key = el.key.as_deref().unwrap_or_default();
    if BESIDE.contains(&key) || key == OPTIONS || key == SEARCHES {
        return false;
    }
    let stands = ASKED_ELSEWHERE.contains(&key) || HOVERS.contains(&key);
    !stands && LAYERS.contains(&el.role_name()) || under(el).any(lists)
}

/// What is drawn in it, and what it floats over the window.
fn under(el: &El) -> impl Iterator<Item = &El> {
    el.children.iter().chain(popover::floating(el))
}

fn of(window: &El) -> Front {
    let mut front = Front::Nothing;
    let mut above = false;
    look(window, false, &mut front);
    for child in under(window) {
        above |= child.key.as_deref() == Some(PALETTE_PLACE);
        walk(child, above, &mut front);
    }
    front
}

fn walk(el: &El, above: bool, front: &mut Front) {
    look(el, above, front);
    for child in under(el) {
        walk(child, above, front);
    }
}

fn look(el: &El, above: bool, front: &mut Front) {
    let rare = el.handlers.get().and_then(|hot| hot.rare_get());
    // A question asks wherever it is drawn.
    let asks = el.role_name() == "alertdialog"
        || (el.key.as_deref()).is_some_and(|key| IN_THE_PAGE.contains(&key));
    if !asks && rare.is_none_or(|rare| rare.modal.is_none()) {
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
