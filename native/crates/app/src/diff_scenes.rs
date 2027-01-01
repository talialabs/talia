//! Made-up diffs for pictures and tests of the Diff tab.

use std::sync::Arc;

use rune_kit::diff::{LineRange, LineRef, Side};
use serde_json::{Value, json};
use talia_native_client::changes::{Totals, Turn};
use talia_native_client::review::{self, Record};
use talia_native_client::rewind::Scope as Snapshots;
use talia_native_client::{Action, Event, News};

use crate::app::changes::{Menu, Scope};
use crate::app::right::Surface;
use crate::app::{App, Main, Server};

const PATCH: &str = "diff --git a/src/signal.rs b/src/signal.rs
new file mode 100644
--- /dev/null
+++ b/src/signal.rs
@@ -0,0 +1,9 @@
+/// Fog thicker than this starts the signal.
+const LIMIT: u32 = 900;
+
+pub fn next(state: Signal, metres: u32) -> Signal {
+    match (state, metres < LIMIT) {
+        (_, true) => Signal::Sounding { clear: 0 },
+        (Signal::Sounding { clear: 0 }, false) => Signal::Sounding { clear: 1 },
+        _ => Signal::Silent,
+    }
";

const README: &str = "diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1,3 +1,3 @@
 # Lighthouse
 
-The signal starts after two readings of fog.
+The signal starts with the first reading of fog and stops after two clear ones.
";

/// The number of the last request of this method that the app has made.
#[must_use]
pub fn asked(main: &Main, method: &str) -> Option<(u64, Value)> {
    let Server::Scripted(actions) = &main.server else {
        return None;
    };
    actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    })
}

/// Answers the last request of this method.
pub fn answer(main: &mut Main, method: &str, answer: Value) {
    if let Some((number, _)) = asked(main, method) {
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
    }
}

#[must_use]
pub fn listed() -> Value {
    let file = |path: &str, change: &str, additions: u64, deletions: u64| {
        json!({"path": path, "previousPath": null, "changeType": change,
               "additions": additions, "deletions": deletions})
    };
    json!({"sources": [{"kind": "branch-range", "baseRef": "main", "truncated": false, "diff": "",
    "files": [
        file("notes.txt", "new", 1, 0),
        file("README.md", "change", 1, 1),
        file("src/signal.rs", "new", 9, 0),
    ]}]})
}

/// Opens a file of the list and answers the request of its patch.
fn open(main: &mut Main, path: &str, patch: &str) {
    let index = main
        .diff_files()
        .iter()
        .position(|file| file.entry.path == path);
    if let Some(index) = index {
        main.toggle_file(index);
        answer(
            main,
            "review.getDiffPreview",
            json!({"sources": [{"kind": "branch-range", "diff": patch}]}),
        );
    }
}

/// The Diff tab with the files of the branch.
pub fn branch(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.open_surface(Surface::Diff);
        answer(main, "review.getDiffPreview", listed());
    }
}

/// Two of its files open, compared with a branch whose name is longer than the head has room for.
pub fn long_base(app: &mut App) {
    let mut listed = listed();
    listed["sources"][0]["baseRef"] = json!("feature/fog-signal-by-day-and-lamp-by-night");
    let Some(main) = app.main_mut() else { return };
    main.open_surface(Surface::Diff);
    answer(main, "review.getDiffPreview", listed);
    open(main, "README.md", README);
    open(main, "src/signal.rs", PATCH);
}

/// A branch with two test files among its files, which are hidden.
pub fn tests_hidden(app: &mut App) {
    let file = |path: &str| {
        json!({"path": path, "previousPath": null, "changeType": "change",
               "additions": 3, "deletions": 1})
    };
    let listed = json!({"sources": [{"kind": "branch-range", "baseRef": "main",
        "truncated": false, "diff": "",
        "files": [file("README.md"), file("src/signal.rs"), file("src/signal_test.rs"),
            file("tests/fog.rs")]}]});
    let Some(main) = app.main_mut() else { return };
    main.open_surface(Surface::Diff);
    answer(main, "review.getDiffPreview", listed);
    main.toggle_hide_tests();
}

