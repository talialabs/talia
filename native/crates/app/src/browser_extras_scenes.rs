//! Made-up data for pictures of what a browser tab asks for.

use std::rc::Rc;

use serde_json::{Value, json};
use talia_native_client::browser::stream::Seen;
use talia_native_client::browser_settings::{ON_THIS_COMPUTER, profiles};
use talia_native_client::{Action, Event, News};

use crate::app::{App, Server};
use crate::browser_scenes;
use crate::browser_settings_scenes::without_sandbox;
use crate::web_engine::scripted::Scripted;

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

/// The server's events of the tabs say something of the one that is shown.
fn event(app: &mut App, kind: &str, mut event: Value) {
    let Some(main) = app.main_mut() else { return };
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let followed = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "subscribePreviewEvents" => {
            Some(*number)
        }
        _ => None,
    });
    let thread = main.thread_id().map(str::to_owned);
    if let Some(number) = followed {
        event["type"] = kind.into();
        event["serverEpoch"] = "one".into();
        event["revision"] = 2.into();
        event["threadId"] = thread.into();
        event["tabId"] = "tab-1".into();
        let news = News::Values(vec![event]);
        main.heard(Event::Streamed { number, news });
    }
}

/// The tab's page has a size of its own, is shown at 90% and dark.
pub fn devices(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    let snapshot = json!({
        "tabId": "tab-1", "runtime": "server", "canGoBack": true, "canGoForward": false,
        "navStatus": {"_tag": "Success", "url": "http://localhost:5173/", "title": "Beacon"},
        "viewport": {"_tag": "freeform", "width": 600, "height": 760},
        "zoomFactor": 0.9, "colorScheme": "dark",
    });
    event(app, "resized", json!({"snapshot": snapshot}));
}

/// The tab is of a profile that somebody made, with a long name.
pub fn profile(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    if let Some(main) = app.main_mut() {
        let made = json!([{"id": "p-1", "name": "The harbour office and its visitors", "kind": "persistent"}]);
        main.keep_preference(profiles::PROFILES, made);
    }
    let snapshot = json!({
        "tabId": "tab-1", "runtime": "server", "canGoBack": true, "canGoForward": false,
        "navStatus": {"_tag": "Success", "url": "http://localhost:65535/", "title": "Beacon"},
        "profileId": "p-1",
    });
    event(app, "navigated", json!({"snapshot": snapshot}));
}

/// A tab that ran in this computer's web engine, which has no sandbox for it any more.
pub fn no_sandbox(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_web_engine(Some(Rc::new(Scripted::default())), None);
    main.keep_preference(ON_THIS_COMPUTER, json!(true));
    main.new_browser_tab(Some("https://a.example/".to_owned()));
    main.set_web_engine(Some(without_sandbox()), None);
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == "preview.open" => {
            Some((*number, call.payload["threadId"].clone()))
        }
        _ => None,
    });
    if let Some((number, thread)) = asked {
        let answer = Ok(json!({
            "tabId": "tab-2", "threadId": thread, "runtime": "desktop", "canGoBack": false,
            "canGoForward": false, "navStatus":
            {"_tag": "Success", "url": "https://a.example/", "title": "Harbour news"},
        }));
        main.heard(Event::Answered { number, answer });
    }
}

/// The "more" menu is open.
pub fn more(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    if let Some(main) = app.main_mut() {
        main.show_browser_menu(Some("tab-1"));
    }
}

/// The address was a file, which the server downloaded instead.
pub fn file(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    app.downloads = Some("/home/keeper/Downloads".into());
    event(
        app,
        "failed",
        json!({
            "url": "http://localhost:5173/report.pdf", "title": "", "code": -3,
            "description": "net::ERR_ABORTED", "canGoBack": true, "canGoForward": false,
            "download": {"id": "d2", "fileName": "report.pdf"},
        }),
    );
}
