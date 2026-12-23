//! Made-up states of the Guide tab of a pull request, for pictures and tests.

use serde_json::{Value, json};

use crate::app::pull_code::Tab;
use crate::app::{App, Main};
use crate::{issues_scenes, pull_code_scenes, pulls_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-guide", |app| guide(app, false)),
    ("pull-guide-dark", |app| guide(app, true)),
    ("pull-guide-none", |app| none(app, false)),
];

fn stops() -> Value {
    json!([
        {"title": "The lamp keeps its state", "summary": "State is written on every change.",
            "attention": {"kind": "edge-case", "note": "A full disk is not handled."},
            "excerpts": [{"path": "src/lamp.ts", "side": "new", "start": 2, "end": 4,
                "caption": "The state is read back at the start."}],
            "files": [{"path": "src/lamp.ts"}, {"path": "src/lamp.test.ts", "note": "One new test."}],
            "notes": [{"path": "src/lamp.ts", "line": 4, "title": "Every change writes",
                "body": "The write is not awaited."}],
            "questions": ["What if the write fails?"]},
        {"title": "What the keeper is told", "summary": "",
            "excerpts": [{"path": "docs/keeper.md", "side": "new", "start": 1, "end": 2,
                "caption": ""}]},
    ])
}

/// What the server answers once the guide is written.
#[must_use]
pub fn answer() -> Value {
    json!({
        "guide": {"headSha": "abc1234", "generatedAt": "2026-12-22T10:00:00.000Z",
            "stops": stops()},
        "run": null, "currentHeadSha": "abc1234",
    })
}

#[must_use]
pub fn empty() -> Value {
    json!({"guide": null, "run": null, "currentHeadSha": "abc1234"})
}

/// The list with the first pull request beside it, on a server with review guides switched on.
pub fn open(app: &mut App, dark: bool, detail: &Value) {
    pulls_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    enable(main);
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let Some(first) = entries.find(|one| one.number == 44).cloned() else {
        return;
    };
    main.keep_preference("diffFilesCollapsed", false.into());
    main.select_pull(&first);
    scenes::answer_pull(main, detail, &pull_code_scenes::activity());
    main.choose_pull_tab(Tab::Guide);
}

fn enable(main: &mut Main) {
    let mut config = main.settings.config().value().clone();
    if !config.is_object() {
        config = json!({});
    }
    config["settings"]["reviewGuidesEnabled"] = true.into();
    main.set_config(&config);
}

/// The guide read, and the diff its excerpts are cut from.
pub fn read(main: &mut Main) {
    issues_scenes::answer(main, "pullRequests.reviewGuide", Ok(answer()));
    pull_code_scenes::answer(main);
}

pub fn guide(app: &mut App, dark: bool) {
    open(app, dark, &pull_code_scenes::lines_detail());
    if let Some(main) = app.main_mut() {
        read(main);
    }
}

pub fn none(app: &mut App, dark: bool) {
    open(app, dark, &pull_code_scenes::lines_detail());
    if let Some(main) = app.main_mut() {
        issues_scenes::answer(main, "pullRequests.reviewGuide", Ok(empty()));
    }
}
