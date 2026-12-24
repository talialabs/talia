//! Keys that no control takes: the shortcuts, the digits of a question, and Return and Escape
//! for an approval that waits.

use rune::{Key, KeyEvent, Mods, Tx};

use crate::app::{App, Main, shortcuts};
use crate::{
    ask, composer, dictation_view, git_actions, pull_guide_view, surfaces, tabs_view,
    workflows_view,
};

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

/// `chat.new`: a thread is begun and its message field has the keyboard.
pub(crate) fn new_thread(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.new_thread();
        composer::focus(main, tx);
    }
}

/// Return approves and Escape declines when the keyboard is in no field, button or dialog
/// (`keepsApprovalKeys` in the web app's `TimelinePendingApprovalRow.tsx`). Of what else takes the
/// keyboard here, the card's scroll boxes keep no keys there.
fn approval(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let approve = match event.key {
        Key::Enter => true,
        Key::Escape => false,
        _ => return false,
    };
    let free = tx.focused().is_none_or(|key| {
        (key.ends_with("-box") || key == "files" || key == "diff") && tx.focus_within("approval")
    });
    let (held, clock, wait) = (tx.key_repeat(), tx.clock(), tx.double_click_interval());
    free && event.mods == Mods::default()
        && app
            .main_mut()
            .filter(|main| !main.covered() && !main.meant_for_gone())
            .is_some_and(|main| main.answer_by_key(approve, held, clock, wait))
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
    crate::pairing::escape(app, event, tx)
        || workflows_view::keys::key(app, event, tx)
        || ask::key(app, event, tx)
        || surfaces::key(app, event, tx)
        || git_actions::key(app, event)
        || dictation_view::key(app, event, tx)
        || tabs_view::key(app, event, tx)
        || pull_guide_view::key(app, event, tx)
        || crate::app::window_frame::key(app, event)
        || crate::tidy_view::key(app, event)
        || event.key == Key::Escape && event.mods == Mods::default() && close(app, event, tx)
        || approval(app, event, tx)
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
