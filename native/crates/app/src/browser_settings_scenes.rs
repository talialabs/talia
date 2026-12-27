//! The settings page Browser: made-up data for its pictures.

use std::rc::Rc;

use serde_json::json;
use talia_native_client::browser_settings::{CUSTOM_URL, ENGINE, ON_THIS_COMPUTER, VIEWPORT};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;
use crate::web_engine::scripted::Scripted;
use crate::web_engine::tab::{Tabs, Unfit};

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

/// The computer's web engine has no sandbox for websites, as on a new Ubuntu.
pub(crate) fn without_sandbox() -> Rc<Scripted> {
    let why = "Websites run on this computer only inside a sandbox, which keeps them away from your \
        files. This system does not let it start. Run this in a terminal once, then check again:";
    let engine = Scripted::default();
    engine.5.borrow_mut().0 = Some(Tabs::Not(Unfit {
        why: why.to_owned(),
        command: Some(
            "sudo apt install apparmor-profiles && sudo cp \
            /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && \
            sudo systemctl reload apparmor"
                .to_owned(),
        ),
    }));
    Rc::new(engine)
}

fn boxless(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_web_engine(Some(without_sandbox()), None);
        main.keep_preference(ON_THIS_COMPUTER, json!(true));
    }
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-browser", plain),
    ("settings-browser-changed", custom),
    ("settings-browser-changed-dark", custom_dark),
    ("settings-browser-no-sandbox", |app| boxless(app, false)),
    ("settings-browser-no-sandbox-dark", |app| boxless(app, true)),
];
