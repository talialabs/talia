//! Made-up data for pictures of the scheduled tasks.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::settings::Page;
use crate::settings_scenes;

/// The list as the server publishes it, a few tasks of every kind.
#[must_use]
pub fn list() -> Value {
    let task = |id: &str, title: &str, prompt: &str, schedule: Value| {
        json!({"id": id, "title": title, "prompt": prompt, "enabled": true,
            "schedule": schedule, "projectId": "p1", "threadId": null, "sendMode": "queue",
            "workspaceStrategy": {"type": "root"},
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "interactionMode": "default",
            "nextRunAt": "2026-12-21T12:45:00.000Z", "lastRunAt": null,
            "lastRunStatus": "never", "lastRunError": null, "runCount": 0})
    };
    let mut dependencies = task(
        "dependencies",
        "Check for outdated dependencies",
        "Look for dependencies that have a newer release, and open a pull request for the safe \
         ones. Say in it what you left out and why.",
        json!({"type": "fixed_time", "timeOfDay": "09:00", "weekdays": [1, 2, 3, 4, 5]}),
    );
    dependencies["workspaceStrategy"] =
        json!({"type": "worktree", "baseRef": "main", "startFromOrigin": true});
    dependencies["lastRunStatus"] = "succeeded".into();
    dependencies["nextRunAt"] = "2026-12-22T08:00:00.000Z".into();
    let mut triage = task(
        "triage",
        "Triage new issues",
        "Label the issues opened since the last run and answer the ones that ask a question.",
        json!({"type": "interval", "everyMs": 7_200_000}),
    );
    triage["lastRunStatus"] = "failed".into();
    triage["lastRunError"] = "The provider is not signed in.".into();
    let mut flaky = task(
        "flaky",
        "Nightly flaky test run",
        "Run the test suite five times and report the tests that did not agree with themselves.",
        json!({"type": "fixed_time", "timeOfDay": "02:30"}),
    );
    flaky["enabled"] = false.into();
    flaky["nextRunAt"] = Value::Null;
    let mut deploy = task(
        "deploy",
        "After a deploy",
        "Read the logs of the new release and report errors that were not there before.",
        json!({"type": "webhook"}),
    );
    deploy["nextRunAt"] = Value::Null;
    // Made up: no server has this address.
    deploy["webhook"] = json!({"path": "/api/webhooks/tasks/deploy/made-up-token", "url": null,
        "hasSecret": true});
    json!({"timeZone": "Europe/Madrid", "tasks": [dependencies, triage, flaky, deploy]})
}

/// The settings at the scheduled tasks, with what the server has said.
pub fn page(app: &mut App, dark: bool, list: &Value) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::Scheduled);
        main.set_scheduled(list);
    }
}

/// The dialog of a new task.
pub fn new_task(app: &mut App, dark: bool) {
    page(app, dark, &list());
    if let Some(main) = app.main_mut() {
        main.new_task();
    }
}

/// The dialog of the first task, which is edited.
pub fn edit(app: &mut App, dark: bool) {
    page(app, dark, &list());
    if let Some(main) = app.main_mut() {
        main.edit_task("dependencies");
    }
}

/// The dialog of the webhook's task, with a filter and a signature.
pub fn webhook(app: &mut App, dark: bool) {
    let mut list = list();
    list["tasks"][3]["schedule"] = json!({"type": "webhook",
        "signature": {"header": "x-hub-signature-256", "encoding": "hex", "prefix": "sha256="},
        "maxDeliveryAgeMinutes": 60,
        "filters": [{"path": "body.action", "op": "in", "value": ["opened", "reopened"]}]});
    page(app, dark, &list);
    if let Some(main) = app.main_mut() {
        main.edit_task("deploy");
    }
}

/// The question before the first task is deleted.
pub fn delete(app: &mut App, dark: bool) {
    page(app, dark, &list());
    if let Some(main) = app.main_mut() {
        main.ask_delete_task("dependencies");
    }
}
