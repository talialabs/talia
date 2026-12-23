//! An agent that asks to move its thread to another machine (`scenes.rs`).

use serde_json::json;
use talia_native_client::handoff_request::{Asked, State};
use talia_native_client::thread::{Kind, RunStatus, Status};
use talia_native_client::{Action, Event};

use crate::app::{App, Server};
use crate::scenes::{item, show, thread_of, user};

fn card(state: State) -> Kind {
    Kind::Handoff(Box::new(Asked {
        thread: "t1".into(),
        state,
        machine: Some("studio".into()),
        project: None,
    }))
}

fn scene(app: &mut App, dark: bool) {
    let line = |id: &str, state| item(id, "r0", Status::Done, card(state));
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
        item("waits", "r0", Status::Running, card(State::Pending)),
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
fn offer(app: &mut App) {
    let Some(main) = app.main_mut() else { return };
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == "threadHandoff.options" => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let answer = Ok(json!({ "options": [
            {"environmentId": "studio", "label": "Studio", "reason": null,
             "projectSelectionRequired": true,
             "projectChoices": [
                {"id": "tides", "title": "tides", "workspaceRoot": "/work/tides"},
             ]},
            {"environmentId": "laptop", "label": "Laptop", "reason": "It is offline."},
        ] }));
        main.heard(Event::Answered { number, answer });
    }
}

pub(crate) fn asked(app: &mut App, dark: bool) {
    scene(app, dark);
    offer(app);
}

/// With the project list of the suggested machine open.
pub(crate) fn projects(app: &mut App, dark: bool) {
    asked(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_handoff_list("waits", crate::app::handoff_request::List::Project);
    }
}
