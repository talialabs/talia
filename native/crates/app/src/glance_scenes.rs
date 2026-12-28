//! What a row of the thread list says at a glance: made-up data for its pictures. The rows are
//! read from the wire, as a server would say them.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::glance::marks::{State as PullState, Summary};
use talia_native_client::shell::ShellFold;
use talia_native_client::thread::RunStatus;
use talia_native_client::wire::ShellItem;

use crate::app::App;
use crate::scenes::{Scene, answer, show, thread_of};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("states", |app| states(app, false)),
    ("states-dark", |app| states(app, true)),
    ("states-offline", offline),
    ("marks", |app| marks(app, false)),
    ("marks-dark", |app| marks(app, true)),
    ("drafts", |app| drafts(app, false)),
    ("drafts-dark", |app| drafts(app, true)),
    ("two-accounts", |app| two_accounts(app, false)),
    ("two-accounts-dark", |app| two_accounts(app, true)),
];

/// Two accounts of one provider, one of them with a colour, and a thread handed from one agent to
/// another: what the rows say of which account a thread is on.
fn two_accounts(app: &mut App, dark: bool) {
    crate::settings_scenes::limits(app, dark, 46);
    let Some(main) = app.main_mut() else { return };
    let mut config = crate::settings_scenes::config(46);
    let mut work = config["providers"][0].clone();
    work["instanceId"] = json!("claude_work");
    work["displayName"] = json!("Claude Work");
    work["accentColor"] = json!("#7c3aed");
    if let Some(all) = config["providers"].as_array_mut() {
        all.push(work);
    }
    // As the server has it for every account that a person added.
    config["settings"]["providerInstances"]["claude_work"] =
        json!({"driver": "claudeAgent", "enabled": true});
    main.set_config(&config);
    let mut shell = (*main.view.shell).clone();
    for row in &mut shell.threads {
        match row.id.as_str() {
            "t5" => Arc::make_mut(row).provider = "claude_work".into(),
            "t3" => Arc::make_mut(row).handed_off_from = ["codex".to_owned()].into(),
            _ => {}
        }
    }
    main.view.shell = Arc::new(shell);
}

/// A thread for each word a row can say, under the titles that name them.
pub(crate) fn threads() -> Vec<Value> {
    let ran = |status: &str| {
        json!({
            "status": status, "latestRunId": "r", "latestRunStartedAt": "2026-12-21T11:56:00Z",
        })
    };
    let done = |status: &str| {
        let mut run = ran(status);
        run["latestRunCompletedAt"] = json!("2026-12-21T11:50:00Z");
        run
    };
    let seen = |mut thread: Value| {
        thread["lastVisitedAt"] = json!("2026-12-21T11:00:00Z");
        thread
    };
    let with = |mut thread: Value, field: &str, value: Value| {
        thread[field] = value;
        thread
    };
    let running = || with(ran("running"), "activeRunId", json!("r"));
    let request = |kind: &str| json!({"id": "q", "kind": kind});
    let task = |kind: &str, field: &str| json!([{"taskId": "t", "kind": kind, field: true}]);
    [
        (
            "Fog signal starts too late",
            with(
                running(),
                "pendingRuntimeRequest",
                request("command_approval"),
            ),
        ),
        (
            "Which chart is the newest one?",
            with(running(), "pendingRuntimeRequest", request("user_input")),
        ),
        (
            "Sign in to the tide service",
            with(
                done("completed"),
                "pendingBackgroundTasks",
                task("command", "needsUserAction"),
            ),
        ),
        (
            "A guest's note on the buoys",
            with(done("completed"), "pendingGuestMessageCount", json!(1)),
        ),
        (
            "Draw the harbour wall anew",
            with(done("failed"), "lastErrorClass", json!("usage_limit")),
        ),
        ("Import the old tide tables", seen(done("failed"))),
        ("Name the channel markers", seen(done("completed"))),
        ("Count the berths", seen(json!({"status": "idle"}))),
        ("Set up the survey boat", ran("preparing")),
        ("Redraw the depth contours", running()),
        (
            "Keep the almanac current",
            with(running(), "goal", json!({"status": "active"})),
        ),
        (
            "Wait for the night's soundings",
            with(
                done("completed"),
                "pendingBackgroundTasks",
                task("background_task", "awaited"),
            ),
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (title, more))| {
        let mut thread = json!({
            "id": format!("t{}", index + 1), "projectId": "p1", "title": title,
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "branch": "feat/fog-signal",
            "createdAt": format!("2026-12-21T09:{:02}:00Z", 59 - index),
            "updatedAt": "2026-12-21T11:50:00Z",
        });
        if let (Some(thread), Value::Object(more)) = (thread.as_object_mut(), more) {
            thread.extend(more);
        }
        thread
    })
    .collect()
}

