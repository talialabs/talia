//! The lists of the new-thread screen with the keyboard alone: arrows, Home, End, a first letter,
//! Return, Escape, and where the keyboard goes then.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native_client::{Action, Event};

use crate::starts::{ALL_RIGHTS, permits};
use crate::threads::asked;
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

/// The project of the new thread that is open.
fn project(runtime: &Runtime<App>) -> String {
    let draft = runtime.state.main().and_then(|main| main.new_draft());
    draft.expect("a new thread").row.project_id.clone()
}

/// The rows of the list over a new thread's field, as they stand.
fn rows(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let keys = elements.iter().filter_map(|one| one.key.clone());
    keys.filter(|key| key.starts_with("project:") || key == "draft-add-project")
        .collect()
}

/// Eight more projects than the scene has.
fn more_projects(runtime: &mut Runtime<App>) {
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
fn a_new_threads_project_is_chosen_with_the_arrows() {
    let mut runtime = scene("new-thread");
    more_projects(&mut runtime);
    click(&mut runtime, "message");
    let rows = rows(&runtime);
    assert!(rows.len() > 3, "{rows:?}");
    let chosen = format!("project:{}", project(&runtime));
    let at = rows.iter().position(|row| *row == chosen).expect("chosen");
    let (last, count) = (rows.len() - 1, rows.len());

    // From the project the thread is in, and round the ends.
    stroke(&mut runtime, Key::Down);
    on(&runtime, &rows[(at + 1) % count]);
    stroke(&mut runtime, Key::Home);
    on(&runtime, &rows[0]);
    stroke(&mut runtime, Key::Up);
    on(&runtime, &rows[last]);
    stroke(&mut runtime, Key::Down);
    on(&runtime, &rows[0]);
    stroke(&mut runtime, Key::End);
    on(&runtime, &rows[last]);
    assert_eq!(format!("project:{}", project(&runtime)), chosen);

    // Escape leaves it as it was, and the field has the caret.
    stroke(&mut runtime, Key::Escape);
    in_the_field(&runtime);
    assert_eq!(format!("project:{}", project(&runtime)), chosen);

    stroke(&mut runtime, Key::Up);
    let other = &rows[(at + count - 1) % count];
    let other = if other == "draft-add-project" {
        stroke(&mut runtime, Key::Up);
        &rows[last - 1]
    } else {
        other
    };
    on(&runtime, other);
    stroke(&mut runtime, Key::Enter);
    assert_eq!(format!("project:{}", project(&runtime)), *other);
    in_the_field(&runtime);
}

#[test]
fn a_new_threads_field_that_holds_words_keeps_its_arrows() {
    let mut runtime = scene("new-thread");
    click(&mut runtime, "message");
    let chosen = project(&runtime);
    letter(&mut runtime, "a");
    for key in [Key::Up, Key::Down] {
        stroke(&mut runtime, key);
        in_the_field(&runtime);
    }
    // Nor are they taken with Shift, which selects.
    stroke(&mut runtime, Key::Backspace);
    let mods = Mods {
        shift: true,
        ..Mods::default()
    };
    let key = Key::Down;
    runtime.key(KeyEvent { key, mods });
    settle(&mut runtime);
    in_the_field(&runtime);
    assert_eq!(project(&runtime), chosen);
}

#[test]
fn the_row_the_arrows_stand_on_is_in_sight() {
    let mut runtime = crate::scene_in("new-thread", (900.0, 360.0), || talia_native::scenes::NOW);
    more_projects(&mut runtime);
    click(&mut runtime, "message");
    let elements = runtime.elements();
    let list = elements
        .iter()
        .find(|one| one.key.as_deref() == Some("projects"));
    let list = list.expect("the list").rect;
    let mut inside = 0;
    for _ in 0..rows(&runtime).len() {
        stroke(&mut runtime, Key::Down);
        let elements = runtime.elements();
        let row = elements.iter().find(|one| one.focused).expect("a row").rect;
        let seen = row[1] >= list[1] - 1.0 && row[1] + row[3] <= list[1] + list[3] + 1.0;
        assert!(seen, "{row:?} in {list:?}");
        inside += 1;
    }
    assert!(inside > 3);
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
    let mut runtime = scene("tabs");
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
