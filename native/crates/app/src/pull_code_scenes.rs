//! Made-up states of the Code tab of a pull request, for pictures and tests.

use rune_kit::diff::{LineRange, LineRef, Side};
use serde_json::{Value, json};

use crate::app::pull_code::Tab;
use crate::app::{App, Main};
use crate::{issues_scenes, pulls_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-code", |app| code(app, false)),
    ("pull-code-dark", |app| code(app, true)),
    ("pull-code-tree", |app| tree(app, false)),
    ("pull-lines", |app| lines(app, false)),
    ("pull-lines-dark", |app| lines(app, true)),
    ("pull-lines-older", |app| older(app, false)),
    ("pull-lines-older-dark", |app| older(app, true)),
    ("pull-standing", |app| standing(app, false)),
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
    // The diff is asked for once the server has dropped what it kept of it.
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    issues_scenes::answer(main, "pullRequests.filesViewed", Ok(marks()));
    issues_scenes::answer(main, talia_native_client::pull_code::DIFF, Ok(page(None)));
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

/// One whose lines can be commented on.
#[must_use]
pub fn lines_detail() -> Value {
    let mut detail = detail();
    detail["headSha"] = "abc1234".into();
    detail["capabilities"]["comment"] = true.into();
    detail["capabilities"]["review"] = json!({"inlineComment": true, "rangeComment": true,
        "reply": true, "resolve": true, "verdicts": ["comment", "approve", "request-changes"]});
    detail["viewerPermissions"]["comment"] = true.into();
    detail["viewerPermissions"]["resolve"] = true.into();
    detail["viewerPermissions"]["verdicts"] = json!(["comment", "approve", "request-changes"]);
    detail
}

/// A conversation on a line of the diff, and one on a file that the diff no longer has.
#[must_use]
pub fn lines_activity() -> Value {
    let thread = |id: &str, path: &str, line: u32, body: &str| {
        json!({"id": id, "path": path, "line": line, "side": "right", "isResolved": false,
            "comments": [{"id": format!("{id}-1"), "author": {"login": "bea"}, "body": body,
                "createdAt": "2026-12-21T12:00:00.000Z"}]})
    };
    let mut activity = activity();
    activity["reviewThreads"] = json!([
        thread("t1", "src/lamp.ts", 4, "What if this throws?"),
        thread("t2", "src/gone.ts", 3, "Is this still used?"),
    ]);
    activity
}

/// The Code tab of one whose lines can be commented on, everything answered.
pub fn commentable(app: &mut App, dark: bool) {
    commentable_as(app, dark, &lines_detail());
}

pub(crate) fn commentable_as(app: &mut App, dark: bool, detail: &Value) {
    pulls_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.keep_preference("diffFilesCollapsed", false.into());
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let first = entries.find(|one| one.number == 44).cloned();
    let Some(first) = first else { return };
    main.select_pull(&first);
    scenes::answer_pull(main, detail, &lines_activity());
    main.choose_pull_tab(Tab::Code);
    answer(main);
}

/// Lines `first` to `last` of the new `src/lamp.ts`, being commented on.
pub fn comment_on(main: &mut Main, first: u32, last: u32, words: &str) {
    let files = main.pull_code().map_or(&[][..], |code| code.files());
    let Some(file) = files.iter().position(|file| file.path == "src/lamp.ts") else {
        return;
    };
    main.start_pull_comment(LineRange {
        file,
        start: LineRef::new(Side::New, first),
        end: LineRef::new(Side::New, last),
    });
    if let Some(text) = main.pull_writing_mut(main.pane()) {
        text.replace_text(words.to_owned());
    }
}

/// One comment waiting for the review and one being written.
pub fn lines(app: &mut App, dark: bool) {
    commentable(app, dark);
    let Some(main) = app.main_mut() else { return };
    comment_on(
        main,
        2,
        2,
        "Reading in a field initialiser hides the failure.",
    );
    main.hold_pull_comment();
    comment_on(main, 4, 5, "Should this wait for the write?");
}

/// A review with a comment that was written before the last push.
pub fn older(app: &mut App, dark: bool) {
    commentable(app, dark);
    let Some(main) = app.main_mut() else { return };
    comment_on(main, 2, 2, "Should this wait for the write?");
    main.hold_pull_comment();
    let mut detail = lines_detail();
    detail["headSha"] = "def5678".into();
    detail["updatedAt"] = "2026-12-23T12:00:00.000Z".into();
    main.refresh_pull();
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    scenes::answer_pull(main, &detail, &lines_activity());
    answer(main);
    if let Some(page) = main.pull_key() {
        main.load_pull_commits(&page, "def5678");
    }
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    scenes::answer_pull(main, &detail, &lines_activity());
    answer(main);
    main.pull_code.lines.review_open = true;
}

/// One that reviewers have spoken on, with a remark on a line, on the page's summary.
#[must_use]
pub fn reviewed() -> (Value, Value) {
    let mut detail = detail();
    detail["reviewDecision"] = "review-required".into();
    detail["reviewers"] = json!([{"login": "bea"}, {"login": "cal"}]);
    let review = |id: &str, login: &str, state: &str| {
        json!({"id": id, "kind": "review", "author": {"login": login}, "body": "",
            "createdAt": "2026-12-22T09:00:00.000Z", "reviewState": state})
    };
    let mut activity = activity();
    activity["comments"] = json!([review("r1", "bea", "APPROVED")]);
    let line =
        |kind: &str, line: u32, text: &str| json!({"kind": kind, "line": line, "text": text});
    activity["reviewThreads"] = json!([{"id": "t1", "path": "src/lamp.ts", "line": 3,
        "side": "right", "isResolved": false,
        "snippet": [line("deleted", 2, "  private on = false;"),
            line("added", 2, "  private on = this.read();"),
            line("context", 3, "  light() { this.on = true; }")],
        "comments": [{"id": "t1-1", "author": {"login": "bea"}, "body": "What if this throws?",
            "createdAt": "2026-12-22T09:00:00.000Z"}]}]);
    (detail, activity)
}

pub fn standing(app: &mut App, dark: bool) {
    pulls_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let first = entries.find(|one| one.number == 44).cloned();
    let Some(first) = first else { return };
    main.select_pull(&first);
    let (detail, activity) = reviewed();
    scenes::answer_pull(main, &detail, &activity);
}
