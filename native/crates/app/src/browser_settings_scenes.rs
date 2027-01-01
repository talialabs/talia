//! The settings page Browser: made-up data for its pictures.

use std::rc::Rc;

use serde_json::json;
use talia_native_client::browser_settings::{CUSTOM_URL, ENGINE, SETTLED, VIEWPORT};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;
use crate::web_engine::scripted::Scripted;
use crate::web_engine::tab::{Tabs, Unfit};

pub(crate) fn page(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Browser);
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["serverBrowser"] = json!(true);
        main.set_config(&config);
        // As after any start of the app.
        main.keep_preference(SETTLED, json!(true));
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

/// The computer's web engine has no sandbox for websites, as on a new Ubuntu.
pub(crate) fn without_sandbox() -> Rc<Scripted> {
    let why = "This system does not let the sandbox start.";
    let engine = Scripted::default();
    engine.5.borrow_mut().0 = Some(Tabs::Not(Unfit {
        why: why.to_owned(),
        command: Some(
            "sudo apt install apparmor-profiles && sudo cp \
            /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && \
            sudo systemctl reload apparmor"
                .to_owned(),
        ),
        is_boxless: true,
    }));
    Rc::new(engine)
}

fn boxless(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_web_engine(Some(without_sandbox()), None);
    }
}

/// What is asked before the data of a profile goes.
fn clearing(app: &mut App, dark: bool) {
    page(app, dark);
    app.ask_about_profile("default", false);
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-browser-clear", |app| clearing(app, false)),
    ("settings-browser-clear-dark", |app| clearing(app, true)),
    ("settings-browser", plain),
    ("settings-browser-changed", custom),
    ("settings-browser-changed-dark", custom_dark),
    ("settings-browser-no-sandbox", |app| boxless(app, false)),
    ("settings-browser-no-sandbox-dark", |app| boxless(app, true)),
];
