//! Keys that no control takes: the shortcuts, the digits of a question, and Return and Escape for
//! an approval.

use rune::{Key, KeyEvent, Tx};
use talia_native_client::requests::{Decision, Reply};

use crate::app::App;
use crate::{ask, composer, git_actions, quotes_view, right_panel, terminal_view};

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

pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if ask::key(app, event, tx)
        || terminal_view::toggle_key(app, event, tx)
        || right_panel::key(app, event, tx)
        || git_actions::key(app, event)
    {
        return true;
    }
    let mods = event.mods;
    // `chat.new`, wherever the keyboard is.
    let typed = letter(event);
    let new = typed == Some(if mods.shift { 'o' } else { 'n' });
    if mods.cmd
        && !mods.alt
        && new
        && let Some(main) = app.main_mut()
    {
        main.new_thread();
        composer::focus(tx);
        return true;
    }
    // `chat.citeSelection`, while a part of an answer is selected.
    if mods.cmd
        && mods.shift
        && !mods.alt
        && typed == Some('l')
        && let Some(main) = app.main_mut()
        && main.citable().is_some()
    {
        quotes_view::cite(main, tx);
        return true;
    }
    // `thread.settle` and `thread.pin`, on the open thread.
    if mods.cmd
        && mods.shift
        && !mods.alt
        && let Some(typed) = typed
        && let Some(main) = app.main_mut()
        && main.thread_key(&typed.to_string())
    {
        return true;
    }
    // Only while nothing has the keyboard: in the field and on a button they mean something else.
    if tx.focused().is_some() || mods.cmd || mods.alt || mods.shift {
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
