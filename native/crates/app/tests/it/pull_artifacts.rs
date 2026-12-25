//! The Artifacts tab of a pull request's page.

use serde_json::json;
use talia_native::app::pull_code::Tab;
use talia_native_client::Action;
use talia_native_client::pull_artifacts::READ;

use crate::pulls::{heard, press, says};
use crate::window::{actions, main_of};
use crate::{scene, settle};

/// What was asked of the server last about the artifacts.
fn asked(runtime: &rune::Runtime<talia_native::app::App>) -> serde_json::Value {
    let calls = actions(runtime).iter().rev();
    calls
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == READ => Some(call.payload.clone()),
            _ => None,
        })
        .next()
        .expect("a read of the artifacts")
}

#[test]
fn the_tab_lists_what_was_built_and_opens_a_text_in_place() {
    let mut runtime = scene("pull-artifacts");
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Artifacts);
    assert!(says(&runtime, "Test report, @bea · 2222222"));
    assert!(says(&runtime, "12 passed"));
    assert_eq!(asked(&runtime)["headSha"], "2222222bbbb");
    press(&mut runtime, "pull-artifact:1");
    assert!(!says(&runtime, "12 passed"));
    press(&mut runtime, "pull-artifacts-next");
    assert_eq!(asked(&runtime)["page"], 2);
    assert!(says(&runtime, "Loading"));
}

#[test]
fn a_report_is_asked_for_by_number_and_only_its_source_is_shown() {
    let mut runtime = scene("pull-artifacts-report-dark");
    settle(&mut runtime);
    assert_eq!(asked(&runtime)["html"]["number"], 2);
    assert_eq!(
        asked(&runtime)["html"]["updatedAt"],
        "2026-12-22T08:01:00.000Z"
    );
    assert!(says(&runtime, "HTML source"));
    assert!(says(&runtime, "<script>"));
}

#[test]
fn a_revision_without_artifacts_says_so() {
    let runtime = scene("pull-artifacts-none");
    assert!(says(&runtime, "No artifacts for this revision"));
}

#[test]
fn a_long_list_is_scrolled_under_the_short_header() {
    let mut runtime = scene("pull-artifacts");
    press(&mut runtime, "pull-artifacts-next");
    let items: Vec<_> = (10..60)
        .map(|number| {
            json!({"number": number, "name": format!("Report {number}"), "author": "bea",
                "commitSha": "2222222bbbb", "markdown": "Passed."})
        })
        .collect();
    heard(
        &mut runtime,
        READ,
        json!({"hasNextPage": false, "items": items}),
    );
    let high = |runtime: &rune::Runtime<talia_native::app::App>| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some("pull-artifact:20"));
        one.expect("a row").rect[1]
    };
    let (x, y) = runtime.find("pull-artifacts").expect("the list");
    let before = high(&runtime);
    runtime.wheel(x, y, -300.0);
    settle(&mut runtime);
    let moved = before - high(&runtime);
    assert!((moved - 300.0).abs() < 2.0, "{moved}");
    assert!(runtime.find("pull-short").is_some());
}
