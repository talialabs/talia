//! The command palette: what it lists, what its rows do, and its keys.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::scenes::NOW;
use talia_native_client::{Action, Call, Event};

use crate::window::{actions, main_of};
use crate::{scene, settle};

const PALETTE: &str = "palette";

pub(crate) fn chord(runtime: &mut Runtime<App>) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('k'),
        mods,
    });
    settle(runtime);
}

/// The palette, opened by its key.
fn opened() -> Runtime<App> {
    let mut runtime = scene("tools");
    chord(&mut runtime);
    assert!(runtime.find(PALETTE).is_some());
    runtime
}

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The rows as they are listed, each with its group.
fn rows(runtime: &Runtime<App>) -> Vec<(&'static str, String)> {
    let main = main_of(runtime);
    let listed = main.palette_listed(runtime.state.appearance(), NOW);
    let mut rows = Vec::new();
    for group in listed.groups {
        for entry in group.entries {
            rows.push((group.label, entry.name()));
        }
    }
    rows
}

fn group(runtime: &Runtime<App>, label: &str) -> Vec<String> {
    let rows = rows(runtime).into_iter();
    rows.filter(|row| row.0 == label).map(|row| row.1).collect()
}

fn first(runtime: &Runtime<App>) -> String {
    rows(runtime).remove(0).1
}

/// Runs the row of this name, as a press on it does.
fn pick(runtime: &mut Runtime<App>, name: &str) {
    let at = rows(runtime).iter().position(|row| row.1 == name);
    let at = at.unwrap_or_else(|| panic!("no {name} in {:?}", rows(runtime)));
    // By the keys: a row may stand below what is shown.
    runtime.update(|app, _| app.main_mut().expect("the main screen").palette_point(at));
    press(runtime, Key::Enter);
}

fn commands(runtime: &Runtime<App>) -> Vec<Value> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == "orchestration.dispatchCommand" => {
            Some(call.payload.clone())
        }
        _ => None,
    });
    asked.collect()
}

fn searches(runtime: &Runtime<App>) -> Vec<(u64, Call)> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "orchestration.searchThreads" => {
            Some((*number, call.clone()))
        }
        _ => None,
    });
    asked.collect()
}

/// Lets the time pass for which the field rests.
fn rest(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.palette_tick(NOW + 1_000);
    });
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, number: u64, matches: Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Ok(json!({ "matches": matches })),
    });
    runtime.update(|_, _| ());
    settle(runtime);
}

#[test]
fn it_opens_with_the_actions_and_the_threads_last_used_but_the_open_one() {
    let runtime = opened();
    assert_eq!(
        group(&runtime, "Actions"),
        [
            "New thread in Lighthouse",
            "New thread in...",
            "Link pull request to thread",
            "Show subagents",
            "Restart agent session",
            "New thread on feat/fog-signal",
            "Pin thread",
            "Settle thread",
            "Snooze",
            "Copy other",
            "Archive thread",
            "Delete",
            "Open beside…",
            "Layout…",
            "Go to file",
            "Search project contents",
            "Add project",
            "Change appearance",
            "Change theme",
            "Toggle theme editor",
            "Show short thread list",
            "Open pull requests",
            "Open issues",
            "Use talia in another app (MCP)",
            "Open usage",
            "Focus Next Workspace Area",
            "Focus Previous Workspace Area",
            "Show every shortcut",
            "Report a problem with talia",
            "Open settings",
            "Project settings",
        ]
    );
    let recent = group(&runtime, "Recent Threads");
    assert!(!recent.is_empty() && recent.len() <= 12, "{recent:?}");
    let open = main_of(&runtime)
        .thread_row()
        .expect("a thread")
        .title
        .clone();
    assert!(!recent.contains(&open), "{recent:?}");
}

#[test]
fn its_key_closes_it_and_so_does_escape() {
    let mut runtime = opened();
    chord(&mut runtime);
    assert!(runtime.find(PALETTE).is_none());
    chord(&mut runtime);
    press(&mut runtime, Key::Escape);
    assert!(runtime.find(PALETTE).is_none());
}

