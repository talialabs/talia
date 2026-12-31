//! The same projects on two machines, whose checkouts are not as new as each other, and on three:
//! made-up data for the pictures and tests of the one icon that all copies have.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::attached::File;
use talia_native_client::connection::State as Connection;
use talia_native_client::thread::{Kind, RunStatus};
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::{Action, Event};

use crate::app::{App, Main, Server};
use crate::folders_scenes::{fill, project, thread};
use crate::scenes::{Scene, answer, show, thread_of, user};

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
    // The list is narrowed, by the button beside the search.
    ("icons-one-chosen", |app| narrowed(app, false, &["light"])),
    ("icons-one-chosen-dark", |app| {
        narrowed(app, true, &["light"])
    }),
    ("icons-two-chosen-dark", |app| {
        narrowed(app, true, &["light", "harbour"])
    }),
    ("icons-elsewhere-chosen", elsewhere),
    // A thread as a chip in a sent message and as a link in an answer, before its project's icon
    // is there and after.
    ("icons-in-words", |app| in_words(app, false)),
    ("icons-in-words-drawn-dark", |app| {
        in_words(app, true);
        draw(app, true);
    }),
    ("icons-letters", |app| letters(app, false)),
    ("icons-letters-dark", |app| letters(app, true)),
    ("icons-three-machines", |app| three(app, false)),
    // Two have the same picture, each on its own disk, and the third has none.
    ("icons-three-machines-drawn-dark", three_drawn),
];

const DESK: &str = "env-desk";
const TOWER: &str = "env-tower";
const QUAY: &str = "env-quay";

/// Both have the lighthouse, the harbour and the tide gauge, each with threads of its own.
fn two(app: &mut App, dark: bool) {
    let items = vec![answer("answer", "r1", "The signal starts on time now.")];
    show(app, dark, thread_of(items, &[]));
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
    app.name_scripted(DESK);
    beside(app, TOWER, "Tower", "/srv", threads);
}

/// "Quay" has them too.
fn three(app: &mut App, dark: bool) {
    two(app, dark);
    let threads = [
        ("t1", "light", "Paint the gallery rail", 50),
        ("t2", "harbour", "Count the berths", 42),
        ("t3", "tide", "Move the datum mark", 34),
    ];
    beside(app, QUAY, "Quay", "/home/keeper/work", threads);
}

/// The id, the project, the title and the minute of each thread.
type Threads = [(&'static str, &'static str, &'static str, u8); 3];

fn beside(app: &mut App, server: &str, name: &str, folder: &str, threads: Threads) {
    let mut other = Box::new(Main::new(Server::Scripted(Vec::new())));
    give(&mut other, name, folder, threads);
    app.machines.hold_screen(server, other);
}

fn give(main: &mut Main, name: &str, folder: &str, threads: Threads) {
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
    let threads =
        threads.map(|(id, of_project, title, sent)| thread(&of(id), &of(of_project), title, sent));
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
        answered(main, number, answer, bytes);
    }
}

/// The server names the icon file, and gives it.
fn answered(main: &mut Main, number: u64, answer: Value, bytes: &[u8]) {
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
            bytes: Arc::from(bytes),
            decoded: decode(bytes),
        });
        main.heard(Event::Fetched { number, file });
    }
}

