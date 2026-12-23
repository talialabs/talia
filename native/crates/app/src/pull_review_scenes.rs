//! Made-up states of what is done with a pull request, for pictures and tests.

use serde_json::{Value, json};
use talia_native_client::{Action, Event};

use crate::app::pages::Page;
use crate::app::pulls::Dropdown;
use crate::app::{App, Main, Server};
use crate::{pulls_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pulls-quick", |app| quick(app, false)),
    ("pulls-quick-dark", |app| quick(app, true)),
    ("pulls-forges", |app| forges(app, false)),
    ("pulls-forges-dark", |app| forges(app, true)),
];

/// The list as two forges answer it, one of which cannot be read.
#[must_use]
pub fn listing(involvement: &str) -> Value {
    let mut listing = pulls_scenes::listing(involvement);
    listing["providers"] = json!([
        {"host": "github.com", "kind": "github", "searchesOnHost": true,
            "actions": ["close", "merge", "ready", "reopen"],
            "configured": true, "detail": null},
        {"host": "git.example.invalid", "kind": "gitlab", "searchesOnHost": false,
            "actions": ["close", "merge"],
            "configured": false, "detail": "Sign in with glab to read it."},
    ]);
    listing
}

/// Answers every list that was asked for and not yet heard of.
pub fn answer(main: &mut Main) {
    let mut heard = Vec::new();
    loop {
        let Server::Scripted(actions) = &main.server else {
            return;
        };
        let next = actions.iter().find_map(|action| match action {
            Action::Call { number, call }
                if call.method == "pullRequests.list" && !heard.contains(number) =>
            {
                let involvement = call.payload["involvement"].as_str();
                Some((*number, involvement.unwrap_or_default().to_owned()))
            }
            _ => None,
        });
        let Some((number, involvement)) = next else {
            return;
        };
        heard.push(number);
        main.heard(Event::Answered {
            number,
            answer: Ok(listing(&involvement)),
        });
    }
}

fn page(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_page(Page::Pulls);
        answer(main);
    }
}

/// The list with Shift held.
pub fn quick(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_pull_speed(true);
    }
}

/// The menu of the forges.
pub fn forges(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_pull_menu(Dropdown::Host);
    }
}
