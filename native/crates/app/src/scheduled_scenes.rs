//! Made-up data for pictures of the scheduled tasks.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Event};

use crate::app::settings::Page;
use crate::app::{App, Main, Server};
use crate::beside_scenes;
use crate::connect_scenes;
use crate::connect_switch_scenes;
use crate::details_card_scenes;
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
    deploy["webhook"] = json!({"path": "/api/hooks/deploy/made-up-token", "url": null,
        "hasSecret": true});
    json!({"timeZone": "Europe/Madrid", "tasks": [dependencies, triage, flaky, deploy]})
}

/// The settings at the scheduled tasks, with what the server has said.
pub fn page(app: &mut App, dark: bool, list: &Value) {
    page_for(app, dark, list, &["orchestration:operate"]);
}

/// The page for a session that may do this much.
pub fn page_for(app: &mut App, dark: bool, list: &Value, permissions: &[&str]) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::Scheduled);
        main.set_scheduled(list);
        details_card_scenes::allow(main, permissions);
    }
}

/// The page on "Desk", with "Tower" connected beside it, which has its own copy of the project.
pub fn two_machines(app: &mut App, dark: bool) {
    page(app, dark, &list());
    let mut other = beside_scenes::taken(app);
    let mut shell = (*other.view.shell).clone();
    for project in &mut shell.projects {
        if project.id == "p1" {
            let project = Arc::make_mut(project);
            project.id = "far-p1".to_owned();
            project.workspace_root = "/tower/lighthouse".to_owned();
        }
    }
    other.view.shell = Arc::new(shell);
    other.view.connection = Connection::Connected { failures: 0 };
    // As when the app was switched away from it.
    other.close_settings();
    page(app, dark, &list());
    if let Some(main) = app.main_mut() {
        main.environment = "Desk".into();
    }
    app.machines.known = vec![
        beside_scenes::known("env-desk", "Desk"),
        beside_scenes::known("env-tower", "Tower"),
    ];
    app.machines.current = Some("env-desk".to_owned());
    app.machines.hold_screen("env-tower", other);
}

/// Two machines and a third, "Mill". The three copies of "Lighthouse" are one repository, and
/// Mill's is not the project that its open thread is in.
pub fn three_machines(app: &mut App, dark: bool) {
    page(app, dark, &list());
    let mut mill = beside_scenes::taken(app);
    mill.environment = "Mill".into();
    let mut shell = (*mill.view.shell).clone();
    let first = shell.projects.iter().position(|one| one.id == "p1");
    if let Some(at) = first {
        let mut copy = (*shell.projects[at]).clone();
        copy.id = "mill-p1".to_owned();
        copy.workspace_root = "/mill/lighthouse".to_owned();
        let other = Arc::make_mut(&mut shell.projects[at]);
        other.title = "Other".to_owned();
        other.workspace_root = "/mill/other".to_owned();
        other.repository_identity = None;
        shell.projects.push(Arc::new(copy));
    }
    mill.view.shell = Arc::new(shell);
    mill.view.connection = Connection::Connected { failures: 0 };
    mill.close_settings();
    two_machines(app, dark);
    (app.machines.known).push(beside_scenes::known("env-mill", "Mill"));
    app.machines.hold_screen("env-mill", mill);
    if let Some(desk) = app.main_mut() {
        one_repository(desk, "p1");
    }
    for (machine, project) in [("env-tower", "far-p1"), ("env-mill", "mill-p1")] {
        if let Some(there) = app.scripted_aside(machine) {
            one_repository(there, project);
        }
    }
}

/// Says which repository a project is a copy of, so that its copies are listed as one.
fn one_repository(main: &mut Main, project: &str) {
    let mut shell = (*main.view.shell).clone();
    for one in shell.projects.iter_mut().filter(|one| one.id == project) {
        let identity = crate::app::links::identity("github", "github.com/harbour/lighthouse");
        Arc::make_mut(one).repository_identity = Some(identity);
    }
    main.view.shell = Arc::new(shell);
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
    hooked(app, dark, list(), &["orchestration:operate"]);
}

