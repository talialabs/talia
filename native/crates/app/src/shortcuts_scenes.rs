//! Every default key, keys that were changed, and switching between recent threads: made-up data for its pictures.

use serde_json::{Value, json};

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("shortcut-sheet", |app| sheet(app, false)),
    ("shortcut-sheet-dark", |app| sheet(app, true)),
    ("keybindings", |app| keybindings(app, false)),
    ("keybindings-dark", |app| keybindings(app, true)),
    ("keybindings-recording", |app| recording(app, false)),
    ("keybindings-recording-dark", |app| recording(app, true)),
    ("keybindings-when", |app| condition(app, false)),
    ("keybindings-when-dark", |app| condition(app, true)),
    ("keybindings-new", |app| new_one(app, false)),
    ("keybindings-new-dark", |app| new_one(app, true)),
];

/// The sheet of every shortcut over a thread.
fn sheet(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    app.sheet_for_picture();
}

fn rule(command: &str, key: &str, shift: bool, when: Option<Value>) -> Value {
    let mut rule = json!({"command": command, "shortcut": {"key": key, "metaKey": false,
        "ctrlKey": false, "shiftKey": shift, "altKey": false, "modKey": true}});
    if let Some(when) = when {
        rule["whenAst"] = when;
    }
    rule
}

/// The settings page, over a thread, with a key changed, one of a project's script that is also
/// another command's, and one that was taken away.
fn keybindings(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let never = json!({"type": "identifier", "name": "false"});
    let free = json!({"type": "not",
        "node": {"type": "identifier", "name": "terminalFocus"}});
    main.set_config(&json!({
        "keybindingsConfigPath": "/home/keeper/.talia/keybindings.json",
        "keybindings": [
            rule("sidebar.toggle", "e", true, Some(free)),
            rule("script.build.run", "k", false, None),
            rule("diff.toggle", "d", false, Some(never)),
        ],
    }));
    main.open_settings(Page::Keybindings);
}

/// The line of a command, by its name.
fn line(main: &Main, command: &str) -> Option<String> {
    let rows = main.binding_rows();
    rows.iter()
        .find(|row| row.command == command)
        .map(talia_native_client::shortcuts::page::Row::id)
}

fn recording(app: &mut App, dark: bool) {
    keybindings(app, dark);
    let Some(main) = app.main_mut() else { return };
    if let Some(line) = line(main, "sidebar.toggle") {
        main.change_binding(&line, false);
    }
}

fn condition(app: &mut App, dark: bool) {
    keybindings(app, dark);
    let Some(main) = app.main_mut() else { return };
    if let Some(line) = line(main, "sidebar.toggle") {
        main.change_binding(&line, true);
    }
    if let Some(edit) = main.binding_edit_mut() {
        edit.when.replace_text("!terminalFocus && lamp");
    }
}

fn new_one(app: &mut App, dark: bool) {
    keybindings(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.add_binding();
    main.pick_binding_command("chat.new");
    if let Some(edit) = main.binding_edit_mut() {
        "mod+k".clone_into(&mut edit.key);
    }
}
