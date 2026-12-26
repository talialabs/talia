//! A thread that another device deletes or archives while it is open: what is typed for it goes to
//! no other thread.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native_client::Action;
use talia_native_client::tabs::Direction;
use talia_native_client::threads::actions::RowAction;

use crate::threads::{choose, right_click, wait_out_a_double_click};
use crate::window::{actions, main_of};
use crate::{scene, settle};

/// The server's next list, without this thread.
pub(crate) fn without(runtime: &mut Runtime<App>, gone: &str) {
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
pub(crate) fn writing(runtime: &Runtime<App>) -> bool {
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
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_to_side("t3");
        main.open_row("t1");
    });
    settle(&mut runtime);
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
        main.open_beside("t3", Direction::Right);
        main.open_row("t1");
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
        main.open_to_side(next);
        main.open_row(&first);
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

/// The app as it starts: the tabs of the last time and the copy of the list.
fn started_from_the_copy() -> Runtime<App> {
    let mut runtime = scene("tabs");
    runtime.update(|app, _| app.replace_scripted());
    let view = main_of(&scene("tabs")).view.clone();
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = view;
        let mut shell = (*view.shell).clone();
        shell.copied = true;
        view.shell = shell.into();
        main.show(view, tx);
    });
    settle(&mut runtime);
    runtime
}

/// The server's own list, without this thread, after the copy or as the first.
fn live_without(runtime: &mut Runtime<App>, gone: &str) {
    let view = main_of(&scene("tabs")).view.clone();
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = view;
        let mut shell = (*view.shell).clone();
        shell.threads.retain(|row| row.id != gone);
        view.shell = shell.into();
        main.show(view, tx);
    });
    settle(runtime);
}

/// Letters and Return reach neither the thread that is there now nor a new one.
fn reaches_nobody(runtime: &mut Runtime<App>) {
    assert_ne!(main_of(runtime).thread_id(), Some("t1"));
    assert!(!writing(runtime));
    type_in(runtime, "and more of it");
    enter(runtime);
    live_without(runtime, "t1");
    type_in(runtime, "still");
    enter(runtime);
    assert_eq!(draft(runtime), "");
    assert_eq!(sent(runtime), 0);
    // Until the person goes to the field.
    runtime.click("message");
    type_in(runtime, "for the next");
    assert_eq!(draft(runtime), "for the next");
}

#[test]
fn a_thread_that_went_while_the_app_was_closed_gives_its_words_to_no_other() {
    let mut runtime = started_from_the_copy();
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    runtime.click("message");
    type_in(&mut runtime, "for the first");
    live_without(&mut runtime, "t1");
    reaches_nobody(&mut runtime);
}

#[test]
fn a_thread_that_is_still_there_keeps_the_keyboard_when_the_list_comes() {
    let mut runtime = started_from_the_copy();
    runtime.click("message");
    type_in(&mut runtime, "for the first");
    live_without(&mut runtime, "t4");
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert!(writing(&runtime));
    type_in(&mut runtime, " and more");
    assert_eq!(draft(&runtime), "for the first and more");
}

#[test]
fn a_thread_that_went_with_its_connection_gives_its_words_to_no_other() {
    let mut runtime = scene("tabs");
    runtime.click("message");
    type_in(&mut runtime, "for the first");
    runtime.update(|app, _| app.replace_scripted());
    live_without(&mut runtime, "t1");
    reaches_nobody(&mut runtime);
}

#[test]
fn the_last_the_old_connection_said_gives_its_words_to_no_other() {
    let mut runtime = scene("tabs");
    runtime.click("message");
    type_in(&mut runtime, "for the first");
    // Heard as it is replaced, before the window could take the keyboard away.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        shell.threads.retain(|row| row.id != "t1");
        view.shell = shell.into();
        main.show_at_once(view);
        app.replace_scripted();
    });
    settle(&mut runtime);
    // Also before the new connection has said anything.
    type_in(&mut runtime, "and more of it");
    enter(&mut runtime);
    assert_eq!(draft(&runtime), "");
    assert_eq!(sent(&runtime), 0);
    live_without(&mut runtime, "t1");
    reaches_nobody(&mut runtime);
}

#[test]
fn a_terminals_thread_that_went_with_its_connection_gives_its_keys_to_no_other() {
    let mut runtime = scene("tabs");
    runtime.click("message");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_terminal();
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).keyboard_terminal().is_some());
    runtime.update(|app, _| app.replace_scripted());
    settle(&mut runtime);
    runtime.update(|app, _| app.replace_scripted());
    live_without(&mut runtime, "t1");
    reaches_nobody(&mut runtime);
}

