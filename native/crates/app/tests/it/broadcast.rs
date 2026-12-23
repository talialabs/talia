//! Broadcast mode: what looks secret is painted over, and nothing else changes.

use rune::{Runtime, clipboard};
use serde_json::json;
use talia_native::app::App;

use crate::{scene, settle};

/// The words of the message of the scene, as they were sent.
const ASKED: &str = "Mail name@example.com when the server at 192.0.2.7 is up. Its key is \
sk-xxxxxxxxxxxxxxxx and it costs $12.50 a month.";

/// What is painted over, and under which element.
fn painted(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let elements = runtime.elements().into_iter();
    elements
        .filter(|one| one.role == "mark" && one.key.as_deref() == Some("masked"))
        .map(|one| (one.path, one.label.unwrap_or_default()))
        .collect()
}

#[test]
fn what_looks_secret_is_painted_over_while_the_switch_is_on() {
    assert_eq!(painted(&scene("broadcast-off")), []);
    let marks = painted(&scene("broadcast"));
    let under = |place: &str, words: &str| {
        let found = |(path, said): &(String, String)| path.contains(place) && said == words;
        assert!(
            marks.iter().any(found),
            "{words} is not masked under {place}: {marks:#?}"
        );
    };
    // The message and its answer, the sidebar, the message field.
    for words in [
        "name@example.com",
        "192.0.2.7",
        "sk-xxxxxxxxxxxxxxxx",
        "$12.50",
    ] {
        under("rows/", words);
    }
    under("sidebar", "name@example.com");
    under("composer", "name@example.com");
    // The web app draws its terminal on a canvas, which is not masked.
    assert!(!marks.iter().any(|(path, _)| path.contains("screen:term-1")));
}

#[test]
fn the_switch_takes_hold_of_what_is_already_drawn() {
    let mut runtime = scene("broadcast-off");
    let mut switch = |runtime: &mut Runtime<App>, on: bool| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("a window");
            main.keep_preference("broadcastMode", json!(on));
        });
        settle(runtime);
        painted(runtime)
    };
    let marks = switch(&mut runtime, true);
    for place in ["rows/", "sidebar", "composer"] {
        let under = marks.iter().any(|(path, _)| path.contains(place));
        assert!(under, "{place} is not masked: {marks:#?}");
    }
    assert_eq!(switch(&mut runtime, false), []);
}

#[test]
fn a_message_that_is_painted_over_is_copied_and_read_as_it_is() {
    let mut runtime = scene("broadcast");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let copy = { runtime.elements().into_iter() }
        .find(|one| {
            one.label.as_deref() == Some("Copy message") && one.path.contains("sent/buttons/")
        })
        .expect("the copy button of the message");
    runtime.click(&copy.path);
    settle(&mut runtime);
    assert_eq!(board.text().expect("a copy").to_string(), ASKED);
    let words = runtime.accessibility_tree().nodes;
    assert!(words.iter().any(|(_, node)| {
        node.value()
            .or(node.label())
            .is_some_and(|words| words.contains("name@example.com"))
    }));
}
