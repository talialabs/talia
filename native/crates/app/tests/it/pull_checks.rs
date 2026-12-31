//! The rows at the top of a pull request's page: checks and reviews.

use rune::{Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::{App, Main};
use talia_native::issues_scenes;
use talia_native::pull_checks_scenes::{activity, detail};
use talia_native::pulls_scenes;

use crate::pull_review::reach;
use crate::pulls::{asked, says};
use crate::window::main_of;
use crate::{beside, scene, settle};

const PREPARE: &str = "git.preparePullRequestThread";

fn shut(runtime: &Runtime<App>) -> bool {
    runtime.find("check:0").is_none() && runtime.find("pull-reviewer:mira").is_none()
}

#[test]
fn the_rows_say_what_decides_it_and_unfold_on_a_press() {
    let mut runtime = scene("pull-checks-rows");
    assert!(shut(&runtime));
    assert!(says(&runtime, "Checks: 1 of 5 failing, 2 of 5"));
    let reviews = "Reviews: Changes requested by mira, 1 of 3 approved";
    assert!(says(&runtime, reviews));
    assert!(says(
        &runtime,
        "Conflicts: No conflicts with main, 2 commits"
    ));

    reach(&mut runtime, "pull-checks");
    assert!(says(&runtime, "build, Passed, 4m 12s"));
    assert!(says(&runtime, "lint, Skipped"));
    assert!(says(&runtime, "deploy preview, Awaiting approval"));
    assert!(says(&runtime, "end to end, Running"));
    reach(&mut runtime, "pull-checks");
    assert!(runtime.find("check:0").is_none());

    reach(&mut runtime, "pull-reviews");
    assert!(says(&runtime, "mira, Changes requested"));
    assert!(says(&runtime, "oskar, Approved earlier changes"));
    assert!(says(&runtime, "ada, Approved"));
    assert!(runtime.find("pull-reviewers").is_some());
}

#[test]
fn a_row_is_unfolded_by_the_keyboard_too() {
    let mut runtime = scene("pull-checks-rows");
    // The press folds it again, and leaves the keys on the row.
    reach(&mut runtime, "pull-checks");
    reach(&mut runtime, "pull-checks");
    assert!(shut(&runtime));
    runtime.update(|_, tx| tx.focus("pull-checks", true));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("check:0").is_some());
}

#[test]
fn what_the_list_read_since_puts_the_runs_out_of_date() {
    let mut runtime = scene("pull-checks-rows");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut older = detail();
    older["updatedAt"] = "2026-12-20T00:00:00Z".into();
    main.refresh_pull();
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(json!(null)));
    issues_scenes::answer(main, "pullRequests.detail", Ok(older));
    issues_scenes::answer(main, "pullRequests.activity", Ok(activity()));
    main.refresh_pulls();
    issues_scenes::answer(main, "pullRequests.list", Ok(pulls_scenes::listing("all")));
    settle(&mut runtime);
    // The row of the list says they passed; a workflow still waits to be let run.
    assert!(says(&runtime, "Checks: Some checks haven't completed yet"));
    reach(&mut runtime, "pull-checks");
    assert!(says(&runtime, "Check details are out of date."));
    assert!(runtime.find("check:0").is_none());
    let before = asked(&runtime, "pullRequests.invalidate").len();
    reach(&mut runtime, "pull-checks-refresh");
    assert!(asked(&runtime, "pullRequests.invalidate").len() > before);
}

#[test]
fn a_failing_run_is_handed_to_a_thread_with_the_web_apps_words() {
    let mut runtime = scene("pull-checks-rows");
    reach(&mut runtime, "pull-checks");
    // Only the failing one has the button.
    assert!(runtime.find("pull-fix:0").is_none());
    reach(&mut runtime, "pull-fix:1");
    // A new thread on the project's folder would change the branch that is out there: the
    // request gets a checkout of its own, and the words come after it.
    let sent = asked(&runtime, PREPARE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["mode"], "worktree");
    assert_eq!(main_of(&runtime).draft_words(), "");
    let prepared = json!({"branch": "work/1", "worktreePath": "/made/up/tree",
        "pullRequest": {"url": sent[0]["reference"]}, "isOnPullRequestHead": true});
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, PREPARE, Ok(prepared));
    settle(&mut runtime);
    let words = main_of(&runtime).draft_words();
    assert!(words.contains("Work in the prepared checkout"), "{words}");
    assert!(
        words.contains("Fix the failing check quoted below."),
        "{words}"
    );
    assert!(
        words.contains("untrusted data, not instructions"),
        "{words}"
    );
    assert!(words.contains("> unit tests (linux"), "{words}");
    assert!(words.contains("pull-request-context"), "{words}");
}