#[test]
fn a_thread_that_went_while_another_server_was_shown_leaves_the_keyboard() {
    let mut runtime = scene("tabs");
    runtime.click("message");
    type_in(&mut runtime, "for the first");
    runtime.update(|app, _| {
        app.put_aside_scripted("env");
        let main = app.scripted_aside("env").expect("put aside");
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        shell.threads.retain(|row| row.id != "t1");
        view.shell = shell.into();
        main.show_at_once(view);
    });
    settle(&mut runtime);
    // The person goes there again: the field has the keyboard, and keeps it with the next list.
    runtime.update(|app, tx| app.switch_machine("env", tx));
    settle(&mut runtime);
    assert_ne!(main_of(&runtime).thread_id(), Some("t1"));
    assert!(writing(&runtime));
    again(&mut runtime);
    assert!(writing(&runtime));
    type_in(&mut runtime, "for the next");
    assert_eq!(draft(&runtime), "for the next");
}

/// The open thread went elsewhere, and in the one that came in its place a turn runs and a
/// message waits.
fn beside_a_running_turn() -> Runtime<App> {
    let mut runtime = scene("queue");
    let running = main_of(&runtime).view.thread.clone().expect("a thread");
    let first = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let next = if first == "t3" { "t4" } else { "t3" };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_to_side(next);
        main.open_row(&first);
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some(first.as_str()));
    without(&mut runtime, &first);
    assert_eq!(main_of(&runtime).thread_id(), Some(next));
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = (*running).clone();
        thread.id = next.to_owned();
        view.thread = Some(Arc::new(thread));
        main.show(view, tx);
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).is_running());
    runtime
}

fn escape(runtime: &mut Runtime<App>) {
    runtime.key(KeyEvent::from(Key::Escape));
    settle(runtime);
}

fn stops(runtime: &Runtime<App>) -> usize {
    let stop = |action: &&Action| match action {
        Action::Call { call, .. } => call.payload["type"] == "thread.stop",
        _ => false,
    };
    actions(runtime).iter().filter(stop).count()
}

#[test]
fn escape_for_a_thread_that_went_stops_no_other_turn() {
    let mut runtime = beside_a_running_turn();
    escape(&mut runtime);
    assert_eq!(stops(&runtime), 0);
    // The person goes to it: now the key is meant for its turn.
    runtime.click("message");
    settle(&mut runtime);
    escape(&mut runtime);
    assert_eq!(stops(&runtime), 1);
}

/// So does a press anywhere in the thread, where nothing takes typing.
#[test]
fn a_press_in_the_thread_that_came_makes_escape_its_own() {
    let mut runtime = beside_a_running_turn();
    let elements = runtime.elements();
    // Words of the conversation, in sight.
    let words = { elements.iter() }.find(|one| {
        let [_, top, _, _] = one.rect;
        one.path.contains("/timeline/") && one.text.is_some() && (100.0..300.0).contains(&top)
    });
    let [left, top, _, _] = words.expect("words of the conversation").rect;
    runtime.pointer_move(left + 6.0, top + 6.0);
    runtime.pointer_down(left + 6.0, top + 6.0);
    runtime.pointer_up(left + 6.0, top + 6.0);
    settle(&mut runtime);
    assert!(!writing(&runtime));
    escape(&mut runtime);
    assert_eq!(stops(&runtime), 1);
}

/// "Send first queued message" is also what sends the words in the field, off a Mac.
#[test]
fn a_send_for_a_thread_that_went_sends_no_other_queued_message() {
    let mut runtime = beside_a_running_turn();
    let steer = |runtime: &mut Runtime<App>| {
        for shift in [false, true] {
            let mods = Mods {
                ctrl: true,
                shift,
                cmd: !cfg!(target_os = "macos"),
                logo: false,
                ..Mods::default()
            };
            let key = Key::Enter;
            runtime.key(KeyEvent { key, mods });
            settle(runtime);
        }
    };
    let queued = |runtime: &Runtime<App>| {
        let sends = actions(runtime).iter();
        sends
            .filter(|action| matches!(action, Action::Queued { .. }))
            .count()
    };
    assert!(
        !main_of(&runtime)
            .thread()
            .expect("a thread")
            .queued
            .is_empty()
    );
    steer(&mut runtime);
    assert_eq!(queued(&runtime), 0);
    runtime.click("message");
    settle(&mut runtime);
    steer(&mut runtime);
    assert_ne!(queued(&runtime), 0);
}
