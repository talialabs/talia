//! Escape in a message field: with words in it, or with a queued message being edited in it, it
//! does nothing, and it never takes the keyboard away. Only in an empty field it stops the turn
//! (`thread.stop` in `packages/shared/src/keybindings.ts`, `composerShortcutEmpty`).

use rune::{Key, KeyEvent, Runtime};
use talia_native::SIZE;
use talia_native::app::App;

use crate::escape::run_a_turn;
use crate::forks::side_faults::{ASIDE, open_aside};
use crate::panes::{both, press};
use crate::window::{main_of, stops_of};
use crate::{enter_text, scene, scene_in, settle};

fn escape(runtime: &mut Runtime<App>, times: usize) {
    for _ in 0..times {
        runtime.key(KeyEvent::from(Key::Escape));
        settle(runtime);
    }
}

fn focus(runtime: &mut Runtime<App>, key: &str) {
    let key = key.to_owned();
    runtime.update(move |_, tx| tx.focus(&*key, true));
    settle(runtime);
}

fn words(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft.text.clone()
}

fn write(runtime: &mut Runtime<App>, words: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        main.draft.replace_text("");
    });
    settle(runtime);
    focus(runtime, "message");
    enter_text(runtime, words);
}

/// A running turn, and nothing in the message field, which has the keyboard.
fn running(name: &str) -> (Runtime<App>, String) {
    let mut runtime = scene(name);
    assert!(run_a_turn(&mut runtime), "{name}: no turn");
    write(&mut runtime, "");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    (runtime, thread)
}

#[test]
fn escape_with_words_in_the_field_stops_nothing_and_loses_nothing() {
    for times in [1, 2, 5] {
        let (mut runtime, thread) = running("queue");
        enter_text(&mut runtime, "ab");
        escape(&mut runtime, times);
        assert_eq!(stops_of(&runtime, &thread).len(), 0, "{times}");
        enter_text(&mut runtime, "c");
        assert_eq!(words(&runtime), "abc", "{times}");
    }
}

#[test]
fn escape_in_an_empty_field_stops_the_turn_and_the_field_keeps_the_keyboard() {
    // The web app does not count spaces and empty lines.
    for typed in ["", "  "] {
        let (mut runtime, thread) = running("queue");
        enter_text(&mut runtime, typed);
        escape(&mut runtime, 1);
        assert_eq!(stops_of(&runtime, &thread).len(), 1, "{typed:?}");
        escape(&mut runtime, 1);
        assert_eq!(stops_of(&runtime, &thread).len(), 1, "{typed:?}: once");
        enter_text(&mut runtime, "a");
        assert_eq!(words(&runtime), format!("{typed}a"));
    }
}

#[test]
fn escape_where_no_turn_runs_leaves_the_field_alone() {
    // A thread at rest, and a new one.
    for new in [false, true] {
        let mut runtime = scene("tools");
        if new {
            runtime.click("new-thread");
            crate::take_the_current(&mut runtime);
            assert!(main_of(&runtime).new_draft().is_some());
        }
        write(&mut runtime, "");
        for letter in ["a", "b"] {
            escape(&mut runtime, 2);
            enter_text(&mut runtime, letter);
        }
        assert_eq!(words(&runtime), "ab", "new: {new}");
    }
}

#[test]
fn escape_while_a_queued_message_is_edited_keeps_the_edit_and_its_words() {
    let (mut runtime, thread) = running("queue-edit");
    // The field was emptied, and Escape is still not for the turn.
    escape(&mut runtime, 2);
    assert_eq!(main_of(&runtime).editing_queued(), Some("r3"));
    enter_text(&mut runtime, "ab");
    escape(&mut runtime, 2);
    enter_text(&mut runtime, "c");
    assert_eq!(main_of(&runtime).editing_queued(), Some("r3"));
    assert_eq!(words(&runtime), "abc");
    assert_eq!(stops_of(&runtime, &thread).len(), 0);
    runtime.click("cancel-edit");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).editing_queued(), None);
    assert_ne!(words(&runtime), "abc");
}

/// Of two threads beside each other each has its own field.
#[test]
fn escape_with_words_in_one_pane_stops_neither_turn() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    for pane in [left, right] {
        press(&mut runtime, pane, "message");
        assert!(run_a_turn(&mut runtime));
        // The press has put the caret into this pane's field: both have the same name.
        enter_text(&mut runtime, "ab");
        let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
        escape(&mut runtime, 2);
        enter_text(&mut runtime, "c");
        assert_eq!(words(&runtime), "abc", "{thread}");
        assert_eq!(stops_of(&runtime, &thread).len(), 0, "{thread}");
    }
}

fn aside(runtime: &Runtime<App>) -> String {
    let chat = main_of(runtime).side_chat(ASIDE).expect("the side chat");
    chat.field.text.clone()
}

/// As in the thread: once, and only with nothing in the field. In the web app a side chat has no
/// `thread.stop`.
#[test]
fn escape_in_a_side_chat_stops_its_own_turn_and_its_field_keeps_the_keyboard() {
    for (typed, own) in [("", 1), ("ab", 0)] {
        let (mut runtime, thread) = running("queue");
        open_aside(&mut runtime);
        focus(&mut runtime, &format!("side-field-{ASIDE}"));
        enter_text(&mut runtime, typed);
        escape(&mut runtime, 5);
        assert_eq!(stops_of(&runtime, &thread).len(), 0, "{typed:?}");
        assert_eq!(stops_of(&runtime, ASIDE).len(), own, "{typed:?}: its own");
        enter_text(&mut runtime, "c");
        assert_eq!(aside(&runtime), format!("{typed}c"));
        assert_eq!(words(&runtime), "");
    }
}

/// With the keyboard on a button of the side chat too, and with a second thread in the window.
#[test]
fn escape_in_a_side_chat_stops_no_turn_of_another_pane() {
    let mut runtime = scene_in("beside-streaming", (1_900.0, 900.0), || {
        talia_native::scenes::NOW
    });
    assert!(run_a_turn(&mut runtime));
    open_aside(&mut runtime);
    focus(&mut runtime, "side-model");
    assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));
    escape(&mut runtime, 2);
    let stops = ["t1", "t3", ASIDE].map(|thread| stops_of(&runtime, thread).len());
    assert_eq!(stops, [0, 0, 1]);
}

/// Up to 980 points the panel is a sheet, which Escape closes also from its field.
#[test]
fn escape_in_a_side_chat_that_lies_over_the_window_closes_it() {
    let mut runtime = scene_in("queue", (900.0, SIZE.1), || talia_native::scenes::NOW);
    assert!(run_a_turn(&mut runtime));
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    open_aside(&mut runtime);
    let field = format!("side-field-{ASIDE}");
    focus(&mut runtime, &field);
    enter_text(&mut runtime, "ab");
    escape(&mut runtime, 1);
    assert!(runtime.find(field.as_str()).is_none(), "it is closed");
    assert_eq!(stops_of(&runtime, &thread).len(), 0);
    assert_eq!(stops_of(&runtime, ASIDE).len(), 0);
}

#[test]
fn escape_makes_one_caret_of_several() {
    let (mut runtime, thread) = running("queue");
    enter_text(&mut runtime, "ab");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        assert!(main.draft.add_caret(0));
    });
    settle(&mut runtime);
    escape(&mut runtime, 1);
    assert!(!main_of(&runtime).draft.has_extra_carets());
    enter_text(&mut runtime, "c");
    assert_eq!(words(&runtime), "abc");
    assert_eq!(stops_of(&runtime, &thread).len(), 0);
}
