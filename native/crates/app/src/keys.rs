//! Keys that no control takes: the shortcuts and the digits of a question. No key answers an
//! approval (the web app has none).

use std::rc::Rc;

use rune::{ElementInfo, EscapeBand, Key, KeyEvent, Mods, Tx};
use talia_native_client::time::Millis;

use crate::app::{App, Main, shortcuts};
use crate::steady::SHOWN_FOR;
use crate::{
    ask, composer, dictation_view, git_actions, pane_view, pull_guide_view, surfaces, tabs_view,
    workflows_view,
};

/// What stands open in the window and closes on Escape, the first of them first: after a menu, a
/// list or a dialog, and before the message field's own Escape and the window's, which stop the
/// turn. As in the web app: the options of an approval are a menu there, the buttons over a
/// selection listen to the document (`selectionActions.ts`) and find to the window
/// (`handleEscape` in `useChatShortcuts.ts`).
pub(crate) const MORE: EscapeBand = EscapeBand::new("approval options", -50);
pub(crate) const SELECTION: EscapeBand = EscapeBand::new("selection", -60);
pub(crate) const FIND: EscapeBand = EscapeBand::new("find in thread", -70);

/// What this machine's keyboard calls the key of the shortcuts, as words and a sign on a key.
pub(crate) const MOD: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl"
};

/// The one character of a key, in lower case. A keyboard gives a letter typed with ⌘ or Ctrl as a
/// command and any other as text, so whatever matches a shortcut asks here.
#[must_use]
pub fn letter(event: &KeyEvent) -> Option<char> {
    let mut typed = match &event.key {
        Key::Command(c) => return Some(c.to_ascii_lowercase()),
        Key::Text(text) => text.chars(),
        _ => return None,
    };
    let first = typed.next()?;
    typed.next().is_none().then(|| first.to_ascii_lowercase())
}

/// What a bare key does nothing under, as in the web app (`ComposerPendingUserInputPanel.tsx`,
/// `TYPE_TO_FOCUS_FLOATING_LAYER_SELECTOR`).
const LAYERS: [&str; 4] = ["menu", "listbox", "dialog", "alertdialog"];

/// Does what a bare key answers, sends or writes, unless the key is for something else: a menu, a
/// list or a dialog lies over the window, or the keyboard is in a field, in what floats over the
/// window, or in another pane.
pub(crate) fn uncovered(tx: &mut Tx, act: impl FnOnce(&mut App, &mut Tx) + 'static) {
    tx.read_elements(move |app: &mut App, shown, tx| {
        let Some(pane) = app.main().map(Main::keyboard_key) else {
            return;
        };
        if !is_covered(shown, &pane) {
            act(app, tx);
        }
    });
}

fn is_covered(shown: &[ElementInfo], pane: &str) -> bool {
    let there = || shown.iter().filter(|one| !one.exiting);
    if there().any(|one| LAYERS.contains(&one.role)) {
        return true;
    }
    let Some(held) = there().find(|one| one.focused) else {
        return false;
    };
    // The message field is off while a question takes no words of one's own.
    let field = matches!(held.role, "textbox" | "searchbox" | "combobox")
        && held.key.as_deref() != Some(composer::FIELD);
    let mut parts = held.path.split('/');
    let floats = !matches!(parts.nth(1), Some("main-column" | "sidebar"));
    let elsewhere = parts.any(|part| part.starts_with("pane:") && part != pane);
    field || floats || elsewhere
}

