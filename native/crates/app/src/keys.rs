//! Keys that no control takes: the digits of a question, and Return and Escape for an approval.

use rune::{Key, KeyEvent, Tx};
use talia_native_client::requests::{Decision, Reply};

use crate::app::App;
use crate::{ask, keyboard_view, right_panel, terminal_view};

pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if ask::key(app, event, tx)
        || terminal_view::toggle_key(app, event, tx)
        || right_panel::key(app, event, tx)
        || keyboard_view::key(app, event, tx)
    {
        return true;
    }
    let mods = event.mods;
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