/// Two of them open.
pub fn opened(app: &mut App) {
    branch(app);
    if let Some(main) = app.main_mut() {
        open(main, "README.md", README);
        open(main, "src/signal.rs", PATCH);
    }
}

/// A comment on one line, in the message already, and another being written.
pub fn commented(app: &mut App) {
    opened(app);
    let Some(main) = app.main_mut() else { return };
    let line = |main: &Main, path: &str, line| {
        let files = main.diff_files();
        let file = files.iter().position(|file| file.entry.path == path)?;
        Some(LineRange::line(file, LineRef::new(Side::New, line)))
    };
    if let Some(lines) = line(main, "src/signal.rs", 2) {
        main.start_line_comment(lines);
        let place = main.writing_key().unwrap_or_default();
        if let Some(field) = main.line_comment_field(&place) {
            field.insert("Why 900 metres? Make it a setting.");
        }
        main.add_line_comment(false);
    }
    if let Some(lines) = line(main, "README.md", 3) {
        main.start_line_comment(lines);
    }
}

/// A comment on a line of a file, in the message of the open thread.
pub fn kept_comment(main: &mut Main, words: &str) {
    let Some(thread) = main.thread_id().map(str::to_owned) else {
        return;
    };
    let path = "src/signal.rs";
    let section = review::file_section(path);
    let excerpt = review::file_excerpt("pub const LIMIT: u32 = 900;\n", 1, 1);
    let record = Record::new("comment-kept", &section, path, &excerpt, words);
    main.draft.insert_pill(record.link(), &record.label);
    main.draft.insert(" ");
    main.restore_line_comments(&thread, vec![record]);
}

/// A comment on a line of a file that is being written, and not added yet.
pub fn writing_comment(main: &mut Main, words: &str) {
    let Some(thread) = main.thread_id().map(str::to_owned) else {
        return;
    };
    let path = "src/signal.rs";
    let place = (thread.clone(), review::file_section(path).id);
    main.comment_on_file(thread, path, "pub const LIMIT: u32 = 900;\n", 1, 1);
    if let Some(field) = main.line_comment_field(&place) {
        field.insert(words);
    }
}

/// Side by side.
pub fn split(app: &mut App) {
    opened(app);
    if let Some(main) = app.main_mut() {
        main.toggle_split();
    }
}

/// A run of letters wider than its half, side by side.
pub fn word(app: &mut App) {
    branch(app);
    let patch = format!(
        "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n\
         @@ -1,2 +1,2 @@\n # Lighthouse\n-short\n+{}\n",
        "fog".repeat(60)
    );
    if let Some(main) = app.main_mut() {
        open(main, "README.md", &patch);
        main.toggle_split();
    }
}

/// A long file, open: its name stays at the top of the list while its lines scroll under it.
pub fn long(app: &mut App) {
    branch(app);
    let mut patch = "diff --git a/notes.txt b/notes.txt\n--- a/notes.txt\n+++ b/notes.txt\n\
                     @@ -1,200 +1,200 @@\n"
        .to_owned();
    for row in 1..=200 {
        let line = if row % 10 == 0 {
            format!("-row {row}: the tide was low\n+row {row}: the flood was low\n")
        } else {
            format!(" row {row}: the tide was low\n")
        };
        patch.push_str(&line);
    }
    if let Some(main) = app.main_mut() {
        open(main, "notes.txt", &patch);
    }
}

/// The same, side by side.
pub fn long_split(app: &mut App) {
    long(app);
    if let Some(main) = app.main_mut() {
        main.toggle_split();
    }
}