/// A press that answers. From the keyboard it does nothing while a menu, a list, a dialog or the
/// details card lies over the window: Tab leaves those open, and what it reaches is not seen. From
/// the pointer it does nothing in a row of quick presses at one place but for the first: the next
/// request comes up to where the answered one was.
pub(crate) fn answers(act: impl Fn(&mut App) + 'static) -> impl Fn(&mut App, &mut Tx) + 'static {
    let act = Rc::new(act);
    move |app, tx| {
        let Some(pane) = app.main().map(Main::pane).filter(|_| tx.by_keys()) else {
            if tx.press_point().is_none() || !app.presses.follows() {
                act(app);
            }
            return;
        };
        let act = Rc::clone(&act);
        tx.read_elements(move |app: &mut App, shown, _| {
            let over = |one: &ElementInfo| {
                LAYERS.contains(&one.role) || one.key.as_deref() == Some("details-behind")
            };
            if !shown.iter().any(|one| !one.exiting && over(one)) {
                pane_view::act_in(app, pane, |app| act(app));
            }
        });
    }
}

/// Whether a press is one of its own, not the second of two quick ones at one place: that one was
/// for what was there before ([`crate::steady`]). A key, or what reads the screen aloud, presses at
/// no place.
fn is_meant(app: &App, tx: &Tx) -> bool {
    tx.press_point().is_none() || !app.presses.again()
}

/// A press that sends, stops or takes away.
pub(crate) fn meant(
    act: impl Fn(&mut App, &mut Tx) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app, tx| {
        if is_meant(app, tx) {
            act(app, tx);
        }
    }
}

/// A press of a button that asks first and does it on the second. From the pointer neither is
/// heard in a row of quick presses at one place, as with [`answers`]: [`meant`] waits out the
/// system's whole double click, which, set slow, outlasts a question that ends by itself. Nor does
/// a press, of a key either, answer what was asked a moment ago: `asked` says since when it asks.
pub(crate) fn confirms(
    asked: impl Fn(&Main) -> Option<Millis> + 'static,
    act: impl Fn(&mut App, &mut Tx) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app, tx| {
        let followed = tx.press_point().is_some() && app.presses.follows();
        let now = app.time();
        let since = app.main().and_then(&asked);
        if !followed && !since.is_some_and(|since| (0..SHOWN_FOR).contains(&(now - since))) {
            act(app, tx);
        }
    }
}

/// [`meant`], for a press that needs the server's screen alone.
pub(crate) fn meant_for(act: impl Fn(&mut Main) + 'static) -> impl Fn(&mut App, &mut Tx) + 'static {
    meant(move |app, _| {
        if let Some(main) = app.main_mut() {
            act(main);
        }
    })
}

/// What nothing that has the keyboard has taken.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    // A question has the keyboard to itself; the window keeps its zoom.
    if app.main().is_some_and(Main::question_has_the_keyboard) {
        return crate::app::window_frame::key(app, event);
    }
    // Behind the welcome nothing is seen, so only the window's own keys do something there.
    if app.main().is_some_and(Main::welcome_shown) {
        let left = event.key == Key::Escape && !event.mods.cmd && app.leave_welcome();
        return left || crate::app::window_frame::key(app, event);
    }
    // The command palette has the keyboard to itself.
    if app.main().is_some_and(|main| main.palette().is_some()) {
        return shortcuts::press(app, event, tx, false);
    }
    // A link has just taken the window elsewhere: these keys were meant for what was there.
    if !event.mods.cmd && app.main().is_some_and(Main::just_moved) {
        return true;
    }
    workflows_view::keys::key(app, event, tx)
        || ask::key(app, event, tx)
        || surfaces::key(app, event, tx)
        || git_actions::key(app, event)
        || dictation_view::key(app, event, tx)
        || tabs_view::key(app, event, tx)
        || pull_guide_view::key(app, event, tx)
        || crate::app::window_frame::key(app, event)
        || crate::tidy_view::key(app, event)
        || event.key == Key::Escape && event.mods == Mods::default() && close(app, event, tx)
        || shortcuts::press(app, event, tx, false)
        || dictation_view::escape_away(app, event)
}

/// Escape closes what is open before it stops the turn: the message field's list, its put-away
/// messages, and in a narrow window the panel that lies over the conversation
/// (`RightPanelSheet.tsx`).
fn close(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if crate::choose::key(app, event, tx) {
        return true;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    if main.stash_menu().is_some() {
        main.close_stash_menu();
        return true;
    }
    if !main.panel_covers() || !main.toggle_side_tabs() {
        return false;
    }
    tabs_view::focus(main, tx);
    true
}
