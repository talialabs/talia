//! A key that is held, and a second press that comes at once, do not answer a question that was not
//! read. Rune presses nothing for a repeated key; what is left to the app is where the keyboard
//! is when the question is there.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native_client::thread::Kind;

use crate::appearance::click;
use crate::window::{actions, main_of};
use crate::{FRAME, SIZE, scene, scene_with, settle};

pub(crate) const SPACE: PhysicalKeyCode = PhysicalKeyCode::Space;
pub(crate) const ENTER: PhysicalKeyCode = PhysicalKeyCode::Enter;

/// One press as the machine sends it; `repeat` for the ones that come while the key is down.
pub(crate) fn stroke(runtime: &mut Runtime<App>, code: PhysicalKeyCode, repeat: bool) {
    hit(runtime, code, repeat);
    settle(runtime);
}

/// [`stroke`], with nothing waited for.
pub(crate) fn hit(runtime: &mut Runtime<App>, code: PhysicalKeyCode, repeat: bool) {
    let key = match code {
        SPACE => Key::Text(" ".into()),
        ENTER => Key::Enter,
        PhysicalKeyCode::ArrowDown => Key::Down,
        PhysicalKeyCode::ArrowUp => Key::Up,
        _ => Key::Tab,
    };
    let input = PhysicalInput::Key {
        key: code,
        mods: Mods::default(),
        pressed: true,
        repeat,
        text: None,
        consumed_mods: Mods::default(),
    };
    runtime.physical_key_input(input, KeyEvent::from(key), None);
    runtime.frame(FRAME);
}

pub(crate) fn has_the_keyboard(runtime: &Runtime<App>, key: &str) -> bool {
    let elements = runtime.elements();
    let focused = elements.iter().find(|element| element.focused);
    focused.is_some_and(|element| {
        let last = element.path.rsplit('/').next().unwrap_or_default();
        // A key with a slash stands escaped in a path.
        last.strip_prefix("#!").unwrap_or(last).starts_with(key)
    })
}

pub(crate) fn tab_to(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..200 {
        stroke(runtime, PhysicalKeyCode::Tab, false);
        if has_the_keyboard(runtime, key) {
            return;
        }
    }
    panic!("Tab never reaches {key}");
}

fn asked(runtime: &Runtime<App>) -> bool {
    main_of(runtime).credit_asked().is_some()
}

/// With the keyboard alone: the part of the bar, and the button in its pop-up.
fn ask_for_a_credit(runtime: &mut Runtime<App>) {
    tab_to(runtime, "usage-limit-codex-");
    stroke(runtime, SPACE, false);
    tab_to(runtime, "usage-segment-credit:0");
    stroke(runtime, SPACE, false);
}

fn sent(runtime: &Runtime<App>) -> usize {
    let used = |one: &&talia_native_client::Action| {
        matches!(one, talia_native_client::Action::Call { call, .. }
            if call.method == "provider.consumeResetCredit")
    };
    actions(runtime).iter().filter(used).count()
}

/// A credit that is sent is written down, so each of these has a folder of its own.
fn usage(folder: &tempfile::TempDir) -> Runtime<App> {
    let clock = || talia_native::scenes::NOW;
    scene_with(folder.path().to_owned(), "usage-limits", SIZE, clock)
}

#[test]
fn a_held_or_second_key_does_not_use_a_credit() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = usage(&folder);
    ask_for_a_credit(&mut runtime);
    assert!(asked(&runtime));
    assert!(has_the_keyboard(&runtime, "keep-credit"));
    for code in [SPACE, SPACE, ENTER, ENTER] {
        stroke(&mut runtime, code, true);
    }
    assert!(asked(&runtime) && sent(&runtime) == 0);
    // A second press says no, with either key.
    for code in [SPACE, ENTER] {
        stroke(&mut runtime, code, false);
        assert!(!asked(&runtime) && sent(&runtime) == 0);
        ask_for_a_credit(&mut runtime);
        assert!(has_the_keyboard(&runtime, "keep-credit"));
    }
    // Held Return on the button that uses it does nothing; a press of its own does.
    tab_to(&mut runtime, "confirm-credit:");
    crate::double_press::wait(&mut runtime, 1.1);
    stroke(&mut runtime, ENTER, true);
    stroke(&mut runtime, SPACE, true);
    assert!(asked(&runtime) && sent(&runtime) == 0);
    stroke(&mut runtime, ENTER, false);
    assert_eq!(sent(&runtime), 1);
}

#[test]
fn a_double_click_does_not_use_a_credit() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = usage(&folder);
    tab_to(&mut runtime, "usage-limit-codex-");
    stroke(&mut runtime, SPACE, false);
    let (x, y) = runtime.find("usage-segment-credit:0").expect("the button");
    for _ in 0..3 {
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(&mut runtime);
        assert!(asked(&runtime) && sent(&runtime) == 0);
    }
}

