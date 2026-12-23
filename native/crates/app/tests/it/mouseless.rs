//! What the agent did can be read without a mouse: the folds, "Show more" of a command, the shelf
//! heads and "Projects" are reached by Tab, and a mouse press on them is as it was.

use rune::{Key, PhysicalKeyCode, Runtime};
use talia_native::app::App;

use crate::held_keys::{has_the_keyboard, stroke, tab_to};
use crate::machines::draft;
use crate::{SIZE, enter_text, scene, scene_in, settle};

const PRESSES: [PhysicalKeyCode; 2] = [PhysicalKeyCode::Enter, PhysicalKeyCode::Space];

/// High enough that nothing of a scene is scrolled away: a mouse can press what the keys press.
fn whole(name: &str) -> Runtime<App> {
    scene_in(name, (SIZE.0, 2000.0), || talia_native::scenes::NOW)
}

/// Where the control with the keyboard is, how high, and whether it is open.
fn focused(runtime: &Runtime<App>) -> (String, f32, Option<bool>) {
    let elements = runtime.elements();
    let one = elements.iter().find(|element| element.focused);
    let one = one.expect("a control with the keyboard");
    (one.path.clone(), one.rect[1], one.expanded)
}

/// How high the control at `path` is once the mouse has pressed it. A head at the bottom of the
/// sidebar goes up as its shelf opens, and a command's sign goes down as the command grows.
fn after_a_mouse_press(name: &str, key: &str, path: &str) -> f32 {
    let mut runtime = whole(name);
    tab_to(&mut runtime, key);
    // By its path: a scene has several folds, and the key alone names the first of them.
    assert_eq!(focused(&runtime).0, path);
    runtime.click(path);
    settle(&mut runtime);
    let elements = runtime.elements();
    let one = elements.iter().find(|element| element.path == path);
    one.expect("the pressed control").rect[1]
}

fn hold(runtime: &mut Runtime<App>, code: PhysicalKeyCode) {
    for _ in 0..5 {
        stroke(runtime, code, true);
    }
}

#[test]
fn a_fold_is_opened_by_return_and_space_once_and_keeps_the_keyboard_where_it_is() {
    for (name, key) in [
        ("turn-fold", "fold"),
        ("turn-fold", "history"),
        ("environments", "fold"),
        ("environments", "Settled"),
        ("output", "more-command"),
    ] {
        for code in PRESSES {
            let mut runtime = whole(name);
            tab_to(&mut runtime, key);
            let (path, _, open) = focused(&runtime);
            let was = open.unwrap_or_else(|| panic!("{name} {key} does not say if it is open"));
            stroke(&mut runtime, code, false);
            hold(&mut runtime, code);
            let now = focused(&runtime);
            assert_eq!(now.0, path, "{name} {key} {code:?}");
            assert_eq!(now.2, Some(!was), "{name} {key} {code:?}");
            let top = after_a_mouse_press(name, key, &path);
            assert!((now.1 - top).abs() < 0.5, "{name} {key}: {top} {}", now.1);
            stroke(&mut runtime, code, false);
            assert_eq!(focused(&runtime).2, Some(was), "{name} {key} {code:?}");
        }
    }
}

#[test]
fn projects_opens_by_return_and_space_and_escape_brings_the_keyboard_back() {
    for code in PRESSES {
        let mut runtime = scene("environments");
        tab_to(&mut runtime, "project-list");
        stroke(&mut runtime, code, false);
        hold(&mut runtime, code);
        assert!(runtime.find("project-list-menu").is_some(), "{code:?}");
        runtime.key(Key::Escape.into());
        settle(&mut runtime);
        assert!(runtime.find("project-list-menu").is_none());
        assert!(has_the_keyboard(&runtime, "project-list"), "{code:?}");
    }
}

/// A press of the mouse takes the caret from the message field there, as it did before the keys
/// reached these: the half-written words stay, and what is typed next goes nowhere.
#[test]
fn a_mouse_press_on_them_does_with_the_caret_what_it_did_before() {
    for (name, key) in [
        ("turn-fold", "fold"),
        ("turn-fold", "history"),
        ("environments", "fold"),
        ("environments", "Settled"),
        ("environments", "project-list"),
        ("output", "more-command"),
        ("offline-banner", "retry"),
    ] {
        let mut runtime = whole(name);
        runtime.click("message");
        enter_text(&mut runtime, "half");
        runtime.click(key);
        settle(&mut runtime);
        enter_text(&mut runtime, "way");
        assert_eq!(draft(&runtime), "half", "{name} {key}");
    }
}

#[test]
fn a_control_that_has_the_keyboard_is_in_sight() {
    let mut away = Vec::new();
    for (name, key) in [
        ("turn-fold", "fold"),
        ("turn-fold", "history"),
        ("environments", "fold"),
        ("environments", "Settled"),
        ("output", "more-command"),
    ] {
        let mut runtime = scene(name);
        tab_to(&mut runtime, key);
        let (path, top, _) = focused(&runtime);
        if !(0.0..SIZE.1).contains(&top) {
            away.push(format!("{name} {key}: {top} {path}"));
        }
    }
    assert!(away.is_empty(), "{away:#?}");
}
