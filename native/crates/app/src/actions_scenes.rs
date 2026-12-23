//! Made-up data for pictures of a project's actions.

use serde_json::json;
use talia_native_client::{Action, Event};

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
