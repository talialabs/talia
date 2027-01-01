//! An agent that asks to move its thread to another machine (`scenes.rs`).

use serde_json::json;
use talia_native_client::handoff_request::{Asked, State};
use talia_native_client::thread::{Kind, RunStatus, Status};
use talia_native_client::{Action, Event};

use crate::app::handoff_request::List;
use crate::app::{App, Server};
use crate::scenes::{item, show, thread_of, user};

fn card(state: State, project: Option<&str>) -> Kind {
    Kind::Handoff(Box::new(Asked {
        thread: "t1".into(),
        state,
        machine: Some("studio".into()),
        project: project.map(str::to_owned),
        message: Some("Pick up the tide tables where they were left.".into()),
    }))
}

fn scene(app: &mut App, dark: bool, project: Option<&str>) {
    let line = |id: &str, state| item(id, "r0", Status::Done, card(state, None));
    let items = vec![
        user(
            "ask",
            "r0",
            "Carry on with the tide tables on the studio machine.",
        ),
        line("moved", State::Accepted(Some("Studio".into()))),
        line("declined", State::Declined),
        line("closed", State::Closed),
        line("there", State::Elsewhere),
        item(
            "waits",
            "r0",
            Status::Running,
            card(State::Pending, project),
        ),
    ];
    let runs = [("r0", RunStatus::Running)];
    show(app, dark, thread_of(items, &runs));
    // The server links to other machines, without which a card offers no move.
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["peerLinks"] = json!(true);
        main.set_config(&config);
    }
}

/// The server says which machines can take the thread.
fn offer(app: &mut App, more: bool) {
    let Some(main) = app.main_mut() else { return };
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == "threadHandoff.options" => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let mut choices = vec![json!(
            {"id": "tides", "title": "tides", "workspaceRoot": "/work/tides"}
        )];
        if more {
            choices.push(json!(
                {"id": "charts", "title": "charts", "workspaceRoot": "/work/charts"}
            ));
        }
        let answer = Ok(json!({ "options": [
            {"environmentId": "studio", "label": "Studio", "reason": null,
             "projectSelectionRequired": true,
             "projectChoices": choices},
            {"environmentId": "laptop", "label": "Laptop", "reason": "It is offline."},
        ] }));
        main.heard(Event::Answered { number, answer });
    }
}

pub(crate) fn asked(app: &mut App, dark: bool) {
    scene(app, dark, None);
    offer(app, false);
}

/// The machine that is picked is not linked yet, so the card asks what may be done there.
pub(crate) fn links(app: &mut App, dark: bool) {
    let mut far = crate::spread_scenes::tower(app, dark);
    far.environment = "Workshop".into();
    far.origin = "https://workshop.example.test".into();
    far.set_config(&json!({"environment": {"label": "Workshop", "capabilities":
        {"peerLinks": true, "peerLinkPairingCodes": true}}, "settings": {}}));
    far.handoff.may_link = Some(true);
    let project = far.view.shell.projects.first().map(|one| one.id.clone());
    asked(app, dark);
    app.machines.hold_screen("env-workshop", far);
    let Some(main) = app.main_mut() else { return };
    main.handoff.may_link = Some(true);
    main.choose_handoff("waits", List::Machine, "env-workshop");
    if let Some(project) = project {
        main.choose_handoff("waits", List::Project, &project);
    }
}

/// The same with the list of what agents may do there open.
pub(crate) fn levels(app: &mut App, dark: bool) {
    links(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_handoff_list("waits", List::Access);
    }
}

/// The agent named a project on the machine.
pub(crate) fn named(app: &mut App, dark: bool) {
    scene(app, dark, Some("tides"));
    offer(app, true);
}

/// With the project list of the suggested machine open.
pub(crate) fn projects(app: &mut App, dark: bool) {
    asked(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_handoff_list("waits", List::Project);
    }
}
