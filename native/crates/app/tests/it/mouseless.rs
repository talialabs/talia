//! What the agent did can be read without a mouse: the folds, "Show more" of a command, the shelf
//! heads and "Projects" are reached by Tab, and a mouse press on them is as it was.

use rune::{Key, KeyEvent, Mods, PhysicalKeyCode, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native_client::Action;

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
        assert!(runtime.find("scope-content").is_some(), "{code:?}");
        runtime.key(Key::Escape.into());
        settle(&mut runtime);
        assert!(runtime.find("scope-content").is_none());
        assert!(has_the_keyboard(&runtime, "project-list"), "{code:?}");
    }
}

#[test]
fn projects_opens_by_down_and_up_once_however_long_they_are_held() {
    for (key, code) in [
        (Key::Down, PhysicalKeyCode::ArrowDown),
        (Key::Up, PhysicalKeyCode::ArrowUp),
    ] {
        let mut runtime = scene("environments");
        tab_to(&mut runtime, "project-list");
        // Held down since before: it opens nothing.
        hold(&mut runtime, code);
        assert!(runtime.find("scope-content").is_none(), "{code:?}");
        runtime.key(key.into());
        settle(&mut runtime);
        assert!(runtime.find("scope-content").is_some(), "{code:?}");
        runtime.key(Key::Escape.into());
        settle(&mut runtime);
        assert!(runtime.find("scope-content").is_none());
        assert!(has_the_keyboard(&runtime, "project-list"), "{code:?}");
    }
}

/// A press of the mouse takes the caret from the message field there, as it did before the keys
/// reached these: the half-written words stay, and what is typed next goes nowhere, as in the web
/// app, where the button has the keyboard then (`composerFocusRedirect.ts`).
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

/// Tabs until the keyboard is on a row of the sidebar that is not the open thread's.
fn tab_to_a_row(runtime: &mut Runtime<App>, row: &str) {
    for _ in 0..200 {
        stroke(runtime, PhysicalKeyCode::Tab, false);
        let elements = runtime.elements();
        let one = elements.iter().find(|element| element.focused);
        if one.is_some_and(|element| element.path.ends_with(row)) {
            return;
        }
    }
    panic!("Tab never reaches {row}");
}

fn menu_keys() -> [KeyEvent; 2] {
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    [
        KeyEvent::from(Key::ContextMenu),
        KeyEvent {
            key: Key::Function(10),
            mods: shift,
        },
    ]
}

#[test]
fn a_row_of_the_sidebar_gives_its_menu_to_the_menu_key_and_to_shift_f10() {
    for key in menu_keys() {
        let mut runtime = whole("tools");
        tab_to_a_row(&mut runtime, "t3/card");
        runtime.key(key.clone());
        settle(&mut runtime);
        for entry in ["Rename", "Archive", "Delete"] {
            let entry = format!("thread-menu-{entry}");
            assert!(runtime.find(&entry).is_some(), "no {entry} for {key:?}");
        }
        // Up from the first entry is the last: the menu has the keyboard.
        runtime.key(KeyEvent::from(Key::Up));
        settle(&mut runtime);
        assert!(focused(&runtime).0.ends_with("thread-menu-Delete"));
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(runtime.find("thread-menu-Delete").is_none());
    }
}

#[test]
fn a_draft_row_of_the_sidebar_gives_its_menu_to_the_menu_key() {
    for key in menu_keys() {
        let mut runtime = whole("drafts");
        let drafts = crate::window::main_of(&runtime).listed_drafts();
        let row = format!("draft-{}/card", drafts[0].id);
        tab_to_a_row(&mut runtime, &row);
        runtime.key(key.clone());
        settle(&mut runtime);
        assert!(runtime.find("draft-menu-discard").is_some(), "{key:?}");
    }
}

#[test]
fn return_on_a_row_of_the_sidebar_opens_its_thread() {
    for code in PRESSES {
        let mut runtime = whole("tools");
        assert_ne!(crate::window::main_of(&runtime).thread_id(), Some("t3"));
        tab_to_a_row(&mut runtime, "t3/card");
        stroke(&mut runtime, code, false);
        assert_eq!(crate::window::main_of(&runtime).thread_id(), Some("t3"));
    }
}

#[test]
fn f2_renames_the_row_of_the_sidebar_that_has_the_keyboard() {
    let mut runtime = whole("tools");
    tab_to_a_row(&mut runtime, "t3/card");
    runtime.key(KeyEvent::from(Key::Function(2)));
    settle(&mut runtime);
    let renaming = |runtime: &Runtime<App>| {
        let renaming = crate::window::main_of(runtime).renaming();
        renaming.map(|one| one.thread.clone())
    };
    assert_eq!(renaming(&runtime).as_deref(), Some("t3"));
    assert!(
        focused(&runtime).0.contains("/rename/"),
        "{:?}",
        focused(&runtime)
    );
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(renaming(&runtime), None);
}

