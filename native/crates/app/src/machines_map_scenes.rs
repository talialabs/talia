//! The map of machines on the settings page "Environments", for pictures and tests. Every name and
//! address is made up.

use serde_json::{Value, json};
use talia_native_client::Machine;
use talia_native_client::connection::State as Connection;
use talia_native_client::machines_map::{Focus, Place, node_id};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::{self, Scene};
use crate::settings_scenes;
use crate::spread_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("machines-map", |app| map(app, false)),
    ("machines-map-dark", |app| map(app, true)),
    ("machines-map-machine", |app| chosen(app, "env-desk")),
    ("machines-map-link", link),
    ("machines-map-stack", |app| stack(app, false)),
    ("machines-map-stack-dark", |app| stack(app, true)),
    ("machines-map-found", found),
    ("machines-map-pull", |app| pull(app, false)),
    ("machines-map-pull-dark", |app| pull(app, true)),
    ("machines-map-linking", linking),
    ("machines-map-forget", |app| {
        chosen(app, "env-tower");
        forget(app);
    }),
    ("machines-map-list", |app| {
        map(app, false);
        app.machines.map.as_list = true;
    }),
];

/// The clock of the scenes stands at 21 December 2026, noon.
const LATER: &str = "2027-03-20T12:00:00.000Z";
const SOON: &str = "2026-12-24T12:00:00.000Z";
const OVER: &str = "2026-12-20T12:00:00.000Z";

fn linked(id: &str, name: &str, access: &str, status: &str, expires: &str) -> Value {
    json!({"environmentId": id, "label": name, "access": access, "status": status,
        "urls": [format!("https://{id}.example.ts.net")],
        "linkedAt": "2026-01-05T09:00:00.000Z", "expiresAt": expires,
        "lastReachedAt": null, "lastError": null})
}

fn saved(id: &str, label: &str, origin: &str) -> Machine {
    Machine {
        environment_id: id.to_owned(),
        label: label.to_owned(),
        origin: origin.to_owned(),
        current: id == "env-desk",
    }
}

fn answered(app: &mut App, id: &str, name: &str, links: &[Value]) {
    if let Some(main) = app.screen_of_mut(id) {
        main.view.connection = Connection::Connected { failures: 0 };
        let mut config = settings_scenes::config(20);
        config["environment"] = json!({"label": name, "capabilities": {"peerLinks": true}});
        main.set_config(&config);
        main.handoff.may_link = Some(true);
        main.ask_links();
        scenes::answer_call(main, "peerLinks.list", json!({"links": links}));
    }
}

/// "Desk" and "Tower" link to each other and to more, and "Attic" is off.
fn map(app: &mut App, dark: bool) {
    spread_scenes::spread(app, dark);
    app.machines.known = vec![
        saved("env-desk", "Desk", "http://127.0.0.1:3773"),
        saved("env-tower", "Tower", "https://tower.example.ts.net"),
        saved("env-attic", "Attic", "http://192.168.1.20:3773"),
    ];
    let of_desk = [
        linked("env-tower", "Tower", "full-access", "reachable", LATER),
        linked("env-build", "Build box", "auto", "reachable", LATER),
        linked("env-shed", "Shed", "read-only", "unreachable", LATER),
    ];
    let of_tower = [
        linked("env-desk", "Desk", "approval-required", "reachable", SOON),
        linked(
            "env-build",
            "Build box",
            "auto-accept-edits",
            "expired",
            OVER,
        ),
    ];
    answered(app, "env-desk", "Desk", &of_desk);
    answered(app, "env-tower", "Tower", &of_tower);
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::Environments);
    }
}

fn chosen(app: &mut App, id: &str) {
    map(app, false);
    app.machines.map.chosen = Some(Focus::Node(node_id(id)));
}

/// The two links between "Desk" and "Tower", which allow the same: one line.
fn link(app: &mut App) {
    map(app, false);
    let back = linked("env-desk", "Desk", "full-access", "reachable", SOON);
    answered(app, "env-tower", "Tower", &[back]);
    let Some(main) = app.main() else { return };
    let graph = app.machines_graph(main);
    let tower = node_id("env-tower");
    let found = graph.links.iter().find(|one| one.to == tower);
    app.machines.map.chosen = found.map(|one| Focus::Edge(one.id.clone()));
}

/// The plus of "Tower" is drawn to "Build box", which it is linked to.
fn pull(app: &mut App, dark: bool) {
    map(app, dark);
    let Some(main) = app.main() else { return };
    let graph = app.machines_graph(main);
    let frame = app.map_frame(&graph, &[], 638.0);
    let (tower, build) = (node_id("env-tower"), node_id("env-build"));
    let Some(to) = frame.layout.nodes.get(&build) else {
        return;
    };
    let at = Place {
        x: (to.x + to.width / 2.0) * frame.view.scale + frame.view.x,
        y: (to.y + to.height / 2.0) * frame.view.scale + frame.view.y,
    };
    app.grab_plus(&frame, &tower);
    if let Some(pull) = &mut app.machines.map.pull {
        pull.at = Some(at);
    }
}

/// The dialog that links "Tower", a server that is not the shown one, to a machine it knows only
/// from "Desk".
fn linking(app: &mut App) {
    map(app, false);
    app.link_on_map(&node_id("env-tower"), Some(&node_id("env-shed")));
}

/// The question before the link of "Tower" to "Desk" is forgotten.
fn forget(app: &mut App) {
    let Some(main) = app.main() else { return };
    let graph = app.machines_graph(main);
    let (from, to) = (node_id("env-tower"), node_id("env-desk"));
    let edge = { graph.links.iter() }.find(|one| one.from == from && one.to == to);
    if let Some(edge) = edge {
        app.ask_forget_on_map(edge);
    }
}

/// "Desk" links to thirty machines alike, some of which do not answer: one card, open.
fn stack(app: &mut App, dark: bool) {
    map(app, dark);
    let links: Vec<Value> = (1..=30)
        .map(|number| {
            let status = if number % 10 == 0 {
                "unreachable"
            } else {
                "reachable"
            };
            let id = format!("env-node-{number}");
            linked(&id, &format!("Node {number}"), "auto", status, LATER)
        })
        .collect();
    answered(app, "env-desk", "Desk", &links);
    answered(app, "env-tower", "Tower", &[]);
    let Some(main) = app.main() else { return };
    let graph = app.machines_graph(main);
    let stacks = talia_native_client::machines_map::stacks(&graph, &app.machines.map.open);
    if let Some(stack) = stacks.first() {
        app.open_stack(&stack.id);
        app.machines.map.chosen = Some(Focus::Stack(stack.id.clone()));
    }
}

/// One of the machines of a closed stack, found by its name.
fn found(app: &mut App) {
    stack(app, false);
    app.machines.map.open.clear();
    app.machines.map.find = rune::TextEdit::new("node 7");
    app.machines.map.members = rune::TextEdit::new("node 7");
}
