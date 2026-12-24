//! The header of a pull request's page: a private one that two threads are linked from.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::app::links;
use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::scenes::Scene;
use crate::{beside_scenes, issues_scenes, pull_review_scenes};

pub const ALL: &[(&str, Scene)] = &[
    ("pull-head", |app| open(app, false)),
    ("pull-head-dark", |app| open(app, true)),
];

/// A private one, changed two hours before the scene's time, with enough under its header to
/// scroll it away.
#[must_use]
pub fn detail() -> Value {
    let mut detail = pull_review_scenes::talk_detail();
    detail["visibility"] = "private".into();
    detail["repository"] = "Harbour/Lighthouse".into();
    detail["updatedAt"] = "2026-12-21T12:00:00.000Z".into();
    // Somebody else's, which may be approved and pushed to.
    detail["viewer"] = "keeper".into();
    detail["maintainerCanModify"] = false.into();
    detail["capabilities"]["edit"] =
        json!({"changeRequest": false, "comment": true, "maintainerEdits": true});
    detail["viewerPermissions"]["maintainerEdits"] = true.into();
    detail["body"] = "After a power cut the lamp stayed dark.\n\n"
        .repeat(20)
        .into();
    detail
}

/// Says which threads of the list are linked from it: the first two that are listed.
pub fn link(main: &mut Main) {
    let threads: Vec<Value> = { main.view.shell.threads.iter() }
        .filter(|row| row.listed)
        .take(2)
        .map(|row| {
            json!({"id": row.id, "projectId": row.project_id, "title": row.title,
                "archivedAt": null})
        })
        .collect();
    let said = json!({ "threads": threads });
    issues_scenes::answer(main, "pullRequests.linkedThreads", Ok(said));
}

/// Two servers side by side, each with this one in a tab of its thread.
pub fn on_two_servers(app: &mut App) {
    let tools = |app: &mut App| crate::scenes::tools(app, false);
    crate::beside_scenes::both(app, tools, |main| {
        main.open_surface(Surface::PullRequest {
            project: Some("p1".into()),
            host: Some("github.com".into()),
            repository: "Harbour/Lighthouse".into(),
            number: 44,
        });
        crate::scenes::answer_pull(main, &detail(), &pull_review_scenes::talk_activity());
        link(main);
    });
}

/// The page's repository on a second machine too: "Desk" is shown, and "Tower", which is not on
/// the window, has its copy as another project, in another folder.
pub fn on_two_machines(app: &mut App) {
    two_machines_of(app, |app| open(app, false));
}

/// [`on_two_machines`] with another scene of such a page.
pub fn two_machines_of(app: &mut App, scene: fn(&mut App)) {
    scene(app);
    let mut other = beside_scenes::taken(app);
    copy_of_it(&mut other, "far-p1", "/tower/lighthouse");
    scene(app);
    if let Some(main) = app.main_mut() {
        main.environment = "Desk".into();
        copy_of_it(main, "p1", "/desk/lighthouse");
    }
    app.machines.known = vec![
        beside_scenes::known("env-desk", "Desk"),
        beside_scenes::known("env-tower", "Tower"),
    ];
    app.machines.current = Some("env-desk".to_owned());
    app.machines.hold_screen("env-tower", other);
}

/// Makes the scene's first project this machine's copy of the request's repository.
fn copy_of_it(main: &mut Main, id: &str, folder: &str) {
    let mut shell = (*main.view.shell).clone();
    for project in &mut shell.projects {
        if project.id == "p1" {
            let project = Arc::make_mut(project);
            project.id = id.to_owned();
            project.workspace_root = folder.to_owned();
            let identity = links::identity("github", "github.com/harbour/lighthouse");
            project.repository_identity = Some(identity);
        }
    }
    main.view.shell = Arc::new(shell);
}

fn open(app: &mut App, dark: bool) {
    pull_review_scenes::open(app, dark, &detail());
    if let Some(main) = app.main_mut() {
        link(main);
    }
}
