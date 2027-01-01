//! The map of machines on the settings page "Environments", for pictures and tests. Every name and
//! address is made up.

use serde_json::{Value, json};
use talia_native_client::Machine;
use talia_native_client::connection::State as Connection;
use talia_native_client::machines_map::{Focus, Place, node_id};

use crate::app::App;
use crate::app::link_several::{Failure, Outcome};
use crate::app::linking::Pick;
use crate::app::settings::Page;
use crate::app::switched_off::Asked;
use crate::link_scenes;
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
    ("machines-map-picked", picked),
    ("machines-map-several", |app| several(app, false)),
    ("machines-map-several-dark", |app| several(app, true)),
    ("machines-map-several-came", came),
    ("machines-map-several-open", |app| levels(app, false)),
    ("machines-map-several-open-dark", |app| levels(app, true)),
    ("machines-map-several-long", |app| long(app, false)),
    ("machines-map-several-long-dark", |app| long(app, true)),
    ("link-one", |app| one(app, false)),
    ("link-one-dark", |app| one(app, true)),
    ("link-one-list", |app| one_list(app, false)),
    ("link-one-list-dark", |app| one_list(app, true)),
    ("link-one-away", |app| one_away(app, false)),
    ("link-one-away-dark", |app| one_away(app, true)),
    ("link-asked", |app| wanted(app, false, "my attic")),
    ("link-asked-dark", |app| wanted(app, true, "my attic")),
    ("link-asked-list", |app| wanted_list(app, false)),
    ("link-asked-list-dark", |app| wanted_list(app, true)),
    ("link-asked-linked", |app| wanted(app, false, "the tower")),
    ("link-asked-linked-dark", |app| {
        wanted(app, true, "the tower")
    }),
    ("link-asked-away", |app| {
        wanted(app, false, "porch");
        away(app);
    }),
    ("link-asked-address", |app| {
        let url = "https://env-attic.example.ts.net/pair";
        wanted_there(app, false, None, Some(url));
    }),
    ("machines-map-forget", |app| {
        chosen(app, "env-tower");
        forget(app);
    }),
    ("machines-map-off", |app| off(app, false)),
    ("machines-map-off-dark", |app| off(app, true)),
    ("machines-map-off-machine", |app| {
        off(app, false);
        app.machines.map.chosen = Some(Focus::Node(node_id("env-attic")));
    }),
    ("machines-map-off-folded", folded),
    ("machine-off", |app| off_in_list(app, false)),
    ("machine-off-dark", |app| off_in_list(app, true)),
    ("machine-off-instead", |app| {
        off_in_list(app, false);
        app.ask_to_remove(Some("env-tower"));
    }),
    ("machine-off-question", |app| off_asked(app, false)),
    ("machine-off-question-dark", |app| off_asked(app, true)),
    ("machine-off-all", |app| {
        for (id, label) in [("env-tower", "Tower"), ("env-attic", "Attic")] {
            let known = saved(id, label, &format!("https://{id}.example.ts.net"));
            app.machines.known.push(known);
            app.machines.off.insert(id.to_owned());
        }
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

/// "Attic" is switched off.
fn off(app: &mut App, dark: bool) {
    map(app, dark);
    app.machines.off.insert("env-attic".to_owned());
    // "Desk" is this computer's own, which has no switch.
    app.show_as_own();
}

fn off_in_list(app: &mut App, dark: bool) {
    off(app, dark);
    app.machines.map.as_list = true;
}

/// "Tower" has a file on its screen that is not saved.
fn off_asked(app: &mut App, dark: bool) {
    off_in_list(app, dark);
    app.machines.switching_off = Some(Asked {
        environment_id: "env-tower".to_owned(),
        loses: "notes/plan.md".to_owned(),
    });
}

/// Many machines, some of them switched off and some away.
fn folded(app: &mut App) {
    map(app, false);
    for number in 1..=6 {
        for (id, name) in [("env-rack", "Rack"), ("env-old", "Old box")] {
            let (id, label) = (format!("{id}-{number}"), format!("{name} {number}"));
            let origin = format!("https://{id}.example.ts.net");
            app.machines.known.push(saved(&id, &label, &origin));
            if name == "Old box" {
                app.machines.off.insert(id);
            }
        }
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
    if let Some(main) = app.screen_of_mut("env-tower") {
        main.same_links();
    }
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

/// "Desk", "Tower" and two more that link to nothing yet, all able to make codes.
fn four(app: &mut App, dark: bool) {
    let more = [("env-attic", "Attic"), ("env-porch", "Porch")];
    let screens = more.map(|(id, name)| {
        let mut main = spread_scenes::tower(app, dark);
        main.environment = name.into();
        (id, name, main)
    });
    map(app, dark);
    app.machines.known.truncate(2);
    for (id, name, main) in screens {
        let origin = format!("https://{id}.example.ts.net");
        app.machines.known.push(saved(id, name, &origin));
        app.machines.hold_screen(id, main);
        answered(app, id, name, &[]);
    }
    for id in ["env-desk", "env-tower", "env-attic", "env-porch"] {
        if let Some(main) = app.screen_of_mut(id) {
            let mut config = main.server_config().value().clone();
            config["environment"]["capabilities"]["peerLinkPairingCodes"] = json!(true);
            main.set_config(&config);
            main.handoff.may_link = Some(true);
        }
    }
}

/// The page "Linked machines" of "Desk", which is linked to "Tower", with the dialog open.
fn one_open(app: &mut App, dark: bool) {
    four(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_settings(Page::Links);
    main.ask_link();
    let tower = linked("env-tower", "Tower", "full-access", "reachable", LATER);
    scenes::answer_call(main, "peerLinks.list", json!({"links": [tower]}));
}

/// The list of machines is open.
fn one_list(app: &mut App, dark: bool) {
    one_open(app, dark);
    away(app);
    if let Some(main) = app.main_mut() {
        main.list_link_machines(true);
    }
}

fn pick(app: &mut App, id: &str, label: &str) {
    if let Some(main) = app.main_mut() {
        main.pick_link(Pick::Machine {
            id: id.to_owned(),
            label: label.to_owned(),
        });
    }
}

/// "Attic" is picked, whose code the app makes.
fn one(app: &mut App, dark: bool) {
    one_open(app, dark);
    pick(app, "env-attic", "Attic");
}

fn away(app: &mut App) {
    if let Some(main) = app.screen_of_mut("env-porch") {
        main.view.connection = Connection::Waiting {
            failures: 2,
            reason: "Connection refused (os error 111)".into(),
        };
    }
}

/// "Porch" is picked, which does not answer.
fn one_away(app: &mut App, dark: bool) {
    one_open(app, dark);
    away(app);
    pick(app, "env-porch", "Porch");
}

/// An agent on "Desk", which is linked to "Tower", asks for a machine: its card, with the dialog
/// open.
fn wanted_there(app: &mut App, dark: bool, hint: Option<&str>, url: Option<&str>) {
    four(app, dark);
    link_scenes::wanted(app, dark, hint, url);
    let tower = linked("env-tower", "Tower", "full-access", "reachable", LATER);
    answered(app, "env-desk", "Desk", std::slice::from_ref(&tower));
    let Some(main) = app.main_mut() else { return };
    main.environment = "Desk".into();
    main.quotes.environment = "env-desk".into();
    app.review_link("waits");
    let Some(main) = app.main_mut() else { return };
    scenes::answer_call(main, "peerLinks.list", json!({"links": [tower]}));
}

fn wanted(app: &mut App, dark: bool, hint: &str) {
    wanted_there(app, dark, Some(hint), None);
}

/// The list of machines is open, and the agent's words name none of them.
fn wanted_list(app: &mut App, dark: bool) {
    wanted(app, dark, "something fast");
    away(app);
    if let Some(main) = app.main_mut() {
        main.list_peer_machines(true);
    }
}

/// Two machines are picked on the map, and how to use it is open.
fn picked(app: &mut App) {
    four(app, false);
    app.pick_on_map(&node_id("env-attic"));
    app.pick_on_map(&node_id("env-porch"));
    app.machines.map.help = true;
}

/// The dialog that links "Tower" to both.
fn several(app: &mut App, dark: bool) {
    four(app, dark);
    app.pick_on_map(&node_id("env-attic"));
    app.pick_on_map(&node_id("env-porch"));
    app.machines.map.chosen = Some(Focus::Node(node_id("env-tower")));
    app.link_several_on_map();
    lists(app);
}

/// The same with the list of what agents may do there open.
fn levels(app: &mut App, dark: bool) {
    several(app, dark);
    app.edit_link_several(|open| open.leveling = true);
}

/// The same with machines whose names are long.
fn long(app: &mut App, dark: bool) {
    several(app, dark);
    for (id, name) in [
        ("env-attic", "The old workstation under the roof"),
        ("env-porch", "porch-weather-station-with-the-long-name"),
    ] {
        if let Some(main) = app.screen_of_mut(id) {
            main.environment = name.into();
        }
        for one in &mut app.machines.known {
            if one.environment_id == id {
                name.clone_into(&mut one.label);
            }
        }
    }
}

/// Answers what the dialog asked of the machines' links.
fn lists(app: &mut App) {
    let of_tower = [linked(
        "env-desk",
        "Desk",
        "approval-required",
        "reachable",
        SOON,
    )];
    for id in ["env-desk", "env-tower", "env-attic", "env-porch"] {
        let links: &[Value] = if id == "env-tower" { &of_tower } else { &[] };
        if let Some(main) = app.screen_of_mut(id) {
            scenes::answer_call(main, "peerLinks.list", json!({"links": links}));
        }
    }
    app.tend_link_several();
}

/// One was linked both ways, and the other could not be reached.
fn came(app: &mut App) {
    several(app, false);
    let porch = Outcome::Failed(Failure {
        what: "Could not link",
        why: Some("Porch did not answer at its address.".to_owned()),
    });
    if let Some(open) = &mut app.link_several.dialog {
        let attic = Outcome::Linked(Some(Ok(())));
        open.outcomes.insert("env-attic".to_owned(), attic);
        open.outcomes.insert("env-porch".to_owned(), porch);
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
