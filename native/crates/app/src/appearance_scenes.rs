//! Fonts, sizes, themes, contrast, the width of the conversation: made-up data for its pictures.

use talia_native_client::appearance::{CONTRAST, Face, SEPARATE};
use talia_native_client::themes::open_vsx::Extension;

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::{self, Scene};
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("appearance", |app| {
        settings_scenes::page(app, false, Page::Appearance)
    }),
    ("appearance-dark", |app| {
        settings_scenes::page(app, true, Page::Appearance)
    }),
    ("appearance-fonts", |app| fonts(app, false)),
    ("appearance-fonts-dark", |app| fonts(app, true)),
    ("appearance-theme", |app| themed(app, false)),
    ("appearance-theme-dark", |app| themed(app, true)),
    ("appearance-theme-search", |app| search(app, false)),
    ("appearance-theme-search-dark", |app| search(app, true)),
    ("appearance-editor", |app| editor(app, false)),
    ("appearance-editor-dark", |app| editor(app, true)),
    ("appearance-large", |app| large(app, false)),
    ("appearance-large-dark", |app| large(app, true)),
    ("appearance-restore", |app| restore(app, false)),
    ("appearance-restore-dark", |app| restore(app, true)),
];

/// The page with every font of its own, and "Advanced" unfolded.
fn fonts(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.set_look(SEPARATE, true.into());
    if let Some(main) = app.main_mut() {
        main.unfold_typography();
    }
}

/// What the scene changed, and "Restore device defaults" asking about it. The word wrap stays: it is
/// a file of the folder that all scenes share.
fn restore(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.set_look(CONTRAST, 120.into());
    app.ask_to_restore();
}

/// A thread with the interface's text at its largest.
fn large(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    app.set_look(Face::Interface.size_key(), Face::Interface.sizes().1.into());
}

/// A thread in one of the themes the app ships.
fn themed(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    app.choose_theme("grove");
}

/// "Add theme" searching Open VSX, with made-up results.
fn search(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.add_theme();
    app.open_theme_search();
    let night = "A calm dark theme with warm accents and quiet comments.";
    let found = vec![
        Extension::made_up("keeper", "Harbour Night", night, 128_000.0),
        Extension::made_up("lantern", "Paper Day", "Black on warm white.", 940.0),
    ];
    if let Some(main) = app.main_mut() {
        main.show_theme_results("harbour", found);
    }
}

/// The theme editor over the page, on a new theme with all its colours.
fn editor(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.edit_theme(None);
    app.theme_editor_advanced();
}
