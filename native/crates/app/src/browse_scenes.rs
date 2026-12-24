//! Browsing a project: its tree, going to a file, searching in all files: made-up data for its pictures.

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::{Action, Event};

use crate::app::browse::head::Shows;
use crate::app::{App, Main, Server};
use crate::scenes::{NOW, Scene, tools};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("project-files", |app| files(app, false)),
    ("project-files-dark", |app| files(app, true)),
    ("file-picker", |app| picker(app, false)),
    ("file-picker-dark", |app| picker(app, true)),
    ("content-search", |app| contents(app, false)),
    ("content-search-dark", |app| contents(app, true)),
    ("file-find", |app| find(app, false)),
    ("file-find-dark", |app| find(app, true)),
    ("file-comment", |app| comment(app, false)),
    ("file-comment-dark", |app| comment(app, true)),
    ("file-steps", |app| steps(app, false)),
];

/// Answers every request of this method that waits, with what `answer` makes of its payload.
fn answer(main: &mut Main, method: &str, answer: impl Fn(&Value) -> Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked: Vec<(u64, Value)> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, answer(&call.payload)))
            }
            _ => None,
        })
        .collect();
    for (number, value) in asked {
        main.heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    }
}

fn entry(path: &str, kind: &str) -> Value {
    json!({"path": path, "kind": kind})
}

/// The folders of the made-up project.
fn listing(payload: &Value) -> Value {
    let entries = match payload["directoryPath"].as_str() {
        Some("src") => vec![
            entry("src/signal", "directory"),
            entry("src/lamp.rs", "file"),
            entry("src/main.rs", "file"),
            entry("src/signal.rs", "file"),
        ],
        Some("src/signal") => vec![
            entry("src/signal/horn.rs", "file"),
            entry("src/signal/timing.rs", "file"),
        ],
        _ => vec![
            entry("docs", "directory"),
            entry("src", "directory"),
            json!({"path": "target", "kind": "directory", "ignored": true}),
            entry("Cargo.toml", "file"),
            entry("README.md", "file"),
        ],
    };
    json!({"entries": entries, "truncated": false})
}

fn files(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_files();
    answer(main, "projects.listEntries", listing);
    main.heard_git(&json!({"_tag": "snapshot",
        "local": {"isRepo": true, "refName": "feat/fog-signal", "isDefaultRef": false,
            "hasPrimaryRemote": true, "hasWorkingTreeChanges": true,
            "workingTree": {"rootPath": "/work/lighthouse", "files": [
                {"path": "src/signal/horn.rs", "insertions": 4, "deletions": 0,
                    "status": "modified"},
                {"path": "docs/signal.md", "insertions": 9, "deletions": 0,
                    "status": "untracked"},
            ]}},
        "remote": {"hasUpstream": true, "aheadCount": 0, "behindCount": 0}}));
    // Two folders are open.
    main.toggle_folder_of_tree("src");
    answer(main, "projects.listEntries", listing);
}

fn picker(app: &mut App, dark: bool) {
    files(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_picker();
    if let Some(input) = main.picker_input() {
        *input = TextEdit::new("horn");
        input.focused = true;
    }
    main.picker_changed(NOW);
    main.picker_asks_now();
    answer(main, "projects.searchEntries", |_| {
        json!({"entries": [
            entry("src/signal/horn.rs", "file"),
            entry("tests/the_horn_sounds.rs", "file"),
        ], "truncated": false})
    });
}

fn contents(app: &mut App, dark: bool) {
    files(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_content_search();
    if let Some(input) = main.content_input() {
        *input = TextEdit::new("start");
        input.focused = true;
    }
    main.content_changed(NOW);
    main.content_asks_now();
    answer(main, "projects.searchContents", |_| {
        let line = |path: &str, number: u32, words: &str| {
            let at = words.find("start").unwrap_or(0);
            json!({"path": path, "lineNumber": number, "lineContent": words,
                "matchRanges": [{"start": at, "end": at + 5}]})
        };
        json!({"truncated": false, "matches": [
            line("src/signal.rs", 3, "    if reading < LIMIT { start(); }"),
            line("src/signal.rs", 12, "fn start() {"),
            line("src/signal/horn.rs", 41, "// The horn starts with the first reading."),
        ]})
    });
}

/// The list of a step of the open file's path.
fn steps(app: &mut App, dark: bool) {
    lamp(app, dark);
    let Some(main) = app.main_mut() else { return };
    let src = || "src".to_owned();
    let shows = Shows::Folder {
        root: src(),
        at: src(),
    };
    main.toggle_file_head("src/lamp.rs", shows);
}

/// A file of the tree.
fn lamp(app: &mut App, dark: bool) {
    files(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_project_file("src/lamp.rs", None, true);
    answer(main, "projects.readFile", |_| {
        json!({"relativePath": "src/lamp.rs", "truncated": false, "contents":
            "use crate::signal::horn;\n\n/// Lights the lamp, and sounds the horn in fog.\npub fn lamp(reading: u32) -> Lamp {\n    if reading < LIMIT {\n        horn::start();\n    }\n    Lamp { lit: true, turns: reading / 8, name: \"the lamp of the lighthouse, which is seen from far out at sea\" }\n}\n"})
    });
}

/// With a word looked for in it.
fn find(app: &mut App, dark: bool) {
    lamp(app, dark);
    let Some(main) = app.main_mut() else { return };
    if main.open_file_find() {
        if let Some(input) = main.file_find_mut() {
            *input = TextEdit::new("lamp");
            input.focused = true;
        }
        main.file_find_changed(|_| {});
    }
}

/// With a comment on some of its lines, and another one being written.
fn comment(app: &mut App, dark: bool) {
    lamp(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.start_file_comment("src/lamp.rs", 5, 7);
    let place = main.writing_key().unwrap_or_default();
    if let Some(field) = main.line_comment_field(&place) {
        *field = TextEdit::new("Sound it after the second reading, not the first.");
    }
    main.add_line_comment(false);
    main.start_file_comment("src/lamp.rs", 8, 8);
}
