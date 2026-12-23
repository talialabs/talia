//! The keys before whatever has the keyboard, and the keys of the sidebar's search field. Which
//! command a key means, and what it does, is in `app/shortcuts.rs`.

use rune::{Key, KeyEvent, Tx};

use crate::app::{App, shortcuts};
use crate::{ask, composer, find_view};

/// Before whatever has the keyboard, as the web app takes most of its commands.
pub fn capture(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if app.main().is_some_and(crate::app::Main::asks_about_update) {
        return false;
    }
    shortcuts::press(app, event, tx, true) || ask::capture(app, event, tx)
}

/// The arrows, Return and Escape in the search field (`handleThreadSearchKeyDown`).
pub fn search_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let plain = !(event.mods.cmd || event.mods.alt || event.mods.ctrl || event.mods.shift);
    match event.key {
        Key::Up | Key::Down if plain && !main.thread_query().is_empty() => {
            if let Some(id) = main.move_found(event.key == Key::Up) {
                tx.scroll_into_view(find_view::row_key(&id));
            }
        }
        Key::Enter if plain && !main.thread_query().is_empty() => {
            if main.open_found() {
                composer::focus(main, tx);
                find_view::show(main, tx);
            }
        }
        // The first Escape empties the field, the next one leaves it.
        Key::Escape if main.thread_query().is_empty() => composer::focus(main, tx),
        Key::Escape => main.end_search(),
        _ => return false,
    }
    true
}
