//! The lists of the new-thread screen with the keyboard alone: arrows, Home, End, a first letter,
//! Return, Escape, and where the keyboard goes then.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};
use talia_native_client::{Action, Event};

use crate::starts::{ALL_RIGHTS, permits};
use crate::threads::asked;
use crate::window::{actions, main_of};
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

/// "ultrathink" in the message is Claude's level: the button says so, and what is chosen counts
/// again once the word is gone.
#[test]
fn a_typed_ultrathink_is_the_effort() {
    let mut runtime = scene("tools");
    let effort = json!({"id": "effort", "label": "Effort", "type": "select",
        "promptInjectedValues": ["ultrathink"], "options": [
            {"id": "low", "label": "Low"},
            {"id": "high", "label": "High", "isDefault": true},
            {"id": "ultrathink", "label": "Ultrathink"}]});
    let model = json!({"slug": "claude-opus-5-5", "name": "Claude Opus 5.5",
        "capabilities": {"optionDescriptors": [effort]}});
    let config = json!({"providers": [{"instanceId": "claudeAgent", "driver": "claudeAgent",
        "enabled": true, "models": [model]}], "settings": {}});
    let write = |runtime: &mut Runtime<App>, words: &str| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.draft.replace_text(words);
        });
        settle(runtime);
    };
    let words = |runtime: &Runtime<App>| main_of(runtime).draft_words();
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").set_config(&config);
    });
    write(&mut runtime, "Find it");
    assert_eq!(label(&runtime, "effort"), "Effort: High");

    // In the text nothing changes it, neither the list nor the keys.
    write(&mut runtime, "Please ultrathink and find it");
    assert_eq!(label(&runtime, "effort"), "Effort: Ultrathink");
    click(&mut runtime, "effort");
    click(&mut runtime, "option:effort:Low");
    assert_eq!(label(&runtime, "effort"), "Effort: Ultrathink");
    stroke(&mut runtime, Key::Escape);
    let down = KeyEvent {
        key: Key::Command(','),
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    };
    runtime.key(down.clone());
    settle(&mut runtime);
    assert_eq!(words(&runtime), "Please ultrathink and find it");
    write(&mut runtime, "Find it");
    assert_eq!(label(&runtime, "effort"), "Effort: High");

    // Before the text it goes when another level is chosen.
    write(&mut runtime, "Ultrathink: find it");
    click(&mut runtime, "effort");
    click(&mut runtime, "option:effort:Low");
    assert_eq!(label(&runtime, "effort"), "Effort: Low");
    assert_eq!(words(&runtime), "find it");
    write(&mut runtime, "Ultrathink: find it");
    runtime.key(down);
    settle(&mut runtime);
    assert_eq!(label(&runtime, "effort"), "Effort: High");
    assert_eq!(words(&runtime), "find it");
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
    // They lie side by side.
    stroke(&mut runtime, Key::Right);
    on(&runtime, "access:auto");
    stroke(&mut runtime, Key::Left);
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
    permits(&mut runtime, &ALL_RIGHTS);
    stroke(&mut runtime, Key::Down);
    stroke(&mut runtime, Key::Enter);
    let (_, switched) = asked(&runtime, "vcs.switchRef").expect("a checkout");
    assert_eq!(switched.payload["refName"], "main");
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

/// The line Return takes is filled, and no other line of its list.
fn marked(runtime: &Runtime<App>, key: &str) {
    let elements = runtime.elements();
    let filled = elements.iter().filter(|one| {
        let fill = one.effective_fill.is_some_and(|fill| fill.a > 0.0);
        one.role.starts_with("menuitem") && fill
    });
    let filled: Vec<_> = filled.filter_map(|one| one.key.as_deref()).collect();
    assert_eq!(filled, [key]);
}

