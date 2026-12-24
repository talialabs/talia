//! The marks under misspelled words: in which fields, and what of their text stays unmarked. The
//! system's checker is not asked here: a word is wrong when it says "wrnog".

use rune::{Ime, Key, KeyEvent, Runtime};
use talia_native::app::App;

use crate::window::main_of;
use crate::{scene, settle};

fn wrong(text: &str) -> Vec<(usize, usize)> {
    text.match_indices("wrnog")
        .map(|(at, word)| (at, at + word.len()))
        .collect()
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// What carries a mark, as a screen reader hears it, with its own rules for the word being typed.
fn marked(runtime: &Runtime<App>) -> Vec<String> {
    let tree = runtime.accessibility_tree();
    let wrong = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.is_spelling_error());
    wrong
        .filter_map(|(_, node)| node.value().map(str::to_owned))
        .collect()
}

#[test]
fn prose_is_marked_and_code_and_paths_are_not() {
    let _checker = rune::spell::with_test_misspelled(wrong);
    let mut runtime = scene("tools");
    runtime.click("message");
    typed(&mut runtime, "a wrnog word ");
    assert_eq!(marked(&runtime), ["wrnog"]);
    typed(&mut runtime, "in src/wrnog.rs and `wrnog it` and (wrnog) ");
    assert_eq!(marked(&runtime), ["wrnog", "wrnog"]);
    assert!(main_of(&runtime).draft.text.contains("src/wrnog.rs"));
}

/// The system would be given all of it at each key.
#[test]
fn a_very_long_draft_is_not_checked() {
    let _checker = rune::spell::with_test_misspelled(wrong);
    let mut runtime = scene("tools");
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Text("wrnog ".repeat(1_600))));
    settle(&mut runtime);
    assert!(!marked(&runtime).is_empty());
    runtime.key(KeyEvent::from(Key::Text("wrnog ".repeat(100))));
    settle(&mut runtime);
    assert!(main_of(&runtime).draft.text.len() > 10_000);
    assert!(marked(&runtime).is_empty());
}

/// An input method shows words that are none yet.
#[test]
fn nothing_is_marked_while_a_word_is_composed() {
    let _checker = rune::spell::with_test_misspelled(wrong);
    let mut runtime = scene("tools");
    runtime.click("message");
    typed(&mut runtime, "a wrnog word ");
    runtime.ime(Ime::Preedit("にほ".to_owned(), None, Vec::new()));
    settle(&mut runtime);
    assert!(marked(&runtime).is_empty(), "{:?}", marked(&runtime));
    runtime.ime(Ime::Commit("日本 ".to_owned()));
    settle(&mut runtime);
    assert_eq!(marked(&runtime), ["wrnog"]);
}

#[test]
fn the_fields_for_prose_are_checked_and_those_for_code_are_not() {
    let _checker = rune::spell::with_test_misspelled(wrong);
    for (name, field, checked) in [
        ("commit", "commit-message", true),
        ("scheduled-new", "task-form-title", true),
        ("scheduled-new", "task-form-prompt", true),
        ("issue", "issue-comment-field", true),
        ("actions-edit", "action-command", false),
    ] {
        let mut runtime = scene(name);
        if name == "issue" {
            // The button that opens the field.
            runtime.click("issue-comment");
            settle(&mut runtime);
        }
        runtime.click(field);
        typed(&mut runtime, " wrnog ");
        let written = runtime
            .accessibility_tree()
            .nodes
            .iter()
            .any(|(_, node)| node.value().is_some_and(|value| value.contains("wrnog")));
        assert!(written, "{name}: nothing was typed into {field}");
        assert_eq!(!marked(&runtime).is_empty(), checked, "{name}: {field}");
    }
}
