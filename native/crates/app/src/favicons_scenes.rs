//! Made-up projects with icons, for pictures. The answers come the way the server's would.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::attached::File;
use talia_native_client::{Action, Event};

use crate::app::{App, Main, Server};

const LAMP: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32">
<rect width="32" height="32" rx="7" fill="#1d4ed8"/><circle cx="16" cy="16" r="7" fill="#fde047"/></svg>"##;
const BUOY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32">
<path d="M16 3 29 29H3z" fill="#dc2626"/><rect x="9" y="18" width="14" height="4" fill="#fff"/></svg>"##;

/// Answers the last call of `method` that `holds` likes.
fn answer(main: &mut Main, method: &str, holds: &str, value: serde_json::Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call }
            if call.method == method && call.payload.to_string().contains(holds) =>
        {
            Some(*number)
        }
        _ => None,
    });
    if let Some(number) = number {
        let answer = Ok(value);
        main.heard(Event::Answered { number, answer });
    }
}

/// Gives the file that was asked for last.
fn give(main: &mut Main, bytes: &[u8]) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Fetch { number, decode, .. } => Some((*number, *decode)),
        _ => None,
    });
    if let Some((number, decode)) = asked {
        let file = Ok(File {
            bytes: Arc::from(bytes),
            decoded: decode(bytes),
        });
        main.heard(Event::Fetched { number, file });
    }
}

/// The sidebar where one project has a file of its own and the other an emoji.
pub(crate) fn sidebar(app: &mut App, dark: bool) {
    crate::scenes::tools(app, dark);
    let now = app.time();
    app.icons_tick(now);
    let Some(main) = app.main_mut() else { return };
    let url = json!({"relativeUrl": "/api/assets/scene/v1-lamp.svg"});
    answer(main, "assets.createUrl", "/work/lighthouse", url);
    give(main, LAMP);
    let mut shell = (*main.view.shell).clone();
    for project in &mut shell.projects {
        if project.id == "p2" {
            Arc::make_mut(project).project_icon = Some(json!({"kind": "emoji", "emoji": "🐙"}));
        }
    }
    main.view.shell = Arc::new(shell);
    app.icons_tick(now);
}

/// The files of a project, in its dialog.
pub(crate) fn picker(app: &mut App, dark: bool) {
    sidebar(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.edit_project("p1");
    main.pick_icon();
    let found = ["art/lamp.svg", "art/buoy.svg", "docs/chart.png"]
        .map(|path| json!({"path": path, "kind": "file"}));
    answer(
        main,
        "projects.searchEntries",
        "imageOnly",
        json!({"entries": found, "truncated": false}),
    );
    for (path, picture) in [("art/lamp.svg", LAMP), ("art/buoy.svg", BUOY)] {
        let url = json!({"relativeUrl": "/api/assets/scene/thumb.svg"});
        answer(main, "assets.createUrl", path, url);
        give(main, picture);
    }
}

/// The dialog of a project with a chosen file.
pub(crate) fn dialog(app: &mut App, dark: bool) {
    sidebar(app, dark);
    if let Some(main) = app.main_mut() {
        main.edit_project("p1");
    }
}
