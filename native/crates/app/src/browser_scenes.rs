//! Made-up data for pictures of the preview browser.

use serde_json::{Value, json};
use talia_native_client::browser::{self, stream::Seen};
use talia_native_client::{Action, Event, News};

use crate::app::browser::Area;
use crate::app::right::Surface;
use crate::app::{App, Main, Server};
use crate::scenes;

const PAGE: (u32, u32) = (600, 760);

/// The number of the last call, stream or watched socket.
fn last(main: &Main, of: impl Fn(&Action) -> Option<u64>) -> Option<u64> {
    let Server::Scripted(actions) = &main.server else {
        return None;
    };
    actions.iter().rev().find_map(of)
}

fn call(action: &Action) -> Option<u64> {
    match action {
        Action::Call { number, .. } => Some(*number),
        _ => None,
    }
}

/// A server with a browser, and one tab of the open thread's.
fn tab(app: &mut App, dark: bool, status: Value) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["serverBrowser"] = json!(true);
    main.set_config(&config);
    if let Some(number) = last(main, call) {
        let answer = Ok(json!({"serverEpoch": "one", "revision": 1, "sessions": [{
            "tabId": "tab-1", "runtime": "server", "navStatus": status,
            "canGoBack": true, "canGoForward": false,
        }]}));
        main.heard(Event::Answered { number, answer });
    }
    main.open_surface(Surface::Browser("tab-1".to_owned()));
    laid_out(main);
}

/// The room the window gives the page, said here so that the socket is opened at once.
fn laid_out(main: &mut Main) {
    let area = Area {
        width: 500.0,
        height: 600.0,
        scale: 1.0,
    };
    main.browser_area(area, scenes::NOW);
}

/// What the tab's socket says.
pub(crate) fn seen(main: &mut Main, seen: Seen) {
    let watched = |action: &Action| match action {
        Action::Watch { number, .. } => Some(*number),
        _ => None,
    };
    if let Some(number) = last(main, watched) {
        main.heard(Event::Seen { number, seen });
    }
}

/// An event of the server's browser tabs.
pub(crate) fn said(main: &mut Main, event: Value) {
    let followed = |action: &Action| match action {
        Action::Follow { number, follow } if follow.method == "subscribePreviewEvents" => {
            Some(*number)
        }
        _ => None,
    };
    if let Some(number) = last(main, followed) {
        let news = News::Values(vec![event]);
        main.heard(Event::Streamed { number, news });
    }
}

/// The socket is open and the page is the user's to move.
fn connected(main: &mut Main) {
    seen(main, Seen::Open);
    let control = json!({"type": "control", "controller": "you", "canOperate": true});
    seen(main, Seen::Said(control));
}

/// An invented page: a bar, a heading, lines of text and a button.
fn drawn() -> Vec<u8> {
    let (width, height) = PAGE;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let inside = |left: u32, top: u32, wide: u32, high: u32| {
                (left..left + wide).contains(&x) && (top..top + high).contains(&y)
            };
            let colour: [u8; 3] = if y < 64 {
                [28, 52, 84]
            } else if inside(40, 110, 320, 30) {
                [30, 34, 40]
            } else if (0..7).any(|line| inside(40, 176 + line * 30, 520 - (line % 3) * 70, 12)) {
                [176, 182, 190]
            } else if inside(40, 420, 170, 44) {
                [230, 120, 50]
            } else if inside(40, 500, 250, 180) || inside(310, 500, 250, 180) {
                [225, 231, 238]
            } else {
                [250, 250, 250]
            };
            rgba.extend_from_slice(&colour);
            rgba.push(255);
        }
    }
    rgba
}

/// A tab of the browser, showing the page that a dev server serves.
pub fn page(app: &mut App, dark: bool) {
    let status = json!({"_tag": "Success", "url": "http://localhost:5173/", "title": "Beacon"});
    tab(app, dark, status);
    let Some(main) = app.main_mut() else { return };
    painted(main);
}

/// The same page on "Desk", which has the keyboard, and on "Tower" beside it.
pub fn on_two_servers(app: &mut App) {
    // It has moved to the tabs, where it has another room.
    let again = |main: &mut Main| {
        laid_out(main);
        painted(main);
    };
    crate::beside_scenes::both(app, |app| page(app, false), again);
}

/// The watched socket is open, the page is the user's, and a picture of it has come.
pub fn painted(main: &mut Main) {
    connected(main);
    let viewport = json!({"type": "viewport", "width": PAGE.0, "height": PAGE.1});
    seen(main, Seen::Said(viewport));
    if let Some(live) = &main.page.live {
        live.picture.set(PAGE.0, PAGE.1, drawn());
    }
    seen(main, Seen::Size(PAGE.0, PAGE.1));
}

/// A new tab: the local servers that were found.
pub fn empty(app: &mut App, dark: bool) {
    tab(app, dark, json!({"_tag": "Idle"}));
    let Some(main) = app.main_mut() else { return };
    connected(main);
    let servers = browser::follow_local_servers().method;
    let followed = |action: &Action| match action {
        Action::Follow { number, follow } if follow.method == servers => Some(*number),
        _ => None,
    };
    if let Some(number) = last(main, followed) {
        let news = News::Values(vec![json!({"servers": [
            {"host": "localhost", "port": 5173, "url": "http://localhost:5173/", "processName": "vite"},
            {"host": "localhost", "port": 8080, "url": "http://localhost:8080/"},
        ]})]);
        main.heard(Event::Streamed { number, news });
    }
}
