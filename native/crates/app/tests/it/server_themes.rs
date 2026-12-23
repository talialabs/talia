//! The themes of this computer's server, and its default theme.

use std::path::Path;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;
use talia_native_client::settings::Appearance;
use talia_native_testing::{Home, Server};

use crate::appearance::click;
use crate::server::until;
use crate::{FRAME, enter, scene_with, settle};

fn shows(runtime: &Runtime<App>, key: &str) -> bool {
    let ending = format!("/{key}");
    let elements = runtime.elements();
    elements.iter().any(|one| one.path.ends_with(&ending))
}

/// What this device has chosen for an appearance.
fn worn(runtime: &Runtime<App>, key: &str) -> Value {
    let main = runtime.state.main();
    main.map(|main| main.device().value(key))
        .unwrap_or_default()
}

/// What the server says, as it comes over the connection.
fn hear(runtime: &mut Runtime<App>, themes: &Value, set_at: &str) {
    let main = runtime.state.main_mut().expect("a server");
    main.set_config(&json!({
        "environment": {"capabilities": {"environmentThemes": true}},
        "settings": {"defaultTheme": "lighthouse", "defaultThemeSetAt": set_at},
    }));
    main.configured(&json!({"version": 1, "type": "environmentThemesUpdated",
                            "payload": {"themes": themes}}));
    runtime.state.tend_server_themes();
    settle(runtime);
}

#[test]
fn a_servers_themes_are_listed_and_its_default_is_applied_once_for_each_time() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().to_path_buf();
    let mut runtime = scene_with(path, "server-themes", SIZE, || scenes::NOW);
    assert!(shows(&runtime, "theme-card-lighthouse"));
    assert!(shows(&runtime, "theme-card-night-ferry"));
    assert_eq!(worn(&runtime, "themeLight"), "lighthouse");
    assert_eq!(worn(&runtime, "themeDark"), "lighthouse");

    click(&mut runtime, "theme-card-grove");
    assert_eq!(worn(&runtime, "themeDark"), "grove");

    // The same setting again, and a broken theme beside a good one.
    let themes = json!([
        {"id": "lighthouse", "name": "Lighthouse", "appearance": "light",
         "canvas": "#eef6f5", "accent": "#0f766e"},
        {"id": "broken", "name": "Broken", "appearance": "light", "canvas": "url(x)"},
        null,
    ]);
    hear(&mut runtime, &themes, "2026-12-23T10:00:00.000Z");
    assert_eq!(worn(&runtime, "themeDark"), "grove");
    assert!(!shows(&runtime, "theme-card-night-ferry"));
    assert!(!shows(&runtime, "theme-card-broken"));

    // Set again: it applies again. It is now a theme of the light only.
    hear(&mut runtime, &themes, "2026-12-23T11:00:00.000Z");
    assert_eq!(worn(&runtime, "themeLight"), "lighthouse");
    assert_eq!(worn(&runtime, "themeDark"), Value::Null);
    assert_eq!(runtime.state.dark, Some(false));

    // Its themes gone, their cards are too.
    hear(&mut runtime, &json!([]), "2026-12-23T11:00:00.000Z");
    assert!(!shows(&runtime, "theme-card-lighthouse"));
}

/// Written whole, as the server may read it at any time.
fn write(path: &Path, value: &Value) {
    let beside = path.with_extension("new");
    std::fs::write(&beside, value.to_string()).expect("written");
    std::fs::rename(&beside, path).expect("in place");
}

fn set_default(state: &Path, theme: &str, at: &str) {
    let path = state.join("settings.json");
    let text = std::fs::read_to_string(&path).expect("the settings");
    let mut settings: Value = serde_json::from_str(&text).expect("JSON");
    settings["defaultTheme"] = theme.into();
    settings["defaultThemeSetAt"] = at.into();
    write(&path, &settings);
}

#[test]
fn a_real_server_publishes_themes_and_sets_the_default() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let state = home.path().join("base/userdata");
    let themes = state.join("themes");
    std::fs::create_dir_all(&themes).expect("a folder");
    let harbor = json!({"name": "Harbor", "appearance": "dark",
                        "canvas": "#101418", "accent": "#3b82f6"});
    write(&themes.join("harbor.json"), &harbor);
    set_default(&state, "harbor", "2026-12-23T10:00:00.000Z");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let link = server.new_pairing_url(&server.pair().await).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store.clone(), crate::server::now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, rune::Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);

    // A theme of the dark only brings its mode.
    until(&mut runtime, "the default theme", |runtime| {
        worn(runtime, "themeDark") == "harbor"
    });
    assert_eq!(store.appearance(), Appearance::Dark);
    let main = runtime.state.main_mut().expect("a server");
    main.open_settings(Page::Appearance);
    until(&mut runtime, "the server's theme in the list", |runtime| {
        shows(runtime, "theme-card-harbor")
    });
    click(&mut runtime, "theme-card-grove");
    assert_eq!(worn(&runtime, "themeDark"), "grove");

    let mut pier = harbor.clone();
    pier["name"] = "Pier".into();
    write(&themes.join("pier.json"), &pier);
    until(&mut runtime, "a theme published meanwhile", |runtime| {
        shows(runtime, "theme-card-pier")
    });
    assert_eq!(worn(&runtime, "themeDark"), "grove");

    set_default(&state, "harbor", "2026-12-23T11:00:00.000Z");
    until(&mut runtime, "the default set again", |runtime| {
        worn(runtime, "themeDark") == "harbor"
    });

    std::fs::remove_file(themes.join("harbor.json")).expect("removed");
    until(&mut runtime, "a theme taken away", |runtime| {
        !shows(runtime, "theme-card-harbor")
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
