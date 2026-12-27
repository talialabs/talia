//! The general, chat, thread and diff settings, for whom they hold, and finding one: made-up data
//! for its pictures.

use serde_json::json;
use talia_native_client::navigation_entries::ID;

use crate::alerts_scenes;
use crate::app::App;
use crate::app::pages;
use crate::app::settings::{Choice, Page};
use crate::scenes::Scene;
use crate::settings_scenes;
use crate::workflows_scenes;

fn general_dark(app: &mut App) {
    alerts_scenes::settings(app, true);
}

/// "Navigation entries" with its menu open, two of the four hidden.
fn navigation_entries(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::General);
    if let Some(main) = app.main_mut() {
        main.set_config(&workflows_scenes::config());
        main.hide_entry(pages::Page::Issues, true);
        main.hide_entry(pages::Page::Workflows, true);
        main.toggle_choice(Choice::Setting(ID));
    }
}

fn navigation(app: &mut App) {
    navigation_entries(app, false);
}

fn navigation_dark(app: &mut App) {
    navigation_entries(app, true);
}

fn chat(app: &mut App) {
    settings_scenes::page(app, false, Page::Chat);
}

fn chat_dark(app: &mut App) {
    settings_scenes::page(app, true, Page::Chat);
}

fn layout(app: &mut App) {
    settings_scenes::page(app, false, Page::Layout);
}

fn layout_dark(app: &mut App) {
    settings_scenes::page(app, true, Page::Layout);
}

fn diffs(app: &mut App) {
    settings_scenes::page(app, false, Page::Diffs);
}

fn diffs_dark(app: &mut App) {
    settings_scenes::page(app, true, Page::Diffs);
}

/// The threads page about one project, which has its own permissions and no instructions yet.
fn project(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Threads);
    if let Some(main) = app.main_mut() {
        let mut config = settings_scenes::config(46);
        config["settings"]["projectSettingsOverrides"] =
            json!({"p1": {"defaultRuntimeMode": "auto"}});
        main.set_config(&config);
        main.set_settings_scope(Some("p1".to_owned()));
    }
}

fn threads_project(app: &mut App) {
    project(app, false);
}

fn threads_project_dark(app: &mut App) {
    project(app, true);
}

fn search(app: &mut App) {
    settings_scenes::page(app, false, Page::Home);
    if let Some(main) = app.main_mut() {
        main.preferences.search.replace_text("diff");
    }
}

fn home(app: &mut App) {
    settings_scenes::page(app, false, Page::Home);
}

fn home_dark(app: &mut App) {
    settings_scenes::page(app, true, Page::Home);
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-home", home),
    ("settings-home-dark", home_dark),
    ("settings-general-dark", general_dark),
    ("settings-navigation", navigation),
    ("settings-navigation-dark", navigation_dark),
    ("settings-chat", chat),
    ("settings-chat-dark", chat_dark),
    ("settings-layout", layout),
    ("settings-layout-dark", layout_dark),
    ("settings-diffs", diffs),
    ("settings-diffs-dark", diffs_dark),
    ("settings-search", search),
    ("settings-threads-project", threads_project),
    ("settings-threads-project-dark", threads_project_dark),
];
