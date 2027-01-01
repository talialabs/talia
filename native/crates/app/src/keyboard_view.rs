//! The keys before whatever has the keyboard, and the keys of the sidebar's search field. Which
//! command a key means, and what it does, is in `app/shortcuts.rs`.

use rune::{Ime, Key, KeyEvent, Tx};

use crate::app::ssh::STRAYS;
use crate::app::{App, shortcuts};
use crate::pairing;
use crate::{
    ask, composer, devices_view, find_view, left, live_html_view, own_page_view, pane_view,
    sign_in_terminal_view, terminal_view, web_engine,
};

/// Whether a key changes what stands in the field that has the keyboard.
fn writes(key: &Key) -> bool {
    match key {
        Key::Text(_) | Key::Enter | Key::Backspace | Key::Delete | Key::Insert => true,
        // Cut, paste, undo and redo.
        Key::Command(letter) => matches!(letter, 'x' | 'v' | 'z' | 'y'),
        _ => false,
    }
}

/// Whether what is typed now goes to somebody who reads words: into a field, or to a program that
/// has its own, as a terminal, a device or a page of the web; or it is the rest of an answer to ssh.
pub(crate) fn is_in_words(app: &App, tx: &Tx) -> bool {
    let own = |key: &str| {
        [
            terminal_view::KEYS,
            live_html_view::KEYS,
            own_page_view::KEYS,
        ]
        .iter()
        .any(|keys| key.starts_with(keys))
            || [
                sign_in_terminal_view::KEY,
                devices_view::SCREEN,
                web_engine::KEY,
                STRAYS,
            ]
            .contains(&key)
    };
    tx.text_focused()
        || tx.focused().is_some_and(own)
        || app.main().is_some_and(|main| main.is_in_browser(tx))
}

/// Whether a key writes where the keyboard is. With the keyboard nowhere a letter goes to the
/// message. On a button Return and the space are a press.
fn is_written(app: &App, key: &Key, tx: &Tx) -> bool {
    if is_in_words(app, tx) {
        return writes(key);
    }
    tx.focused().is_none() && matches!(key, Key::Text(_))
}

/// What an input method writes, and what it composes.
pub fn composed(app: &mut App, ime: &Ime, tx: &mut Tx) -> bool {
    if matches!(ime, Ime::Preedit(..) | Ime::Commit(_)) {
        app.ssh_typed(tx);
    }
    devices_view::composed(app, ime, tx)
}

/// Before whatever has the keyboard, as the web app takes most of its commands.
pub fn capture(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    app.hand_line_over(tx);
    pane_view::note_side(app, tx);
    app.tabbed = event.key == Key::Tab;
    app.pressed_at = [Some(tx.clock()), app.pressed_at[0]];
    if app.ssh_keeps_key(event, tx) {
        return true;
    }
    // The next key after a second press on the open row: F2 renames it, wherever the keyboard is.
    if !matches!(event.key, Key::Modifier { .. })
        && let Some((server, thread)) = app.rename_next.take()
        && event.key == Key::Function(2)
    {
        app.rename_row(&server, &thread, tx);
        return true;
    }
    if !matches!(event.key, Key::Modifier { .. }) {
        app.typed_beside_the_list(tx);
    }
    if is_written(app, &event.key, tx) {
        app.ssh_typed(tx);
    }
    pane_view::walks(app, event);
    // The keyboard has gone on from the control that was pressed.
    if tx.focused().is_some() {
        app.pressed_control = None;
    }
    // A key in a card may be the last one before it goes, and the next is then still meant for it.
    if tx.focused().is_some()
        && !tx.focus_within("secret")
        && let Some(main) = app.main_mut()
    {
        main.found_keyboard(tx.clock(), tx.double_click_interval());
    }
    if app.main().is_some_and(crate::app::Main::is_questioned) {
        return false;
    }
    if let Some(held) = crate::mcp_frame_view::full_key(app, event, tx) {
        return held;
    }
    // Typing moves no row; Enter and a shortcut may (the shift guard's own input).
    let mods = event.mods;
    if let Some(main) = app.main()
        && (event.key == Key::Enter || mods.cmd || mods.ctrl || mods.alt || mods.logo)
    {
        main.own_input();
    }
    pane_view::follow_caret(app, tx);
    if left::field_into_card(app, event, tx) {
        return true;
    }
    // Ahead of the fields, whose Escape would only give up the keyboard.
    pairing::escape(app, event, tx)
        || shortcuts::press(app, event, tx, true)
        || ask::capture(app, event, tx)
}

/// The arrows, Return and Escape in the search field (`handleThreadSearchKeyDown`).
pub fn search_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main() else {
        return false;
    };
    let searching = !main.thread_query().is_empty();
    let recent = app.recent_searches().is_some();
    let plain = !(event.mods.cmd || event.mods.alt || event.mods.ctrl || event.mods.shift);
    match event.key {
        Key::Up | Key::Down if plain && recent => {
            if let Some(at) = app.move_search(event.key == Key::Up) {
                tx.scroll_into_view(find_view::recent_key(at));
            }
        }
        Key::Enter if plain && recent => {
            let Some(words) = app.searches.chosen().map(str::to_owned) else {
                return false;
            };
            app.search_again(&words, tx);
        }
        Key::Up | Key::Down if plain && searching => {
            if let Some(key) = app.move_found(event.key == Key::Up) {
                tx.scroll_into_view(find_view::row_key(&key));
            }
        }
        // Return on the cross in the field is a press on it.
        Key::Enter if plain && searching && tx.focused() == Some(find_view::CLEAR) => return false,
        Key::Enter if plain && searching => {
            if app.open_found(tx) {
                composer::focus_shown(app, tx);
                if let Some(main) = app.main_mut() {
                    find_view::show(main, tx);
                }
            } else {
                // Words that found nothing were searched for all the same.
                app.remember_search();
            }
        }
        // In the short list's first row one Escape does both.
        Key::Escape if app.search_in_line() => app.leave_search(tx),
        // The first Escape empties the field, the next one leaves it.
        Key::Escape if !searching => composer::focus_shown(app, tx),
        Key::Escape => app.clear_search(tx),
        _ => return false,
    }
    true
}
