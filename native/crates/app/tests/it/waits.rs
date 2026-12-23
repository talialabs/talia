//! An agent that waits for more than an approval or an answer.

use talia_native_client::shell::ThreadState;

use crate::scene;
use crate::window::main_of;

#[test]
fn what_the_app_cannot_show_has_a_line_and_the_list_says_the_thread_waits() {
    let runtime = scene("unshown");
    let said = |words: &str| {
        let mut nodes = runtime.accessibility_tree().nodes.into_iter();
        nodes.any(|(_, node)| node.value() == Some(words) || node.label() == Some(words))
    };
    let waits = "The agent asks for something this app cannot show yet. Answer it in the web app.";
    assert!(said(waits));
    let row = main_of(&runtime).thread_row().expect("a row");
    assert_eq!(row.state, ThreadState::NeedsInput);
}
