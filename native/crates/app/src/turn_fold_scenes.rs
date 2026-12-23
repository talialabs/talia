//! "Fold each turn's work": three turns that are over, each ended in its own way, and one at work.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::events::Failure;
use talia_native_client::thread::{Item, Kind, RunStatus, Status, Tool, ToolKind};

use crate::app::App;
use crate::app::settings::Page;
use crate::labs_view;
use crate::scenes::{NOW, Scene, answer, item, show, thread_of, tool, user};
use crate::settings_scenes;

pub const ALL: &[(&str, Scene)] = &[
    ("turn-fold", |app| turns(app, false)),
    ("turn-fold-dark", |app| turns(app, true)),
    ("turn-fold-labs", |app| labs(app, false)),
    ("turn-fold-labs-dark", |app| labs(app, true)),
];

/// Labs with the switch on, and "Skipped runs kept" under "Workflows".
fn labs(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Labs);
    if let Some(main) = app.main_mut() {
        main.set_config(&json!({"settings": {"workflowsEnabled": true}}));
        main.keep_preference(labs_view::ACCEPTED, json!(true));
        main.keep_preference("turnWorkFoldEnabled", json!(true));
    }
}

/// The item, `from` and `to` seconds before now.
fn at(mut item: Arc<Item>, from: i64, to: i64) -> Arc<Item> {
    let changed = Arc::make_mut(&mut item);
    changed.started = Some(NOW - from * 1_000);
    changed.completed = Some(NOW - to * 1_000);
    item
}

fn step(id: &str, run: &str, kind: ToolKind, title: &str, subject: &str) -> Arc<Item> {
    item(
        id,
        run,
        Status::Done,
        Kind::Tool(tool(kind, title, subject)),
    )
}

fn turns(app: &mut App, dark: bool) {
    let edit = Tool {
        lines: Some((9, 4)),
        ..tool(ToolKind::Edit, "Edited", "src/signal.rs")
    };
    let items = vec![
        at(
            user("ask", "r1", "Why does the fog signal start late?"),
            900,
            900,
        ),
        at(
            step("look", "r1", ToolKind::Search, "Searched", "LIMIT"),
            890,
            885,
        ),
        at(answer("note", "r1", "Let me change the check."), 880, 878),
        at(item("fix", "r1", Status::Done, Kind::Tool(edit)), 860, 855),
        at(
            step("test", "r1", ToolKind::Command, "Ran command", "cargo test"),
            840,
            820,
        ),
        at(
            answer("done", "r1", "It starts with the first low reading now."),
            815,
            812,
        ),
        at(
            user("ask-2", "r2", "Also redraw the harbour map."),
            700,
            700,
        ),
        at(
            step("draw", "r2", ToolKind::Command, "Ran command", "make map"),
            690,
            660,
        ),
        at(
            item(
                "stop",
                "r2",
                Status::Done,
                Kind::Stopped("Stopped by user".into()),
            ),
            640,
            640,
        ),
        at(user("ask-3", "r3", "Publish the tide table."), 500, 500),
        at(
            step("send", "r3", ToolKind::Command, "Ran command", "make tides"),
            490,
            480,
        ),
        at(
            item(
                "broke",
                "r3",
                Status::Failed,
                Kind::Error(Failure {
                    label: "Provider error".into(),
                    detail: "The provider closed the connection.".into(),
                    failed: true,
                    limit: false,
                    reset_at: None,
                    verify: None,
                }),
            ),
            460,
            460,
        ),
        at(user("ask-4", "r4", "Try the tide table again."), 80, 80),
        at(
            step("tides", "r4", ToolKind::Search, "Searched", "tide"),
            78,
            76,
        ),
        at(
            step("read", "r4", ToolKind::Other, "Read", "tides/table.md"),
            76,
            75,
        ),
        at(
            step(
                "months",
                "r4",
                ToolKind::Command,
                "Ran command",
                "make months",
            ),
            75,
            74,
        ),
        at(
            step(
                "weeks",
                "r4",
                ToolKind::Command,
                "Ran command",
                "make weeks",
            ),
            74,
            73,
        ),
        at(
            step("days", "r4", ToolKind::Command, "Ran command", "make days"),
            73,
            72,
        ),
        at(
            step(
                "again",
                "r4",
                ToolKind::Command,
                "Ran command",
                "make tides",
            ),
            70,
            60,
        ),
        at(
            answer("saying", "r4", "The table builds now. I check its dates."),
            55,
            50,
        ),
        at(
            step(
                "dates",
                "r4",
                ToolKind::Command,
                "Ran command",
                "make check",
            ),
            40,
            30,
        ),
    ];
    let thread = thread_of(
        items,
        &[
            ("r1", RunStatus::Completed),
            ("r2", RunStatus::Interrupted),
            ("r3", RunStatus::Failed),
            ("r4", RunStatus::Running),
        ],
    );
    show(app, dark, thread);
    if let Some(main) = app.main_mut() {
        main.keep_preference("turnWorkFoldEnabled", json!(true));
    }
}
