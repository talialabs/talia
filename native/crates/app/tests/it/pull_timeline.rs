//! The Timeline tab of a pull request's page.

use talia_native_app::app::pull_code::Tab;

use crate::pulls::{press, says};
use crate::window::main_of;
use crate::{scene, settle};

#[test]
fn the_timeline_shows_the_life_of_the_request_newest_first_and_turns_round() {
    let mut runtime = scene("pull-timeline");
    let keys = |runtime: &_| {
        let rows = main_of(runtime).pull_timeline_rows().expect("rows");
        rows.iter().map(|row| row.key()).collect::<Vec<_>>()
    };
    let newest = [
        "commit:2222222bbbb",
        "review:r1",
        "review-request:request:2026-12-20T11:00:00.000Z:bea",
        "commit:1111111aaaa",
        "opened:created",
    ];
    assert_eq!(keys(&runtime), newest);
    assert!(says(&runtime, "requested changes"));
    // Pushed to after the verdict.
    assert!(says(&runtime, "Changes requested earlier changes"));
    assert!(says(&runtime, "src/lamp.ts:4"));
    press(&mut runtime, "pull-timeline-order");
    let mut oldest = newest;
    oldest.reverse();
    assert_eq!(keys(&runtime), oldest);
}

#[test]
fn what_came_since_the_last_look_stands_over_a_line() {
    let mut runtime = scene("pull-timeline");
    settle(&mut runtime);
    assert!(says(&runtime, "New since you looked"));
}

#[test]
fn a_review_text_opens_and_its_lines_lead_to_the_code() {
    let mut runtime = scene("pull-timeline");
    assert!(!says(&runtime, "Hide review text"));
    press(&mut runtime, "pull-timeline-toggle:review:r1");
    assert!(says(&runtime, "Hide review text"));
    press(&mut runtime, "pull-timeline-lines:r1");
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Code);
}

#[test]
fn a_commit_row_reads_that_commit_on_the_code_tab() {
    let mut runtime = scene("pull-timeline");
    press(&mut runtime, "commit:1111111aaaa");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Code);
    let code = main_of(&runtime).pull_code().expect("the Code tab");
    assert_eq!(code.commit(), Some("1111111aaaa"));
}