/// The same for a machine with Talia Connect, where the whole internet can call the address. The
/// service keeps the requests while the machine is off, or not.
pub fn webhook_public(app: &mut App, dark: bool, held: bool) {
    let mut list = list();
    // Made up: no server has this address.
    list["tasks"][3]["webhook"]["url"] = format!(
        "https://{}/api/hooks/deploy/made-up-token",
        connect_switch_scenes::ANYWHERE
    )
    .into();
    hooked(app, dark, list, &["orchestration:operate", "relay:read"]);
    app.connect.shows(connect_switch_scenes::signed_in());
    let now = app.time();
    if let Some(main) = app.main_mut() {
        let mut state = connect_switch_scenes::linked();
        state["holdWebhooksWhileOffline"] = held.into();
        main.ask_connect_state(now);
        connect_switch_scenes::says(main, &state);
    }
}

/// The same while the machine lets this device in although Talia Connect is out.
pub fn webhook_out(app: &mut App, dark: bool) {
    webhook(app, dark);
    let (machine, until) = (
        app.shown_server().to_owned(),
        app.time() + 20 * 60 * 60 * 1000,
    );
    app.connect.shows_without(&machine, until);
}

/// The same over the port that the machine opened at home, where it tells no address of a webhook.
pub fn webhook_at_home(app: &mut App, dark: bool) {
    let mut list = list();
    if let Some(task) = list["tasks"][3].as_object_mut() {
        task.remove("webhook");
    }
    hooked(app, dark, list, &["orchestration:operate"]);
    if let Some(main) = app.main_mut() {
        connect_scenes::at_the_port_at_home(main);
    }
}

fn hooked(app: &mut App, dark: bool, mut list: Value, permissions: &[&str]) {
    list["tasks"][3]["schedule"] = json!({"type": "webhook",
        "signature": {"header": "x-hub-signature-256", "encoding": "hex", "prefix": "sha256="},
        "maxDeliveryAgeMinutes": 60,
        "filters": [{"path": "body.action", "op": "in", "value": ["opened", "reopened"]}]});
    page_for(app, dark, &list, permissions);
    if let Some(main) = app.main_mut() {
        main.edit_task("deploy");
    }
}

/// The deliveries of the webhook's task, and with `one` the first of them alone.
pub fn deliveries(app: &mut App, dark: bool, one: bool) {
    page(app, dark, &list());
    let Some(main) = app.main_mut() else { return };
    main.open_deliveries("deploy");
    let taken = delivery_list();
    answer(main, "scheduledTasks.listWebhookDeliveries", taken.clone());
    if one {
        main.pick_delivery("d1");
        answer(main, "scheduledTasks.getWebhookDelivery", delivery());
    }
}

/// Two made-up requests.
#[must_use]
pub fn delivery_list() -> Value {
    let summary = |id: &str, outcome: &str, missing: &[&str], error: Value| {
        json!({"id": id, "taskId": "deploy", "receivedAt": "2026-12-21T10:00:00.000Z",
            "method": "POST", "contentType": "application/json", "bodyBytes": 31,
            "outcome": outcome, "signatureVerified": true, "missingFields": missing,
            "error": error})
    };
    json!({"deliveries": [
        summary("d1", "accepted", &["body.sha"], Value::Null),
        summary("d2", "filtered", &[], "body.action is not \"opened\"".into()),
    ]})
}

/// The first of [`delivery_list`] alone.
#[must_use]
pub fn delivery() -> Value {
    let mut one = delivery_list()["deliveries"][0].take();
    one["headers"] = json!({"content-type": "application/json", "x-event": "deploy"});
    one["query"] = "env=staging".into();
    one["body"] = "{\"action\": \"**done**\", \"see\": \"https://example.test\"}".into();
    one["bodyTruncated"] = false.into();
    one["renderedPrompt"] = "Read the logs of release .".into();
    json!({ "delivery": one })
}

/// Answers the call of `method` that was made last.
fn answer(main: &mut Main, method: &str, answer: Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let answer = Ok(answer);
        main.heard(Event::Answered { number, answer });
    }
}

/// The question before the first task is deleted.
pub fn delete(app: &mut App, dark: bool) {
    page(app, dark, &list());
    if let Some(main) = app.main_mut() {
        main.ask_delete_task("dependencies");
    }
}
