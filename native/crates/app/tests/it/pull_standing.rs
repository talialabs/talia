//! Where a pull request stands with its reviewers, and the code under a remark on a line.

use talia_native::pull_code_scenes;

use crate::pulls::says;
use crate::{scene, settle};

#[test]
fn the_page_says_how_the_reviews_stand_and_who_said_what() {
    let mut runtime = scene("pull-standing");
    assert!(says(&runtime, "Awaiting review, 1 of 2 approved"));
    runtime.click("pull-reviews");
    settle(&mut runtime);
    assert!(says(&runtime, "bea, Approved"));
    assert!(says(&runtime, "cal, Pending"));
}

#[test]
fn a_remark_on_a_line_has_the_code_it_is_about_under_it() {
    let mut runtime = scene("pull-standing");
    assert!(runtime.find("pull-snippet").is_some());
    let shown = runtime.elements().into_iter().filter_map(|one| one.text);
    let shown: Vec<String> = shown.collect();
    assert!(shown.iter().any(|one| one == "  private on = this.read();"));
    assert!(shown.iter().any(|one| one == "Unresolved"));
    // On the Code tab the thread stands under its line already.
    runtime.click("pull-tab-code");
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    pull_code_scenes::answer(main);
    settle(&mut runtime);
    assert!(runtime.find("pull-snippet").is_none());
}