/// The list with those threads in it, and the last of them open, so that both shelves show.
fn states(app: &mut App, dark: bool) {
    let items = vec![answer("answer", "r1", "The almanac is current.")];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else { return };
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p1", "title": "Lighthouse", "workspaceRoot": "/work/lighthouse"}],
        "threads": threads(),
    }});
    let mut fold = ShellFold::default();
    let Ok(item) = serde_json::from_value::<ShellItem>(item) else {
        return;
    };
    fold.apply(item);
    main.view.shell = Arc::new(fold.view());
    main.open_thread("t11");
}

/// The server cannot be reached: the rows of threads at work say so.
fn offline(app: &mut App) {
    states(app, false);
    if let Some(main) = app.main_mut() {
        main.view.connection = Connection::Blocked {
            reason: "The server cannot be reached.".into(),
            way_out: talia_native_client::connection::WayOut::None,
        };
    }
}

/// A pull request of each state, a stack, issues, a running terminal and subagents.
fn marks(app: &mut App, dark: bool) {
    let link = |number: u64, state: &str, draft: bool, base: &str| {
        json!({
            "host": "github.com", "repository": "keeper/lamp", "number": number,
            "url": format!("https://github.com/keeper/lamp/pull/{number}"),
            "source": "agent", "linkedAt": "2026-12-21T10:00:00Z", "stack": null,
            "snapshot": {
                "title": "Trim the wick", "state": state, "isDraft": draft,
                "headBranch": format!("layer-{number}"), "baseBranch": base,
            },
        })
    };
    let issue = |number: u64| {
        json!({
            "tracker": "github", "host": "github.com", "scope": "keeper/lamp",
            "key": number.to_string(), "projectId": "p1", "displayKey": format!("#{number}"),
            "url": format!("https://github.com/keeper/lamp/issues/{number}"),
            "title": "The lamp flickers", "linkedAt": "2026-12-21T10:00:00Z",
        })
    };
    let marked = [
        (
            "Open, with an issue",
            json!([link(12, "open", false, "main")]),
            json!([issue(7)]),
        ),
        (
            "A draft, two terminals",
            json!([link(13, "open", true, "main")]),
            json!([]),
        ),
        (
            "Merged, settled",
            json!([link(14, "merged", false, "main")]),
            json!([]),
        ),
        (
            "Closed, with two issues",
            json!([link(15, "closed", false, "main")]),
            json!([issue(8), issue(9)]),
        ),
        (
            "A stack of two",
            json!([
                link(16, "open", false, "main"),
                link(17, "open", false, "layer-16")
            ]),
            json!([]),
        ),
        (
            "Two apart",
            json!([
                link(18, "open", false, "main"),
                link(19, "merged", false, "main")
            ]),
            json!([]),
        ),
        ("The branch's own, two subagents", json!([]), json!([])),
    ];
    let shell: Vec<Value> = { marked.iter().enumerate() }
        .map(|(index, (title, links, issues))| {
            let mut thread = json!({
                "id": format!("m{index}"), "projectId": "p1", "title": title,
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-5-5"},
                "runtimeMode": "full-access", "interactionMode": "default",
                "branch": "lamp", "worktreePath": null,
                "createdAt": "2026-12-21T09:00:00Z", "updatedAt": "2026-12-21T09:00:00Z",
                "status": "completed", "latestRunId": null,
                "pullRequests": links, "issues": issues,
            });
            if index == 2 {
                thread["settledOverride"] = json!("settled");
                thread["settledAt"] = json!("2026-12-21T09:00:00Z");
            }
            if index == 6 {
                thread["branchPullRequest"] = json!({
                    "repository": "keeper/lamp", "number": 21,
                    "url": "https://github.com/keeper/lamp/pull/21",
                });
                thread["runningSubagentCount"] = json!(2);
            }
            thread
        })
        .collect();
    states(app, dark);
    let Some(main) = app.main_mut() else { return };
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 2, "archivedThreads": [],
        "projects": [{"id": "p1", "title": "Lighthouse", "workspaceRoot": "/work/lighthouse"}],
        "threads": shell,
    }});
    let mut fold = ShellFold::default();
    let Ok(item) = serde_json::from_value::<ShellItem>(item) else {
        return;
    };
    fold.apply(item);
    main.view.shell = Arc::new(fold.view());
    for terminal in ["t-1", "t-2"] {
        main.hear_terminals(&json!({"type": "upsert", "terminal": {
            "threadId": "m1", "terminalId": terminal, "label": "cargo",
            "hasRunningSubprocess": true,
        }}));
    }
    main.set_pull_summary(
        "p1",
        "keeper/lamp",
        21,
        Summary {
            state: PullState::Open,
            title: "Oil the hinge".to_owned(),
        },
    );
    main.settled_open = Some(true);
    main.open_thread("m0");
}

/// Two new threads that something is written in, and a thread with words that are not sent.
fn drafts(app: &mut App, dark: bool) {
    states(app, dark);
    let Some(main) = app.main_mut() else { return };
    for words in [
        "Paint the lantern room before the inspection",
        "Ask the harbour master why the night bell rings twice\nand what the log says",
    ] {
        main.new_thread_in("p1");
        main.set_draft_words(words);
    }
    main.open_thread("t3");
    main.set_draft_words("Take the winter tables too");
    main.open_thread("t11");
}
