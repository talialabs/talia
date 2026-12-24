//! The lists of the new-thread screen with the keyboard alone: arrows, Home, End, a first letter,
//! Return, Escape, and where the keyboard goes then.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native_client::{Action, Event};

use crate::window::actions;
use crate::{scene, settle};

fn focused(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements();
    let focused = elements.iter().find(|element| element.focused);
    focused
        .map(|element| element.path.clone())
        .unwrap_or_default()
}

fn on(runtime: &Runtime<App>, key: &str) {
    let at = focused(runtime);
    assert!(at.ends_with(key), "the keyboard is at {at:?}, not {key}");
}

fn in_the_field(runtime: &Runtime<App>) {
    let at = focused(runtime);
    assert!(at.contains("message"), "the keyboard is at {at:?}");
}

fn label(runtime: &Runtime<App>, key: &str) -> String {
    let elements = runtime.elements();
    let element = elements.iter().find(|one| one.key.as_deref() == Some(key));
    element
        .and_then(|one| one.label.clone())
        .unwrap_or_default()
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn stroke(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn letter(runtime: &mut Runtime<App>, letter: &str) {
    stroke(runtime, Key::Text(letter.to_owned()));
}

/// ⌘⇧ on a Mac and Ctrl+Shift elsewhere, with a letter.
fn shortcut(runtime: &mut Runtime<App>, letter: char) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        shift: true,
        ..Mods::default()
    };
    let key = Key::Command(letter);
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

#[test]
fn work_in_is_chosen_with_the_keys() {
    let mut runtime = scene("start-modes");
    // The scene has the list open: closed, and opened by a press.
    click(&mut runtime, "env-mode");
    click(&mut runtime, "env-mode");
    on(&runtime, "mode:Current checkout");
    stroke(&mut runtime, Key::Down);
    on(&runtime, "mode:New worktree");
    stroke(&mut runtime, Key::Down);
    on(&runtime, "previous-worktree");
    stroke(&mut runtime, Key::Down);
    on(&runtime, "mode:Current checkout");
    stroke(&mut runtime, Key::Up);
    on(&runtime, "previous-worktree");
    stroke(&mut runtime, Key::Home);
    on(&runtime, "mode:Current checkout");
    stroke(&mut runtime, Key::End);
    on(&runtime, "previous-worktree");
    letter(&mut runtime, "n");
    on(&runtime, "mode:New worktree");
    stroke(&mut runtime, Key::Enter);
    assert!(runtime.find("mode:New worktree").is_none());
    assert_eq!(label(&runtime, "env-mode"), "Work in: New worktree");
    in_the_field(&runtime);

    shortcut(&mut runtime, 'x');
    on(&runtime, "mode:New worktree");
    stroke(&mut runtime, Key::Escape);
    assert!(runtime.find("mode:New worktree").is_none());
    assert_eq!(label(&runtime, "env-mode"), "Work in: New worktree");
    in_the_field(&runtime);
}

/// The server answers the last request for the refs.
fn refs_arrive(runtime: &mut Runtime<App>) {
    let asked = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == "vcs.listRefs" => Some(*number),
            _ => None,
        });
    let number = asked.expect("the refs are asked for");
    let answer = Ok(json!({"isRepo": true, "refs": [
        {"name": "feat/fog-signal", "current": true},
        {"name": "main", "isDefault": true},
    ]}));
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

#[test]
fn the_list_of_refs_that_a_shortcut_opens_takes_the_keys() {
    let mut runtime = scene("start-refs");
    click(&mut runtime, "base-branch");
    shortcut(&mut runtime, 'g');
    // The keyboard is in the field's own input.
    on(&runtime, "ref-search/value/input");
    // The list asks for the refs anew.
    refs_arrive(&mut runtime);
    // From the chosen ref to the one below it.
    stroke(&mut runtime, Key::Down);
    stroke(&mut runtime, Key::Enter);
    assert!(runtime.find("ref-search").is_none());
    // A worktree from the default branch starts from the server's copy of it.
    assert_eq!(
        label(&runtime, "base-branch"),
        "Base branch: From main (remote)"
    );
    in_the_field(&runtime);
}

