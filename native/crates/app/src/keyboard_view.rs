//! The keys before whatever has the keyboard, and the keys of the sidebar's search field. Which
//! command a key means, and what it does, is in `app/shortcuts.rs`.

use rune::{Key, KeyEvent, Tx};

use crate::app::{App, shortcuts};
use crate::{ask, composer, find_view, pane_view};

/// Before whatever has the keyboard, as the web app takes most of its commands.
pub fn capture(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    pane_view::walks(app, event);
    if app
        .main()
        .is_some_and(crate::app::Main::question_has_the_keyboard)
    {
        return false;
    }
    if let Some(held) = crate::mcp_frame_view::full_key(app, event, tx) {
        return held;
    }
    pane_view::follow_caret(app, tx);
    shortcuts::press(app, event, tx, true) || ask::capture(app, event, tx)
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
        Key::Enter if plain && searching && tx.focused() == Some("action") => app.clear_search(tx),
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
        // The first Escape empties the field, the next one leaves it.
        Key::Escape if !searching => composer::focus_shown(app, tx),
        Key::Escape => {
            app.remember_search();
            if let Some(main) = app.main_mut() {
                main.end_search();
            }
        }
        _ => return false,
    }
    true
}
