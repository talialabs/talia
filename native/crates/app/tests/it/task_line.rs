//! The line of the agent's task list in the pill over the message field.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;

use crate::{enter, scene, settle};

const HEAD: &str = "task-list-head";

fn names(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements
        .filter_map(|element| element.accessible_name)
        .collect()
}

fn has(runtime: &Runtime<App>, name: &str) -> bool {
    names(runtime).iter().any(|one| one == name)
}

fn keyed(runtime: &Runtime<App>, key: &str) -> Option<[f32; 4]> {
    let ends = format!("/{key}");
    let found = runtime.elements().into_iter().find(|element| {
        let own = element.key.as_deref();
        own.is_some_and(|own| own == key || own.ends_with(&ends))
    });
    found.map(|element| element.rect)
}

fn press(runtime: &mut Runtime<App>) {
    assert!(runtime.find(HEAD).is_some(), "{:?}", names(runtime));
    runtime.click(HEAD);
    settle(runtime);
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

#[test]
fn the_line_names_the_step_under_way_and_lists_all_when_pressed() {
    let mut runtime = scene("task-line");
    let closed = "Tasks: Paint the door, 1 of 3 completed";
    assert!(has(&runtime, closed), "{:?}", names(&runtime));
    assert!(!has(&runtime, "Pending: Trim the wick"));
    press(&mut runtime);
    for wanted in [
        "Tasks, 1 of 3 completed",
        "Completed: Read the logbook, 42s",
        "Running: Paint the door",
        "Pending: Trim the wick",
    ] {
        assert!(has(&runtime, wanted), "{wanted}: {:?}", names(&runtime));
    }
    press(&mut runtime);
    assert!(has(&runtime, closed));
    assert!(!has(&runtime, "Pending: Trim the wick"));
}

#[test]
fn the_line_is_opened_and_closed_by_the_keys() {
    let mut runtime = scene("task-line");
    runtime.update(|_, tx| tx.focus(HEAD.to_owned(), true));
    settle(&mut runtime);
    key(&mut runtime, Key::Enter);
    assert!(
        has(&runtime, "Pending: Trim the wick"),
        "{:?}",
        names(&runtime)
    );
    key(&mut runtime, Key::Text(" ".into()));
    assert!(!has(&runtime, "Pending: Trim the wick"));
}

#[test]
fn many_steps_have_a_list_that_scrolls() {
    let mut runtime = scene("task-line-long");
    let closed = "Tasks: Oil the winding gear, 5 of 14 completed";
    assert!(has(&runtime, closed), "{:?}", names(&runtime));
    press(&mut runtime);
    let [_, top, _, high] = keyed(&runtime, "task-list-steps").expect("the list");
    assert!(high <= 320.5, "{high}");
    let [_, field, _, _] = keyed(&runtime, "message").expect("the field");
    assert!(top + high <= field + 0.5);
}

#[test]
fn a_finished_list_says_so_while_its_turn_is_at_work() {
    let runtime = scene("task-line-done");
    let done = "Tasks: All completed, 3 of 3 completed";
    assert!(has(&runtime, done), "{:?}", names(&runtime));
}

#[test]
fn the_list_goes_with_the_turn_that_wrote_it() {
    let runtime = scene("task-line-over");
    assert!(keyed(&runtime, HEAD).is_none(), "{:?}", names(&runtime));
}

#[test]
fn a_message_sent_into_a_turn_at_work_leaves_its_list() {
    let mut runtime = scene("task-line");
    runtime.update(|_, tx| tx.focus("message".to_owned(), true));
    settle(&mut runtime);
    enter(&mut runtime, "And the windows.");
    settle(&mut runtime);
    assert!(keyed(&runtime, HEAD).is_some(), "{:?}", names(&runtime));
}

#[test]
fn another_thread_and_back_finds_the_list_closed() {
    let mut runtime = scene("task-line");
    press(&mut runtime);
    assert!(has(&runtime, "Pending: Trim the wick"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread("t2");
    main.open_thread("t1");
    settle(&mut runtime);
    assert!(
        !has(&runtime, "Pending: Trim the wick"),
        "{:?}",
        names(&runtime)
    );
}
