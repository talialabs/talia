//! The Code tab of a pull request's page: its files, their marks and the pages of its diff.

use rune::{Key, KeyEvent, Runtime};
use rune_kit::diff::DiffMode;
use serde_json::{Value, json};
use talia_native::app::notices::Kind;
use talia_native::app::pull_code::Tab;
use talia_native::app::{App, Main};
use talia_native::{issues_scenes, pull_code_scenes, scenes};
use talia_native_client::pull_code::DIFF;
use talia_native_client::{NOT_REACHED, Refusal};

use crate::pulls::{asked, heard, press, says};
use crate::window::main_of;
use crate::{scene, settle};

/// The diff is asked for once the server has dropped what it kept of it.
fn forgotten(runtime: &mut Runtime<App>) {
    heard(runtime, "pullRequests.invalidate", Value::Null);
}

fn refused(runtime: &mut Runtime<App>, method: &str, tag: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    let refusal = Refusal {
        tag: tag.to_owned(),
        text: "The host said no.".to_owned(),
    };
    issues_scenes::answer(main, method, Err(refusal));
    settle(runtime);
}

fn paths(runtime: &Runtime<App>) -> Vec<String> {
    paths_of(main_of(runtime))
}

fn paths_of(main: &Main) -> Vec<String> {
    let code = main.pull_code().expect("the code tab");
    code.files().iter().map(|file| file.path.clone()).collect()
}

fn folded(runtime: &Runtime<App>, path: &str) -> bool {
    let code = main_of(runtime).pull_code().expect("the code tab");
    let file = code.files().iter().find(|file| file.path == path);
    file.expect("a file").folded
}

fn last(runtime: &Runtime<App>, method: &str) -> Value {
    asked(runtime, method).pop().expect("it was asked")
}

fn told(runtime: &Runtime<App>) -> Vec<(Kind, String, Option<String>)> {
    main_of(runtime).notices_said()
}

#[test]
fn the_code_tab_lists_the_files_in_review_order_with_the_viewed_ones_folded() {
    let runtime = scene("pull-code");
    assert_eq!(
        paths(&runtime),
        [
            "docs/keeper.md",
            "src/lamp.ts",
            "src/lamp.test.ts",
            "pnpm-lock.yaml"
        ]
    );
    assert!(folded(&runtime, "docs/keeper.md"));
    // Pushed to since it was marked: shown again, and said to have changed.
    assert!(!folded(&runtime, "src/lamp.test.ts"));
    assert!(says(&runtime, "Changed since viewed"));
    assert_eq!(
        last(&runtime, DIFF),
        json!({"projectId": "p1", "host": "github.com", "repository": "Harbour/Lighthouse",
            "number": 44})
    );
    assert_eq!(asked(&runtime, DIFF).len(), 1);
}

#[test]
fn a_press_on_viewed_folds_the_file_and_is_written_with_the_version_that_was_seen() {
    let mut runtime = scene("pull-code");
    press(&mut runtime, "viewed:src/lamp.ts");
    assert!(folded(&runtime, "src/lamp.ts"));
    let sent = json!({"projectId": "p1", "host": "github.com",
        "repository": "Harbour/Lighthouse", "number": 44,
        "files": [{"path": "src/lamp.ts", "viewed": true, "revision": "4444444"}]});
    assert_eq!(asked(&runtime, "pullRequests.setFilesViewed"), [sent]);
    // A second press while the first is on its way waits for it.
    press(&mut runtime, "viewed:src/lamp.ts");
    assert_eq!(asked(&runtime, "pullRequests.setFilesViewed").len(), 1);
    heard(&mut runtime, "pullRequests.setFilesViewed", Value::Null);
    assert_eq!(asked(&runtime, "pullRequests.setFilesViewed").len(), 2);
    assert!(!folded(&runtime, "src/lamp.ts"));
}