#[test]
fn a_list_of_choices_is_entered_and_left() {
    let mut runtime = opened();
    pick(&mut runtime, "Change appearance");
    assert_eq!(
        group(&runtime, "Change appearance"),
        ["System", "Light", "Black chrome", "Dark"]
    );
    press(&mut runtime, Key::Backspace);
    assert_eq!(first(&runtime), "New thread in Lighthouse");
    pick(&mut runtime, "Change appearance");
    typed(&mut runtime, "dark");
    press(&mut runtime, Key::Enter);
    assert!(runtime.find(PALETTE).is_none());
    assert_eq!(runtime.state.dark, Some(true));
}

/// What stands in the open palette's field.
#[track_caller]
fn words(runtime: &Runtime<App>) -> String {
    let palette = main_of(runtime).palette().expect("the palette");
    palette.input.text.clone()
}

#[test]
fn going_back_from_a_list_keeps_what_was_typed() {
    let mut runtime = opened();
    assert!(runtime.find("palette-back").is_none());
    typed(&mut runtime, "appear");
    press(&mut runtime, Key::Enter);
    assert_eq!(words(&runtime), "");

    // The arrow stands where the sign of searching did, and the field takes the keys again.
    runtime.click("palette-back");
    settle(&mut runtime);
    assert!(runtime.find("palette-back").is_none());
    assert_eq!(words(&runtime), "appear");
    // Not the whole word: that is the name of a settings page, which then stands first.
    typed(&mut runtime, "an");
    assert_eq!(words(&runtime), "appearan");

    // Escape goes the same way back.
    press(&mut runtime, Key::Enter);
    press(&mut runtime, Key::Escape);
    assert_eq!(words(&runtime), "appearan");
    assert_eq!(first(&runtime), "Change appearance");
}

#[test]
fn a_new_thread_is_started_in_the_picked_project() {
    let mut runtime = opened();
    pick(&mut runtime, "New thread in...");
    typed(&mut runtime, "harb");
    press(&mut runtime, Key::Enter);
    assert!(runtime.find(PALETTE).is_none());
    let draft = main_of(&runtime).new_draft().expect("a new thread");
    assert_eq!(draft.row.project_id, "p2");
}

#[test]
fn what_a_list_does_not_have_is_searched_everywhere() {
    let mut runtime = opened();
    pick(&mut runtime, "Change appearance");
    typed(&mut runtime, "open settings");
    assert_eq!(first(&runtime), "Open settings");
}

#[test]
fn the_open_thread_is_pinned_from_it() {
    let mut runtime = opened();
    let open = main_of(&runtime).thread_id().expect("open").to_owned();
    typed(&mut runtime, "pin");
    assert_eq!(first(&runtime), "Pin thread");
    press(&mut runtime, Key::Enter);
    assert!(runtime.find(PALETTE).is_none());
    let sent = commands(&runtime).pop().expect("a command");
    assert_eq!(sent["type"], "thread.pin");
    assert_eq!(sent["threadId"], open.as_str());
}

#[test]
fn a_greater_sign_lists_only_the_actions() {
    let mut runtime = opened();
    typed(&mut runtime, ">");
    assert_eq!(rows(&runtime).len(), group(&runtime, "Actions").len());
    typed(&mut runtime, "lamp");
    assert!(rows(&runtime).is_empty(), "{:?}", rows(&runtime));
    rest(&mut runtime);
    assert!(searches(&runtime).is_empty());
}

#[test]
fn threads_are_found_by_their_titles_and_their_messages() {
    let mut runtime = opened();
    typed(&mut runtime, "lamp");
    assert!(
        group(&runtime, "Threads").contains(&"Lamp schedule for the winter".to_owned()),
        "{:?}",
        rows(&runtime)
    );
    rest(&mut runtime);
    let (number, call) = searches(&runtime).pop().expect("a search");
    assert_eq!(call.payload, json!({"query": "lamp"}));
    let found = json!({"threadId": "t6", "projectId": "p1", "source": "user",
        "snippet": "Which lamp is lit?", "messageCreatedAt": null, "quality": 1.0, "hits": 1,
        "messageId": "m"});
    answer(&mut runtime, number, json!([found]));
    assert_eq!(
        group(&runtime, "In messages").len(),
        1,
        "{:?}",
        rows(&runtime)
    );
    // It is the last row.
    press(&mut runtime, Key::Up);
    press(&mut runtime, Key::Enter);
    assert!(runtime.find(PALETTE).is_none());
    assert_eq!(main_of(&runtime).thread_id(), Some("t6"));
}