/// The pointer moves to the middle of `key`.
fn points_at(runtime: &mut Runtime<App>, key: &str) {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
    let [left, top, wide, high] = found.unwrap_or_else(|| panic!("no {key}")).rect;
    runtime.pointer_move(left + wide / 2.0, top + high / 2.0);
    settle(runtime);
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

/// One line of the access list is marked, the sentence is of it, and Return takes it.
fn return_takes_access(runtime: &mut Runtime<App>, line: &str, sentence: &str) {
    on(runtime, line);
    marked(runtime, line);
    assert_eq!(says(runtime), sentence);
    let words = label(runtime, line);
    stroke(runtime, Key::Enter);
    assert!(runtime.find(line).is_none(), "the list is gone");
    assert_eq!(label(runtime, "access"), format!("Access: {words}"));
}

const ASKS: &str = "Ask before commands and file changes.";
const EDITS: &str = "Auto-approve edits, ask before other actions.";
const AUTO: &str = "Supported providers approve routine actions; others still ask.";

/// The mark is one for the pointer and the arrows, as the web app's highlight.
#[test]
fn a_pointer_that_moves_takes_the_mark_and_return_takes_the_marked_line() {
    let mut runtime = scene("new-thread");
    // Right after it opens, with no arrow yet.
    click(&mut runtime, "access");
    let chosen = focused(&runtime);
    marked(
        &runtime,
        &format!(
            "access:{}",
            chosen.rsplit("access:").next().expect("a line")
        ),
    );
    stroke(&mut runtime, Key::Home);
    return_takes_access(&mut runtime, "access:approval-required", ASKS);

    // After an arrow.
    click(&mut runtime, "access");
    stroke(&mut runtime, Key::Down);
    return_takes_access(&mut runtime, "access:auto-accept-edits", EDITS);

    // The pointer moved on another line.
    click(&mut runtime, "access");
    points_at(&mut runtime, "access:auto");
    return_takes_access(&mut runtime, "access:auto", AUTO);

    // It left the list: the mark stays where the keyboard is.
    click(&mut runtime, "access");
    points_at(&mut runtime, "access:approval-required");
    points_at(&mut runtime, "access-says");
    runtime.pointer_move(1.0, 1.0);
    settle(&mut runtime);
    return_takes_access(&mut runtime, "access:approval-required", ASKS);

    // The arrows after the pointer, which rests where it was.
    click(&mut runtime, "access");
    points_at(&mut runtime, "access:auto");
    stroke(&mut runtime, Key::Up);
    return_takes_access(&mut runtime, "access:auto-accept-edits", EDITS);

    // Opened by the keyboard: one mark from the start, and the pointer moves it.
    shortcut(&mut runtime, 'a');
    marked(&runtime, "access:auto-accept-edits");
    points_at(&mut runtime, "access:auto");
    return_takes_access(&mut runtime, "access:auto", AUTO);
}

/// The list comes up under a pointer that does not move: the mark is on the chosen line.
#[test]
fn a_pointer_that_rests_where_a_list_opens_leaves_the_mark() {
    let mut runtime = scene("new-thread");
    click(&mut runtime, "access");
    stroke(&mut runtime, Key::Home);
    stroke(&mut runtime, Key::Enter);
    click(&mut runtime, "access");
    points_at(&mut runtime, "access:auto-accept-edits");
    let at = runtime.find("access:auto-accept-edits").is_some();
    assert!(at);
    stroke(&mut runtime, Key::Escape);
    // Opened by the keyboard: the pointer stays where that line was, and is now again.
    shortcut(&mut runtime, 'a');
    return_takes_access(&mut runtime, "access:approval-required", ASKS);
}

/// The lists of the strip have the same one mark.
#[test]
fn a_pointer_that_moves_takes_the_mark_in_the_lists_of_the_strip() {
    let mut runtime = scene("start-modes");
    // The scene has the list open: closed, and opened by a press.
    click(&mut runtime, "env-mode");
    click(&mut runtime, "env-mode");
    marked(&runtime, "mode:Current checkout");
    points_at(&mut runtime, "mode:New worktree");
    marked(&runtime, "mode:New worktree");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(label(&runtime, "env-mode"), "Work in: New worktree");

    let mut runtime = scene("spread");
    shortcut(&mut runtime, 'h');
    marked(&runtime, "run-on:auto");
    let elements = runtime.elements();
    let machine = elements
        .iter()
        .filter_map(|one| one.key.clone())
        .find(|key| key.starts_with("run-on:env-"))
        .expect("a machine");
    points_at(&mut runtime, &machine);
    marked(&runtime, &machine);
    stroke(&mut runtime, Key::Enter);
    assert!(!label(&runtime, "run-on").contains("Auto"));

    let mut runtime = scene("start-repositories");
    click(&mut runtime, "repositories");
    click(&mut runtime, "repositories");
    let before = label(&runtime, "repositories");
    // All are chosen as the scene opens, so "Select all" is off.
    points_at(&mut runtime, "repository-none");
    marked(&runtime, "repository-none");
    stroke(&mut runtime, Key::Enter);
    assert_ne!(label(&runtime, "repositories"), before);
}

/// The list of refs keeps the keyboard in its search: the lit line is what moves.
#[test]
fn a_pointer_that_moves_lights_a_ref_and_return_takes_the_lit_one() {
    let mut runtime = scene("start-refs");
    click(&mut runtime, "base-branch");
    shortcut(&mut runtime, 'g');
    refs_arrive(&mut runtime);
    on(&runtime, "ref-search/value/input");
    points_at(&mut runtime, "ref:main");
    marked(&runtime, "ref:main");
    // Typing lights the first of what is left, under a pointer that rests on a line.
    letter(&mut runtime, "a");
    refs_arrive(&mut runtime);
    let elements = runtime.elements();
    let first = elements
        .iter()
        .filter_map(|one| one.key.clone())
        .find(|key| key.starts_with("ref:"))
        .expect("a ref");
    assert_eq!(first, "ref:feat/fog-signal");
    marked(&runtime, &first);
    points_at(&mut runtime, "ref:main");
    marked(&runtime, "ref:main");
    // Off the list, the light stays on it.
    runtime.pointer_move(1.0, 1.0);
    settle(&mut runtime);
    marked(&runtime, "ref:main");
    on(&runtime, "ref-search/value/input");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(
        label(&runtime, "base-branch"),
        "Base branch: From main (remote)"
    );

    // The branch list under the message field.
    let mut runtime = scene("tools");
    shortcut(&mut runtime, 'g');
    // Until the session's rights are known no line can be taken, and none is marked.
    permits(&mut runtime, &ALL_RIGHTS);
    points_at(&mut runtime, "branch:main");
    marked(&runtime, "branch:main");
    on(&runtime, "ref-search/value/input");
    stroke(&mut runtime, Key::Enter);
    let (_, switched) = asked(&runtime, "vcs.switchRef").expect("a checkout");
    assert_eq!(switched.payload["refName"], "main");
}

/// The project of the new thread that is open.
fn project(runtime: &Runtime<App>) -> String {
    let draft = runtime.state.main().and_then(|main| main.new_draft());
    draft.expect("a new thread").row.project_id.clone()
}

/// The rows of the list that the heading of a new thread opens, as they stand.
fn rows(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let keys = elements.iter().filter_map(|one| one.key.clone());
    keys.filter(|key| key.starts_with("project:") || key == "draft-add-project")
        .collect()
}

/// Eight more projects than the scene has.
pub(crate) fn more_projects(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("main");
    let mut shell = (*main.view.shell).clone();
    for number in 0..8 {
        let mut project = (*shell.projects[0]).clone();
        project.id = format!("more-{number}");
        project.title = format!("Island {number}");
        project.workspace_root = format!("/work/island-{number}");
        shell.projects.push(std::sync::Arc::new(project));
    }
    main.view.shell = std::sync::Arc::new(shell);
    settle(runtime);
}

#[test]
fn a_new_threads_project_is_chosen_in_the_list_of_its_heading() {
    let mut runtime = scene("new-thread");
    more_projects(&mut runtime);
    let chosen = format!("project:{}", project(&runtime));
    assert!(rows(&runtime).is_empty());
    let field = runtime.find("message").expect("the field");
    click(&mut runtime, "draft-project");
    on(&runtime, "draft-project-search/value/input");
    // It floats: nothing under it moves.
    assert_eq!(runtime.find("message"), Some(field));
    let all = rows(&runtime);
    let last = all.last().expect("rows").clone();
    assert!(all.len() > 9, "{all:?}");
    // The project the thread is in stands first, and Return leaves it.
    assert_eq!(all[0], chosen);
    assert_eq!(last, "draft-add-project");
    marked(&runtime, &all[0]);

    stroke(&mut runtime, Key::Down);
    marked(&runtime, &all[1]);
    stroke(&mut runtime, Key::Up);
    stroke(&mut runtime, Key::Up);
    marked(&runtime, &last);
    stroke(&mut runtime, Key::Down);
    marked(&runtime, &all[0]);
    stroke(&mut runtime, Key::Escape);
    assert!(rows(&runtime).is_empty());
    in_the_field(&runtime);
    assert_eq!(format!("project:{}", project(&runtime)), chosen);

    // What is typed there searches, and Return takes the first that is left.
    click(&mut runtime, "draft-project");
    for one in ["i", "s", "l", "a", "n", "d", " ", "5"] {
        letter(&mut runtime, one);
    }
    assert_eq!(rows(&runtime), ["project:more-5"]);
    stroke(&mut runtime, Key::Enter);
    assert_eq!(project(&runtime), "more-5");
    assert!(rows(&runtime).is_empty());
    in_the_field(&runtime);
}

/// The arrows in the message field are the field's own, whether it holds words or not.
#[test]
fn a_new_threads_field_keeps_its_arrows() {
    let mut runtime = scene("new-thread");
    click(&mut runtime, "message");
    let chosen = project(&runtime);
    for key in [Key::Up, Key::Down] {
        stroke(&mut runtime, key);
        in_the_field(&runtime);
    }
    letter(&mut runtime, "a");
    for key in [Key::Up, Key::Down] {
        stroke(&mut runtime, key);
        in_the_field(&runtime);
    }
    assert_eq!(project(&runtime), chosen);
}

#[test]
fn the_project_the_arrows_stand_on_is_in_sight() {
    let mut runtime = crate::scene_in("new-thread", (900.0, 420.0), || talia_native::scenes::NOW);
    more_projects(&mut runtime);
    click(&mut runtime, "draft-project");
    let place = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let list = place(&runtime, "projects");
    let all = rows(&runtime);
    for key in all.iter().skip(1) {
        stroke(&mut runtime, Key::Down);
        let row = place(&runtime, key);
        let seen = row[1] >= list[1] - 1.0 && row[1] + row[3] <= list[1] + list[3] + 1.0;
        assert!(seen, "{key}: {row:?} in {list:?}");
    }
}

/// The lists of the line under the field float at their button (`ComposerControl`).
#[test]
fn work_in_and_branch_move_nothing() {
    let mut runtime = scene("new-thread");
    let stands = |runtime: &Runtime<App>| {
        ["draft-heading", "message", "env-mode", "base-branch"].map(|key| runtime.find(key))
    };
    let before = stands(&runtime);
    for (button, inside) in [
        ("env-mode", "mode:New worktree"),
        ("base-branch", "ref-search"),
    ] {
        click(&mut runtime, button);
        assert!(runtime.find(inside).is_some(), "{button}");
        assert_eq!(stands(&runtime), before, "{button}");
        stroke(&mut runtime, Key::Escape);
        assert!(runtime.find(inside).is_none(), "{button}");
    }
}

/// `composer.workspace` works where there is a workspace to choose, and nowhere else.
#[test]
fn the_keys_for_the_workspace_need_a_new_thread() {
    let mut runtime = scene("tools");
    shortcut(&mut runtime, 'x');
    assert!(runtime.find("draft-menu").is_none());
    let mut runtime = scene("new-thread");
    shortcut(&mut runtime, 'x');
    assert!(runtime.find("mode:New worktree").is_some());
}

/// The keys of its files are for it as well: its list opens at its own button and has the keyboard,
/// and the files are still the pane in front.
#[test]
fn the_list_of_a_new_thread_opens_from_its_files_too() {
    let mut runtime = scene("new-thread");
    let files = |main: &Main| matches!(main.surface(), Some(Surface::Files));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_files();
        let mut panes = main.panes().into_iter();
        let pane = panes.find(|pane| main.with_pane(*pane, files) == Some(true));
        main.focus_pane(pane.expect("the files beside it"));
    });
    settle(&mut runtime);
    let front = |runtime: &Runtime<App>| main_of(runtime).keyboard_surface().cloned();
    assert_eq!(front(&runtime), Some(Surface::Files));
    shortcut(&mut runtime, 'x');
    assert!(runtime.find("mode:New worktree").is_some());
    let at = focused(&runtime);
    assert!(at.contains("mode:"), "the keyboard is at {at:?}");
    assert_eq!(front(&runtime), Some(Surface::Files));
}