#[test]
fn arrows_move_between_the_rows_of_the_file_tree_and_fold_its_folders() {
    let mut runtime = whole("project-files");
    let tree_row = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let one = elements.iter().find(|element| element.focused);
        one.filter(|element| element.role == "treeitem")
            // A key with a slash stands escaped in a path.
            .map(|element| element.path.replace("#!", "").replace("%2F", "/"))
    };
    for _ in 0..200 {
        stroke(&mut runtime, PhysicalKeyCode::Tab, false);
        if tree_row(&runtime).is_some() {
            break;
        }
    }
    let press = |runtime: &mut Runtime<App>, key: Key, at: &str| {
        runtime.key(KeyEvent::from(key.clone()));
        settle(runtime);
        let path = tree_row(runtime).unwrap_or_default();
        assert!(path.ends_with(at), "{key:?}: at {path:?}, not {at}");
    };
    press(&mut runtime, Key::Home, "/docs");
    press(&mut runtime, Key::Down, "/src");
    press(&mut runtime, Key::Down, "/src/signal");
    assert!(runtime.find("src/signal/horn.rs").is_none());
    press(&mut runtime, Key::Right, "/src/signal");
    assert_eq!(focused(&runtime).2, Some(true));
    crate::browse::answer(
        &mut runtime,
        "projects.listEntries",
        json!({"entries": [{"path": "src/signal/horn.rs", "kind": "file"}], "truncated": false}),
    );
    // From an open folder Right goes into it, and Left goes back out.
    runtime.key(KeyEvent::from(Key::Right));
    settle(&mut runtime);
    let inside = tree_row(&runtime).unwrap_or_default();
    assert!(inside.ends_with("/src/signal/horn.rs"), "{inside:?}");
    press(&mut runtime, Key::Left, "/src/signal");
    assert_eq!(focused(&runtime).2, Some(true));
    press(&mut runtime, Key::Left, "/src/signal");
    assert_eq!(focused(&runtime).2, Some(false));
    press(&mut runtime, Key::Left, "/src");
    press(&mut runtime, Key::End, "/README.md");
    // The tree is one stop of Tab.
    stroke(&mut runtime, PhysicalKeyCode::Tab, false);
    assert_eq!(tree_row(&runtime), None);
}

#[test]
fn a_list_of_the_changes_tab_that_the_keyboard_opens_is_worked_with_it() {
    let mut runtime = whole("panel");
    let press = |runtime: &mut Runtime<App>, key: Key| {
        runtime.key(KeyEvent::from(key));
        settle(runtime);
    };
    let at = |runtime: &Runtime<App>, key: &str| {
        let path = focused(runtime).0;
        assert!(path.ends_with(key), "at {path:?}, not {key}");
    };
    tab_to(&mut runtime, "diff-scope");
    press(&mut runtime, Key::Enter);
    at(&runtime, "scope:branch");
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("scope:uncommitted").is_none());
    at(&runtime, "diff-scope");
    press(&mut runtime, Key::Enter);
    press(&mut runtime, Key::End);
    at(&runtime, "scope:commits");
    press(&mut runtime, Key::Enter);
    at(&runtime, "commits:back");
    press(&mut runtime, Key::Enter);
    // At the one that is chosen, as in the web app.
    at(&runtime, "scope:branch");
    press(&mut runtime, Key::Up);
    at(&runtime, "scope:uncommitted");
    press(&mut runtime, Key::Enter);
    assert!(runtime.find("scope:branch").is_none());
    at(&runtime, "diff-scope");
}

#[test]
fn the_pin_and_the_settings_sign_of_a_project_line_are_reached_by_tab() {
    for code in PRESSES {
        for sign in ["pin:p1", "manage:p1"] {
            let mut runtime = whole("several");
            let main = runtime.state.main_mut().expect("the main screen");
            main.set_config(&json!({"environment":
                {"capabilities": {"projectOrganization": true}}}));
            settle(&mut runtime);
            runtime.click("project-list");
            settle(&mut runtime);
            tab_to(&mut runtime, sign);
            stroke(&mut runtime, code, false);
            let pinned = crate::window::actions(&runtime).iter().any(
                |one| matches!(one, Action::Call { call, .. } if call.method == "projects.mutate"),
            );
            assert_eq!(pinned, sign == "pin:p1", "{sign} {code:?}");
            assert_eq!(
                runtime.find("project-name").is_some(),
                sign == "manage:p1",
                "{sign} {code:?}"
            );
        }
    }
}
