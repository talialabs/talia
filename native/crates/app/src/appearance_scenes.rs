//! Fonts, sizes, themes, contrast, the width of the conversation: made-up data for its pictures.

use talia_native_client::appearance::{Face, SEPARATE};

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
    ("appearance-large", |app| large(app, false)),
    ("appearance-large-dark", |app| large(app, true)),
];

/// The page with every font of its own, and "Advanced" unfolded.
fn fonts(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.set_look(SEPARATE, true.into());
    if let Some(main) = app.main_mut() {
        main.unfold_typography();
    }
}

/// A thread with the interface's text at its largest.
fn large(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    app.set_look(Face::Interface.size_key(), Face::Interface.sizes().1.into());
}
