//! A thread that another device deletes or archives while it is open: what is typed for it goes to
//! no other thread.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native_client::Action;
use talia_native_client::tabs::Direction;
use talia_native_client::threads::actions::RowAction;

use crate::threads::{choose, right_click, wait_out_a_double_click};
use crate::window::{actions, main_of};
use crate::{scene, settle};

/// The server's next list, without this thread.
fn without(runtime: &mut Runtime<App>, gone: &str) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        shell.threads.retain(|row| row.id != gone);
        view.shell = shell.into();
        main.show(view, tx);
    });
    settle(runtime);
}

/// The server's next list, the same as before.
fn again(runtime: &mut Runtime<App>) {
    without(runtime, "");
}

fn type_in(runtime: &mut Runtime<App>, words: &str) {
    runtime.key(KeyEvent::from(Key::Text(words.to_owned())));
    settle(runtime);
}

fn enter(runtime: &mut Runtime<App>) {
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

fn draft(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft.text.to_string()
}

/// The message field has the keyboard.
fn writing(runtime: &Runtime<App>) -> bool {
    let elements = runtime.elements();
    let focused = elements.iter().find(|element| element.focused);
    focused.is_some_and(|one| one.path.contains("/message/"))
}

fn sent(runtime: &Runtime<App>) -> usize {
    let sends = actions(runtime).iter();
    sends
        .filter(|action| matches!(action, Action::Send { .. }))
        .count()
}

#[test]
fn what_is_typed_for_a_thread_that_went_elsewhere_reaches_no_other() {
    let mut runtime = scene("tabs");
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    runtime.click("message");
    type_in(&mut runtime, "for the first");
    without(&mut runtime, "t1");
    assert_ne!(main_of(&runtime).thread_id(), Some("t1"));
    assert!(!writing(&runtime));
    type_in(&mut runtime, "and more of it");
    enter(&mut runtime);
    // Nor later, when the list comes again.
    again(&mut runtime);
    type_in(&mut runtime, "still");
    enter(&mut runtime);
    assert_eq!(draft(&runtime), "");
    assert_eq!(sent(&runtime), 0);
    // The person goes to the field and writes to the thread that is there.
    runtime.click("message");
    type_in(&mut runtime, "for the next");
    assert_eq!(draft(&runtime), "for the next");
}

#[test]
fn the_only_thread_that_went_elsewhere_starts_no_other() {
    let mut runtime = scene("tools");
    runtime.click("message");
    type_in(&mut runtime, "for the first");
    let open = main_of(&runtime).thread_id().expect("a thread").to_owned();
    without(&mut runtime, &open);
    assert!(main_of(&runtime).new_draft().is_some());
    assert!(!writing(&runtime));
    type_in(&mut runtime, "and more of it");
    enter(&mut runtime);
    assert_eq!(draft(&runtime), "");
    assert_eq!(sent(&runtime), 0);
}

#[test]
fn a_thread_that_went_from_the_other_pane_leaves_the_keyboard() {
    let mut runtime = scene("tabs");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_beside("t3", Direction::Right);
    });
    settle(&mut runtime);
    runtime.click("message");
    settle(&mut runtime);
    let here = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let other = if here == "t3" { "t1" } else { "t3" };
    without(&mut runtime, other);
    assert_eq!(main_of(&runtime).thread_id(), Some(here.as_str()));
    assert!(writing(&runtime));
    type_in(&mut runtime, "for this one");
    assert_eq!(draft(&runtime), "for this one");
}

#[test]
fn the_keyboard_outside_the_thread_that_went_stays() {
    let mut runtime = scene("tabs");
    runtime.click("search");
    settle(&mut runtime);
    type_in(&mut runtime, "a");
    without(&mut runtime, "t1");
    type_in(&mut runtime, "b");
    assert_eq!(main_of(&runtime).thread_query(), "ab");
}

#[test]
fn your_own_delete_and_archive_keep_the_keyboard() {
    let mut runtime = scene("tabs");
    // The list can say it before the answer to the command does.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference("confirmThreadDelete", false.into());
        main.row_action("t1", RowAction::Archive);
    });
    settle(&mut runtime);
    runtime.click("message");
    without(&mut runtime, "t1");
    assert!(writing(&runtime), "after an archive here");
    let next = main_of(&runtime).thread_id().expect("a thread").to_owned();
    right_click(&mut runtime, &next);
    choose(&mut runtime, "Delete…");
    wait_out_a_double_click(&mut runtime);
    runtime.click("message");
    without(&mut runtime, &next);
    assert!(writing(&runtime), "after a delete here");
}

#[test]
fn the_question_of_the_thread_that_comes_takes_no_key() {
    let mut runtime = scene("question");
    let asking = main_of(&runtime).view.thread.clone().expect("a thread");
    let first = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let next = if first == "t3" { "t4" } else { "t3" };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_in_tab(next);
        main.open_in_tab(&first);
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some(first.as_str()));
    without(&mut runtime, &first);
    assert_eq!(main_of(&runtime).thread_id(), Some(next));
    // Its question comes.
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = (*asking).clone();
        thread.id = next.to_owned();
        view.thread = Some(Arc::new(thread));
        main.show(view, tx);
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).question().is_some());
    type_in(&mut runtime, "2");
    enter(&mut runtime);
    let chosen = main_of(&runtime).answer();
    assert!(chosen.is_none_or(|answer| answer.selected.is_empty()));
    let answered = |action: &Action| matches!(action, Action::Answer { .. } | Action::Send { .. });
    assert!(!actions(&runtime).iter().any(answered));
}
