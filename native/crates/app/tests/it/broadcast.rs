//! Broadcast mode: what looks secret is painted over, and nothing else changes.

use rune::{Runtime, clipboard};
use serde_json::json;
use talia_native::app::App;
use talia_native::scenes;

use std::fs;
use std::path::Path;

use crate::sign_in::click;
use crate::wake_keys::sources;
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

/// What builds a part of the screen after `lib.rs` has walked it, so the walk
/// does not reach it, and what gives it to the walk.
const LATE: [(&[&str], &[&str], &str); 3] = [
    (
        &[
            ".virtual_rows(",
            "memo(",
            "memo_with_hash(",
            "memo_unverified(",
        ],
        &["broadcast_view::rows(", "broadcast_view::shown("],
        "wrap the builder of rows in `broadcast_view::rows`, and what a `memo` builds in \
         `broadcast_view::shown`, with `broadcast_view::on` in what the memo depends on",
    ),
    (
        &["DiffView::new("],
        &["broadcast_view::line("],
        "give the list `.text_highlights` with `broadcast_view::line` of the line's text",
    ),
    (
        &["Markdown::new(", "tables::markdown("],
        &["typeset(", "broadcast_view::written("],
        "pass the Markdown through `Look::typeset`, which keeps its blocks out of memos while the \
         switch is on",
    ),
];

/// The files that may have more of the first than of the second, how often, and why.
const KNOWN: &[(&str, usize, &str)] = &[
    (
        "broadcast_view.rs",
        2,
        "`has_memo`, which asks and builds nothing, and `kept`, which has none while the switch is on",
    ),
    (
        "tables.rs",
        2,
        "`markdown`, whose callers typeset what it builds",
    ),
];

/// Broadcast mode paints over what is drawn, and a row that is built later is
/// painted over only where its builder says so. The sources are read, so that a
/// new list cannot forget it.
#[test]
fn every_list_that_is_built_later_is_painted_over_too() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        // A call can be on several lines.
        let text: String = text.split_whitespace().collect();
        let count = |of: &[&str]| -> usize { of.iter().map(|one| text.matches(one).count()).sum() };
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        let known = KNOWN.iter().find(|(file, ..)| *file == name);
        let known = known.map_or(0, |(_, count, _)| *count);
        for (late, masked, write) in LATE {
            let more = count(late).saturating_sub(count(masked));
            if more > known {
                wrong.push(format!("{name}: {more} not painted over: {write}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{wrong:#?}\nor say in KNOWN why the file needs none"
    );
}