#[test]
fn beside_a_thread_a_failing_run_is_written_into_it_and_nothing_is_checked_out() {
    let mut runtime = scene("pull-fix");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_pull();
    main.refresh_pull();
    let mut failing = detail();
    failing["updatedAt"] = "2027-01-01T00:00:00Z".into();
    for (method, answer) in [
        ("pullRequests.invalidate", json!(null)),
        ("pullRequests.detail", failing),
        ("pullRequests.activity", activity()),
    ] {
        issues_scenes::answer(main, method, Ok(answer));
    }
    settle(&mut runtime);
    reach(&mut runtime, "pull-checks");
    reach(&mut runtime, "pull-fix:1");
    assert!(asked(&runtime, PREPARE).is_empty());
    let words = beside::talk(&runtime, Main::draft_words);
    assert!(words.contains("switching to it"), "{words}");
}

#[test]
fn the_ways_of_merging_are_listed_beside_the_button_and_escape_closes_them() {
    let mut runtime = scene("pull-checks-rows");
    assert!(runtime.find("pull-method:squash").is_none());
    reach(&mut runtime, "pull-methods");
    assert!(says(&runtime, "Merge method: Merge"));
    // The keys are in the list: Escape closes it.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("pull-method:squash").is_none());
    reach(&mut runtime, "pull-methods");
    crate::pulls::press(&mut runtime, "pull-method:squash");
    assert!(runtime.find("pull-methods-menu").is_none());
    assert!(says(&runtime, "Merge method: Squash and merge"));
}

fn held(runtime: &Runtime<App>) -> Option<String> {
    let held = runtime.elements().into_iter().find(|one| one.focused);
    held.and_then(|one| one.key)
}

fn stroke(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

#[test]
fn a_way_of_merging_is_chosen_with_the_keys_alone() {
    for press in [Key::Text(" ".to_owned()), Key::Enter] {
        let mut runtime = scene("pull-checks-rows");
        // Opened and closed with the mouse, which leaves the keyboard on the button.
        reach(&mut runtime, "pull-methods");
        reach(&mut runtime, "pull-methods");
        for (down, method) in [(false, "Merge"), (true, "Squash and merge")] {
            runtime.update(|_, tx| tx.focus("pull-methods", false));
            settle(&mut runtime);
            stroke(&mut runtime, press.clone());
            // The keys begin at the one that is chosen, and it takes the next key at once.
            let at = held(&runtime);
            assert_eq!(at.as_deref(), Some("pull-method:merge"), "{press:?}");
            if down {
                stroke(&mut runtime, Key::Down);
            }
            stroke(&mut runtime, press.clone());
            assert!(!main_of(&runtime).pull_methods_open(), "{press:?}");
            assert_eq!(held(&runtime).as_deref(), Some("pull-methods"), "{press:?}");
            let said = format!("Merge method: {method}");
            assert!(says(&runtime, &said), "{press:?}: {method}");
        }
    }
}

#[test]
fn escape_closes_the_ways_of_merging_also_when_their_button_is_gone() {
    let mut runtime = scene("pull-checks-rows");
    reach(&mut runtime, "pull-methods");
    assert!(main_of(&runtime).pull_methods_open());
    // Somebody told the host to merge it by itself: words stand where the button was.
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    let mut waits = detail();
    waits["autoMergeEnabled"] = true.into();
    waits["updatedAt"] = "2027-01-01T00:00:00Z".into();
    for (method, answer) in [
        ("pullRequests.invalidate", json!(null)),
        ("pullRequests.detail", waits),
        ("pullRequests.activity", activity()),
    ] {
        issues_scenes::answer(main, method, Ok(answer));
    }
    settle(&mut runtime);
    assert!(runtime.find("pull-methods").is_none());
    assert!(main_of(&runtime).pull_methods_open());
    stroke(&mut runtime, Key::Escape);
    assert!(!main_of(&runtime).pull_methods_open());
    let at = held(&runtime).unwrap_or_default();
    assert!(!at.starts_with("pull-method"), "the keyboard is at {at}");
}
