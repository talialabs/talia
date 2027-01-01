//! Made-up states of the Guide tab of a pull request, for pictures and tests.

use rune_kit::diff::{LineRange, LineRef, Side};
use serde_json::{Value, json};

use crate::app::pull_code::Tab;
use crate::app::{App, Main};
use crate::{issues_scenes, pull_code_scenes, pulls_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-guide", |app| guide(app, false)),
    ("pull-guide-dark", |app| guide(app, true)),
    ("pull-guide-comment", |app| comment(app, false)),
    ("pull-guide-comment-dark", |app| comment(app, true)),
    ("pull-guide-none", |app| none(app, false)),
    ("pull-guide-writing", |app| answered(app, false, writing())),
    ("pull-guide-failed", |app| answered(app, false, failed())),
    ("pull-guide-failed-dark", |app| {
        answered(app, true, failed())
    }),
];

fn stops() -> Value {
    json!([
        {"title": "The lamp keeps its state", "summary": "State is written on every change.",
            "attention": {"kind": "risk", "note": "A full disk is not handled."},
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

#[must_use]
pub fn writing() -> Value {
    json!({"guide": null, "currentHeadSha": "abc1234",
        "run": {"_tag": "Running", "headSha": "abc1234"}})
}

#[must_use]
pub fn failed() -> Value {
    json!({"guide": null, "currentHeadSha": "abc1234",
        "run": {"_tag": "Failed", "headSha": "abc1234",
            "failedAt": "2026-12-22T10:05:00.000Z", "detail": "The model did not answer."}})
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

pub(crate) fn enable(main: &mut Main) {
    let mut config = main.settings.config().value().clone();
    if !config.is_object() {
        config = json!({});
    }
    config["settings"]["reviewGuidesEnabled"] = true.into();
    main.set_config(&config);
}

/// The guide read, and the diff its excerpts are cut from: one of its lines is a long one.
pub fn read(main: &mut Main) {
    issues_scenes::answer(main, "pullRequests.reviewGuide", Ok(answer()));
    let mut page = pull_code_scenes::page(None);
    let long = pull_code_scenes::patch().replace(
        "write(\"lamp\", this.on); }",
        "write(\"lamp\", this.on, { retries: 3, fallback: this.lastKnownState }); }",
    );
    page["patch"] = long.into();
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    issues_scenes::answer(
        main,
        "pullRequests.filesViewed",
        Ok(pull_code_scenes::marks()),
    );
    issues_scenes::answer(main, talia_native_client::pull_code::DIFF, Ok(page));
}

pub fn guide(app: &mut App, dark: bool) {
    open(app, dark, &pull_code_scenes::lines_detail());
    if let Some(main) = app.main_mut() {
        read(main);
    }
}

/// A comment being written on a line of an excerpt.
pub fn comment(app: &mut App, dark: bool) {
    guide(app, dark);
    let Some(main) = app.main_mut() else { return };
    let Some(page) = main.pull_key() else { return };
    let at = (page, "0:src/lamp.ts:new:2-4".to_owned());
    let line = LineRef::new(Side::New, 4);
    let chosen = LineRange {
        file: 0,
        start: line,
        end: line,
    };
    main.start_guide_comment(&at, chosen);
    if let Some(text) = main.guide_draft_mut(&at) {
        text.replace_text("Is this awaited?".to_owned());
    }
}

pub fn none(app: &mut App, dark: bool) {
    answered(app, dark, empty());
}

fn answered(app: &mut App, dark: bool, answer: Value) {
    open(app, dark, &pull_code_scenes::lines_detail());
    if let Some(main) = app.main_mut() {
        issues_scenes::answer(main, "pullRequests.reviewGuide", Ok(answer));
    }
}
