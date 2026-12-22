//! Changed files, their diffs, commits and pull requests.

use crate::scene;

fn says(runtime: &rune::Runtime<talia_native::app::App>, label: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| one.label.as_deref() == Some(label))
}

#[test]
fn a_finished_turn_says_how_many_lines_it_changed() {
    assert!(says(&scene("tools"), "9 additions, 4 deletions"));
    // A turn that only answered says nothing of lines.
    assert!(!says(&scene("long"), "0 additions, 0 deletions"));
}
