//! Four threads at work side by side, each with another agent: made-up data for the website's picture.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::catalog::Catalog;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::tabs::Direction;

use crate::app::{App, Main};
use crate::scenes::{self, NOW, Scene};
use crate::subagent_scenes::heard;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("four-agents", |app| four(app, false)),
    ("four-agents-dark", |app| four(app, true)),
];

const SECOND: i64 = 1_000;

/// A thread in each quarter of the window, all of them at work.
fn four(app: &mut App, dark: bool) {
    scenes::streaming(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&config());
    main.view.catalog = Arc::new(Catalog::read(&config()));
    let shell = Arc::make_mut(&mut main.view.shell);
    shell
        .threads
        .retain(|row| ["t1", "t4", "t6"].contains(&row.id.as_str()));
    for (id, title, agent, model, name, since) in [
        (
            "buoys",
            "Draw the buoys from the new chart",
            "codex",
            "gpt-6-sol",
            "GPT-6 Sol",
            48,
        ),
        (
            "almanac",
            "Keep the almanac current",
            "opencode",
            "glm-5",
            "GLM-5",
            95,
        ),
        (
            "lamp",
            "Dim the lamp before sunrise",
            "kiro",
            "auto",
            "Auto",
            12,
        ),
    ] {
        let at = NOW - since * SECOND;
        let mut row = ThreadRow::sample(id, title, "Lighthouse", ThreadState::Working, at);
        row.provider = agent.into();
        row.model = name.into();
        row.selection.instance_id = agent.into();
        row.selection.model = model.into();
        row.project_id = "p1".into();
        row.branch = Some(format!("feat/{id}"));
        row.cwd = format!("/work/{id}");
        row.root = "/work/lighthouse".into();
        row.worktree = true;
        shell.threads.push(Arc::new(row));
    }
    main.turn_shelf(Section::Working, true);
    beside(main, "buoys", Direction::Right, &buoys());
    beside(main, "almanac", Direction::Down, &almanac());
    main.go_to_pane(Direction::Left);
    beside(main, "lamp", Direction::Down, &lamp());
    main.go_to_pane(Direction::Up);
}

fn beside(main: &mut Main, thread: &str, side: Direction, turn: &[Value]) {
    main.open_beside(thread, side);
    let items: Vec<Value> = (turn.iter().enumerate())
        .map(|(at, item)| {
            let mut item = item.clone();
            item["id"] = json!(format!("{thread}-{at}"));
            item["ordinal"] = json!(at);
            item["runId"] = json!("run");
            item["nodeId"] = json!("node");
            item
        })
        .collect();
    let listed: Vec<Value> = (items.iter().enumerate())
        .map(|(at, item)| {
            json!({"position": at, "visibility": "local", "sourceThreadId": thread,
                "sourceItemId": item["id"], "item": item})
        })
        .collect();
    let told = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
        "runs": [{"id": "run", "ordinal": 1, "status": "running", "rootNodeId": "node",
            "startedAt": "2026-12-21T11:59:00.000Z"}],
        "turnItems": items, "visibleTurnItems": listed}});
    heard(main, thread, &told);
}

fn asked(text: &str) -> Value {
    json!({"type": "user_message", "status": "completed", "text": text})
}

fn said(text: &str) -> Value {
    json!({"type": "assistant_message", "status": "completed", "text": text})
}

fn writes(text: &str) -> Value {
    json!({"type": "assistant_message", "status": "running", "streaming": true, "text": text})
}

fn ran(command: &str, status: &str) -> Value {
    json!({"type": "command_execution", "status": status, "input": command})
}

fn edited(file: &str, more: u32, less: u32) -> Value {
    json!({"type": "file_change", "status": "completed", "fileName": file,
        "additions": more, "deletions": less})
}

fn buoys() -> Vec<Value> {
    vec![
        asked("Draw the buoys from the new chart, and keep them off the land."),
        said(
            "The chart has 212 of them. Nine stand within ten metres of the shore, so I check those against the coastline.",
        ),
        edited("src/chart/buoys.ts", 64, 12),
        writes(
            "The buoys come from the chart now:\n\n```ts\nexport function place(buoy: Buoy, coast: Line) {\n  const near = coast.nearest(buoy.at);\n  return near.metres < 10 ? near.seaward(10) : buoy.at;\n}\n```\n\nNext I draw",
        ),
    ]
}

fn almanac() -> Vec<Value> {
    vec![
        asked(
            "The almanac still has last year's tides. Fetch the new ones and make it do that by itself.",
        ),
        said(
            "The service has the tables for 2027. I load them first, then add a check for each December.",
        ),
        edited("almanac/tides.py", 31, 8),
        edited("almanac/tests/test_tides.py", 22, 0),
        said("The new tables are in. Now the tests."),
        ran("pytest almanac", "running"),
    ]
}

fn lamp() -> Vec<Value> {
    vec![
        asked("Dim the lamp in the half hour before sunrise."),
        said("The schedule knows only on and off. I give it a level from 0 to 100."),
        edited("src/lamp.rs", 27, 9),
        writes("The lamp now goes from 100 to 20 in thirty steps, one a minute. If the sun"),
    ]
}

fn config() -> Value {
    let one = |id: &str, name: &str, model: &str, called: &str| {
        json!({"instanceId": id, "driver": id, "displayName": name, "enabled": true,
            "installed": true, "status": "ready", "auth": {"status": "authenticated"},
            "models": [{"slug": model, "name": called, "isDefault": true}]})
    };
    json!({"providers": [
        one("claudeAgent", "Claude", "claude-opus-5-5", "Claude Opus 5.5"),
        one("codex", "Codex", "gpt-6-sol", "GPT-6 Sol"),
        one("opencode", "OpenCode", "glm-5", "GLM-5"),
        one("kiro", "Kiro", "auto", "Auto"),
    ]})
}
