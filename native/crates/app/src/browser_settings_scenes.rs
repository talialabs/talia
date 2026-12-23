//! The settings page Browser: made-up data for its pictures.

use serde_json::json;
use talia_native_client::browser_settings::{CUSTOM_URL, ENGINE, VIEWPORT};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;

fn page(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Browser);
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["serverBrowser"] = json!(true);
        main.set_config(&config);
    }
}

fn plain(app: &mut App) {
    page(app, false);
}

/// Everything changed: a size that is typed and a search address of one's own.
fn changed(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.keep_preference(
            VIEWPORT,
            json!({"_tag": "freeform", "width": 1280, "height": 800}),
        );
        main.keep_preference(ENGINE, "custom".into());
        main.keep_preference(CUSTOM_URL, "https://search.example/".into());
    }
}

fn custom(app: &mut App) {
    changed(app, false);
}

fn custom_dark(app: &mut App) {
    changed(app, true);
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-browser", plain),
    ("settings-browser-changed", custom),
    ("settings-browser-changed-dark", custom_dark),
];
