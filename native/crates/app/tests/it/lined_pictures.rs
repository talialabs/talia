//! Pictures in a table, in a list and in a line of text. Row 6 of the behaviours that are checked
//! on every version, as a table: every place in an answer, with every source.

use rune::{Runtime, clipboard};
use talia_native::app::App;
use talia_native::viewer_scenes::saying;

use crate::keyboard::letter;
use crate::window::main_of;
use crate::{scene, settle};

/// Where a picture can stand; `{}` is the picture, and how wide it may be there.
const PLACES: &[(&str, &str, f32)] = &[
    ("a cell", "| a | b |\n|---|---|\n| {} | lit |", 361.0),
    (
        "a cell with words",
        "| a | b |\n|---|---|\n| see {} | lit |",
        361.0,
    ),
    (
        "one of many columns",
        "| a | b | c | d | e | f |\n|---|---|---|---|---|---|\n| {} | b | c | d | e | f |",
        131.0,
    ),
    (
        "a table's head",
        "| {} | b |\n|---|---|\n| dark | lit |",
        361.0,
    ),
    ("a line of a list", "- first\n- {}\n", 481.0),
    (
        "a line of a list with words",
        "- first\n- see {} here\n",
        481.0,
    ),
    ("a numbered line", "1. see {}\n", 481.0),
    ("a line of text", "It is {} there.", 481.0),
    ("a paragraph of its own", "First.\n\n{}\n\nThen.", 481.0),
    ("a heading", "## See {}", 481.0),
    ("bold words", "It is **{}** there.", 481.0),
    ("a quote", "> see {}", 481.0),
];

/// Of a size of its own, large and small, from the project, from the disk and from the web.
const SOURCES: &[(&str, &str)] = &[
    ("in the project", "charts/curves.png"),
    ("a small one", "signs/lamp.png"),
    (
        "a path of the machine",
        "/work/lighthouse/charts/curves.png",
    ),
    ("the web", "https://pictures.invalid/harbour.png"),
];

fn saying_it(words: &str) -> Runtime<App> {
    let mut runtime = scene("tools");
    saying(&mut runtime.state, false, words);
    settle(&mut runtime);
    runtime
}

/// The pictures that are drawn, each with what it is called and where it is.
fn drawn(runtime: &Runtime<App>, role: &str, called: &str) -> Vec<(String, [f32; 4])> {
    let elements = runtime.elements().into_iter();
    elements
        .filter(|one| one.key.as_deref() == Some("picture") && one.role == role)
        .filter(|one| one.accessible_name.as_deref() == Some(called))
        .map(|one| (one.path.to_string(), one.rect))
        .collect()
}

/// They are decoded on a thread of their own, which in a scene wakes nothing.
fn wait(runtime: &mut Runtime<App>, there: impl Fn(&Runtime<App>) -> bool) -> bool {
    let start = std::time::Instant::now();
    while !there(runtime) {
        if start.elapsed().as_secs() > 5 {
            return false;
        }
        std::thread::yield_now();
        runtime.update(|_, _| ());
        settle(runtime);
    }
    true
}

#[test]
fn a_picture_is_drawn_wherever_an_answer_has_it_and_opens() {
    let mut wrong = Vec::new();
    for (place, words, widest) in PLACES {
        for (kind, source) in SOURCES {
            let line = format!("{kind}, in {place}");
            let mut runtime = saying_it(&words.replace("{}", &format!("![The one]({source})")));
            if !wait(&mut runtime, |runtime| {
                !drawn(runtime, "button", "Preview The one").is_empty()
            }) {
                wrong.push(format!("{line}: not drawn"));
                continue;
            }
            let found = drawn(&runtime, "button", "Preview The one");
            let (path, [_, _, width, height]) = &found[0];
            if found.len() != 1 || *width < 15.0 || *height < 15.0 || width > widest {
                wrong.push(format!("{line}: {found:?}"));
            }
            runtime.click(path);
            settle(&mut runtime);
            let shown = main_of(&runtime).viewer().map(|viewer| viewer.at);
            if shown != Some(0) {
                wrong.push(format!("{line}: opens {shown:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn one_that_is_not_to_be_had_shows_its_words() {
    let mut wrong = Vec::new();
    for (place, words, _) in PLACES {
        let mut runtime = saying_it(&words.replace("{}", "![The lost one](charts/gone.png)"));
        settle(&mut runtime);
        let nodes = runtime.accessibility_tree().nodes;
        let said = nodes.iter().any(|(_, node)| {
            let words = node.value().or(node.label());
            words.is_some_and(|words| words.contains("The lost one"))
        });
        if !said || !drawn(&runtime, "button", "Preview The lost one").is_empty() {
            wrong.push(*place);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn several_in_one_table_are_each_their_own() {
    let mut runtime = saying_it(
        "| a | b |\n|---|---|\n| ![One](charts/one.png) | ![Two](charts/two.png) |\n\
         | ![Lost](charts/gone.png) | ![Four](https://pictures.invalid/harbour.png) |",
    );
    let names = ["Preview One", "Preview Two", "Preview Four"];
    assert!(wait(&mut runtime, |runtime| {
        { names.iter() }.all(|name| !drawn(runtime, "button", name).is_empty())
    }));
    for (at, name) in names.into_iter().enumerate() {
        let (path, _) = drawn(&runtime, "button", name).remove(0);
        runtime.click(&path);
        settle(&mut runtime);
        let viewer = main_of(&runtime).viewer().expect("a viewer");
        let shown = viewer.entries[viewer.at].name.clone();
        assert_eq!(shown, ["one.png", "two.png", "harbour.png"][at]);
        runtime.click("close-preview");
        settle(&mut runtime);
    }
}

#[test]
fn in_a_link_a_picture_is_what_the_link_shows() {
    let words =
        "| a | b |\n|---|---|\n| [![The one](charts/curves.png)](https://example.invalid/) | b |";
    let mut runtime = saying_it(words);
    assert!(wait(&mut runtime, |runtime| {
        !drawn(runtime, "link", "The one").is_empty()
    }));
    let (path, _) = drawn(&runtime, "link", "The one").remove(0);
    runtime.click(&path);
    settle(&mut runtime);
    assert!(main_of(&runtime).viewer().is_none());
}

/// What is copied has the picture's words, and nothing of what marks them.
#[test]
fn what_marks_a_picture_is_not_copied() {
    let mut runtime = saying_it("It is ![lamp](signs/lamp.png) there.");
    assert!(wait(&mut runtime, |runtime| {
        !drawn(runtime, "button", "Preview lamp").is_empty()
    }));
    let [x, y, _, height] = drawn(&runtime, "button", "Preview lamp").remove(0).1;
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let middle = y + height / 2.0;
    // From before its first word to past its last.
    runtime.pointer_down(x - 60.0, middle);
    runtime.pointer_move(x + 200.0, middle);
    runtime.pointer_up(x + 200.0, middle);
    settle(&mut runtime);
    letter(&mut runtime, 'c');
    let copied = board.text().expect("something was copied").to_string();
    assert_eq!(copied.trim(), "It is lamp there.");
}
