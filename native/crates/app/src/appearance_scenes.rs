//! Fonts, sizes, themes, contrast, the width of the conversation: made-up data for its pictures.

use talia_native_client::appearance::{CONTRAST, Face, HTML_PREVIEW_WIDTH, SEPARATE};
use talia_native_client::themes::Mode;

use crate::app::App;
use crate::app::palette::Page as Palette;
use crate::app::settings::Page;
use crate::scenes::{self, Scene};
use crate::{html_scenes, palette_scenes, settings_scenes};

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
    ("appearance-import", |app| import(app, false)),
    ("appearance-import-dark", |app| import(app, true)),
    ("appearance-package", |app| package(app, false)),
    ("appearance-package-dark", |app| package(app, true)),
    ("appearance-package-remove", |app| package_asked(app, false)),
    ("appearance-package-remove-dark", |app| {
        package_asked(app, true)
    }),
    ("appearance-html-wide", |app| wide_page(app, false)),
    ("appearance-html-wide-dark", |app| wide_page(app, true)),
    ("appearance-palette", |app| themes_of_palette(app, false)),
    ("appearance-palette-dark", |app| {
        themes_of_palette(app, true)
    }),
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

/// "Add theme" with a theme's text in its field.
fn import(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.add_theme();
    app.theme_paste_field().replace_text(
        r##"{"version":1,"name":"Rosewood","appearance":"light",
"colors":{"canvas":"#fbf3f0","accent":"#a8384f","sidebar":"#f3e4df","warning":"#b86e1f"}}"##
            .to_owned(),
    );
    app.theme_paste_typed();
}

/// A package's themes on one card, its dark fan open.
/// The same, with "Remove" pressed and one of its themes ticked.
fn package_asked(app: &mut App, dark: bool) {
    package(app, dark);
    app.ask_to_remove_collection("reef");
    app.check_leaving_theme("reef-dusk");
}

fn package(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    for (name, appearance, canvas, accent) in [
        ("Reef Day", "light", "#eef8ff", "#0077aa"),
        ("Reef Night", "dark", "#001828", "#22aadd"),
        ("Reef Dusk", "dark", "#201030", "#cc66aa"),
        ("Reef Deep", "dark", "#00140c", "#33cc88"),
    ] {
        app.add_theme();
        app.theme_paste_field().replace_text(format!(
            r##"{{"version":1,"name":"{name}","appearance":"{appearance}",
"colors":{{"canvas":"{canvas}","accent":"{accent}"}},"collection":{{"id":"reef","label":"Reef"}}}}"##
        ));
        app.import_pasted_theme();
        app.close_add_theme();
    }
    if let Some(main) = app.main_mut() {
        main.open_fan("reef", Mode::Dark);
    }
}

/// A page in a conversation that lets it be as wide as there is room.
fn wide_page(app: &mut App, dark: bool) {
    html_scenes::page(app, dark);
    app.set_look(HTML_PREVIEW_WIDTH, "full".into());
}

/// The palette's list of themes.
fn themes_of_palette(app: &mut App, dark: bool) {
    palette_scenes::open(app, dark, "");
    if let Some(main) = app.main_mut() {
        main.palette_enter(Palette::Theme);
    }
}

/// The theme editor over the page, on a new theme with all its colours.
fn editor(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.edit_theme(None);
    app.theme_editor_advanced();
}
