//! The menu bar of a Mac. Rune already gives the app's own menu (About, Services, Hide, Quit),
//! Edit (Undo, Redo, Cut, Copy, Paste, Select All) and Window (Minimize, Close), each sent on as
//! its key. Here is what this app adds. Every entry does what its key does: the key itself goes to
//! the window first, and the entry runs when the window has not taken it.

use rune::{MenuItem, Tx};

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::{keys, right_panel, terminal_view};

/// The entries, for [`rune::App::menu_item`]. Without a server there is nothing for them to do,
/// and they are off.
#[must_use]
pub fn items(paired: bool) -> Vec<MenuItem<App>> {
    let items = [
        item("Settings…", "mod+,", settings),
        item("New Thread", "mod+n", new_thread).menu("File"),
        item("Toggle Sidebar", "mod+b", sidebar).menu("View"),
        item("Toggle Right Panel", "mod+alt+b", panel).menu("View"),
        item("Toggle Diff", "mod+d", diff).menu("View"),
        item("Toggle Terminal", "mod+j", terminal).menu("View"),
    ];
    // The window's own entries work without a server.
    let window = [
        item("Actual Size", "mod+0", actual_size).menu("View"),
        item("Zoom In", "mod+=", zoom_in).menu("View"),
        item("Zoom Out", "mod+-", zoom_out).menu("View"),
        item("Toggle Full Screen", "ctrl+mod+f", full_screen).menu("View"),
    ];
    { items.map(|item| item.enabled(paired)).into_iter() }
        .chain(window)
        .collect()
}

fn actual_size(app: &mut App, _: &mut Tx) {
    app.zoom_reset();
}

fn zoom_in(app: &mut App, _: &mut Tx) {
    app.zoom_in();
}

fn zoom_out(app: &mut App, _: &mut Tx) {
    app.zoom_out();
}

fn full_screen(_: &mut App, tx: &mut Tx) {
    tx.toggle_full_screen();
}

fn item(title: &str, key: &str, run: fn(&mut App, &mut Tx)) -> MenuItem<App> {
    let item = MenuItem::new(title, run).keys_first();
    match key.parse() {
        Ok(key) => item.key_equivalent(key),
        Err(_) => item,
    }
}

/// The shown server, unless the welcome is in front of what these entries change.
fn behind(app: &mut App) -> Option<&mut Main> {
    app.main_mut()
        .filter(|main| main.first_run.welcome.is_none())
}

fn settings(app: &mut App, _: &mut Tx) {
    if let Some(main) = behind(app) {
        main.open_settings(Page::Appearance);
    }
}

fn new_thread(app: &mut App, tx: &mut Tx) {
    if behind(app).is_some() {
        keys::new_thread(app, tx);
    }
}

fn sidebar(app: &mut App, _: &mut Tx) {
    if let Some(main) = behind(app) {
        main.sidebar_hidden = !main.sidebar_hidden;
    }
}

/// The panel is behind the settings page: these three leave it alone, as their keys do.
fn panel(app: &mut App, tx: &mut Tx) {
    if let Some(main) = behind(app).filter(|main| main.settings_page().is_none()) {
        right_panel::toggle(main, tx);
    }
}

fn diff(app: &mut App, _: &mut Tx) {
    if let Some(main) = behind(app).filter(|main| main.settings_page().is_none()) {
        right_panel::toggle_diff(main);
    }
}

fn terminal(app: &mut App, tx: &mut Tx) {
    if behind(app).is_some() {
        terminal_view::toggle(app, tx);
    }
}