/// The list of scopes, over a thread with two finished turns.
pub fn scopes(app: &mut App) {
    opened(app);
    let now = app.now;
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    let Some(thread) = view.thread.as_mut() else {
        return;
    };
    let turn = |ordinal, ago| Turn {
        run: format!("r{ordinal}"),
        ordinal,
        ready: true,
        totals: Totals::default(),
        completed: Some(now - ago),
        files: Vec::new(),
        cut: false,
    };
    Arc::make_mut(thread).turns = vec![turn(1, 3_600_000), turn(2, 60_000)].into();
    main.show_at_once(view);
    main.open_diff_menu(Menu::Scope);
}

/// The folders of the project of several, as `workspace.listFolders` says them.
fn folders() -> Value {
    let folder = |name: &str, state: &str| json!({"name": name, "path": format!("/work/{name}"), "state": state});
    json!({"folders": [folder("api", "git"), folder("notes", "plain"), folder("web", "git")]})
}

/// A turn's patches of two repositories of the project, as `orchestration.getTurnDiff` says
/// them.
fn turn_of_two() -> Value {
    let one = |name: &str, inside: &str, patch: &str| {
        json!({"repositoryPath": format!("/work/{name}"), "name": name,
            "relativePath": inside, "diff": patch})
    };
    json!({"diff": "", "repositories": [
        one("api", "services/api", PATCH), one("web", "web", README),
    ]})
}

/// Answers the newest follow of the status of a folder.
pub fn status(main: &mut Main, cwd: &str) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let followed = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.payload["cwd"] == cwd => Some(*number),
        _ => None,
    });
    let status = json!({"_tag": "snapshot",
        "local": {"isRepo": true, "refName": "fog", "isDefaultRef": false,
            "hasPrimaryRemote": true, "hasWorkingTreeChanges": true,
            "workingTree": {"files": [], "fileCount": 0, "insertions": 0, "deletions": 0}},
        "remote": null});
    if let Some(number) = followed {
        let news = News::Values(vec![status]);
        main.heard(Event::Streamed { number, news });
    }
}

/// The Diff tab of a thread in a folder that is no repository and tracks two, after turns that
/// changed both: the latest turn's patches of them.
pub fn several(app: &mut App) {
    let now = app.now;
    let Some(main) = app.main_mut() else { return };
    let project = main.thread_row().map(|row| row.project_id.clone());
    let mut view = main.view.clone();
    let mut shell = (*view.shell).clone();
    for one in &mut shell.projects {
        if Some(&one.id) == project.as_ref() {
            Arc::make_mut(one).tracks_folders = true;
        }
    }
    view.shell = Arc::new(shell);
    (view.changes, view.no_repository) = (None, true);
    let Some(thread) = view.thread.as_mut() else {
        return;
    };
    let thread = Arc::make_mut(thread);
    thread.turns = vec![Turn {
        run: "r1".into(),
        ordinal: 1,
        ready: false,
        totals: Totals::default(),
        completed: Some(now - 60_000),
        files: Vec::new(),
        cut: false,
    }]
    .into();
    Arc::make_mut(&mut thread.rewind).scopes = ["api", "web"]
        .map(|name| Snapshots {
            id: name.to_owned(),
            repository_path: Some(format!("/work/{name}")),
            cwd: format!("/work/{name}"),
            label: None,
        })
        .into();
    main.show_at_once(view);
    main.open_surface(Surface::Diff);
    answer(main, "workspace.listFolders", folders());
    main.choose_scope(Scope::Turn(None));
    answer(main, "orchestration.getTurnDiff", turn_of_two());
}

/// The same, with the list of the repositories that the turn changed.
pub fn several_of_a_turn(app: &mut App) {
    several(app);
    if let Some(main) = app.main_mut() {
        main.open_diff_menu(Menu::Sections);
    }
}

/// The changes of the branch of one of them, with the list of the repositories.
pub fn several_to_read(app: &mut App) {
    several(app);
    if let Some(main) = app.main_mut() {
        main.choose_scope(Scope::Branch);
        if let Some(one) = main.diff_repository() {
            status(main, &one.cwd);
        }
        answer(main, "review.getDiffPreview", listed());
        main.open_diff_menu(Menu::Repository);
    }
}