/// The open thread names itself in each way, and one message names none.
fn in_words(app: &mut App, dark: bool) {
    two(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.quotes.environment = DESK.into();
    let mut sent = user(
        "sent",
        "r1",
        "Go on from [Fog signal starts late](t3-context://v1/thread/thread_desk-t1).",
    );
    if let Kind::User { context, .. } = &mut Arc::make_mut(&mut sent).kind {
        *context = json!({"records": [
            {"kind": "thread", "contextId": "thread_desk-t1", "threadId": "desk-t1"},
        ]});
    }
    let items = vec![
        sent,
        answer(
            "linked",
            "r1",
            "It is told in [it](t3-thread://v1/desk-t1).",
        ),
        user("plain", "r2", "Then paint the door."),
        answer("done", "r2", "The door is red now."),
    ];
    let runs = [("r1", RunStatus::Completed), ("r2", RunStatus::Completed)];
    let mut thread = thread_of(items, &runs);
    thread.id = "desk-t1".into();
    let mut view = main.view.clone();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}

/// "Desk" has the lighthouse's and the tide gauge's old logos, "Tower" the harbour's.
fn drawn(app: &mut App, dark: bool, timed: bool) {
    two(app, dark);
    draw(app, timed);
}

/// The servers have found those logos.
fn draw(app: &mut App, timed: bool) {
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

/// The repositories have a name of their owner, which the list says instead of the projects' titles.
fn owned(main: &mut Main) {
    for one in &mut Arc::make_mut(&mut main.view.shell).projects {
        let one = Arc::make_mut(one);
        let title = one.title.clone();
        if let Some(identity) = &mut one.repository_identity {
            identity.display_name = Some(format!("keeper/{title}"));
            identity.name = Some(title);
        }
    }
}

/// The list shows only these projects, on both machines.
fn narrowed(app: &mut App, dark: bool, projects: &[&str]) {
    drawn(app, dark, true);
    if let Some(main) = app.main_mut() {
        owned(main);
    }
    if let Some(main) = app.scripted_aside(TOWER) {
        owned(main);
    }
    app.share_project_icons();
    // The filter is chosen after the thread was opened, else that would end it.
    app.reveal_across();
    let only: Vec<(Arc<str>, String)> = [(DESK, "desk"), (TOWER, "tower")]
        .into_iter()
        .flat_map(|(server, name)| {
            let ids = projects.iter().map(move |id| format!("{name}-{id}"));
            ids.map(move |id| (Arc::from(server), id))
        })
        .collect();
    app.set_scope_everywhere(&only);
}

/// The list shows only a project that the shown machine does not have.
fn elsewhere(app: &mut App) {
    narrowed(app, false, &["tide"]);
    if let Some(main) = app.main_mut() {
        let shell = Arc::make_mut(&mut main.view.shell);
        shell.projects.retain(|one| one.id != "desk-tide");
        shell.threads.retain(|one| one.project_id != "desk-tide");
    }
    app.share_project_icons();
}

/// The files are a letter on a tile, which names fonts that are not there.
fn letters(app: &mut App, dark: bool) {
    two(app, dark);
    let now = app.time();
    app.icons_tick(now);
    let letter = |ground: &str, letter: &str| {
        let file = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 64\">\
             <rect width=\"64\" height=\"64\" rx=\"14\" fill=\"{ground}\"/>\
             <text x=\"32\" y=\"32\" dy=\"0.35em\" text-anchor=\"middle\" \
             font-family=\"ui-sans-serif, system-ui, sans-serif\" font-size=\"32\" \
             font-weight=\"600\" fill=\"#ffffff\">{letter}</text></svg>"
        );
        file.into_bytes()
    };
    if let Some(main) = app.main_mut() {
        let icons = [
            ("light", letter("#dc2626", "L"), 1),
            ("harbour", letter("#0284c7", "H"), 1),
            ("tide", letter("#059669", "T"), 1),
        ];
        find(main, &icons, true);
    }
    app.share_project_icons();
}

fn three_drawn(app: &mut App) {
    three(app, true);
    let picture = logo("#dc2626", "M13 6h6l2 20H11z");
    let revision = format!("v{}-lamp.svg", "5c".repeat(32));
    for (server, path) in [
        (DESK, "/Users/keeper/icons/lamp.svg"),
        (TOWER, "/home/keeper/icons/lamp.svg"),
    ] {
        let main = match server {
            DESK => app.main_mut(),
            _ => app.scripted_aside(server),
        };
        let Some(main) = main else { continue };
        for one in &mut Arc::make_mut(&mut main.view.shell).projects {
            if one.workspace_root.ends_with("/light") {
                Arc::make_mut(one).favicon_path = Some(path.to_owned());
            }
        }
    }
    let now = app.time();
    app.icons_tick(now);
    for server in [DESK, TOWER] {
        let main = match server {
            DESK => app.main_mut(),
            _ => app.scripted_aside(server),
        };
        let Some(main) = main else { continue };
        let calls = asked(main).into_iter().filter_map(|action| match action {
            Action::Call { number, call } if call.method == "assets.createUrl" => {
                let path = call.payload["resource"]["path"].as_str()?.to_owned();
                Some((number, path))
            }
            _ => None,
        });
        for (number, path) in calls.collect::<Vec<_>>() {
            let answer = json!({
                "relativeUrl": format!("/api/assets/a/{revision}"), "sourcePath": path,
            });
            answered(main, number, answer, &picture);
        }
    }
    app.share_project_icons();
}
