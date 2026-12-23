//! The general, chat, thread and diff settings, for whom they hold, and finding one: made-up data
//! for its pictures.

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;

fn chat(app: &mut App) {
    settings_scenes::page(app, false, Page::Chat);
}

fn chat_dark(app: &mut App) {
    settings_scenes::page(app, true, Page::Chat);
}

fn diffs(app: &mut App) {
    settings_scenes::page(app, false, Page::Diffs);
}

fn diffs_dark(app: &mut App) {
    settings_scenes::page(app, true, Page::Diffs);
}

fn search(app: &mut App) {
    settings_scenes::page(app, false, Page::Appearance);
    if let Some(main) = app.main_mut() {
        main.preferences.search.replace_text("diff");
    }
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-chat", chat),
    ("settings-chat-dark", chat_dark),
    ("settings-diffs", diffs),
    ("settings-diffs-dark", diffs_dark),
    ("settings-search", search),
];
