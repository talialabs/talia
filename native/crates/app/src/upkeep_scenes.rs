//! Cleaning up and finding faults: made-up data for the pictures of the pages Worktrees and
//! Maintenance.

use serde_json::{Value, json};

use crate::app::App;
use crate::app::settings::Page;
use crate::scenes::Scene;
use crate::settings_scenes;

fn config() -> Value {
    json!({
        "environment": {"label": "workshop", "capabilities": {
            "storageCleanup": true, "storageCleanupRun": true,
            "settledWorktreeCleanup": true, "worktreesDirectory": true,
        }},
        "settings": {
            "branchNamingMode": "static", "branchNamePrefix": "t3", "branchNameInstructions": "",
            "worktreesDirectory": "",
            "storageCleanup": {
                "worktreeKeepWhen": "uncommitted-changes", "worktreeAfterDays": 45,
                "worktreeSettledAfterDays": null, "worktreeOnMerge": true,
                "worktreeOnDelete": false, "worktreeUnchanged": false,
                "browserArtifactsAfterDays": 30, "logsAfterDays": null,
            },
        },
    })
}

fn report() -> Value {
    json!({
        "trigger": "manual", "startedAt": "2026-12-22T09:00:00.000Z",
        "finishedAt": "2026-12-22T09:00:01.000Z", "omittedCount": 0, "bytesFreed": 48_300_000,
        "counts": {"removed": 1, "kept": 1, "failed": 0},
        "entries": [
            {"kind": "worktree", "outcome": "removed", "reason": "pull request was merged",
             "path": "/srv/worktrees/lighthouse/lamp-timer", "projectPath": "/srv/lighthouse",
             "threadId": "one", "threadTitle": "Fix the lamp timer", "bytes": 48_300_000},
            {"kind": "worktree", "outcome": "kept", "reason": "uncommitted changes",
             "path": "/srv/worktrees/lighthouse/fog-horn", "projectPath": "/srv/lighthouse",
             "threadId": "two", "threadTitle": "Louder fog horn"},
        ],
    })
}

/// The page over invented settings.
pub fn page(app: &mut App, dark: bool, page: Page) {
    settings_scenes::page(app, dark, page);
    if let Some(main) = app.main_mut() {
        main.set_config(&config());
        main.set_cleanup_report(&report());
        main.set_may_run_cleanup(true);
    }
}

fn worktrees(app: &mut App) {
    page(app, false, Page::Worktrees);
}

fn worktrees_dark(app: &mut App) {
    page(app, true, Page::Worktrees);
}

fn maintenance(app: &mut App) {
    page(app, false, Page::Maintenance);
}

fn maintenance_dark(app: &mut App) {
    page(app, true, Page::Maintenance);
}

/// The folds open: every rule and what the last run did.
fn open(app: &mut App) {
    page(app, false, Page::Maintenance);
    if let Some(main) = app.main_mut() {
        main.toggle_advanced();
        main.toggle_last_run();
    }
}

fn asking(app: &mut App, dark: bool) {
    page(app, dark, Page::Maintenance);
    if let Some(main) = app.main_mut() {
        main.ask_delete_now();
    }
}

fn ask(app: &mut App) {
    asking(app, false);
}

fn ask_dark(app: &mut App) {
    asking(app, true);
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-worktrees", worktrees),
    ("settings-worktrees-dark", worktrees_dark),
    ("settings-maintenance", maintenance),
    ("settings-maintenance-dark", maintenance_dark),
    ("settings-maintenance-open", open),
    ("settings-maintenance-ask", ask),
    ("settings-maintenance-ask-dark", ask_dark),
];
