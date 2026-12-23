//! What a thread tells besides the agent's work: notices, made threads, wakes, limits and
//! messages of others.

use rune::Runtime;
use talia_native::app::App;

use crate::window::main_of;
use crate::{scene, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn open(runtime: &Runtime<App>) -> Option<String> {
    main_of(runtime).thread_id().map(str::to_owned)
}

#[test]
fn a_made_thread_has_a_card_under_the_answer_that_opens_it() {
    let mut runtime = scene("events");
    assert!(runtime.find("open-chat").is_some());
    press(&mut runtime, "open-chat");
    assert_eq!(open(&runtime).as_deref(), Some("t2"));
}

#[test]
fn a_woken_turn_opens_the_subagent_it_names() {
    let mut runtime = scene("events");
    press(&mut runtime, "open-subagent");
    assert_eq!(open(&runtime).as_deref(), Some("t4"));
}

/// What the button under a long message says.
fn fold(runtime: &Runtime<App>) -> Option<String> {
    let button =
        { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some("full"));
    button.and_then(|button| button.label)
}

#[test]
fn a_long_message_is_opened_and_folded_again() {
    let mut runtime = scene("events-senders");
    assert_eq!(fold(&runtime).as_deref(), Some("Show full message"));
    press(&mut runtime, "full");
    assert_eq!(fold(&runtime).as_deref(), Some("Show less"));
    press(&mut runtime, "full");
    assert_eq!(fold(&runtime).as_deref(), Some("Show full message"));
}
