//! Broadcast mode: what looks secret is painted over, and nothing else changes.

use rune::{Runtime, clipboard};
use serde_json::json;
use talia_native::app::App;
use talia_native::scenes;

use crate::sign_in::click;
use crate::{enter_text, scene, scene_in, settle};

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
    // The answer's list, table, code block and diff.
    for words in [
        "ops@example.com",
        "198.51.100.4",
        "203.0.113.9",
        "203.0.113.10",
    ] {
        under("rows/", words);
    }
    under("sidebar", "name@example.com");
    under("composer", "name@example.com");
    // The web app draws its terminal on a canvas, which is not masked.
    assert!(!marks.iter().any(|(path, _)| path.contains("screen:term-1")));
}

/// The line of a step is there twice, at rest and with its time under the pointer.
#[test]
fn a_step_in_the_room_of_its_group_is_painted_over() {
    let marks = painted(&scene("broadcast-steps"));
    for line in ["/work/rest/", "/work/hovered/"] {
        let found = |(path, said): &(String, String)| {
            path.contains("/step-0/") && path.contains(line) && said == "192.0.2.7"
        };
        assert!(marks.iter().any(found), "{line} is not masked: {marks:#?}");
    }
}

#[test]
fn a_comment_between_the_lines_of_a_file_is_painted_over() {
    // One comment is there, and the box of the next is open.
    let mut runtime = scene("file-comments");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a window");
        main.keep_preference("broadcastMode", json!(true));
    });
    settle(&mut runtime);
    let is_masked = |runtime: &Runtime<App>, words: &str| {
        let marks = painted(runtime);
        let beside = |path: &str| !path.contains("composer");
        marks
            .iter()
            .any(|(path, said)| beside(path) && said.contains(words))
    };
    click(&mut runtime, "diff-comment");
    enter_text(&mut runtime, "Ask new@example.com");
    assert!(is_masked(&runtime, "new@example.com"), "in the field");
    click(&mut runtime, "comment-done");
    assert!(is_masked(&runtime, "new@example.com"), "on the card");
}

#[test]
fn a_notebook_is_painted_over_in_its_cells_and_outputs() {
    let mut runtime = scene("file-notebook");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a window");
        main.keep_preference("broadcastMode", json!(true));
    });
    settle(&mut runtime);
    let marks = painted(&runtime);
    // A Markdown cell, a code cell, a text output and an error.
    for words in [
        "tide@example.com",
        "192.0.2.7",
        "out@example.com",
        "198.51.100.4",
    ] {
        let found = |(path, said): &(String, String)| path.contains("notebook") && said == words;
        assert!(marks.iter().any(found), "{words} is not masked: {marks:#?}");
    }
}

#[test]
fn the_switch_takes_hold_of_what_is_already_drawn() {
    let mut runtime = scene("broadcast-off");
    let switch = |runtime: &mut Runtime<App>, on: bool| {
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
    // Tall enough for the whole message to stand above its answer.
    let mut runtime = scene_in("broadcast", (1360.0, 1400.0), || scenes::NOW);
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

/// A row whose name is not shown says so: with nothing in its place it looks broken.
#[test]
fn what_is_not_shown_has_the_word_hidden_in_its_place() {
    let said = |runtime: &Runtime<App>| -> Vec<String> {
        let all = runtime.elements().into_iter();
        all.filter(|one| !one.inert && !one.exiting)
            .filter_map(|one| one.text)
            .collect()
    };
    let hidden = |said: &[String]| said.iter().filter(|one| *one == "Hidden").count();
    let mut runtime = scene("broadcast-access");
    let rows = |runtime: &Runtime<App>, key: &str| {
        let all = runtime.elements().into_iter();
        all.filter(|one| one.role == "group")
            .filter(|one| one.key.as_deref().is_some_and(|one| one.starts_with(key)))
            .count()
    };
    let rows = rows(&runtime, "link-") + rows(&runtime, "device-");
    assert!(rows > 2, "{rows}");
    let without = said(&runtime);
    assert!(hidden(&without) >= rows, "{without:?}");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference("broadcastMode", json!(false));
    });
    settle(&mut runtime);
    let with = said(&runtime);
    assert_eq!(hidden(&with), 0);
    assert!(with.len() > without.len());
}
