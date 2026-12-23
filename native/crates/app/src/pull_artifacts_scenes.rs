//! Made-up states of the Artifacts tab of a pull request, for pictures and tests.

use serde_json::{Value, json};
use talia_native_client::pull_artifacts::READ;

use crate::app::pull_code::Tab;
use crate::app::{App, Main};
use crate::{pull_code_scenes, pulls_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-artifacts", |app| text(app, false)),
    ("pull-artifacts-report-dark", |app| report(app, true)),
    ("pull-artifacts-none", |app| none(app, false)),
];

#[must_use]
pub fn detail() -> Value {
    let mut detail = pull_code_scenes::detail();
    detail["capabilities"]["artifacts"] = true.into();
    detail["headSha"] = "2222222bbbb".into();
    detail
}

/// A page of them: a text, a report and one that only the host shows.
#[must_use]
pub fn listing(next: bool) -> Value {
    json!({"hasNextPage": next, "items": [
        {"number": 1, "name": "Test report", "author": "bea", "commitSha": "2222222bbbb",
            "markdown": "**12 passed**, 0 failed.", "updatedAt": "2026-12-22T08:00:00.000Z"},
        {"number": 2, "name": "Coverage", "author": "cal", "commitSha": "2222222bbbb",
            "markdown": null, "htmlUpdatedAt": "2026-12-22T08:01:00.000Z",
            "updatedAt": "2026-12-22T08:01:00.000Z"},
        {"number": 3, "name": "lamp-firmware.bin", "author": null, "commitSha": null,
            "markdown": null, "updatedAt": "2026-12-22T08:02:00.000Z"},
    ]})
}

pub const REPORT: &str = "<!doctype html>\n<h1>Coverage</h1>\n<script>fetch('/x')</script>";

/// The list with the first pull request beside it, on the Artifacts tab, before it is answered.
pub fn open(app: &mut App, dark: bool) {
    pulls_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let first = entries.find(|one| one.number == 44).cloned();
    let Some(first) = first else { return };
    main.select_pull(&first);
    scenes::answer_pull(main, &detail(), &pull_code_scenes::activity());
    main.choose_pull_tab(Tab::Artifacts);
}

pub fn answer(main: &mut Main, value: Value) {
    scenes::answer_call(main, READ, value);
}

fn text(app: &mut App, dark: bool) {
    open(app, dark);
    if let Some(main) = app.main_mut() {
        answer(main, listing(true));
        main.toggle_pull_artifact(1);
    }
}

fn report(app: &mut App, dark: bool) {
    open(app, dark);
    if let Some(main) = app.main_mut() {
        answer(main, listing(false));
        main.toggle_pull_artifact(2);
        let mut with = listing(false);
        with["html"] = REPORT.into();
        answer(main, with);
    }
}

fn none(app: &mut App, dark: bool) {
    open(app, dark);
    if let Some(main) = app.main_mut() {
        answer(main, json!({"items": [], "hasNextPage": false}));
    }
}
