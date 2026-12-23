//! Fonts, sizes, themes, contrast, the width of the conversation: made-up data for its pictures.

use talia_native_client::appearance::{CONTRAST, Face, SEPARATE};

use crate::app::App;
use crate::app::settings::Page;
use crate::code_blocks_scenes;
use crate::diff_scenes;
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
    ("appearance-editor", |app| editor(app, false)),
    ("appearance-editor-dark", |app| editor(app, true)),
    ("appearance-large", |app| large(app, false)),
    ("appearance-large-dark", |app| large(app, true)),
    ("code-colours", |app| coloured(app, false)),
    ("code-colours-dark", |app| coloured(app, true)),
    ("code-colours-diff", |app| coloured_diff(app, false)),
    ("code-colours-diff-dark", |app| coloured_diff(app, true)),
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

/// A theme with colours of code of its own, on both screens.
const HARBOUR: &str = r##"{"version": 1, "name": "Harbour", "appearance": "light",
    "colors": {"canvas": "#fdf6e3"}, "variants": {"dark": {"canvas": "#0d1b2a"}},
    "syntax": {
        "light": {"foreground": {"color": "#1b263b"}, "keyword": {"color": "#9a3412", "font_weight": 700},
            "string": {"color": "#0f766e"}, "comment": {"color": "#64748b"},
            "number": {"color": "#7c2d12"}, "type": {"color": "#3f6212"}},
        "dark": {"foreground": {"color": "#e0e1dd"}, "keyword": {"color": "#ffb703", "font_weight": 700},
            "string": {"color": "#8ecae6"}, "comment": {"color": "#778da9"},
            "number": {"color": "#fb8500"}, "type": {"color": "#90be6d"}}}}"##;

/// Code blocks in a theme that was added with its colours of code.
fn coloured(app: &mut App, dark: bool) {
    code_blocks_scenes::code(app, dark);
    wear_harbour(app);
}

/// The diff in that theme.
fn coloured_diff(app: &mut App, dark: bool) {
    scenes::diff(app, dark, diff_scenes::opened);
    wear_harbour(app);
}

fn wear_harbour(app: &mut App) {
    app.add_theme();
    app.theme_paste_field().replace_text(HARBOUR.to_owned());
    app.import_pasted_theme();
    // It is there already where the folder of the device's settings has been here before.
    app.close_add_theme();
    app.choose_theme("harbour");
}

/// The theme editor over the page, on a new theme with all its colours.
fn editor(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.edit_theme(None);
    app.theme_editor_advanced();
}
