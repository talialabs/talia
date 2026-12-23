//! The pages that take the place of the thread, and which one is open.

use talia_native::app::pages::Page;

use crate::window::main_of;
use crate::{scene, settle};

#[test]
fn choosing_a_thread_closes_the_page() {
    let mut runtime = scene("tools");
    assert!(runtime.find("open-usage").is_some());
    assert!(runtime.find("page-back").is_none());
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_page(Page::Usage);
    main.open_thread("t1");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).page(), None);
}