#[test]
fn a_refused_mark_is_taken_back_and_a_lost_answer_is_not_called_a_failure() {
    let mut runtime = scene("pull-code");
    press(&mut runtime, "viewed:src/lamp.ts");
    refused(
        &mut runtime,
        "pullRequests.setFilesViewed",
        "PullRequestOperationError",
    );
    assert!(!folded(&runtime, "src/lamp.ts"));
    let titles = |runtime: &_| {
        let notices = told(runtime).into_iter();
        notices.map(|one| one.1).collect::<Vec<_>>()
    };
    assert_eq!(titles(&runtime), ["Could not update viewed files"]);
    press(&mut runtime, "viewed:src/lamp.ts");
    refused(&mut runtime, "pullRequests.setFilesViewed", NOT_REACHED);
    let lost = "No answer came; the files may have been marked".to_owned();
    assert!(titles(&runtime).contains(&lost), "{:?}", titles(&runtime));
    // Sent once each, and read again after each.
    assert_eq!(asked(&runtime, "pullRequests.setFilesViewed").len(), 2);
    assert_eq!(asked(&runtime, "pullRequests.filesViewed").len(), 3);
}

#[test]
fn a_withheld_file_is_asked_for_by_itself() {
    let mut runtime = scene("pull-code");
    press(&mut runtime, "pull-load:pnpm-lock.yaml");
    assert_eq!(last(&runtime, DIFF)["path"], "pnpm-lock.yaml");
    heard(
        &mut runtime,
        DIFF,
        json!({"patch": "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n--- a/pnpm-lock.yaml\n\
                +++ b/pnpm-lock.yaml\n@@ -1 +1 @@\n-a\n+b\n",
            "truncated": false, "nextCursor": null}),
    );
    assert!(runtime.find("pull-load:pnpm-lock.yaml").is_none());
}

/// The Code tab of the chosen pull request, whose diff is still to come.
fn code_tab(activity: &Value) -> Runtime<App> {
    let mut runtime = scene("pulls-chosen");
    let main = runtime.state.main_mut().expect("main");
    main.open_page(talia_native::app::pages::Page::Pulls);
    scenes::answer_pull(main, &pull_code_scenes::detail(), activity);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("main");
    main.refresh_pull();
    scenes::answer_pull(main, &pull_code_scenes::detail(), activity);
    settle(&mut runtime);
    heard(&mut runtime, "pullRequests.invalidate", Value::Null);
    let main = runtime.state.main_mut().expect("main");
    scenes::answer_pull(main, &pull_code_scenes::detail(), activity);
    settle(&mut runtime);
    press(&mut runtime, "pull-tab-code");
    forgotten(&mut runtime);
    runtime
}

#[test]
fn the_next_page_is_read_when_it_is_asked_for_and_a_failure_can_be_tried_again() {
    let mut runtime = code_tab(&pull_code_scenes::activity());
    heard(&mut runtime, DIFF, pull_code_scenes::page(Some("2")));
    press(&mut runtime, "pull-code-load");
    assert_eq!(last(&runtime, DIFF)["cursor"], "2");
    refused(&mut runtime, DIFF, "PullRequestError");
    assert!(says(&runtime, "Retry"));
    press(&mut runtime, "pull-code-load");
    assert_eq!(last(&runtime, DIFF)["cursor"], "2");
}

#[test]
fn one_commit_is_read_by_itself_and_its_marks_name_no_version() {
    let mut runtime = scene("pull-code");
    press(&mut runtime, "pull-code-scope");
    press(&mut runtime, "pull-scope:2222222bbbb");
    forgotten(&mut runtime);
    assert_eq!(last(&runtime, DIFF)["commit"], "2222222bbbb");
    heard(&mut runtime, DIFF, pull_code_scenes::page(None));
    press(&mut runtime, "viewed:src/lamp.ts");
    let sent = last(&runtime, "pullRequests.setFilesViewed");
    assert_eq!(
        sent["files"],
        json!([{"path": "src/lamp.ts", "viewed": true}])
    );
}

