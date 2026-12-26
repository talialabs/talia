//! One line for a finished turn: one that was steered twice; and three turns that are over, each
//! ended in its own way, with one at work, the same and with "Fold each turn's work"; and a long
//! group, unfolded.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::events::Failure;
use talia_native_client::requests::Reply;
use talia_native_client::thread::{Item, Kind, RunStatus, Status, Steer, Tool, ToolKind};

use crate::app::App;
use crate::app::settings::Page;
use crate::labs_view;
use crate::scenes::{
    self, NOW, Scene, answer, asks_to, item, show, thread_of, tool, user, waiting,
};
use crate::{settings_scenes, threads_scenes};

pub const ALL: &[(&str, Scene)] = &[
    ("turn-fold", |app| turns(app, false, true)),
    ("turn-fold-dark", |app| turns(app, true, true)),
    ("one-fold", |app| steered(app, false, "")),
    ("one-fold-dark", |app| steered(app, true, "")),
    ("one-fold-open", |app| steered(app, false, "turn-fold:r1")),
    ("one-fold-open-dark", |app| {
        steered(app, true, "turn-fold:r1")
    }),
    ("one-fold-off", |app| off(app, false)),
    ("one-fold-off-dark", |app| off(app, true)),
    ("one-fold-endings", |app| turns(app, false, false)),
    ("one-fold-endings-dark", |app| turns(app, true, false)),
    ("fold-approval", |app| approval(app, false)),
    ("fold-approval-dark", |app| approval(app, true)),
    ("fold-question", |app| question(app, false)),
    ("fold-question-dark", |app| question(app, true)),
    ("fold-setup", |app| setup(app, false)),
    ("fold-setup-dark", |app| setup(app, true)),
    ("long-group", |app| long_group(app, false, "")),
    ("long-group-dark", |app| long_group(app, true, "")),
    ("long-group-opened", |app| long_group(app, false, "step-3")),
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

/// A finished turn into which two messages were sent, with `open` opened.
fn steered(app: &mut App, dark: bool, open: &str) {
    let edit = Tool {
        lines: Some((6, 0)),
        ..tool(ToolKind::Edit, "Edited", "src/forecast.rs")
    };
    let steer = |id: &str, text: &str, ago: i64| {
        let mut item = user(id, "r1", text);
        if let Kind::User { steer, .. } = &mut Arc::make_mut(&mut item).kind {
            *steer = Some(Steer::Sent);
        }
        at(item, ago, ago)
    };
    let command = |id: &str, subject: &str, from: i64, to: i64| {
        at(
            step(id, "r1", ToolKind::Command, "Ran command", subject),
            from,
            to,
        )
    };
    let says = |id: &str, text: &str, ago: i64| at(answer(id, "r1", text), ago, ago - 1);
    let items = vec![
        at(
            user("ask", "r1", "Add a rain chart to the forecast page."),
            60,
            60,
        ),
        says("plan", "Let me look at the page first.", 59),
        command("look", "ls src", 58, 57),
        at(item("chart", "r1", Status::Done, Kind::Tool(edit)), 56, 54),
        says(
            "drawn",
            "The chart is on the page. It shows the rain for each of the next seven days.",
            53,
        ),
        steer("blue", "Use the same blue as the map.", 51),
        command("colours", "make colours", 50, 48),
        says(
            "coloured",
            "The chart now uses the map's blue, on the forecast page and on the page of each town. \
             The key beside it has the same blue, and the chart tests pass.",
            47,
        ),
        steer("legend", "And keep the legend under the chart.", 46),
        command("check", "make check", 45, 43),
        says(
            "done",
            "Done. The rain chart is on the forecast page, in the map's blue, with its legend \
             under it. All 8 chart tests pass.",
            42,
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    if let Some(main) = app.main_mut().filter(|_| !open.is_empty()) {
        main.toggle(open);
    }
}

/// An unfolded group of thirty steps, which scrolls by itself, with the step `open` opened.
fn long_group(app: &mut App, dark: bool, open: &str) {
    let mut items = vec![user("ask", "r1", "Draw every month of the tide table.")];
    items.extend((0..30).map(|month| {
        let mut made = tool(
            ToolKind::Command,
            "Ran command",
            &format!("make month-{month}"),
        );
        made.output = "drawn\n".repeat(8);
        item(
            &format!("step-{month}"),
            "r1",
            Status::Done,
            Kind::Tool(made),
        )
    }));
    items.push(answer("done", "r1", "All thirty months are drawn."));
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
    if let Some(main) = app.main_mut() {
        main.toggle("group:step-0");
        if !open.is_empty() {
            main.toggle(open);
        }
    }
}

/// The same with "One line per finished turn" turned off.
fn off(app: &mut App, dark: bool) {
    steered(app, dark, "");
    if let Some(main) = app.main_mut() {
        main.keep_preference("oneFoldPerTurn", json!(false));
    }
}

fn turns(app: &mut App, dark: bool, labs: bool) {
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
        main.keep_preference("turnWorkFoldEnabled", json!(labs));
    }
}

/// The turn at work of `turns` waits to be let through.
fn approval(app: &mut App, dark: bool) {
    turns(app, dark, true);
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    let Some(thread) = &mut view.thread else {
        return;
    };
    let asks = asks_to(
        "publish",
        "command",
        "git push origin main",
        waiting(Reply::LiveFeedback),
    );
    let thread = Arc::make_mut(thread);
    let asks = at(item("publish", "r4", Status::Running, asks), 20, 20);
    let mut items = thread.items.to_vec();
    items.push(asks);
    thread.items = items.into_iter().collect();
    main.show_at_once(view);
}

fn question(app: &mut App, dark: bool) {
    scenes::question(app, dark);
    if let Some(main) = app.main_mut() {
        main.keep_preference("turnWorkFoldEnabled", json!(true));
    }
}

/// The worktree could not be set up, and the turn works all the same.
fn setup(app: &mut App, dark: bool) {
    threads_scenes::setup(app, dark, true);
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    if let Some(thread) = &mut view.thread {
        let thread = Arc::make_mut(thread);
        let first = { thread.items.first() }.map_or("", |item| item.id.as_str());
        let look = at(
            step("look", "r1", ToolKind::Command, "Ran command", "ls src"),
            20,
            18,
        );
        let over = thread_of(
            vec![
                user(first, "r1", "Why does the fog signal start late?"),
                look,
            ],
            &[("r1", RunStatus::Running)],
        );
        thread.items = over.items;
        thread.runs = over.runs;
    }
    main.show_at_once(view);
    main.keep_preference("turnWorkFoldEnabled", json!(true));
}
