//! The menu bar of a Mac. Rune already gives the app's own menu (About, Services, Hide, Quit),
//! Edit (Undo, Redo, Cut, Copy, Paste, Select All) and Window (Minimize, Close), each sent on as
//! its key. Here is what this app adds. Every entry does what its key does: the key itself goes to
//! the window first, and the entry runs when the window has not taken it.

use rune::{CloseResponse, Key, KeyEvent, MenuItem, Mods, Tx};
use talia_native_client::shortcuts::Rule;
use talia_native_client::shortcuts::page::menu_keys;

use crate::app::settings::Page;
use crate::app::{App, Main, close_requested};
use crate::composer::FIELD;
use crate::forks_view::SIDE_FIELD;
use crate::front::Front;
use crate::{dialogs, surfaces, terminal_view};

/// The entries, for [`rune::App::menu_item`], with the keys that `rules` give their commands.
/// Without a server there is nothing for them to do, and they are off. `released`: this build has a
/// release version, so it can look for a newer one.
#[must_use]
pub fn items(paired: bool, released: bool, rules: &[Rule]) -> Vec<MenuItem<App>> {
    // No key does this, so it is not one of `item`'s.
    let look = |menu: Option<&str>| {
        let item = MenuItem::new("Check for Updates…", check_updates);
        match menu {
            Some(menu) => item.id("help-updates").menu(menu),
            None => item,
        }
    };
    // In the app's own menu, and under Help, where the web app's desktop has it.
    let updates = released.then(|| [look(None), look(Some("Help"))]);
    let mac = cfg!(target_os = "macos");
    // An entry keeps the key it had while that still does the same.
    let keys = |command, usual| menu_keys(rules, command, usual, mac);
    let items = [
        item("Settings…", Some("mod+,".into()), settings),
        item("New Thread", keys("chat.new", "mod+n"), new_thread).menu("File"),
        item("Toggle Sidebar", keys("sidebar.toggle", "mod+b"), sidebar).menu("View"),
        item(
            "Toggle Right Panel",
            keys("rightPanel.toggle", "mod+alt+b"),
            panel,
        )
        .menu("View"),
        item("Toggle Diff", keys("diff.toggle", "mod+d"), diff).menu("View"),
        item(
            "Toggle Terminal",
            keys("terminal.toggle", "mod+j"),
            terminal,
        )
        .menu("View"),
    ];
    // The window's own entries work without a server, and their keys are not bindings.
    let own = |title, key: &str, run| item(title, Some(key.into()), run).menu("View");
    let window = [
        own("Actual Size", "mod+0", actual_size),
        own("Zoom In", "mod+=", zoom_in),
        own("Zoom Out", "mod+-", zoom_out),
        own("Toggle Full Screen", "ctrl+mod+f", full_screen),
        item("Paste as Text", Some("mod+shift+v".into()), paste_as_text).menu("Edit"),
        MenuItem::new("Delete", delete).menu("Edit"),
        // Without a key, as upstream has it: ⌘W closes a tab.
        MenuItem::new("Close Window", close_window).menu("File"),
    ];
    { updates.into_iter().flatten().chain(items) }
        .map(|item| item.enabled(paired))
        .chain(window)
        .collect()
}

/// The About page says what the look found.
fn check_updates(app: &mut App, tx: &mut Tx) {
    reopen(app, tx);
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::About);
        app.check_releases();
    }
}

/// What its key does in a message field, in a terminal and beside them. Any other field takes plain
/// words only and knows no such key, so it gets the one of "Paste".
fn paste_as_text(app: &mut App, tx: &mut Tx) {
    if app.is_window_closed() {
        return;
    }
    // The editor inside has the keyboard, not the element with the field's key.
    let side = tx
        .focused_path()
        .is_some_and(|path| path.contains(SIDE_FIELD));
    let own = side || tx.focus_within(FIELD);
    let mods = Mods {
        cmd: true,
        shift: own || !tx.text_focused(),
        ..Mods::default()
    };
    tx.send_key(KeyEvent {
        key: Key::Command('v'),
        mods,
    });
}

/// Takes out what is chosen in the field that has the keyboard, as its Backspace does. Outside of
/// a field that key may mean something else.
fn delete(app: &mut App, tx: &mut Tx) {
    if !app.is_window_closed() && tx.text_focused() {
        tx.send_key(KeyEvent::from(Key::Backspace));
    }
}

fn actual_size(app: &mut App, _: &mut Tx) {
    if !app.is_window_closed() {
        app.zoom_reset();
    }
}

fn zoom_in(app: &mut App, _: &mut Tx) {
    if !app.is_window_closed() {
        app.zoom_in();
    }
}

fn zoom_out(app: &mut App, _: &mut Tx) {
    if !app.is_window_closed() {
        app.zoom_out();
    }
}

fn full_screen(app: &mut App, tx: &mut Tx) {
    if !app.is_window_closed() {
        tx.toggle_full_screen();
    }
}

/// What a press on the red button does: nothing while a dialog for files hangs on the window.
fn close_window(app: &mut App, tx: &mut Tx) {
    if app.is_window_closed() || dialogs::any_open() {
        return;
    }
    if close_requested(app, tx) == CloseResponse::Close {
        tx.close_window();
    }
}

/// These three bring a closed window back. The others change what is in it, and do nothing then.
fn reopen(app: &mut App, tx: &mut Tx) {
    if app.is_window_going() {
        app.come_forward(tx);
    }
}

fn item(title: &str, key: Option<String>, run: fn(&mut App, &mut Tx)) -> MenuItem<App> {
    let item = MenuItem::new(title, run).keys_first();
    match key.and_then(|key| key.parse().ok()) {
        Some(key) => item.key_equivalent(key),
        None => item,
    }
}

/// The shown server, unless the welcome is in front of what these entries change, or a dialog
/// that is more than `under`. A key that a dialog holds back comes here next.
fn behind(app: &mut App, under: Front) -> Option<&mut Main> {
    if app.is_window_closed() {
        return None;
    }
    app.main_mut()
        .filter(|main| main.first_run.welcome.is_none() && main.front.get() <= under)
}

/// The same for what waits until a menu or a list is closed too, as its key does.
fn uncovered(app: &mut App) -> Option<&mut Main> {
    behind(app, Front::Nothing).filter(|main| !main.is_listed_over())
}

fn settings(app: &mut App, tx: &mut Tx) {
    reopen(app, tx);
    if let Some(main) = behind(app, Front::Dialog) {
        main.open_settings(Page::Home);
    }
}

fn new_thread(app: &mut App, tx: &mut Tx) {
    reopen(app, tx);
    if behind(app, Front::Nothing).is_some() {
        app.new_thread_asked(false, tx);
    }
}

fn sidebar(app: &mut App, tx: &mut Tx) {
    if let Some(main) = behind(app, Front::Above) {
        main.sidebar_hidden = !main.sidebar_hidden;
        main.move_panels(tx);
    }
}

/// The tabs are behind the settings and the usage: these three leave them alone, as their keys do.
fn panel(app: &mut App, tx: &mut Tx) {
    if let Some(main) = uncovered(app).filter(|main| !main.panes_covered()) {
        surfaces::toggle(main, tx);
    }
}

fn diff(app: &mut App, tx: &mut Tx) {
    if let Some(main) = behind(app, Front::Nothing).filter(|main| !main.panes_covered()) {
        surfaces::toggle_diff(main, tx);
    }
}

fn terminal(app: &mut App, tx: &mut Tx) {
    if uncovered(app).is_some() {
        terminal_view::toggle(app, tx);
    }
}