/// Asks with the keyboard at `opener`, then presses the same key once more: the question has
/// the keyboard on `no`, so it is gone and `yes` was never pressed.
fn asks_and_says_no(runtime: &mut Runtime<App>, opener: &str, no: &str, yes: &str) {
    for code in [SPACE, ENTER] {
        tab_to(runtime, opener);
        stroke(runtime, SPACE, false);
        assert!(has_the_keyboard(runtime, no), "{no}");
        stroke(runtime, code, true);
        assert!(runtime.find(yes).is_some(), "{yes}");
        stroke(runtime, code, false);
        assert!(runtime.find(yes).is_none(), "{yes}");
    }
}

fn commands(runtime: &Runtime<App>) -> usize {
    let changes = |one: &&talia_native_client::Action| {
        !matches!(one, talia_native_client::Action::Call { call, .. }
            if call.method.contains("get") || call.method.contains("list"))
    };
    actions(runtime).iter().filter(changes).count()
}

#[test]
fn a_second_key_does_not_switch_the_branch() {
    let mut runtime = scene("banners");
    crate::turns::reached(&mut runtime, "restore-branch");
    let before = commands(&runtime);
    asks_and_says_no(
        &mut runtime,
        "restore-branch",
        "cancel-switch",
        "confirm-switch",
    );
    assert_eq!(commands(&runtime), before);
}

#[test]
fn a_double_click_does_not_switch_the_branch() {
    let mut runtime = scene("banners");
    crate::turns::reached(&mut runtime, "restore-branch");
    let switched = |runtime: &Runtime<App>| {
        actions(runtime)
            .iter()
            .any(|one| matches!(one, talia_native_client::Action::Switch { .. }))
    };
    let (x, y) = runtime.find("restore-branch").expect("the button");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    // A tenth of a second, as between the presses of a double click: `settle` would let more
    // time pass than that.
    runtime.frame(0.1);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert!(!switched(&runtime), "a double click switched");
    assert!(runtime.find("confirm-switch").is_some(), "no question left");
    // A press that is meant, a moment later, switches.
    runtime.frame(1.0);
    click(&mut runtime, "confirm-switch");
    assert!(switched(&runtime));
}

#[test]
fn a_fresh_return_switches_the_branch_at_once() {
    let mut runtime = scene("banners");
    crate::turns::reached(&mut runtime, "restore-branch");
    tab_to(&mut runtime, "restore-branch");
    stroke(&mut runtime, SPACE, false);
    tab_to(&mut runtime, "confirm-switch");
    stroke(&mut runtime, ENTER, false);
    let switched = |one: &talia_native_client::Action| {
        matches!(one, talia_native_client::Action::Switch { .. })
    };
    assert!(actions(&runtime).iter().any(switched));
}

#[test]
fn a_second_key_does_not_delete_a_side_chat() {
    let mut runtime = crate::forks::side_faults::side_scene("tools");
    let before = commands(&runtime);
    asks_and_says_no(
        &mut runtime,
        "delete-side",
        "keep-side",
        "delete-side-confirm",
    );
    assert_eq!(commands(&runtime), before);
}

#[test]
fn a_second_key_does_not_remove_a_machine() {
    let mut runtime = scene("environments");
    crate::machines::environments(&mut runtime);
    for code in [SPACE, ENTER] {
        on_remove(&mut runtime);
        stroke(&mut runtime, SPACE, false);
        assert!(has_the_keyboard(&runtime, "remove-cancel"));
        stroke(&mut runtime, code, true);
        assert!(runtime.find("remove-confirm").is_some());
        stroke(&mut runtime, code, false);
        assert!(runtime.find("remove-confirm").is_none());
    }
    assert!(runtime.find("machine:laptop").is_some());
}

/// The keyboard on "Remove" in the menu of a machine's row, which is its last line.
fn on_remove(runtime: &mut Runtime<App>) {
    tab_to(runtime, "machine-more:laptop");
    stroke(runtime, SPACE, false);
    runtime.key(KeyEvent::from(Key::End));
    settle(runtime);
    assert!(has_the_keyboard(runtime, "machine-remove:laptop"));
}

/// The line that asks to remove a machine and "Remove" at the question answer Return: a key that is
/// held, from that line into the question or on "Remove" itself, still presses nothing.
#[test]
fn a_held_key_does_not_remove_a_machine() {
    let mut runtime = scene("environments");
    crate::machines::environments(&mut runtime);
    let row = "machine:laptop";
    let hold = |runtime: &mut Runtime<App>, code| {
        for _ in 0..5 {
            stroke(runtime, code, true);
        }
        assert!(runtime.find(row).is_some());
    };
    for code in [SPACE, ENTER] {
        // The question of the round before keeps the keyboard until "Cancel", which has it.
        if runtime.find("remove-confirm").is_some() {
            stroke(&mut runtime, SPACE, false);
            assert!(runtime.find("remove-confirm").is_none());
        }
        on_remove(&mut runtime);
        stroke(&mut runtime, code, false);
        hold(&mut runtime, code);
    }
    // The question stands, from Return; "Cancel" has the keyboard.
    if runtime.find("remove-confirm").is_none() {
        on_remove(&mut runtime);
        stroke(&mut runtime, SPACE, false);
    }
    tab_to(&mut runtime, "remove-confirm");
    for code in [SPACE, ENTER] {
        hold(&mut runtime, code);
        assert!(runtime.find("remove-confirm").is_some());
    }
    // A press of its own does remove it.
    stroke(&mut runtime, ENTER, false);
    assert!(runtime.find("remove-confirm").is_none());
    assert!(runtime.find(row).is_none());
}

