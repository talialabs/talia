//! Other ways to start a thread: without a project, from a pull request, in an earlier worktree:
//! made-up data for its pictures.

use std::sync::Arc;

use serde_json::json;

use crate::app::threads::Menu;
use crate::app::{App, Main};
use crate::scenes::{Scene, answer_call, tools};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("start-modes", |app| modes(app, false)),
    ("start-modes-dark", |app| modes(app, true)),
    ("start-refs", |app| refs(app, false)),
    ("start-refs-dark", |app| refs(app, true)),
];

/// A new thread of a project that is a repository, one of whose threads works in a worktree.
fn writing(app: &mut App, dark: bool) -> Option<&mut Main> {
    tools(app, dark);
    let main = app.main_mut()?;
    let mut shell = (*main.view.shell).clone();
    for project in &mut shell.projects {
        let project = Arc::make_mut(project);
        let folder = project.title.to_lowercase().replace(' ', "-");
        project.workspace_root = format!("/home/keeper/code/{folder}");
    }
    let project = shell.projects.first()?.id.clone();
    for row in &mut shell.threads {
        let row = Arc::make_mut(row);
        if row.project_id == project {
            row.worktree = true;
            row.cwd = "/home/keeper/worktrees/oil".into();
            row.branch = Some("feat/oil-level".into());
            row.marks.updated = "2026-12-21T09:40:00.000Z".into();
        }
    }
    main.view.shell = Arc::new(shell);
    main.new_thread_in(&project);
    main.set_config(&json!({"scratchWorkspaceRoot": "/home/keeper/scratch", "settings": {}}));
    let refs = json!({"isRepo": true, "refs": [
        {"name": "feat/fog-signal", "current": true, "lastCommitAt": 1_797_847_200},
    ]});
    answer_call(main, "vcs.listRefs", refs);
    Some(main)
}

/// The workspaces, with the previous worktree.
fn modes(app: &mut App, dark: bool) {
    let Some(main) = writing(app, dark) else {
        return;
    };
    main.open_draft_menu(Menu::Mode);
    let status = json!({"isRepo": true, "workingTree": {"files": [{}, {}, {}]}});
    answer_call(main, "vcs.refreshStatus", status);
}

/// The base of a new worktree.
fn refs(app: &mut App, dark: bool) {
    let Some(main) = writing(app, dark) else {
        return;
    };
    main.choose_mode(talia_native_client::threads::Mode::Worktree);
    main.open_draft_menu(Menu::Base);
    let refs = json!({"isRepo": true, "totalCount": 214, "nextCursor": 100, "refs": [
        {"name": "feat/fog-signal", "current": true, "lastCommitAt": 1_797_847_200},
        {"name": "main", "isDefault": true, "lastCommitAt": 1_797_768_000},
        {"name": "feat/oil-level", "worktreePath": "/home/keeper/worktrees/oil",
         "lastCommitAt": 1_797_600_000},
        {"name": "origin/main", "isRemote": true, "remoteName": "origin",
         "lastCommitAt": 1_797_768_000},
        {"name": "origin/release", "isRemote": true, "remoteName": "origin",
         "lastCommitAt": 1_796_000_000},
    ]});
    answer_call(main, "vcs.listRefs", refs);
}