#[test]
fn repositories_are_ticked_with_the_keys() {
    let mut runtime = scene("start-repositories");
    click(&mut runtime, "repositories");
    click(&mut runtime, "repositories");
    let first = focused(&runtime);
    assert!(
        first.contains("repository:") && first.ends_with("api"),
        "{first}"
    );
    stroke(&mut runtime, Key::Down);
    let second = focused(&runtime);
    // A path's strokes are written out in an element's address.
    assert!(second.ends_with("apps%2Fweb"), "{second}");
    let before = label(&runtime, "repositories");
    stroke(&mut runtime, Key::Enter);
    assert_ne!(label(&runtime, "repositories"), before);
    assert_eq!(focused(&runtime), second, "the list stays open");
    stroke(&mut runtime, Key::Escape);
    assert!(runtime.find("repository-all").is_none());
    in_the_field(&runtime);
}

#[test]
fn a_machine_is_chosen_with_the_keys() {
    let mut runtime = scene("spread");
    shortcut(&mut runtime, 'h');
    on(&runtime, "run-on:auto");
    stroke(&mut runtime, Key::Home);
    let first = focused(&runtime);
    assert!(first.contains("run-on:env-"), "{first}");
    stroke(&mut runtime, Key::Down);
    assert_ne!(focused(&runtime), first);
    // The pins are no stops of the arrows.
    assert!(!focused(&runtime).contains("run-on-pin"));
    stroke(&mut runtime, Key::Home);
    stroke(&mut runtime, Key::Enter);
    assert!(runtime.find("run-on:auto").is_none());
    assert!(!label(&runtime, "run-on").contains("Auto"));
    in_the_field(&runtime);
}

#[test]
fn the_effort_is_chosen_with_the_keys_and_stepped_also_for_a_provider_that_is_off() {
    let mut runtime = scene("model-provider-missing");
    shortcut(&mut runtime, 'e');
    on(&runtime, "option:effort:Medium");
    stroke(&mut runtime, Key::Down);
    on(&runtime, "option:effort:High");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(label(&runtime, "effort"), "Effort: High");
    in_the_field(&runtime);

    click(&mut runtime, "effort");
    on(&runtime, "option:effort:High");
    stroke(&mut runtime, Key::Home);
    on(&runtime, "option:effort:Low");
    stroke(&mut runtime, Key::Escape);
    assert_eq!(label(&runtime, "effort"), "Effort: High");
    in_the_field(&runtime);

    // The keys that step the effort without a list.
    let mods = Mods {
        ctrl: true,
        shift: true,
        ..Mods::default()
    };
    let key = Key::Command(',');
    runtime.key(KeyEvent { key, mods });
    settle(&mut runtime);
    assert_eq!(label(&runtime, "effort"), "Effort: Medium");
}

#[test]
fn access_is_chosen_with_the_keys() {
    let mut runtime = scene("new-thread");
    click(&mut runtime, "access");
    let chosen = focused(&runtime);
    assert!(chosen.contains("access:"), "{chosen}");
    stroke(&mut runtime, Key::Home);
    on(&runtime, "access:approval-required");
    stroke(&mut runtime, Key::Down);
    on(&runtime, "access:auto-accept-edits");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(label(&runtime, "access"), "Access: Auto-accept edits");
    in_the_field(&runtime);
}

#[test]
fn a_branch_is_reached_with_the_keys() {
    let mut runtime = scene("tools");
    shortcut(&mut runtime, 'g');
    // The keyboard is in the search, and the arrows move over the branches.
    on(&runtime, "ref-search/value/input");
    stroke(&mut runtime, Key::Escape);
    assert!(runtime.find("ref-search").is_none());
    in_the_field(&runtime);

    shortcut(&mut runtime, 'g');
    stroke(&mut runtime, Key::Down);
    stroke(&mut runtime, Key::Enter);
    let switched = actions(&runtime).last();
    assert!(
        matches!(switched, Some(Action::Switch { branch, .. }) if branch == "main"),
        "{switched:?}"
    );
    in_the_field(&runtime);
}

