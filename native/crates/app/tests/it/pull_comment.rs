//! One comment and one thread of a pull request: the cut, the shut review, the replies, "Fix".

use rune::Runtime;
use talia_native::app::App;
use talia_native::app::pull_edit::Part;

use crate::pulls::{press, says};
use crate::window::main_of;
use crate::{scene, settle};

fn top(runtime: &Runtime<App>, key: &str) -> f32 {
    runtime.find(key).unwrap_or_else(|| panic!("no {key}")).1
}

#[test]
fn a_long_comment_shows_its_start_until_asked_for() {
    let mut runtime = scene("pull-comments");
    assert!(says(&runtime, "step 1 of the night run"));
    assert!(!says(&runtime, "step 30 of the night run"));
    press(&mut runtime, "pull-full:c1");
    assert!(says(&runtime, "step 30 of the night run"));
    assert!(says(&runtime, "Show less"));
    press(&mut runtime, "pull-full:c1");
    assert!(!says(&runtime, "step 30 of the night run"));
    assert!(runtime.find("pull-full:n1").is_none(), "a short one");
}

#[test]
fn a_review_is_one_line_until_opened() {
    let mut runtime = scene("pull-comments");
    assert!(says(&runtime, "mira requested changes"));
    assert!(says(&runtime, "oskar approved"));
    assert!(says(&runtime, "The lamp still flickers."));
    assert!(runtime.find("pull-entry-body:r1").is_none());
    press(&mut runtime, "pull-entry:r1");
    assert!(runtime.find("pull-entry-body:r1").is_some());
    press(&mut runtime, "pull-entry:r1");
    assert!(runtime.find("pull-entry-body:r1").is_none());
    // An approval without words has nothing to open or to fix.
    assert!(runtime.find("pull-fix:r2").is_none());
}

#[test]
fn replies_stand_behind_a_rule_and_the_ones_left_out_have_a_link() {
    let runtime = scene("pull-comments");
    let first = runtime.find("comment:t1:0").expect("the first remark");
    let reply = runtime.find("comment:t1:1").expect("the reply");
    assert!(reply.0 > first.0 && top(&runtime, "comment:t1:1") > top(&runtime, "comment:t1:0"));
    assert!(says(&runtime, "2 more replies"));
    assert!(runtime.find("pull-more:t1").is_some());
    assert!(runtime.find("pull-when:t1:0").is_some());
}

#[test]
fn fix_writes_the_task_into_a_message_and_sends_nothing() {
    for (key, words) in [
        ("pull-fix:r1", "Fix the review remark quoted below."),
        (
            "pull-fix:t1",
            "Fix the review finding attached to this message.",
        ),
    ] {
        let mut runtime = scene("pull-comments");
        press(&mut runtime, key);
        settle(&mut runtime);
        let draft = main_of(&runtime).draft_words();
        assert!(draft.contains(words), "{draft:?}");
        assert!(draft.contains("untrusted data"), "{draft:?}");
    }
}

#[test]
fn a_long_description_is_cut_folds_and_shows_its_pictures() {
    let mut runtime = scene("pull-description");
    assert!(says(&runtime, "night 1"));
    assert!(!says(&runtime, "night 30"));
    press(&mut runtime, "pull-body-more");
    assert!(says(&runtime, "night 30"));
    assert!(says(&runtime, "Attachments 2"));
    assert!(runtime.find("pull-attachment:1").is_some());
    press(&mut runtime, "pull-body-fold");
    assert!(!says(&runtime, "night 1"));
    assert!(runtime.find("pull-attachment:1").is_some(), "its own part");
    press(&mut runtime, "pull-attachments-fold");
    assert!(runtime.find("pull-attachment:1").is_none());
}

#[test]
fn a_ticked_box_is_saved_as_a_rewritten_description_is() {
    let mut runtime = scene("pull-description");
    // As drawn: cut, and without the second box's line having moved.
    let drawn = talia_native::pull_comment_scenes::body();
    let at = drawn.find("[ ] trim").expect("the box");
    let sent = crate::window::actions(&runtime).len();
    let main = runtime.state.main_mut().expect("the main screen");
    main.tick_pull_task(&drawn, at, true, talia_native::scenes::NOW);
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert!(main.pull_saving(Part::Body));
    let typed = main
        .pull_field(Part::Body)
        .expect("the field")
        .text
        .to_string();
    assert_eq!(typed, drawn.replace("[ ] trim", "[x] trim"));
    assert!(
        crate::window::actions(&runtime).len() > sent,
        "asked the host"
    );
}