#[test]
fn the_menus_of_the_code_tab_are_used_with_the_keys_alone() {
    let mut runtime = scene("pull-code");
    let stroke = |runtime: &mut Runtime<App>, key: Key| {
        runtime.key(KeyEvent::from(key));
        settle(runtime);
    };
    let held = |runtime: &Runtime<App>| {
        let held = runtime.elements().into_iter().find(|one| one.focused);
        held.and_then(|one| one.key).unwrap_or_default()
    };
    let at = |runtime: &mut Runtime<App>, button: &'static str| {
        runtime.update(move |_, tx| tx.focus(button, true));
        settle(runtime);
    };
    // One without a choice begins at its first row, and after Up at its last.
    at(&mut runtime, "pull-code-more");
    for (open, row) in [(Key::Down, "pull-wrap"), (Key::Up, "pull-fold-all")] {
        stroke(&mut runtime, open);
        assert_eq!(held(&runtime), row);
        stroke(&mut runtime, Key::Escape);
        assert_eq!(held(&runtime), "pull-code-more");
    }
    stroke(&mut runtime, Key::Up);
    stroke(&mut runtime, Key::Enter);
    assert!(runtime.find("pull-code-menu").is_none());
    assert_eq!(held(&runtime), "pull-code-more");

    at(&mut runtime, "pull-code-scope");
    for (key, row) in [
        (Key::Down, "pull-scope:all"),
        // Round to the last, which is the oldest commit.
        (Key::Up, "pull-scope:1111111aaaa"),
        (Key::Enter, "pull-code-scope"),
        // The commit that is chosen now, from either end.
        (Key::Up, "pull-scope:1111111aaaa"),
        (Key::Escape, "pull-code-scope"),
        (Key::Down, "pull-scope:1111111aaaa"),
    ] {
        stroke(&mut runtime, key);
        assert_eq!(held(&runtime), row);
    }
}

#[test]
fn a_commit_far_down_the_list_is_in_sight_when_that_opens() {
    let mut activity = pull_code_scenes::activity();
    let commits = (0..40).map(|at| {
        json!({"oid": format!("{at:07}cccc"), "messageHeadline": format!("Step {at}"),
            "changedFiles": 1, "committedDate": "2026-12-20T10:00:00.000Z"})
    });
    activity["commits"] = commits.collect();
    let mut runtime = code_tab(&activity);
    heard(&mut runtime, DIFF, pull_code_scenes::page(None));
    let all = main_of(&runtime).pull_commits();
    let (first, far) = (all[0].oid.clone(), all[30].oid.clone());
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        main.choose_pull_commit(Some(far));
    });
    settle(&mut runtime);
    press(&mut runtime, "pull-code-scope");
    let shown = runtime.elements();
    let of = |key: &str| {
        let one = shown.iter().find(|one| one.key.as_deref() == Some(key));
        one.unwrap_or_else(|| panic!("{key}")).rect
    };
    let [_, y, _, high] = of("pull-code-menu");
    let within = |[_, top, _, tall]: [f32; 4]| top >= y && top + tall <= y + high;
    let chosen = format!("pull-scope:{}", all[30].oid);
    assert!(within(of(&chosen)), "{:?} in {y}, {high}", of(&chosen));
    assert!(!within(of(&format!("pull-scope:{first}"))));
    // The rest is still behind its row.
    assert!(
        shown
            .iter()
            .any(|one| one.key.as_deref() == Some("pull-scope:more"))
    );
}

#[test]
fn test_files_can_be_hidden_and_shown_again() {
    let mut runtime = scene("pull-code");
    press(&mut runtime, "pull-code-more");
    press(&mut runtime, "pull-hide-tests");
    assert!(!paths(&runtime).contains(&"src/lamp.test.ts".to_owned()));
    press(&mut runtime, "pull-code-hidden");
    assert!(paths(&runtime).contains(&"src/lamp.test.ts".to_owned()));
}

/// The two texts of `src/lamp.ts`, with three lines below what the patch shows.
fn lamp_texts() -> Value {
    let tail = "// one\n// two\n// three\n";
    let old = "export class Lamp {\n  private on = false;\n  light() { this.on = true; }\n}\n";
    let new = "export class Lamp {\n  private on = this.read();\n\n  remember() { write(\"lamp\", \
               this.on); }\n  light() { this.on = true; }\n}\n";
    json!({"oldContents": format!("{old}{tail}"), "newContents": format!("{new}{tail}")})
}

