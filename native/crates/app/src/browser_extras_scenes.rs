//! Made-up data for pictures of what a browser tab asks for.

use serde_json::{Value, json};
use talia_native_client::browser::stream::Seen;
use talia_native_client::{Action, Event};

use crate::app::{App, Server};
use crate::browser_scenes;

/// What the watched socket says.
fn say(app: &mut App, message: Value) {
    let Some(main) = app.main_mut() else { return };
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let watched = actions.iter().rev().find_map(|action| match action {
        Action::Watch { number, .. } => Some(*number),
        _ => None,
    });
    if let Some(number) = watched {
        let seen = Seen::Said(message);
        main.heard(Event::Seen { number, seen });
    }
}

/// The page asks for a file, has made a download, and the agent has pointed at it.
pub fn files(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    say(
        app,
        json!({"type": "fileChooser", "id": "pick", "multiple": false, "accept": ".csv"}),
    );
    say(
        app,
        json!({"type": "download", "id": "d1", "fileName": "lamp-hours.csv", "sizeBytes": 18432}),
    );
    say(
        app,
        json!({"type": "pointer", "phase": "click", "x": 120, "y": 440, "sequence": 1}),
    );
}

/// The page's server asks who is there.
pub fn sign_in(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    say(
        app,
        json!({"type": "control", "controller": "you", "canOperate": true, "dialog": {
            "type": "auth", "message": "Sign in to localhost:5173 (Lamp room)",
            "defaultValue": "", "authChallengeId": "who",
        }}),
    );
}
