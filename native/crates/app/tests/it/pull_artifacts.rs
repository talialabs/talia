//! The Artifacts tab of a pull request's page.

use talia_native::app::pull_code::Tab;
use talia_native_client::Action;
use talia_native_client::pull_artifacts::READ;

use crate::pulls::{press, says};
use crate::window::{actions, main_of};
use crate::{scene, settle};

/// What was asked of the server last about the artifacts.
fn asked(runtime: &rune::Runtime<talia_native::app::App>) -> serde_json::Value {
    let calls = actions(runtime).iter().rev();
    calls
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == READ => {
                Some(call.payload.clone())
            }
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
