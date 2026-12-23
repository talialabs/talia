//! Archived threads: seeing, searching, unarchiving and deleting them: made-up data for its pictures.

use serde_json::{Value, json};
use talia_native_client::archive;

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("archive", |app| page(app, false, &snapshot())),
    ("archive-dark", |app| page(app, true, &snapshot())),
    ("archive-empty", |app| page(app, false, &nothing())),
    ("archive-empty-dark", |app| page(app, true, &nothing())),
];

fn thread(id: &str, project: &str, title: &str, created: &str, archived: &str) -> Value {
    json!({"id": id, "projectId": project, "title": title, "status": "idle",
        "createdAt": created, "updatedAt": archived, "archivedAt": archived})
}

fn answer(projects: &Value, threads: &Value) -> Value {
    json!({"snapshotSequence": 1, "projects": projects, "threads": threads})
}

/// What the server answers for two projects, three days ago and more.
#[must_use]
pub fn snapshot() -> Value {
    let projects = json!([
        {"id": "p1", "title": "Lighthouse", "workspaceRoot": "/work/lighthouse"},
        {"id": "p2", "title": "Harbour map", "workspaceRoot": "/work/harbour-map"},
    ]);
    let mut counted = thread(
        "a1",
        "p1",
        "Replace the old lamp driver",
        "2026-12-10T09:00:00.000Z",
        "2026-12-21T09:00:00.000Z",
    );
    counted["messageCount"] = 12.into();
    let threads = json!([
        counted,
        thread(
            "a2",
            "p1",
            "Why does the rotation stutter in frost?",
            "2026-12-02T09:00:00.000Z",
            "2026-12-18T12:00:00.000Z",
        ),
        thread(
            "a3",
            "p2",
            "Label the buoys on the new chart",
            "2026-11-28T09:00:00.000Z",
            "2026-12-01T09:00:00.000Z",
        ),
    ]);
    answer(&projects, &threads)
}

fn nothing() -> Value {
    answer(&json!([]), &json!([]))
}

/// The settings page with the server's answer on it.
fn page(app: &mut App, dark: bool, answer: &Value) {
    settings_scenes::page(app, dark, Page::Archived);
    if let Some(main) = app.main_mut()
        && let Ok(groups) = archive::read(answer)
    {
        main.put_archive(groups);
    }
}
