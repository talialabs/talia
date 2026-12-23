//! The header of a pull request's page: a private one that two threads are linked from.

use serde_json::{Value, json};

use crate::app::{App, Main};
use crate::scenes::Scene;
use crate::{issues_scenes, pull_review_scenes};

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

fn open(app: &mut App, dark: bool) {
    pull_review_scenes::open(app, dark, &detail());
    if let Some(main) = app.main_mut() {
        link(main);
    }
}