#[test]
fn the_filter_by_project_takes_the_arrows() {
    let mut runtime = scene("environments");
    click(&mut runtime, "project-list");
    let scoped = |runtime: &Runtime<App>| -> Vec<String> {
        let main = runtime.state.main().expect("main");
        let scoped = main.scoped_projects().into_iter();
        scoped.map(|one| one.id.clone()).collect()
    };
    let before = scoped(&runtime);
    assert!(before.is_empty(), "{before:?}");
    // With nothing chosen none is lit, and Return does nothing.
    stroke(&mut runtime, Key::Enter);
    assert!(runtime.find("project-list-menu").is_some());
    for _ in 0..3 {
        stroke(&mut runtime, Key::Down);
    }
    stroke(&mut runtime, Key::Enter);
    assert!(runtime.find("project-list-menu").is_none());
    let one = scoped(&runtime);
    assert_eq!(one.len(), 1, "{one:?}");

    // It opens on the chosen one; with Shift the next joins it, and the list stays.
    click(&mut runtime, "project-list");
    stroke(&mut runtime, Key::Down);
    let mods = Mods {
        shift: true,
        ..Mods::default()
    };
    let key = Key::Enter;
    runtime.key(KeyEvent { key, mods });
    settle(&mut runtime);
    assert!(runtime.find("project-list-menu").is_some());
    assert_eq!(scoped(&runtime).len(), 2);

    // The first line adds a project.
    stroke(&mut runtime, Key::Escape);
    click(&mut runtime, "project-list");
    for letters in ["q", "q"] {
        letter(&mut runtime, letters);
    }
    stroke(&mut runtime, Key::Enter);
    assert!(runtime.find("project-list-menu").is_some(), "nothing found");
    assert_eq!(scoped(&runtime).len(), 2);
}

