//! Made-up data for pictures of a project's actions.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::{Action, Event, News};

use crate::app::{App, Main, Server};
use crate::scenes;

/// What the repository's `t3.json` offers: one that runs by itself, one that does not.
const FILE: &str = r#"{
  // For everyone who clones the repository.
  "scripts": [
    {"name": "Install", "command": "pnpm install --frozen-lockfile", "runOnWorktreeCreate": true},
    {"name": "Dev server", "command": "PORT=5173 pnpm --filter beacon run dev -- --host 0.0.0.0"},
  ],
}"#;

fn last_call(main: &Main) -> Option<u64> {
    let Server::Scripted(actions) = &main.server else {
        return None;
    };
    actions.iter().rev().find_map(|action| match action {
        Action::Call { number, .. } => Some(*number),
        _ => None,
    })
}

/// The list open, with what the repository offers.
pub fn menu(app: &mut App, dark: bool) {
    scenes::actions(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.toggle_actions();
    if let Some(number) = last_call(main) {
        let answer = Ok(json!({"contents": FILE, "truncated": false}));
        main.heard(Event::Answered { number, answer });
    }
}

pub fn edit(app: &mut App, dark: bool) {
    scenes::actions(app, dark);
    if let Some(main) = app.main_mut() {
        let first = main.project_actions().into_iter().next();
        if let Some(action) = first {
            main.edit_action(action.id(), &action.command);
        }
    }
}

pub fn delete(app: &mut App, dark: bool) {
    edit(app, dark);
    if let Some(main) = app.main_mut() {
        main.ask_delete_action();
    }
}

/// Actions with icons of their own, the first one's server running, and the list open.
pub fn running(app: &mut App, dark: bool) {
    scenes::actions(app, dark);
    let Some(main) = app.main_mut() else { return };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.first_mut() {
        Arc::make_mut(row).actions = Arc::new(vec![
            json!({"id": "dev", "name": "Dev server", "command": "pnpm dev", "icon": "play",
                   "previewUrl": "http://localhost:5173", "autoOpenPreview": true,
                   "runOnWorktreeCreate": false}),
            json!({"id": "test", "name": "Test", "command": "cargo test", "icon": "test",
                   "runOnWorktreeCreate": false}),
            json!({"id": "lint", "name": "Lint", "command": "cargo clippy", "icon": "lint",
                   "runOnWorktreeCreate": false}),
        ]);
    }
    main.set_config(&json!({
        "environment": {"capabilities": {"localServerStop": true}}, "settings": {},
    }));
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let followed = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "subscribeDiscoveredLocalServers" => {
            Some(*number)
        }
        _ => None,
    });
    if let Some(number) = followed {
        let news = News::Values(vec![json!({"servers": [
            {"host": "localhost", "port": 5173, "url": "http://localhost:5173/", "pid": 4201,
             "terminal": {"threadId": "t1", "terminalId": "action"}},
        ]})]);
        main.heard(Event::Streamed { number, news });
    }
    main.toggle_actions();
}

/// The form of an action with an address, its icons shown to choose from.
pub fn icons(app: &mut App, dark: bool) {
    edit(app, dark);
    let Some(main) = app.main_mut() else { return };
    let Some(form) = main.action_form.as_mut() else {
        return;
    };
    "test".clone_into(&mut form.icon);
    form.preview
        .replace_text("http://localhost:5173".to_owned());
    form.open_preview = true;
    form.picking = true;
}
