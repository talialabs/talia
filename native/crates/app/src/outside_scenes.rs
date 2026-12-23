//! Opening from outside: links, prompts, folders and files, and only one running app: made-up data for its pictures.

use serde_json::json;

use crate::app::App;
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("outside-checkout", |app| checkout(app, false)),
    ("outside-checkout-dark", |app| checkout(app, true)),
    ("outside-clone", |app| clone(app, false)),
    ("outside-clone-dark", |app| clone(app, true)),
];

fn start(app: &mut App, dark: bool) {
    let items = vec![scenes::answer(
        "answer",
        "r1",
        "The signal now starts at once.",
    )];
    let runs = [("r1", talia_native_client::thread::RunStatus::Completed)];
    scenes::show(app, dark, scenes::thread_of(items, &runs));
}

/// A link to a request of a repository that a project has.
fn checkout(app: &mut App, dark: bool) {
    start(app, dark);
    let Some(main) = app.main_mut() else { return };
    let project = main.view.shell.projects.first().map(|one| one.id.clone());
    main.ask_for_scene(
        "talia://new?pr=example%2Flighthouse%238",
        project.as_deref(),
    );
}

/// One of a repository that no project has.
fn clone(app: &mut App, dark: bool) {
    start(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&json!({
        "scratchWorkspaceRoot": "/home/keeper/scratch",
        "newProjectsRoot": "/home/keeper/projects",
    }));
    main.ask_for_scene("talia://new?pr=example%2Ftower%233", None);
}