#[test]
fn it_says_so_when_nothing_matches() {
    let mut runtime = opened();
    typed(&mut runtime, "qqqqq");
    assert!(rows(&runtime).is_empty());
    rest(&mut runtime);
    let number = searches(&runtime).pop().expect("a search").0;
    answer(&mut runtime, number, json!([]));
    assert!(runtime.find("palette-empty").is_some());
}

#[test]
fn it_opens_over_the_settings_and_keeps_other_keys_to_itself() {
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Providers);
    settle(&mut runtime);
    chord(&mut runtime);
    assert!(runtime.find(PALETTE).is_some());
    // No thread is in front, so there is nothing to do with one.
    assert!(!group(&runtime, "Actions").contains(&"Pin thread".to_owned()));
    typed(&mut runtime, "appearance");
    press(&mut runtime, Key::Escape);
    assert!(runtime.find(PALETTE).is_none());
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
}

#[test]
fn the_issues_page_is_opened_from_it_and_has_no_thread_in_front() {
    let mut runtime = opened();
    typed(&mut runtime, "issues");
    press(&mut runtime, Key::Enter);
    assert!(main_of(&runtime).page().is_some());
    chord(&mut runtime);
    assert!(!group(&runtime, "Actions").contains(&"Pin thread".to_owned()));
}

#[test]
fn what_is_chosen_is_not_left_under_the_usage_page() {
    let mut runtime = opened();
    typed(&mut runtime, "usage");
    press(&mut runtime, Key::Enter);
    assert!(runtime.find("usage").is_some());
    chord(&mut runtime);
    typed(&mut runtime, ">open settings");
    press(&mut runtime, Key::Enter);
    assert!(runtime.find("usage").is_none());
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Appearance));
}

#[test]
fn usage_asks_before_what_is_written_in_the_settings_is_lost() {
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Scheduled);
    main.new_task();
    assert!(main.task_editor().is_some());
    settle(&mut runtime);
    chord(&mut runtime);
    typed(&mut runtime, "usage");
    press(&mut runtime, Key::Enter);
    let main = main_of(&runtime);
    assert!(main.task_editor().is_some());
    assert!(main.page().is_none());
    let asked = |(_, title, _): &(_, String, _)| title == "Leave Settings to see the usage?";
    assert!(main.notices_said().iter().any(asked));
}

#[test]
fn a_pointer_at_rest_under_the_list_chooses_nothing() {
    let mut runtime = opened();
    let place = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let row = elements.iter().find(|one| one.key.as_deref() == Some(key));
        let [x, y, w, h] = row.expect("a row").rect;
        (x + w / 2.0, y + h / 2.0)
    };
    let (x, y) = place(&runtime, "palette-3");
    chord(&mut runtime);
    // It rests where a row comes to stand.
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    chord(&mut runtime);
    let lit = |runtime: &Runtime<App>| main_of(runtime).palette_highlighted(100);
    assert_eq!(lit(&runtime), 0);
    // It moves over it, and then the rows change under it.
    runtime.pointer_move(x + 2.0, y + 1.0);
    settle(&mut runtime);
    assert_eq!(lit(&runtime), 3);
    runtime.key(KeyEvent::from(Key::Text("a".to_owned())));
    settle(&mut runtime);
    assert_eq!(lit(&runtime), 0);
}

/// A server that has only just connected brings its projects while the palette is open. The row that
/// was chosen moves down by them, and Return runs that one.
#[test]
fn rows_that_come_above_do_not_take_return_from_the_chosen_one() {
    let mut runtime = opened();
    let full = std::sync::Arc::clone(&main_of(&runtime).view.shell);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        std::sync::Arc::make_mut(&mut main.view.shell)
            .projects
            .clear();
    });
    settle(&mut runtime);
    let place = |runtime: &Runtime<App>| {
        let mut rows = rows(runtime).into_iter();
        rows.position(|row| row.1 == "Change theme").expect("a row")
    };
    let before = place(&runtime);
    for _ in 0..before {
        press(&mut runtime, Key::Down);
    }
    runtime.update(|app, _| app.main_mut().expect("the main screen").view.shell = full);
    settle(&mut runtime);
    assert!(place(&runtime) > before, "nothing came above it");
    press(&mut runtime, Key::Enter);
    let page = main_of(&runtime).palette().map(|palette| palette.page);
    assert_eq!(page, Some(talia_native::app::palette::Page::Theme));
}

