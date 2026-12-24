//! Escape while a turn runs and find or the buttons over a selection are open: it closes them, and
//! the turn goes on (the web app's `handleEscape` and `selectionActions.ts`).

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;

use crate::escape::run_a_turn;
use crate::forks::side_faults::{ASIDE, open_aside};
use crate::navigate::command;
use crate::window::{main_of, stops_of};
use crate::{FRAME, scene, settle};

fn there(runtime: &Runtime<App>, key: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| !one.exiting && one.key.as_deref() == Some(key))
}

fn finds(runtime: &Runtime<App>) -> bool {
    there(runtime, "thread-find")
}

/// The path of what has the keyboard, or nothing.
fn held(runtime: &Runtime<App>) -> String {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused)
        .map_or_else(String::new, |one| one.path)
}

fn focus(runtime: &mut Runtime<App>, key: &str) {
    let key = key.to_owned();
    runtime.update(move |_, tx| {
        if key.is_empty() {
            tx.blur()
        } else {
            tx.focus(&*key, true)
        }
    });
    settle(runtime);
}

fn escape(runtime: &mut Runtime<App>) {
    runtime.key(KeyEvent::from(Key::Escape));
    settle(runtime);
}

fn stops(runtime: &Runtime<App>) -> usize {
    let thread = main_of(runtime).thread_id().expect("a thread").to_owned();
    stops_of(runtime, &thread).len()
}

/// A long thread whose turn runs, with find open.
fn finding() -> Runtime<App> {
    let mut runtime = scene("turns");
    assert!(run_a_turn(&mut runtime));
    runtime.key(command('f'));
    settle(&mut runtime);
    assert!(finds(&runtime));
    runtime
}

#[test]
fn escape_closes_find_and_the_turn_goes_on() {
    let all = ["thread-find-field", "", "message", "thread-find-close"];
    for at in all {
        let mut runtime = finding();
        focus(&mut runtime, at);
        let before = held(&runtime);
        assert_eq!(before.is_empty(), at.is_empty(), "{at}: {before}");
        escape(&mut runtime);
        assert!(!finds(&runtime), "{at}: closed");
        assert_eq!(stops(&runtime), 0, "{at}: the turn goes on");
        // From the bar the keyboard goes to the message field, else it stays.
        if at.starts_with("thread-find") {
            assert!(held(&runtime).contains("message"), "{}", held(&runtime));
        } else {
            assert_eq!(held(&runtime), before, "{at}");
        }
        escape(&mut runtime);
        assert_eq!(stops(&runtime), 1, "{at}: nothing is open any more");
    }
}

/// A list over the window goes before find does.
#[test]
fn escape_closes_a_list_before_find() {
    let mut runtime = finding();
    let before = runtime.elements().len();
    runtime.click("model");
    settle(&mut runtime);
    assert!(runtime.elements().len() > before, "the list is open");
    escape(&mut runtime);
    assert!(finds(&runtime));
    escape(&mut runtime);
    assert!(!finds(&runtime));
    assert_eq!(stops(&runtime), 0);
}

/// Escape in a side chat is the side chat's: the conversation beside it keeps its find.
#[test]
fn escape_in_a_side_chat_leaves_the_find_of_the_conversation() {
    let mut runtime = finding();
    open_aside(&mut runtime);
    assert!(finds(&runtime));
    focus(&mut runtime, &format!("side-field-{ASIDE}"));
    assert_eq!(main_of(&runtime).side_has_keyboard(), Some(ASIDE));
    escape(&mut runtime);
    assert!(finds(&runtime), "not the conversation's");
    focus(&mut runtime, "message");
    let before = stops(&runtime);
    escape(&mut runtime);
    assert!(!finds(&runtime));
    assert_eq!(stops(&runtime), before);
}

/// Of two panes only the one with the keyboard closes its find.
#[test]
fn escape_closes_the_find_of_the_pane_with_the_keyboard() {
    let mut runtime = scene("turns");
    let mods = command('f').mods;
    runtime.key(KeyEvent {
        key: Key::Command('\\'),
        mods,
    });
    settle(&mut runtime);
    let [left, right] = main_of(&runtime).panes()[..] else {
        panic!("two panes");
    };
    let press = |runtime: &mut Runtime<App>, pane, key: &str| {
        let place = main_of(runtime).pane_ref(pane).expect("a pane").place();
        let inside = format!("pane:{place}/");
        let all = runtime.elements();
        let one = { all.iter() }
            .find(|one| one.key.as_deref() == Some(key) && one.path.contains(&inside));
        let path = one.map(|one| one.path.clone());
        if let Some(path) = &path {
            runtime.click(path);
            settle(runtime);
        }
        path.is_some()
    };
    let open = |runtime: &Runtime<App>, pane| {
        let find = |pane: &talia_native::app::Main| pane.navigate.find.is_some();
        main_of(runtime).with_pane(pane, find) == Some(true)
    };
    // Both have find open, and the keyboard is on the left.
    for pane in [right, left] {
        assert!(press(&mut runtime, pane, "message"));
        runtime.key(command('f'));
        settle(&mut runtime);
    }
    assert!(press(&mut runtime, left, "message"));
    assert!(open(&runtime, left) && open(&runtime, right));
    escape(&mut runtime);
    assert!(!open(&runtime, left) && open(&runtime, right));
    escape(&mut runtime);
    assert!(open(&runtime, right), "it is not the left pane's");
    assert!(press(&mut runtime, right, "message"));
    escape(&mut runtime);
    assert!(!open(&runtime, right));
}

#[test]
fn escape_closes_the_buttons_over_a_selection_and_nothing_else() {
    for at in ["", "message", "cite"] {
        let mut runtime = scene("cite");
        assert!(run_a_turn(&mut runtime));
        if at == "message" {
            focus(&mut runtime, at);
        }
        runtime.update(|_, tx| tx.select_all_text("text:source"));
        for _ in 0..3 {
            runtime.frame(FRAME);
        }
        settle(&mut runtime);
        if at == "cite" {
            focus(&mut runtime, at);
        }
        assert!(there(&runtime, "cite-toolbar"), "{at}");
        let selected = runtime.selected_text();
        assert!(selected.is_some());
        escape(&mut runtime);
        assert!(!there(&runtime, "cite-toolbar"), "{at}: gone");
        assert_eq!(stops(&runtime), 0, "{at}: the turn goes on");
        assert_eq!(runtime.selected_text(), selected, "{at}: still selected");
        assert!(
            main_of(&runtime).draft_words().is_empty(),
            "{at}: not cited"
        );
        escape(&mut runtime);
        assert_eq!(stops(&runtime), 1, "{at}: nothing is open any more");
    }
}

/// The buttons over a selection go before find does.
#[test]
fn escape_closes_the_buttons_over_a_selection_before_find() {
    let mut runtime = finding();
    runtime.update(|_, tx| tx.select_all_text("text:answer-39"));
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    assert!(there(&runtime, "cite-toolbar"));
    escape(&mut runtime);
    assert!(!there(&runtime, "cite-toolbar") && finds(&runtime));
    escape(&mut runtime);
    assert!(!finds(&runtime));
    assert_eq!(stops(&runtime), 0);
}
