//! A new thread of a project that two machines have, for pictures and tests.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::attached::Source;
use talia_native_client::connection::State as Connection;
use talia_native_client::spread::Balancing;
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::{Action, Machine, usage};

use crate::app::adding::Then;
use crate::app::settings::Page;
use crate::app::{App, Main, Server};
use crate::offline_scenes::{OF_ACCOUNT, is_over_connect};
use crate::scenes::{self, Scene};
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("spread", |app| spread(app, false)),
    ("spread-dark", |app| spread(app, true)),
    ("spread-menu", |app| menu(app, false)),
    ("spread-menu-dark", |app| menu(app, true)),
    ("spread-one", |app| one(app, false)),
    ("spread-one-dark", |app| one(app, true)),
    ("spread-beside", |app| {
        spread(app, false);
        app.lay_out_scripted(&["env-desk", "env-tower"]);
    }),
    ("add-project-machines", |app| adding(app, false)),
    ("add-project-machines-dark", |app| adding(app, true)),
    ("add-project-on", |app| adding_there(app, false)),
    ("add-project-on-dark", |app| adding_there(app, true)),
    ("spread-settings", |app| settings(app, false)),
    ("spread-settings-dark", |app| settings(app, true)),
    ("spread-settings-away", |app| away(app, false)),
    ("spread-settings-away-dark", |app| away(app, true)),
];

fn config(name: &str) -> Value {
    let mut config = settings_scenes::config(20);
    config["environment"] = json!({"label": name});
    config["settings"]["defaultThreadEnvMode"] = json!("worktree");
    config
}

/// Its projects are copies of the same repositories as the other machine's.
fn same_repositories(main: &mut Main, prefix: &str) {
    let shell = Arc::make_mut(&mut main.view.shell);
    for project in &mut shell.projects {
        let project = Arc::make_mut(project);
        let name = project.title.to_lowercase().replace(' ', "-");
        project.repository_identity = Some(Identity {
            canonical_key: format!("example.test/keeper/{name}"),
            ..Identity::default()
        });
        project.id = format!("{prefix}{}", project.id);
    }
}

fn known(id: &str, label: &str) -> Machine {
    Machine {
        environment_id: id.to_owned(),
        label: label.to_owned(),
        origin: format!("https://{id}.example.test"),
        current: id == "env-desk",
    }
}

/// The other machine: connected, with the same projects and no threads.
pub(crate) fn tower(app: &mut App, dark: bool) -> Box<Main> {
    scenes::tools(app, dark);
    let screen = std::mem::replace(&mut app.screen, crate::app::Screen::Pairing(Box::default()));
    let crate::app::Screen::Main(mut main) = screen else {
        unreachable!("a scene has a main screen");
    };
    main.environment = "Tower".into();
    main.quotes.environment = "env-tower".into();
    main.origin = known("env-tower", "Tower").origin;
    let mut shell = (*main.view.shell).clone();
    shell.threads.clear();
    main.view.shell = Arc::new(shell);
    main.view.thread = None;
    main.view.connection = Connection::Connected { failures: 0 };
    same_repositories(&mut main, "tower-");
    main.open_thread("");
    main.set_config(&config("Tower"));
    // The question about its session is open: whoever answers it finds it here.
    if let Server::Scripted(actions) = &mut main.server {
        actions.retain(|action| {
            matches!(action, Action::Fetch { source: Source::Own(path), .. } if path == usage::SESSION)
        });
    }
    main
}

/// A new thread on "Desk", with "Tower" beside it, and new threads spread by load.
pub(crate) fn spread(app: &mut App, dark: bool) {
    let other = tower(app, dark);
    scenes::new_thread(app, dark);
    if let Some(main) = app.main_mut() {
        main.environment = "Desk".into();
        main.quotes.environment = "env-desk".into();
        main.origin = known("env-desk", "Desk").origin;
        same_repositories(main, "");
        let project = main.new_draft().map(|draft| draft.row.project_id.clone());
        main.set_config(&config("Desk"));
        if let Some(project) = project {
            main.new_thread_in(&project);
        }
    }
    app.machines.known = vec![known("env-desk", "Desk"), known("env-tower", "Tower")];
    app.machines.current = Some("env-desk".to_owned());
    app.machines.hold_screen("env-tower", other);
    app.assume_balancing(Balancing {
        enabled: true,
        ..Balancing::default()
    });
}

