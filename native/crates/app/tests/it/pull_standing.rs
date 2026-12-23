//! The code under a remark on a line.

use talia_native::pull_code_scenes;

use crate::{scene, settle};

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