#[test]
fn a_second_key_does_not_remove_a_theme() {
    let mut runtime = scene("appearance");
    click(&mut runtime, "theme-bring");
    click(&mut runtime, "theme-pasted");
    let file = r##"{"version":1,"name":"Sea","appearance":"dark","colors":{"canvas":"#001020"}}"##;
    for letter in file.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    click(&mut runtime, "theme-add");
    asks_and_says_no(
        &mut runtime,
        "theme-remove-sea",
        "theme-remove-no",
        "theme-remove-yes-sea",
    );
    assert!(runtime.find("theme-remove-sea").is_some());
    // Leaving the page takes the question along.
    let page = |runtime: &mut Runtime<App>, page: Page| {
        runtime.update(|app, _| app.main_mut().expect("main").open_settings(page));
        settle(runtime);
    };
    tab_to(&mut runtime, "theme-remove-sea");
    stroke(&mut runtime, SPACE, false);
    page(&mut runtime, Page::Home);
    page(&mut runtime, Page::Appearance);
    assert!(runtime.find("theme-remove-yes-sea").is_none());
    // With the keyboard alone it goes.
    tab_to(&mut runtime, "theme-remove-sea");
    stroke(&mut runtime, SPACE, false);
    tab_to(&mut runtime, "theme-remove-yes-sea");
    stroke(&mut runtime, SPACE, false);
    assert!(runtime.find("theme-remove-sea").is_none());
}

#[test]
fn a_held_return_does_not_answer_a_workflows_question() {
    let mut runtime = scene("workflows");
    click(&mut runtime, "workflows-needs-you");
    runtime.key(KeyEvent::from(Key::Text("1".into())));
    settle(&mut runtime);
    let before = actions(&runtime).len();
    stroke(&mut runtime, ENTER, true);
    assert_eq!(actions(&runtime).len(), before);
    stroke(&mut runtime, ENTER, false);
    assert!(actions(&runtime).len() > before);
}

/// An approval that has only just come, or that is next after one answered by a key, takes no
/// key; a held key answers nothing at all.
#[test]
fn a_held_or_second_key_does_not_answer_the_next_approval() {
    let mut runtime = crate::scene_timed("approval", crate::goes_on);
    runtime.state.bare_keys_approve = true;
    runtime.update(|_, tx| tx.blur());
    stroke(&mut runtime, ENTER, false);
    assert_eq!(decided(&runtime), 0, "it has only just come");
    runtime.frame(1.0);
    stroke(&mut runtime, ENTER, true);
    assert_eq!(decided(&runtime), 0, "a held key");
    // A second one behind it.
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let mut thread = view.thread.as_deref().expect("a thread").clone();
    let mut items = thread.items.to_vec();
    let first = items
        .iter()
        .find(|item| item.id == "delete")
        .expect("the approval");
    let mut second = (**first).clone();
    second.id = "delete-2".into();
    if let Kind::Approval(approval) = &mut second.kind {
        approval.request = "delete-2".into();
    }
    items.push(Arc::new(second));
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
    runtime.frame(1.0);
    settle(&mut runtime);
    stroke(&mut runtime, ENTER, false);
    assert_eq!(decided(&runtime), 1);
    // The server has answered for the first: the second is next.
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let mut thread = view.thread.as_deref().expect("a thread").clone();
    let mut items = thread.items.to_vec();
    items.retain(|item| item.id != "delete");
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
    settle(&mut runtime);
    // "Approved" is said for a moment, and no key answers in it.
    runtime.frame(1.0);
    runtime.update(|_, tx| tx.blur());
    stroke(&mut runtime, ENTER, false);
    assert_eq!(decided(&runtime), 1, "the next one is not there yet");
    crate::later(1.3);
    runtime.update(|_, _| ());
    runtime.frame(0.01);
    runtime.update(|_, tx| tx.blur());
    stroke(&mut runtime, ENTER, false);
    assert_eq!(decided(&runtime), 1, "it is only now next");
    runtime.frame(1.0);
    runtime.update(|_, tx| tx.blur());
    stroke(&mut runtime, ENTER, false);
    assert_eq!(decided(&runtime), 2);
}

fn decided(runtime: &Runtime<App>) -> usize {
    let decide = |one: &&talia_native_client::Action| {
        matches!(one, talia_native_client::Action::Decide { .. })
    };
    actions(runtime).iter().filter(decide).count()
}
