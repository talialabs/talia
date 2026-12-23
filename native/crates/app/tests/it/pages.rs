//! The pages that take the place of the thread, and which one is open.

use crate::scene;
use crate::window::main_of;

#[test]
fn without_a_page_the_sidebar_has_the_settings_alone() {
    let runtime = scene("tools");
    assert_eq!(main_of(&runtime).page(), None);
    assert!(runtime.find("open-settings").is_some());
    assert!(runtime.find("page-back").is_none());
}
