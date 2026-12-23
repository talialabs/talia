//! Made-up states of the Code tab of a pull request, for pictures and tests.

use serde_json::{Value, json};

use crate::app::pull_code::Tab;
use crate::app::{App, Main};
use crate::{issues_scenes, pulls_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-code", |app| code(app, false)),
    ("pull-code-folded", |app| {
        code(app, false);
        if let Some(main) = app.main_mut() {
            // As the web app starts: every file folded.
            main.keep_preference("diffFilesCollapsed", true.into());
        }
    }),
    ("pull-code-dark", |app| code(app, true)),
    ("pull-code-tree", |app| tree(app, false)),
];

/// The first pull request of the list, with a diff and marks of viewed files.
#[must_use]
pub fn detail() -> Value {
    let mut detail = pulls_scenes::detail();
    detail["provider"] = "github".into();
    detail["changedFiles"] = 4.into();
    detail["capabilities"]["diff"] = true.into();
    detail["capabilities"]["viewedFiles"] = "host".into();
    detail["updatedAt"] = "2026-12-22T09:30:00.000Z".into();
    detail
}

#[must_use]
pub fn activity() -> Value {
    let commit = |oid: &str, words: &str, day: u8| {
        json!({"oid": oid, "messageHeadline": words, "changedFiles": 2,
            "committedDate": format!("2026-12-{day}T10:00:00.000Z")})
    };
    json!({"comments": [], "reviewThreads": [], "commits": [
        commit("1111111aaaa", "Write the lamp's state on every change", 20),
        commit("2222222bbbb", "Read it back after a power cut", 21),
    ]})
}

/// One page of the diff.
#[must_use]
pub fn patch() -> String {
    [
        "diff --git a/src/lamp.test.ts b/src/lamp.test.ts",
        "index 1111111..2222222 100644",
        "--- a/src/lamp.test.ts",
        "+++ b/src/lamp.test.ts",
        "@@ -1,3 +1,4 @@",
        " import { Lamp } from \"./lamp\";",
        " ",
        "+test(\"the lamp remembers\", () => new Lamp().remember());",
        " test(\"the lamp lights\", () => new Lamp().light());",
        "diff --git a/src/lamp.ts b/src/lamp.ts",
        "index 3333333..4444444 100644",
        "--- a/src/lamp.ts",
        "+++ b/src/lamp.ts",
        "@@ -1,4 +1,6 @@",
        " export class Lamp {",
        "-  private on = false;",
        "+  private on = this.read();",
        "+",
        "+  remember() { write(\"lamp\", this.on); }",
        "   light() { this.on = true; }",
        " }",
        "diff --git a/docs/keeper.md b/docs/keeper.md",
        "new file mode 100644",
        "index 0000000..5555555",
        "--- /dev/null",
        "+++ b/docs/keeper.md",
        "@@ -0,0 +1,2 @@",
        "+# The keeper",
        "+The lamp keeps its state.",
        "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml",
        "index 6666666..7777777 100644",
        "--- a/pnpm-lock.yaml",
        "+++ b/pnpm-lock.yaml",
        "",
    ]
    .join("\n")
}

#[must_use]
pub fn page(cursor: Option<&str>) -> Value {
    json!({
        "patch": patch(), "truncated": false, "nextCursor": cursor,
        "omittedFileStats": [{"path": "pnpm-lock.yaml", "additions": 40, "deletions": 12}],
        "withheldFilesReadable": true,
    })
}

#[must_use]
pub fn marks() -> Value {
    json!({"files": [{"path": "docs/keeper.md", "state": "viewed"},
        {"path": "src/lamp.test.ts", "state": "dismissed"}], "truncated": false})
}

/// The list with the first pull request beside it, on the Code tab, unanswered.
pub fn open(app: &mut App, dark: bool) {
    pulls_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let first = entries.find(|one| one.number == 44).cloned();
    let Some(first) = first else { return };
    // With files that start folded, as they do by default, there is nothing to look at.
    main.keep_preference("diffFilesCollapsed", false.into());
    main.select_pull(&first);
    scenes::answer_pull(main, &detail(), &activity());
    main.choose_pull_tab(Tab::Code);
}

pub fn answer(main: &mut Main) {
    issues_scenes::answer(main, "pullRequests.filesViewed", Ok(marks()));
    issues_scenes::answer(main, "pullRequests.diff", Ok(page(None)));
}

pub fn code(app: &mut App, dark: bool) {
    open(app, dark);
    if let Some(main) = app.main_mut() {
        answer(main);
    }
}

pub fn tree(app: &mut App, dark: bool) {
    code(app, dark);
    if let Some(main) = app.main_mut() {
        main.pull_code.tree = true;
    }
}