/// The branch's commits, behind "Commits".
pub fn commits(app: &mut App) {
    opened(app);
    if let Some(main) = app.main_mut() {
        main.open_diff_menu(Menu::Commits);
        answer_commits(main);
    }
}

/// The one call that was asked for: what the edit of the scene's turn changed.
pub fn answer_call(main: &mut Main) {
    let patch = "--- /work/lighthouse/src/signal.rs\n+++ /work/lighthouse/src/signal.rs\n\
                 @@ -12,5 +12,5 @@\n fn next(self, metres: u32) -> Signal {\n\
                 -    if self.low_readings >= 2 {\n+    if metres < LIMIT {\n\
                 \x20        return Signal::Sounding;\n     }\n     Signal::Silent\n";
    let item = json!({
        "type": "file_change", "status": "completed",
        "fileName": "/work/lighthouse/src/signal.rs", "diffStr": patch,
    });
    answer(main, "orchestration.getTurnItem", json!({ "item": item }));
}

/// The edit's row open, and the Diff tab at what it changed.
pub(crate) fn call(app: &mut App) {
    let Some(main) = app.main_mut() else { return };
    main.toggle("turn-fold:r1");
    main.toggle("group:thought");
    main.toggle("edit");
    let thread = main.thread_id().map(str::to_owned);
    if let Some(thread) = thread {
        main.open_call_diff(&thread, "edit");
    }
    answer_call(main);
}

pub fn answer_commits(main: &mut Main) {
    // Five minutes and two hours before the time the scenes are at.
    let commit = |sha: &str, subject: &str, at: &str| json!({"sha": sha, "subject": subject, "committedAt": at});
    answer(
        main,
        "review.getBranchCommits",
        json!({"truncated": false, "commits": [
            commit("4f1c2a9b77d0e1", "Sound the signal at once", "2026-12-21T11:55:00Z"),
            commit(
                "9b30e7c1aa52f4",
                "Keep sounding through a short gap in the fog",
                "2026-12-21T10:00:00Z",
            ),
        ]}),
    );
}

/// With the list of the files beside the diff.
pub fn tree(app: &mut App) {
    opened(app);
    if let Some(main) = app.main_mut() {
        main.changes.tree = true;
        main.diff_mut().picked = Some("README.md".to_owned());
    }
}

/// Answers both requests of the list of bases: the local branches and the remote ones.
pub fn answer_refs(main: &mut Main) {
    answer_refs_with(main, &[]);
}

/// The same, with more branches here.
fn answer_refs_with(main: &mut Main, more: &[&str]) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked: Vec<(u64, bool)> = { actions.iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "vcs.listRefs" => {
                Some((*number, call.payload["refKind"] == "remote"))
            }
            _ => None,
        })
        .collect();
    for (number, remote) in asked {
        let refs = if remote {
            json!([{"name": "origin/main", "remoteName": "origin"},
                   {"name": "origin/tide-tables", "remoteName": "origin"}])
        } else {
            let here = ["main", "fog-signal"];
            let names = here.iter().chain(more);
            names.map(|name| json!({"name": name})).collect()
        };
        main.heard(Event::Answered {
            number,
            answer: Ok(json!({"isRepo": true, "refs": refs})),
        });
    }
}

/// The list of what the branch can be compared with.
pub fn base(app: &mut App) {
    opened(app);
    if let Some(main) = app.main_mut() {
        main.open_diff_menu(Menu::Base);
        answer_refs(main);
    }
}

/// The same list with more branches than it shows at once, one of them with a long name.
pub fn many_bases(app: &mut App) {
    opened(app);
    if let Some(main) = app.main_mut() {
        main.open_diff_menu(Menu::Base);
        answer_refs_with(
            main,
            &[
                "feature/the-lamp-turns-at-night-and-the-fog-signal-sounds-by-day",
                "harbour-lights",
                "keeper-log",
                "lens-cleaning",
                "oil-store",
                "radio-beacon",
                "storm-shutters",
                "tower-stairs",
            ],
        );
    }
}