/// A new thread of a project that only "Desk" has, among projects in long folders.
fn one(app: &mut App, dark: bool) {
    spread(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let chosen = main.new_draft().map(|draft| draft.row.project_id.clone());
    let shell = Arc::make_mut(&mut main.view.shell);
    for project in &mut shell.projects {
        let project = Arc::make_mut(project);
        let name = project.title.to_lowercase().replace(' ', "-");
        project.workspace_root = format!("/home/keeper/work/checkouts/september/second/{name}");
        if chosen.as_ref() == Some(&project.id)
            && let Some(identity) = &mut project.repository_identity
        {
            identity.canonical_key = "example.test/keeper/only-here".to_owned();
        }
    }
}

/// "Add project" while it asks which of the two machines gets it.
fn adding(app: &mut App, dark: bool) {
    spread(app, dark);
    if let Some(main) = app.main_mut() {
        main.view.connection = Connection::Connected { failures: 0 };
    }
    app.add_project();
}

/// "Tower" was chosen, while the window shows "Desk".
fn adding_there(app: &mut App, dark: bool) {
    adding(app, dark);
    app.add_on("env-tower", Then::Sources);
}

/// "Desk" is overloaded, and its heaviest agents are one of a thread and one that several share.
/// With `both`, "Tower" is overloaded as well.
pub(crate) fn pressure(app: &mut App, dark: bool, both: bool) {
    spread(app, dark);
    let strained = |name: &str, thread: Option<&str>| {
        let mut config = config(name);
        config["environment"]["capabilities"] = json!({"threadForceStop": true});
        let mut agents = vec![json!(
            {"threadId": null, "agent": "codex", "memoryBytes": 734_003_200, "cpuCores": 1}
        )];
        agents.splice(
            0..0,
            thread.map(|thread| {
                json!({"threadId": thread, "agent": "claude",
                    "memoryBytes": 3_221_225_472_u64, "cpuCores": 3.5})
            }),
        );
        config["hostPressure"] = json!({"memory": "none", "cpu": "severe", "io": "none",
            "disk": "none", "diskFreeBytes": null, "heaviestAgents": agents,
            "severeSince": {"cpu": 1_000}});
        config
    };
    if let Some(main) = app.main_mut() {
        let thread = main.view.shell.threads.first().map(|row| row.id.clone());
        main.view.connection = Connection::Connected { failures: 0 };
        main.set_config(&strained("Desk", thread.as_deref()));
    }
    if both && let Some(main) = app.screen_of_mut("env-tower") {
        main.set_config(&strained("Tower", None));
    }
}

/// The list of machines open, while their load is asked.
pub(crate) fn menu(app: &mut App, dark: bool) {
    spread(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_machine_menu();
    }
}

/// The page of linked machines with "Load balancing" on it.
pub(crate) fn settings(app: &mut App, dark: bool) {
    spread(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::Links);
        scenes::answer_call(main, "peerLinks.list", json!({"links": []}));
    }
}

/// The same page with a machine that is off line and one with a long name, as far as anyone can
/// see them go wrong.
pub(crate) fn away(app: &mut App, dark: bool) {
    let mut attic = tower(app, dark);
    attic.environment = LONG_NAME.into();
    attic.view.connection = Connection::Waiting {
        failures: 3,
        reason: "https://env-attic.example.test cannot be reached".into(),
    };
    attic.origin = "https://env-attic.example.test".into();
    settings(app, dark);
    app.machines.known.push(known("env-attic", LONG_NAME));
    app.machines.hold_screen("env-attic", attic);
}

/// The list of machines, where "Tower" is not reached.
pub(crate) fn not_reached(app: &mut App, connection: Connection) {
    spread(app, false);
    app.machines.map.as_list = true;
    if is_over_connect(&connection) {
        app.machines.known[1].origin = OF_ACCOUNT.to_owned();
    }
    if let Some(tower) = app.screen_of_mut("env-tower") {
        tower.view.connection = connection;
    }
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::Environments);
    }
}

/// Sixty letters.
const LONG_NAME: &str = "The lighthouse keeper's old workshop laptop up in the north ";