#[test]
fn unchanged_lines_are_opened_from_the_files_texts_where_they_fit_the_patch() {
    let mut runtime = scene("pull-code");
    let main = runtime.state.main_mut().expect("the main screen");
    let index = paths_of(main).iter().position(|path| path == "src/lamp.ts");
    let index = index.expect("the file");
    main.read_pull_context(index);
    settle(&mut runtime);
    assert_eq!(
        last(&runtime, "pullRequests.diffFileContents"),
        json!({"projectId": "p1", "host": "github.com", "repository": "Harbour/Lighthouse",
            "number": 44, "changeType": "change", "oldPath": "src/lamp.ts",
            "newPath": "src/lamp.ts"})
    );
    let opens = |runtime: &Runtime<App>| {
        let code = main_of(runtime).pull_code().expect("the code tab");
        code.diff.can_expand(index)
    };
    // Changed since: not taken.
    heard(
        &mut runtime,
        "pullRequests.diffFileContents",
        json!({"oldContents": "other\n", "newContents": "other\n"}),
    );
    assert!(!opens(&runtime));
    let titles = |runtime: &Runtime<App>| told(runtime).into_iter().map(|one| one.1);
    assert!(titles(&runtime).any(|title| title == "Could not open the lines"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.read_pull_context(index);
    settle(&mut runtime);
    heard(&mut runtime, "pullRequests.diffFileContents", lamp_texts());
    assert!(opens(&runtime));
}

#[test]
fn a_link_to_a_line_of_the_diff_opens_the_code_tab_at_it() {
    let mut runtime = scene("pull-code");
    let url = "https://github.com/Harbour/Lighthouse/pull/44";
    let lamp = "8ef9b02870265d4273c30bf09c4410e886cfc5811830f427ddde9e551a94157c";
    let follow = |runtime: &mut Runtime<App>, link: String| {
        let mut taken = false;
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("the main screen");
            taken = main.reveal_pull_link(&link);
            main.answer_pull_reveal(tx);
        });
        settle(runtime);
        taken
    };
    // Another pull request's, and a comment's, are left to the browser.
    assert!(!follow(&mut runtime, format!("{url}4/files#diff-{lamp}R3")));
    assert!(!follow(&mut runtime, format!("{url}#issuecomment-12")));
    let main = runtime.state.main_mut().expect("the main screen");
    let index = paths_of(main).iter().position(|path| path == "src/lamp.ts");
    let index = index.expect("the file");
    main.toggle_pull_file(index);
    main.choose_pull_tab(Tab::Summary);
    assert!(follow(&mut runtime, format!("{url}/files#diff-{lamp}R3")));
    let main = main_of(&runtime);
    assert_eq!(main.pull_tab(), Tab::Code);
    let code = main.pull_code().expect("the code tab");
    assert!(!code.files()[index].folded);
    let selected = code.diff.selection().expect("the line is marked");
    assert_eq!((selected.file, selected.start.line), (index, 3));
}

#[test]
fn the_split_button_and_the_settings_redraw_the_tab_that_is_open() {
    let mut runtime = scene("pull-code");
    let drawn = |runtime: &Runtime<App>| {
        let code = main_of(runtime).pull_code().expect("the code tab");
        (code.diff.mode(), code.diff.wrap())
    };
    let (mode, wrap) = drawn(&runtime);
    assert_eq!(mode, DiffMode::Unified);
    press(&mut runtime, "pull-code-split");
    assert_eq!(drawn(&runtime), (DiffMode::Split, wrap));
    press(&mut runtime, "pull-code-split");
    assert_eq!(drawn(&runtime), (DiffMode::Unified, wrap));
    let main = runtime.state.main_mut().expect("the main screen");
    main.apply_word_wrap(!wrap);
    settle(&mut runtime);
    assert_eq!(drawn(&runtime), (DiffMode::Unified, !wrap));
}
