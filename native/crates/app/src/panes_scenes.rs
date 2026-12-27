//! Four threads at work side by side, each with another agent: made-up data for the website's picture.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::Beside;
use talia_native_client::catalog::Catalog;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::tabs::Direction;
use talia_native_client::thread::{Item, Kind, RunStatus, Status, Tool, ToolKind};

use crate::app::App;
use crate::scenes::{self, NOW, Scene, answer, item, thread_of, tool, user};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("four-agents", |app| four(app, false)),
    ("four-agents-dark", |app| four(app, true)),
];

const SECOND: i64 = 1_000;

/// One of the threads beside the first: how long its agent is at work, and what it did.
struct Other {
    id: &'static str,
    title: &'static str,
    agent: &'static str,
    model: &'static str,
    called: &'static str,
    seconds: i64,
    items: fn() -> Vec<Arc<Item>>,
}

const OTHERS: [Other; 3] = [
    Other {
        id: "buoys",
        title: "Draw the buoys from the new chart",
        agent: "codex",
        model: "gpt-6-sol",
        called: "GPT-6 Sol",
        seconds: 48,
        items: buoys,
    },
    Other {
        id: "almanac",
        title: "Keep the almanac current",
        agent: "opencode",
        model: "glm-5",
        called: "GLM-5",
        seconds: 95,
        items: almanac,
    },
    Other {
        id: "lamp",
        title: "Dim the lamp before sunrise",
        agent: "kiro",
        model: "auto",
        called: "Auto",
        seconds: 12,
        items: lamp,
    },
];

/// A thread in each quarter of the window, all of them at work.
fn four(app: &mut App, dark: bool) {
    scenes::streaming(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&config());
    let left = main.pane();
    main.open_beside("buoys", Direction::Right);
    main.open_beside("almanac", Direction::Down);
    main.focus_pane(left);
    main.open_beside("lamp", Direction::Down);
    main.focus_pane(left);
    main.turn_shelf(Section::Working, true);

    let mut view = main.view.clone();
    view.catalog = Arc::new(Catalog::read(&config()));
    let started = { view.thread.iter() }.find_map(|thread| thread.runs.first()?.started);
    let shell = Arc::make_mut(&mut view.shell);
    // What rests stays, so that the list is not only of these.
    shell
        .threads
        .retain(|row| ["t1", "t4", "t6"].contains(&row.id.as_str()));
    for row in shell.threads.iter_mut().filter(|row| row.id == "t1") {
        Arc::make_mut(row).since = started;
    }
    let mut shown = HashMap::new();
    for other in OTHERS {
        let at = NOW - other.seconds * SECOND;
        shell.threads.push(Arc::new(row(&other, at)));
        let mut thread = thread_of((other.items)(), &[("r1", RunStatus::Running)]);
        thread.id = other.id.into();
        let mut runs = thread.runs.to_vec();
        runs[0].started = Some(at);
        thread.runs = runs.into();
        let one = Beside {
            thread: Arc::new(thread),
            changes: None,
            no_repository: false,
            details: Arc::default(),
        };
        shown.insert(other.id.to_owned(), one);
    }
    view.beside = Arc::new(shown);
    main.show_at_once(view);
}

fn row(other: &Other, at: i64) -> ThreadRow {
    let state = ThreadState::Working;
    let mut row = ThreadRow::sample(other.id, other.title, "Lighthouse", state, at);
    row.provider = other.agent.into();
    row.model = other.called.into();
    row.selection.instance_id = other.agent.into();
    row.selection.model = other.model.into();
    row.project_id = "p1".into();
    row.branch = Some(format!("feat/{}", other.id));
    row.cwd = format!("/work/{}", other.id);
    row.root = "/work/lighthouse".into();
    row.worktree = true;
    row
}

fn edited(id: &str, file: &str, lines: (u32, u32)) -> Arc<Item> {
    let edit = Tool {
        lines: Some((lines.0.into(), lines.1.into())),
        ..tool(ToolKind::Edit, "Edited", file)
    };
    item(id, "r1", Status::Done, Kind::Tool(edit))
}

fn writes(text: &str) -> Arc<Item> {
    let kind = Kind::Assistant {
        text: text.into(),
        streaming: true,
    };
    item("writes", "r1", Status::Running, kind)
}

fn buoys() -> Vec<Arc<Item>> {
    vec![
        user(
            "ask",
            "r1",
            "Draw the buoys from the new chart, and keep them off the land.",
        ),
        answer(
            "first",
            "r1",
            "The chart has 212 of them. Nine stand within ten metres of the shore, so I check those \
against the coastline.",
        ),
        edited("edit", "src/chart/buoys.ts", (64, 12)),
        writes(
            "The buoys come from the chart now:

```ts
export function place(buoy: Buoy, coast: Line) {
  const near = coast.nearest(buoy.at);
  return near.metres < 10 ? near.seaward(10) : buoy.at;
}
```

Next I draw their lights, each with",
        ),
    ]
}

fn almanac() -> Vec<Arc<Item>> {
    let tests = tool(ToolKind::Command, "Ran command", "pytest almanac");
    vec![
        user(
            "ask",
            "r1",
            "The almanac still has last year's tides. Fetch the new ones, and make it do that by \
itself from now on.",
        ),
        answer(
            "first",
            "r1",
            "The service has the tables for 2027. I load them first, then add a check for each \
December.",
        ),
        edited("load", "almanac/tides.py", (31, 8)),
        edited("test", "almanac/tests/test_tides.py", (22, 0)),
        answer(
            "between",
            "r1",
            "The new tables are in, and the check runs on the first of December. Now the tests.",
        ),
        item("run", "r1", Status::Running, Kind::Tool(tests)),
    ]
}

fn lamp() -> Vec<Arc<Item>> {
    vec![
        user("ask", "r1", "Dim the lamp in the half hour before sunrise."),
        answer(
            "first",
            "r1",
            "The schedule knows only on and off. I give it a level from 0 to 100.",
        ),
        edited("edit", "src/lamp.rs", (27, 9)),
        writes(
            "The lamp now goes from 100 to 20 in thirty steps, one a minute:

| Before sunrise | Level |
| --- | --- |
| 30 minutes | 100 |
| 15 minutes | 60 |
| Sunrise | 20 |

If the sun rises while",
        ),
    ]
}

fn config() -> Value {
    let one = |id: &str, name: &str, model: &str, called: &str| {
        json!({"instanceId": id, "driver": id, "displayName": name, "enabled": true,
            "installed": true, "status": "ready", "auth": {"status": "authenticated"},
            "models": [{"slug": model, "name": called, "isDefault": true}]})
    };
    let mut all = vec![one(
        "claudeAgent",
        "Claude",
        "claude-opus-5-5",
        "Claude Opus 5.5",
    )];
    let names = ["Codex", "OpenCode", "Kiro"];
    all.extend(
        { OTHERS.iter() }
            .zip(names)
            .map(|(other, name)| one(other.agent, name, other.model, other.called)),
    );
    json!({ "providers": all })
}
