//! The themes of this computer's server: made-up data for their pictures.

use serde_json::json;
use talia_native_client::Machine;

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::{self, Scene};
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("server-themes", |app| page(app, false)),
    ("server-themes-dark", |app| page(app, true)),
    ("server-themes-thread", |app| thread(app, false)),
    ("server-themes-thread-dark", |app| thread(app, true)),
];

/// The shown server is the one on this computer, and publishes two themes: one for both
/// appearances, which is its default, and one for the dark only.
fn publish(app: &mut App) {
    app.machines.current = Some("made-up".to_owned());
    app.machines.known = vec![Machine {
        environment_id: "made-up".to_owned(),
        label: "This machine".to_owned(),
        origin: "http://127.0.0.1:1".to_owned(),
        current: true,
    }];
    let themes = json!([
        {"id": "lighthouse", "name": "Lighthouse", "appearance": "light",
         "canvas": "#eef6f5", "accent": "#0f766e",
         "variants": {"dark": {"canvas": "#0d1b1e", "text": "#d9f2ee", "sidebar": "#0a1417"}}},
        {"id": "night-ferry", "name": "Night ferry", "appearance": "dark",
         "canvas": "#171226", "accent": "#c084fc"},
    ]);
    if let Some(main) = app.main_mut() {
        main.set_config(&json!({
            "environment": {"capabilities": {"environmentThemes": true}},
            "settings": {"defaultTheme": "lighthouse",
                         "defaultThemeSetAt": "2026-12-23T10:00:00.000Z"},
        }));
        main.configured(&json!({"version": 1, "type": "environmentThemesUpdated",
                                "payload": {"themes": themes}}));
    }
    app.tend_server_themes();
}

fn page(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    publish(app);
}

fn thread(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    publish(app);
}