#[test]
fn return_takes_no_branch_while_none_is_lit() {
    let mut runtime = scene("tools");
    // As with a detached HEAD: what is checked out is none of the listed.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        let mut listed = (*view.branches).clone();
        listed.1.retain(|branch| !branch.current);
        for branch in &mut listed.1 {
            branch.name = format!("other-{}", branch.name);
        }
        view.branches = std::sync::Arc::new(listed);
        main.show_at_once(view);
    });
    shortcut(&mut runtime, 'g');
    assert!(runtime.find("branch:other-main").is_some());
    let before = actions(&runtime).len();
    stroke(&mut runtime, Key::Enter);
    assert_eq!(actions(&runtime).len(), before, "nobody chose a branch");
    assert!(runtime.find("ref-search").is_some(), "the list stays");
}

/// The line that Return takes is lit, and no other line of its list.
fn marked(runtime: &Runtime<App>, key: &str) {
    on(runtime, key);
    let elements = runtime.elements();
    let lit = elements
        .iter()
        .filter(|one| one.role.starts_with("menuitem") && one.hover > 0.5);
    let lit: Vec<_> = lit.filter_map(|one| one.key.as_deref()).collect();
    assert_eq!(lit, [key]);
}

/// The sentence under the access list.
fn says(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements();
    let at = elements
        .iter()
        .position(|one| one.key.as_deref() == Some("access-says"));
    let at = at.expect("a sentence under the list");
    let words = elements[at + 1..].iter().find_map(|one| one.text.clone());
    words.unwrap_or_default()
}

/// The lists that a press opens show no ring; the arrows then have to show where they are.
#[test]
fn the_line_the_arrows_are_on_is_marked_in_a_list_a_press_opened() {
    let mut runtime = scene("new-thread");
    click(&mut runtime, "access");
    stroke(&mut runtime, Key::Home);
    marked(&runtime, "access:approval-required");
    stroke(&mut runtime, Key::Down);
    marked(&runtime, "access:auto-accept-edits");
    stroke(&mut runtime, Key::Down);
    marked(&runtime, "access:auto");

    let mut runtime = scene("model-provider-missing");
    click(&mut runtime, "effort");
    stroke(&mut runtime, Key::Down);
    marked(&runtime, "option:effort:High");

    let mut runtime = scene("start-modes");
    // The scene has the list open: closed, and opened by a press.
    click(&mut runtime, "env-mode");
    click(&mut runtime, "env-mode");
    stroke(&mut runtime, Key::Down);
    marked(&runtime, "mode:New worktree");
}

#[test]
fn the_access_list_says_what_the_line_the_keyboard_is_on_allows() {
    let mut runtime = scene("new-thread");
    click(&mut runtime, "access");
    stroke(&mut runtime, Key::Home);
    assert_eq!(says(&runtime), "Ask before commands and file changes.");
    stroke(&mut runtime, Key::Down);
    assert_eq!(
        says(&runtime),
        "Auto-approve edits, ask before other actions."
    );
    stroke(&mut runtime, Key::Down);
    assert_eq!(
        says(&runtime),
        "Supported providers approve routine actions; others still ask."
    );
    stroke(&mut runtime, Key::Down);
    assert_eq!(says(&runtime), "Allow commands and edits without prompts.");
    stroke(&mut runtime, Key::Enter);
    // Opened again, it says what the chosen one allows.
    click(&mut runtime, "access");
    assert_eq!(says(&runtime), "Allow commands and edits without prompts.");
}

/// The list comes up under a pointer that does not move, or a moved one passes over a line: the
/// sentence is then of the line the arrows are on, which Return takes.
#[test]
fn the_sentence_goes_back_to_the_keyboards_line_when_the_pointer_leaves() {
    let mut runtime = scene("new-thread");
    click(&mut runtime, "access");
    stroke(&mut runtime, Key::Up);
    on(&runtime, "access:auto");
    let at = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
        let [left, top, wide, high] = found.expect("a line").rect;
        (left + wide / 2.0, top + high / 2.0)
    };
    let (x, y) = at(&runtime, "access:approval-required");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    assert_eq!(says(&runtime), "Ask before commands and file changes.");
    let (x, y) = at(&runtime, "access-says");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    on(&runtime, "access:auto");
    assert_eq!(
        says(&runtime),
        "Supported providers approve routine actions; others still ask."
    );
    // With the pointer resting on a line, the arrows have the word again.
    let (x, y) = at(&runtime, "access:approval-required");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    stroke(&mut runtime, Key::Up);
    assert_eq!(
        says(&runtime),
        "Auto-approve edits, ask before other actions."
    );
}