#[test]
fn a_new_tabs_arrows_reach_every_row_as_they_stand() {
    // Of a side that has no thread yet: that of a thread offers its windows.
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.new_pane(talia_native_client::tabs::Direction::Right);
    });
    crate::beside::new_tab(&mut runtime);
    on(&runtime, "new-tab-list");
    // An archived project has no row, and no stop; "No project" has both.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_config(&json!({"scratchWorkspaceRoot": "/home/keeper/scratch"}));
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        std::sync::Arc::make_mut(&mut shell.projects[0]).archived = true;
        view.shell = std::sync::Arc::new(shell);
        main.show_at_once(view);
    });
    settle(&mut runtime);
    let elements = runtime.elements();
    let keys = elements.iter().filter_map(|one| one.key.clone());
    let stands: Vec<String> = { keys }
        .filter(|key| key.starts_with("start:") || key.starts_with("start-"))
        .collect();
    assert!(
        stands.iter().any(|key| key.starts_with("start-page:")),
        "{stands:?}"
    );
    assert!(stands.iter().any(|key| key == "start-none"), "{stands:?}");
    let mut stops = Vec::new();
    on(&runtime, "new-tab-list");
    stroke(&mut runtime, Key::Home);
    on(&runtime, &stands[0]);
    let first = focused(&runtime);
    loop {
        let at = focused(&runtime);
        stops.push(at.rsplit('/').next().unwrap_or_default().to_owned());
        stroke(&mut runtime, Key::Down);
        if focused(&runtime) == first {
            break;
        }
        assert!(stops.len() < 100, "{stops:?}");
    }
    stops.retain(|key| key.starts_with("start"));
    assert_eq!(stops, stands);
}
