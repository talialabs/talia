//! The same projects on two machines, whose checkouts are not as new as each other: made-up data for
//! the pictures and tests of the one icon that all copies have.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::attached::File;
use talia_native_client::connection::State as Connection;
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::{Action, Event};

use crate::app::{App, Main, Server};
use crate::folders_scenes::{fill, project, thread};
use crate::scenes::{Scene, answer, show, thread_of};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("icons-two-machines", |app| two(app, false)),
    ("icons-two-machines-dark", |app| two(app, true)),
    ("icons-two-machines-drawn-dark", |app| {
        drawn(app, true, true)
    }),
    // Servers that do not say when a file changed: each copy has its own.
    ("icons-two-machines-older-dark", |app| {
        drawn(app, true, false)
    }),
];

const DESK: &str = "env-desk";
const TOWER: &str = "env-tower";

/// Both have the lighthouse, the harbour and the tide gauge, each with threads of its own.
fn two(app: &mut App, dark: bool) {
    let items = vec![answer("answer", "r1", "The signal starts on time now.")];
    show(app, dark, thread_of(items, &[]));
    let mut other = Box::new(Main::new(Server::Scripted(Vec::new())));
    let give = |main: &mut Main, name: &str, folder: &str, threads: [(&str, &str, &str, u8); 3]| {
        main.environment = name.into();
        main.origin = format!("https://{}.example.test", name.to_lowercase());
        main.view.connection = Connection::Connected { failures: 0 };
        let of = |id: &str| format!("{}-{id}", name.to_lowercase());
        let projects = [
            ("light", "Lighthouse"),
            ("harbour", "Harbour"),
            ("tide", "Tide gauge"),
        ];
        let projects = projects.map(|(id, title)| {
            let root = format!("{folder}/{id}");
            project(&of(id), title, &root, 2)
        });
        let threads = threads
            .map(|(id, of_project, title, sent)| thread(&of(id), &of(of_project), title, sent));
        fill(main, projects.to_vec(), threads.to_vec());
        for one in &mut Arc::make_mut(&mut main.view.shell).projects {
            let one = Arc::make_mut(one);
            let name = one.workspace_root.rsplit('/').next().unwrap_or_default();
            one.repository_identity = Some(Identity {
                canonical_key: format!("example.test/keeper/{name}"),
                root_path: Some(one.workspace_root.clone()),
                ..Identity::default()
            });
        }
    };
    if let Some(main) = app.main_mut() {
        let threads = [
            ("t1", "light", "Fog signal starts late", 52),
            ("t2", "harbour", "Dredge the north channel", 44),
            ("t3", "tide", "Read the gauge at night", 36),
        ];
        give(main, "Desk", "/work", threads);
        main.open_thread("desk-t1");
    }
    let threads = [
        ("t1", "light", "Trim the lamp wick", 48),
        ("t2", "harbour", "Renew the mooring lines", 40),
        ("t3", "tide", "Log the spring tides", 32),
    ];
    give(&mut other, "Tower", "/srv", threads);
    app.name_scripted(DESK);
    app.machines.hold_screen(TOWER, other);
}

fn logo(ground: &str, sign: &str) -> Vec<u8> {
    let file = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"32\" height=\"32\">\
         <rect width=\"32\" height=\"32\" rx=\"7\" fill=\"{ground}\"/>\
         <path d=\"{sign}\" fill=\"#fff\"/></svg>"
    );
    file.into_bytes()
}

/// An icon that a server found: the end of the project's folder, the file, and when it changed.
type Icon = (&'static str, Vec<u8>, i64);

fn asked(main: &Main) -> Vec<Action> {
    match &main.server {
        Server::Scripted(actions) => actions.clone(),
        Server::Live(_) => Vec::new(),
    }
}

/// The server of this screen answers for these icons.
fn find(main: &mut Main, icons: &[Icon], timed: bool) {
    let calls = asked(main).into_iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "assets.createUrl" => {
            let cwd = call.payload["resource"]["cwd"].as_str()?.to_owned();
            Some((number, cwd))
        }
        _ => None,
    });
    for (number, cwd) in calls.collect::<Vec<_>>() {
        let Some((name, bytes, changed)) = icons.iter().find(|one| cwd.ends_with(one.0)) else {
            continue;
        };
        let mut answer = json!({
            "relativeUrl": format!("/api/assets/a/v{changed}-{name}.svg"),
            "sourcePath": "favicon.svg",
        });
        if timed {
            answer["sourceChangedAt"] = json!(changed);
        }
        let answer = Ok(answer);
        main.heard(Event::Answered { number, answer });
        let last = asked(main)
            .into_iter()
            .rev()
            .find_map(|action| match action {
                Action::Fetch { number, decode, .. } => Some((number, decode)),
                _ => None,
            });
        if let Some((number, decode)) = last {
            let file = Ok(File {
                bytes: Arc::from(&bytes[..]),
                decoded: decode(bytes),
            });
            main.heard(Event::Fetched { number, file });
        }
    }
}

/// "Desk" has the lighthouse's and the tide gauge's old logos, "Tower" the harbour's.
fn drawn(app: &mut App, dark: bool, timed: bool) {
    two(app, dark);
    let now = app.time();
    app.icons_tick(now);
    let tower = "M13 6h6l2 20H11z";
    let buoy = "M16 5 27 25H5z";
    let gauge = "M7 6h5v20H7zM14 14h5v12h-5zM21 10h4v16h-4z";
    let old = "#6b7280";
    if let Some(main) = app.main_mut() {
        let icons = [
            ("light", logo(old, tower), 1),
            ("harbour", logo("#0284c7", buoy), 9),
            ("tide", logo(old, gauge), 1),
        ];
        find(main, &icons, timed);
    }
    if let Some(main) = app.scripted_aside(TOWER) {
        let icons = [
            ("light", logo("#dc2626", tower), 9),
            ("harbour", logo(old, buoy), 1),
            ("tide", logo("#059669", gauge), 9),
        ];
        find(main, &icons, timed);
    }
    app.share_project_icons();
}