/// Two projects of one name and path on two servers are told apart by the machine, in what is
/// drawn and in what is spoken.
#[test]
fn equal_projects_on_two_machines_are_told_apart() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        app.put_aside_scripted("env-far");
        let (_, fill) = { talia_native::scenes::ALL.iter() }
            .find(|(name, _)| *name == "tools")
            .expect("the scene");
        fill(app);
        app.main_mut().expect("the shown server").environment = "Workshop".into();
        app.scripted_aside("env-far").expect("Far").environment = "Attic".into();
    });
    settle(&mut runtime);
    chord(&mut runtime);
    let options = |runtime: &Runtime<App>| -> Vec<String> {
        { runtime.elements().into_iter() }
            .filter(|one| one.role == "option")
            .filter_map(|one| one.label)
            .collect()
    };
    let mut waiting = 0;
    for (words, name) in [
        ("harbour", "Harbour map"),
        ("new thread in harb", "New thread in Harbour map"),
    ] {
        for _ in 0..waiting {
            runtime.key(KeyEvent::from(Key::Backspace));
        }
        typed(&mut runtime, words);
        waiting = words.len();
        let listed = options(&runtime);
        for machine in ["Workshop", "Attic"] {
            let row = format!("{name}, {machine}");
            let found = listed.iter().filter(|one| **one == row).count();
            assert_eq!(found, 1, "{row}: {listed:?}");
        }
    }
}

/// Two threads of one name on two servers are told apart by the machine, and each says its status.
#[test]
fn a_threads_row_says_its_status_and_its_machine() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        app.put_aside_scripted("env-far");
        let (_, fill) = { talia_native::scenes::ALL.iter() }
            .find(|(name, _)| *name == "tools")
            .expect("the scene");
        fill(app);
        app.main_mut().expect("the shown server").environment = "Workshop".into();
        app.scripted_aside("env-far").expect("Far").environment = "Attic".into();
    });
    settle(&mut runtime);
    chord(&mut runtime);
    typed(&mut runtime, "tide tables");
    let listed: Vec<String> = { runtime.elements().into_iter() }
        .filter(|one| one.role == "option")
        .filter_map(|one| one.label)
        .collect();
    for machine in ["Workshop", "Attic"] {
        let row = format!("May I delete the old tide tables?, Pending Approval, {machine}");
        let found = listed.iter().filter(|one| **one == row).count();
        assert_eq!(found, 1, "{row}: {listed:?}");
    }
}

#[test]
fn fast_worktree_checkout_is_listed_only_for_a_server_that_can_clone() {
    let mut runtime = opened();
    typed(&mut runtime, "fast worktree checkout");
    let listed = |runtime: &Runtime<App>| {
        let mut rows = rows(runtime).into_iter();
        rows.any(|row| row.1 == "Fast worktree checkout")
    };
    assert!(!listed(&runtime));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["fastWorktreeCheckout"] = json!(true);
        main.set_config(&config);
    });
    settle(&mut runtime);
    assert!(listed(&runtime));
}

/// A thread of another machine has its project's icon, which that machine knows.
#[test]
fn a_thread_of_another_machine_has_the_icon_of_its_project() {
    let mut runtime = scene("icons-two-machines");
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    for one in &mut Arc::make_mut(&mut tower.view.shell).projects {
        Arc::make_mut(one).project_icon = Some(json!({"kind": "emoji", "emoji": "🐟"}));
    }
    settle(&mut runtime);
    chord(&mut runtime);
    let has = |runtime: &Runtime<App>| {
        let words = crate::project_icons::words_in(runtime, "palette-list");
        words.iter().any(|one| one == "🐟")
    };
    // The recent ones are the last of the list, below what one sees of it at first.
    press(&mut runtime, Key::Up);
    settle(&mut runtime);
    assert!(has(&runtime), "among the recent ones");
    typed(&mut runtime, "trim the lamp wick");
    assert!(has(&runtime), "among those found");
}
