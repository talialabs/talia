//! Made-up linked machines and moves, for pictures and tests.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::client::Event;
use talia_native_client::handoff::{Asked, Handoff};
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::settings::Page;
use crate::app::{App, Main, Server};
use crate::{scenes, settings_scenes};

/// Answers the newest request of this name.
fn answer(main: &mut Main, method: &str, value: Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        talia_native_client::Action::Call { number, call } if call.method == method => {
            Some(*number)
        }
        _ => None,
    });
    if let Some(number) = number {
        main.heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    }
}

/// An open thread on a server that links to other machines.
pub(crate) fn offered(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut config = settings_scenes::config(20);
    config["environment"] = json!({"label": "Desk", "capabilities": {"peerLinks": true}});
    main.set_config(&config);
    if let Some(main) = app.main_mut() {
        main.handoff.may_link = Some(true);
    }
}

/// The question of where the thread goes on, with its answers.
pub(crate) fn question(app: &mut App, dark: bool) {
    offered(app, dark);
    let Some(main) = app.main_mut() else { return };
    let Some(thread) = main.thread_id().map(str::to_owned) else {
        return;
    };
    main.ask_move(&thread);
    answer(
        main,
        "threadHandoff.options",
        json!({"scratch": false, "options": [
            {"environmentId": "env-tower", "label": "Tower", "projectId": "p", "reason": null},
            {"environmentId": "env-buoy", "label": "Buoy", "projectId": null,
             "reason": "Not answering right now."},
        ]}),
    );
    answer(
        main,
        "vcs.refreshStatus",
        json!({"isRepo": true, "refName": "horn/clock", "hasWorkingTreeChanges": true,
            "workingTree": {"files": [{"path": "a"}, {"path": "b"}]}}),
    );
}

fn suggestion() -> Asked {
    Asked {
        thread: "t1".into(),
        status: "pending".into(),
        environment_id: Some("env-tower".into()),
        ..Asked::default()
    }
}

/// The agent asked to move its thread, and suggests Tower.
pub(crate) fn asked(app: &mut App, dark: bool) {
    card(app, dark, suggestion());
}

/// It named the project there and what to go on with.
pub(crate) fn asked_named(app: &mut App, dark: bool) {
    let asked = Asked {
        project_id: Some("p2".into()),
        then: Some("Carry on with the tide tables.".into()),
        ..suggestion()
    };
    card(app, dark, asked);
}

/// An ask of the thread this one was forked from.
pub(crate) fn asked_elsewhere(app: &mut App, dark: bool) {
    let asked = Asked {
        thread: "t-source".into(),
        ..suggestion()
    };
    card(app, dark, asked);
}

pub(crate) fn asked_answered(app: &mut App, dark: bool) {
    let asked = Asked {
        status: "accepted".into(),
        accepted_label: Some("Tower".into()),
        ..suggestion()
    };
    card(app, dark, asked);
}

fn card(app: &mut App, dark: bool, asked: Asked) {
    let items = vec![
        scenes::user("ask", "r0", "Go on with this on the big machine."),
        scenes::item(
            "move",
            "r0",
            Status::Running,
            Kind::HandoffRequest(Box::new(asked)),
        ),
    ];
    let thread = scenes::thread_of(items, &[("r0", RunStatus::Running)]);
    scenes::show(app, dark, thread);
    let Some(main) = app.main_mut() else { return };
    let mut config = settings_scenes::config(20);
    config["environment"] = json!({"capabilities": {"peerLinks": true}});
    main.set_config(&config);
    main.move_card_shown("move", "t1");
    answer(
        main,
        "threadHandoff.options",
        json!({"options": [
            {"environmentId": "env-tower", "label": "Tower", "projectId": null,
             "reason": "Choose the destination project for this thread.",
             "projectSelectionRequired": true, "projectChoices": [
                {"id": "p1", "title": "Lighthouse", "workspaceRoot": "/srv/lighthouse"},
                {"id": "p2", "title": "Lighthouse notes", "workspaceRoot": "/srv/notes"},
             ]},
            {"environmentId": "env-buoy", "label": "Buoy", "projectId": null,
             "reason": "Not answering right now."},
        ]}),
    );
}

/// The open thread with its move at this state.
pub(crate) fn moved(app: &mut App, dark: bool, state: &str) {
    offered(app, dark);
    let Some(main) = app.main_mut() else { return };
    let open = main.thread_id().map(str::to_owned);
    let handoff = Handoff {
        state: state.to_owned(),
        handoff_id: "h1".into(),
        environment_id: "env-tower".into(),
        label: "Tower".into(),
        thread_id: (state == "departed").then(|| "moved".to_owned()),
        last_error: (state == "failed").then(|| "Tower stopped answering.".to_owned()),
    };
    let shell = Arc::make_mut(&mut main.view.shell);
    for row in &mut shell.threads {
        if Some(&row.id) == open.as_ref() {
            Arc::make_mut(row).handoff = Some(Arc::new(handoff.clone()));
        }
    }
}

/// The open thread came here from Desk over a limited link.
pub(crate) fn adoptable(app: &mut App, dark: bool) {
    offered(app, dark);
    let Some(main) = app.main_mut() else { return };
    let open = main.thread_id().map(str::to_owned);
    let shell = Arc::make_mut(&mut main.view.shell);
    for row in &mut shell.threads {
        if Some(&row.id) == open.as_ref() {
            Arc::make_mut(row).adopt_from = Some("Desk".to_owned());
        }
    }
}

/// The settings page with two linked machines.
pub(crate) fn linked(app: &mut App, dark: bool) {
    offered(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_settings(Page::Links);
    answer(
        main,
        "peerLinks.list",
        json!({"links": [
            {"environmentId": "env-tower", "label": "Tower", "status": "reachable",
             "access": "full-access", "urls": ["https://tower.example.test"],
             "expiresAt": "2027-03-01T00:00:00.000Z", "lastError": null},
            {"environmentId": "env-buoy", "label": "Buoy", "status": "unreachable",
             "access": "read-only", "urls": ["http://192.0.2.7:3773"],
             "expiresAt": "2027-03-01T00:00:00.000Z", "lastError": null},
        ]}),
    );
}

/// The dialog that links a machine, half filled in.
pub(crate) fn linking(app: &mut App, dark: bool) {
    linked(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.ask_link();
    if let Some(form) = &mut main.handoff.link.form {
        form.address.replace_text("https://anchor.example.test");
    }
    main.link_address_changed();
    if let Some(form) = &mut main.handoff.link.form {
        form.code.replace_text("EXAMPLE-CODE");
    }
}

/// The question before a machine is forgotten.
pub(crate) fn forgetting(app: &mut App, dark: bool) {
    linked(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.ask_forget_machine("env-tower");
}
