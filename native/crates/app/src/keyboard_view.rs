//! The keys for threads, and the keys of the sidebar's search field.

use rune::{Key, KeyEvent, Tx};
use talia_native_client::keyboard::{Context, Pressed, command, rules};

use crate::app::{App, Main};
use crate::{composer, field, find_view, keys, quotes_view, terminal_view};

/// The key of the sidebar's search field.
const SEARCH: &str = "search";

/// Before whatever has the keyboard: the next thread and the one before, which the web app takes
/// before a field can (`Sidebar`, the capturing listener).
pub fn capture(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let back = match resolve(app, event, tx).as_deref() {
        Some("thread.previous") => true,
        Some("thread.next") => false,
        _ => return false,
    };
    if !tx.key_repeat()
        && let Some(main) = app.main_mut()
        && main.step_thread(back)
    {
        composer::focus(tx);
    }
    true
}

/// What nothing that has the keyboard has taken: a thread by its number, a new one, the search,
/// settling and pinning. True when the key was one of these.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(command) = resolve(app, event, tx) else {
        return false;
    };
    let repeat = tx.key_repeat();
    let Some(main) = app.main_mut() else {
        return false;
    };
    match command.as_str() {
        "chat.new" => {
            if !repeat {
                keys::new_thread(app, tx);
            }
        }
        "filePicker.toggle" => {
            if !repeat {
                crate::browse_view::toggle_picker(app, tx);
            }
        }
        "projectSearch.toggle" => {
            if !repeat {
                crate::browse_view::toggle_search(app, tx);
            }
        }
        // Bound while a part of an answer is selected.
        "chat.citeSelection" => quotes_view::cite(main, tx),
        // There is no command palette here; its key goes to what searches threads.
        "commandPalette.toggle" => {
            main.sidebar_hidden = false;
            tx.focus_when_shown(SEARCH, false);
        }
        // Not while a page covers the thread.
        "thread.settle" if main.page().is_none() => return main.thread_key("s"),
        "thread.pin" if main.page().is_none() => return main.thread_key("p"),
        command => {
            let number = command.strip_prefix("thread.jump.");
            let Some(number) = number.and_then(|number| number.parse().ok()) else {
                return false;
            };
            if repeat || !main.jump_thread(number) {
                return false;
            }
            composer::focus(tx);
        }
    }
    true
}

/// The command of a press, where the thread keys are at all: the settings page and the dialog for
/// a new project have the keyboard to themselves.
pub(crate) fn resolve(app: &App, event: &KeyEvent, tx: &Tx) -> Option<String> {
    let main = app.main()?;
    if main.settings_page().is_some() || main.places.adding.is_some() {
        return None;
    }
    let name = name(&event.key)?;
    let mods = event.mods;
    let mac = cfg!(target_os = "macos");
    let pressed = Pressed {
        key: &name,
        // Off macOS Rune reports Control as `cmd` too.
        meta: mods.logo || mac && mods.cmd,
        ctrl: mods.ctrl || !mac && mods.cmd,
        shift: mods.shift,
        alt: mods.alt,
    };
    // Nothing that is bound by default is typed without one of these, and reading the rules for
    // every letter of a message would be for nothing.
    if !(pressed.meta || pressed.ctrl || pressed.alt) {
        return None;
    }
    let context = context(main, tx, mac);
    let rules = rules(&main.server_config().value()["keybindings"]);
    command(&rules, pressed, context).map(str::to_owned)
}

fn context(main: &Main, tx: &Tx, mac: bool) -> Context {
    let focused = tx.focused();
    let terminal = terminal_view::key("");
    Context {
        mac,
        terminal_focus: focused.is_some_and(|key| key.starts_with(&terminal)),
        editable_focus: tx.text_focused(),
        composer_focus: focused == Some("message"),
        model_picker_open: main.menu() == Some(field::Menu::Model),
        assistant_selection: main.citable().is_some(),
    }
}

/// A key as the bindings name it.
fn name(key: &Key) -> Option<String> {
    Some(match key {
        Key::Text(typed) => typed.to_lowercase(),
        Key::Command(typed) => typed.to_lowercase().collect(),
        Key::Tab => "tab".into(),
        Key::Enter => "enter".into(),
        Key::Escape => "escape".into(),
        Key::Backspace => "backspace".into(),
        Key::Delete => "delete".into(),
        Key::Left => "arrowleft".into(),
        Key::Right => "arrowright".into(),
        Key::Up => "arrowup".into(),
        Key::Down => "arrowdown".into(),
        Key::Home => "home".into(),
        Key::End => "end".into(),
        _ => return None,
    })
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
                composer::focus(tx);
                find_view::show(main, tx);
            }
        }
        // The first Escape empties the field, the next one leaves it.
        Key::Escape if main.thread_query().is_empty() => composer::focus(tx),
        Key::Escape => main.end_search(),
        _ => return false,
    }
    true
}
