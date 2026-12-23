//! Keys that no control takes: the shortcuts, the digits of a question, and Return and Escape for
//! an approval.

use rune::{Key, KeyEvent, Tx};
use talia_native_client::requests::{Decision, Reply};

use crate::app::{App, Main, shortcuts};
use crate::{ask, composer, dictation_view, git_actions, right_panel, tabs_view, workflows_view};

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

/// What nothing that has the keyboard has taken.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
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
        || right_panel::key(app, event, tx)
        || git_actions::key(app, event)
        || dictation_view::key(app, event, tx)
        || tabs_view::key(app, event, tx)
        || crate::app::window_frame::key(app, event)
        || approval(app, event, tx)
        || shortcuts::press(app, event, tx, false)
}

/// Return and Escape for the approval that waits.
fn approval(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    // Only while nothing has the keyboard: in the field and on a button they mean something else.
    if tx.focused().is_some() || mods.cmd || mods.alt || mods.shift {
        return false;
    }
    // Nor does a Return approve while the field holds a link's words: it may be one meant to send
    // them.
    if event.key == Key::Enter && app.main().is_some_and(Main::holds_linked) {
        return false;
    }
    let approve = match event.key {
        Key::Enter => true,
        Key::Escape => false,
        _ => return false,
    };
    let Some(main) = app.main_mut() else {
        return false;
    };
    // An approval behind the settings page is not answered by a key pressed on the page.
    if main.settings_page().is_some() || main.page().is_some() {
        return false;
    }
    let Some((request, decision)) = main
        .approvals()
        .find(|approval| approval.waiting.reply != Reply::Lost)
        .and_then(|approval| {
            let buttons = approval.buttons();
            let button = if approve {
                buttons.primary
            } else {
                buttons.decline
            };
            let decision: Decision = button?.decision;
            Some((approval.request.clone(), decision))
        })
    else {
        return false;
    };
    main.decide(&request, decision);
    true
}
