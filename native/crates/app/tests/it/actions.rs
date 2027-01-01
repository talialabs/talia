//! A project's actions: the form of one, the question before it is deleted, what the repository's
//! `t3.json` offers, and one round of all of it against the real server.

use std::time::Instant;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::{Action, Event, NOT_REACHED, News, Refusal, Store};
use talia_native_testing::{Home, PATIENCE, Server as Talia};

use crate::{FRAME, enter, scene, scene_in, settle};

/// The calls of one method that the app has asked for: their numbers and payloads.
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let of = |action: &Action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    };
    actions.iter().filter_map(of).collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

/// A scene whose server has told its configuration, so that what it answers to a save is kept.
fn configured(name: &str) -> Runtime<App> {
    let mut runtime = scene(name);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"settings": {}}));
    });
    settle(&mut runtime);
    runtime
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

/// The list of actions that a saved change sends, and the number of its call.
fn saved(runtime: &Runtime<App>) -> (usize, u64, Value) {
    let saves = calls(runtime, "server.updateSettings");
    let (number, payload) = saves.last().expect("a save");
    let entry = &payload["patch"]["projectSettingsOverrides"]["p1"];
    (saves.len(), *number, entry["defaultProjectScripts"].clone())
}

/// The settings a server answers with once it has taken `list`.
fn settings_with(list: &Value) -> Value {
    json!({"projectSettingsOverrides": {"p1": {"defaultProjectScripts": list}}})
}

fn names(list: &Value) -> Vec<&str> {
    let list = list.as_array().expect("a list");
    list.iter().filter_map(|one| one["name"].as_str()).collect()
}

#[test]
fn an_edit_is_saved_once_and_the_form_goes_when_the_server_has_it() {
    let mut runtime = configured("actions");
    press(&mut runtime, "actions");
    press(&mut runtime, "edit-action-1");
    // The name has the keyboard.
    for letter in " all".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    press(&mut runtime, "action-on-settle");
    press(&mut runtime, "save-action");
    let (count, number, list) = saved(&runtime);
    assert_eq!(count, 1);
    assert_eq!(names(&list), ["Test", "Lint all"]);
    assert_eq!(list[1]["command"], "cargo clippy");
    assert_eq!(list[1]["runOnSettle"], true);
    // While it is on its way nothing else is saved.
    runtime.click("save-action");
    settle(&mut runtime);
    assert_eq!(saved(&runtime).0, 1);
    assert!(runtime.find("action-form").is_some());
    answer(&mut runtime, number, Ok(settings_with(&list)));
    assert!(runtime.find("action-form").is_none());
    press(&mut runtime, "actions");
    let shown: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter_map(|element| element.accessible_name)
        .collect();
    assert!(
        shown.iter().any(|name| name == "Run Lint all (on settle)"),
        "{shown:?}"
    );
}

#[test]
fn a_written_action_stays_when_another_form_is_asked_for() {
    let mut runtime = configured("actions");
    let typed = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("main");
        main.shown_form().map(|form| form.name.text.clone())
    };
    press(&mut runtime, "actions");
    press(&mut runtime, "add-action");
    runtime.key(KeyEvent::from(Key::Text("D".to_owned())));
    press(&mut runtime, "actions");
    press(&mut runtime, "add-action");
    assert_eq!(typed(&runtime).as_deref(), Some("D"));
    press(&mut runtime, "actions");
    press(&mut runtime, "edit-action-0");
    assert_eq!(typed(&runtime).as_deref(), Some("D"));
}

fn escape(runtime: &mut Runtime<App>) {
    runtime.key(KeyEvent::from(Key::Escape));
    settle(runtime);
}

/// What has the keyboard.
fn at(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

/// The card stays where it stands beside the conversation, as in the web app; over the window, in a
/// narrow one, it goes last.
#[test]
fn escape_closes_the_icons_then_the_form_then_the_card() {
    for (size, floats) in [(SIZE, false), ((400.0, 860.0), true)] {
        for opener in ["add-action", "edit-action-0"] {
            let mut runtime = scene_in("actions", size, || scenes::NOW);
            if floats {
                press(&mut runtime, "details-toggle");
            }
            press(&mut runtime, "actions");
            press(&mut runtime, opener);
            runtime.key(KeyEvent::from(Key::Text("D".to_owned())));
            press(&mut runtime, "action-icon");
            assert!(runtime.find("action-icon-test").is_some());

            escape(&mut runtime);
            assert!(runtime.find("action-icon-test").is_none(), "{opener}");
            assert!(runtime.find("action-form").is_some(), "{opener}");
            assert_eq!(at(&runtime).as_deref(), Some("action-icon"), "{opener}");

            escape(&mut runtime);
            assert!(runtime.find("action-form").is_none(), "{opener}");
            assert_eq!(at(&runtime).as_deref(), Some("actions"), "{opener}");

            escape(&mut runtime);
            assert_eq!(runtime.find("actions").is_none(), floats, "{opener}");
        }
    }
}

#[test]
fn the_form_of_the_first_action_gives_the_keyboard_back() {
    let mut runtime = configured("tools");
    press(&mut runtime, "add-first-action");
    // From the field, which would only let go of the keyboard.
    runtime.key(KeyEvent::from(Key::Text("D".to_owned())));
    escape(&mut runtime);
    assert!(runtime.find("action-form").is_none());
    assert_eq!(at(&runtime).as_deref(), Some("add-first-action"));

    press(&mut runtime, "add-first-action");
    press(&mut runtime, "cancel-action");
    assert!(runtime.find("action-form").is_none());
    assert_eq!(at(&runtime).as_deref(), Some("add-first-action"));
    assert!(calls(&runtime, "server.updateSettings").is_empty());
}

#[test]
fn a_save_the_server_refuses_keeps_what_was_typed() {
    let mut runtime = configured("actions");
    press(&mut runtime, "actions");
    press(&mut runtime, "edit-action-0");
    press(&mut runtime, "save-action");
    let (_, number, _) = saved(&runtime);
    let refusal = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The socket closed.".to_owned(),
    };
    answer(&mut runtime, number, Err(refusal));
    assert!(runtime.find("action-form").is_some());
    let main = runtime.state.main().expect("main");
    let problem = main
        .action_form
        .as_ref()
        .and_then(|form| form.problem.clone());
    assert_eq!(
        problem.as_deref(),
        Some("No answer from the server; the change may have been saved.")
    );
    // And it can be tried again.
    press(&mut runtime, "save-action");
    assert_eq!(saved(&runtime).0, 2);
}

#[test]
fn deleting_asks_first_and_a_double_click_does_not_answer() {
    let mut runtime = configured("actions");
    press(&mut runtime, "actions");
    press(&mut runtime, "edit-action-0");
    // At once: the second press of the double click that asked.
    runtime.click("delete-action");
    runtime.frame(FRAME);
    assert!(runtime.find("action-question").is_some());
    runtime.click("confirm-delete-action");
    settle(&mut runtime);
    let taken = calls(&runtime, "server.updateSettings");
    assert!(taken.is_empty(), "{taken:?}");
    assert!(runtime.find("action-question").is_some());

    runtime.frame(1.0);
    press(&mut runtime, "keep-action");
    assert!(runtime.find("action-question").is_none());
    assert!(calls(&runtime, "server.updateSettings").is_empty());

    press(&mut runtime, "delete-action");
    // Escape says no.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("action-question").is_none());

    press(&mut runtime, "delete-action");
    runtime.frame(1.0);
    press(&mut runtime, "confirm-delete-action");
    let (count, _, list) = saved(&runtime);
    assert_eq!(count, 1);
    assert_eq!(names(&list), ["Lint"]);
    assert!(runtime.find("action-form").is_none());
    assert!(runtime.find("action-question").is_none());
}

#[test]
fn what_the_repository_offers_is_shown_with_its_command_and_taken_in() {
    let mut runtime = configured("actions-menu");
    let names_shown: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter_map(|element| element.accessible_name)
        .collect();
    let wanted = "Import Install (setup): pnpm install --frozen-lockfile";
    assert!(
        names_shown.iter().any(|name| name == wanted),
        "{names_shown:?}"
    );
    press(&mut runtime, "import-action-0");
    let (_, number, list) = saved(&runtime);
    assert_eq!(names(&list), ["Test", "Lint", "Install"]);
    assert_eq!(list[2]["command"], "pnpm install --frozen-lockfile");
    assert_eq!(list[2]["runOnWorktreeCreate"], true);
    answer(&mut runtime, number, Ok(settings_with(&list)));
    // What is taken in is no longer offered.
    press(&mut runtime, "actions");
    let main = runtime.state.main().expect("main");
    let offered: Vec<String> = main
        .offered_actions(false)
        .into_iter()
        .map(|offer| offer.name)
        .collect();
    assert_eq!(offered, ["Dev server"]);
}

#[test]
fn the_action_run_last_stands_for_the_list() {
    let mut runtime = scene("actions");
    press(&mut runtime, "actions");
    press(&mut runtime, "run-action-1");
    press(&mut runtime, "run-action");
    let main = runtime.state.main().expect("main");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let ran: Vec<&str> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Run(script) => Some(script.command.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ran, ["cargo clippy", "cargo clippy"]);
}

#[test]
fn an_actions_terminal_has_a_number_for_a_name() {
    let mut runtime = scene("actions");
    press(&mut runtime, "actions");
    press(&mut runtime, "run-action-1");
    // Another at once: the server has not listed the first one's terminal yet, so it has its own.
    press(&mut runtime, "actions");
    press(&mut runtime, "run-action-0");
    let main = runtime.state.main().expect("main");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let names: Vec<String> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Run(script) => Some(main.terminal_title(&script.terminal)),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["Terminal 1", "Terminal 2"]);
}

/// Holds the pointer down on `key`, lets `meanwhile` happen, and lets go at the same place.
fn press_across(runtime: &mut Runtime<App>, key: &str, meanwhile: impl FnOnce(&mut Runtime<App>)) {
    let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    meanwhile(runtime);
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn action(id: &str, name: &str, command: &str) -> Value {
    json!({"id": id, "name": name, "command": command, "icon": "play",
        "runOnWorktreeCreate": false})
}

/// The server says the project of the scene has this list now.
fn list_is(runtime: &mut Runtime<App>, list: &[Value]) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"settings": settings_with(&json!(list))}));
    });
    settle(runtime);
}

/// The commands that were started.
fn ran(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main().expect("main");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let command = |action: &Action| match action {
        Action::Run(script) => Some(script.command.clone()),
        _ => None,
    };
    actions.iter().filter_map(command).collect()
}

/// The titles of the messages over the window.
fn said(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main().expect("main");
    let said = main.notices_said().into_iter();
    said.map(|(_, title, _)| title).collect()
}

fn problem(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("main");
    let form = main.action_form.as_ref().expect("a form");
    form.problem.clone().unwrap_or_default()
}

#[test]
fn a_press_runs_what_was_on_the_row_or_nothing() {
    let test = action("test", "Test", "cargo test");
    let lint = action("lint", "Lint", "cargo clippy");
    let deploy = action("deploy", "Deploy", "./deploy production");
    let mut runtime = configured("actions");
    press(&mut runtime, "actions");
    // Another window deletes the first one while the pointer is down on it.
    press_across(&mut runtime, "run-action-0", |runtime| {
        list_is(runtime, &[deploy.clone(), lint.clone()]);
    });
    assert_eq!(ran(&runtime), [""; 0]);
    // The same for the one that stands for the list, with the id kept and the command changed.
    let other = action("deploy", "Deploy", "./deploy staging");
    press_across(&mut runtime, "run-action", |runtime| {
        list_is(runtime, &[other.clone(), lint.clone()]);
    });
    assert_eq!(ran(&runtime), [""; 0]);
    // And the pencil opens no other form.
    press_across(&mut runtime, "edit-action-0", |runtime| {
        list_is(runtime, &[test.clone(), lint.clone()]);
    });
    assert!(runtime.find("action-form").is_none());

    // A handler of a row that was drawn before a change says so.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.run_action("deploy", "./deploy production", None);
        main.edit_action("test", "cargo test --release");
    });
    settle(&mut runtime);
    assert_eq!(ran(&runtime), [""; 0]);
    let said = said(&runtime);
    assert!(
        said.iter().any(|title| title == "Nothing was run"),
        "{said:?}"
    );
    assert!(
        said.iter().any(|title| title == "Nothing was opened"),
        "{said:?}"
    );
    assert!(runtime.find("action-form").is_none());

    press(&mut runtime, "run-action-0");
    assert_eq!(ran(&runtime), ["cargo test"]);
}

#[test]
fn an_import_takes_the_offer_that_was_on_the_row_or_nothing() {
    let mut runtime = configured("actions-menu");
    // Closed and opened again: the file is being read once more.
    press(&mut runtime, "actions");
    press(&mut runtime, "actions");
    let reads = calls(&runtime, "projects.readFile");
    let number = reads.last().expect("a read").0;
    let file = r#"{"scripts": [{"name": "Dev server", "command": "run dev"}]}"#;
    press_across(&mut runtime, "import-action-0", |runtime| {
        answer(
            runtime,
            number,
            Ok(json!({"contents": file, "truncated": false})),
        );
    });
    let saves = calls(&runtime, "server.updateSettings");
    assert!(saves.is_empty(), "{saves:?}");
}

#[test]
fn the_form_and_the_question_leave_alone_what_took_the_actions_place() {
    let test = action("test", "Test", "cargo test");
    let lint = action("lint", "Lint", "cargo clippy");
    let replaced = action("test", "Test", "./deploy production");
    let mut runtime = configured("actions");
    press(&mut runtime, "actions");
    press(&mut runtime, "edit-action-0");
    press(&mut runtime, "delete-action");
    runtime.frame(1.0);
    // Deleted elsewhere and made anew under the same id, while the question is open.
    press_across(&mut runtime, "confirm-delete-action", |runtime| {
        list_is(runtime, &[replaced.clone(), lint.clone()]);
    });
    assert!(runtime.find("action-question").is_none());
    let gone =
        "This action was changed or removed since the form opened. Open it again to change it.";
    assert_eq!(problem(&runtime), gone);
    // Also when the old one seems to be back.
    list_is(&mut runtime, &[test, lint]);
    press(&mut runtime, "delete-action");
    assert!(runtime.find("action-question").is_none());
    press(&mut runtime, "save-action");
    assert_eq!(problem(&runtime), gone);
    let saves = calls(&runtime, "server.updateSettings");
    assert!(saves.is_empty(), "{saves:?}");
}

#[test]
fn nothing_is_saved_before_the_settings_have_arrived() {
    let unloaded = "The server's settings have not arrived yet; nothing was changed.";
    let mut runtime = scene("actions");
    press(&mut runtime, "actions");
    press(&mut runtime, "edit-action-0");
    press(&mut runtime, "save-action");
    assert_eq!(problem(&runtime), unloaded);
    press(&mut runtime, "delete-action");
    runtime.frame(1.0);
    press(&mut runtime, "confirm-delete-action");
    assert_eq!(problem(&runtime), unloaded);
    let saves = calls(&runtime, "server.updateSettings");
    assert!(saves.is_empty(), "{saves:?}");

    let mut runtime = scene("actions-menu");
    press(&mut runtime, "import-action-0");
    let saves = calls(&runtime, "server.updateSettings");
    assert!(saves.is_empty(), "{saves:?}");
    assert_eq!(said(&runtime), ["Failed to import Install"]);
}

#[test]
fn what_the_client_cannot_read_stays_when_the_list_is_saved() {
    let odd = json!({"id": "greet", "command": 5, "added-later": true});
    let test = action("test", "Test", "cargo test");
    let mut runtime = configured("actions");
    list_is(&mut runtime, &[odd.clone(), test]);
    press(&mut runtime, "actions");
    press(&mut runtime, "edit-action-0");
    press(&mut runtime, "save-action");
    let (_, _, list) = saved(&runtime);
    assert_eq!(list[0], odd);
    assert_eq!(names(&list), ["Test"]);
}

#[test]
fn return_starts_a_new_line_of_the_command() {
    let mut runtime = configured("actions");
    press(&mut runtime, "actions");
    press(&mut runtime, "edit-action-0");
    press(&mut runtime, "action-command");
    runtime.key(KeyEvent::from(Key::Enter));
    for letter in "ls".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(calls(&runtime, "server.updateSettings").is_empty());
    press(&mut runtime, "save-action");
    let (_, _, list) = saved(&runtime);
    assert_eq!(list[0]["command"], "cargo test\nls");
}

/// The scene's server, able to do what `capabilities` says, with this list of actions.
fn able(capabilities: &Value, list: &[Value]) -> Runtime<App> {
    let mut runtime = scene("actions");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({
            "environment": {"capabilities": capabilities},
            "settings": settings_with(&json!(list)),
        }));
    });
    settle(&mut runtime);
    runtime
}

/// An action whose server listens on 5173, and whose preview opens when it is run.
fn serving(url: &str) -> Value {
    json!({"id": "dev", "name": "Dev", "command": "run dev", "previewUrl": url,
           "autoOpenPreview": true})
}

/// The command of the run that was started is in the terminal now.
fn typed(runtime: &mut Runtime<App>, tag: u64) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let run = view.run.as_mut().expect("a run");
        std::sync::Arc::make_mut(run).typed = Some(tag);
        main.show_at_once(view);
        main.open_run_preview(tx);
    });
    settle(runtime);
}

/// The server found these, as it says on the list that is followed.
fn listening(runtime: &mut Runtime<App>, servers: &Value) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let number = actions.iter().rev().find_map(|action| match action {
            Action::Follow { number, follow }
                if follow.method == "subscribeDiscoveredLocalServers" =>
            {
                Some(*number)
            }
            _ => None,
        });
        let news = News::Values(vec![json!({ "servers": servers })]);
        let number = number.expect("the list is followed");
        main.heard(Event::Streamed { number, news });
    });
    settle(runtime);
}

/// A server on 5173 that the process `pid` of this thread's terminal runs.
fn found(pid: u32, thread: &str) -> Value {
    json!([{"host": "localhost", "port": 5173, "url": "http://localhost:5173/", "pid": pid,
            "terminal": {"threadId": thread, "terminalId": "one"}}])
}

#[test]
fn an_icon_and_an_address_are_saved_with_the_action() {
    let mut runtime = configured("actions");
    press(&mut runtime, "actions");
    press(&mut runtime, "edit-action-0");
    press(&mut runtime, "action-icon");
    press(&mut runtime, "action-icon-debug");
    press(&mut runtime, "action-preview-url");
    for letter in "localhost:5173".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    press(&mut runtime, "action-open-preview");
    press(&mut runtime, "save-action");
    let (_, _, list) = saved(&runtime);
    assert_eq!(list[0]["icon"], "debug");
    assert_eq!(list[0]["previewUrl"], "localhost:5173");
    assert_eq!(list[0]["autoOpenPreview"], true);
}

#[test]
fn an_arrow_goes_over_the_icons_and_only_a_press_takes_one() {
    let mut runtime = scene("actions-icons");
    let on = |runtime: &Runtime<App>| -> Vec<String> {
        let all = runtime.elements().into_iter();
        let icons = all.filter(|one| one.effective_fill.is_some_and(|ground| ground.a > 0.0));
        icons
            .filter_map(|one| one.key)
            .filter(|key| key.starts_with("action-icon-"))
            .collect()
    };
    let before = on(&runtime);
    assert_eq!(before.len(), 1, "{before:?}");
    let first = before[0].clone();
    runtime.update(move |_, tx| tx.focus(first, true));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Right));
    settle(&mut runtime);
    assert_eq!(on(&runtime), before, "the icons are still shown");
    runtime.key(KeyEvent::from(Key::Text(" ".into())));
    settle(&mut runtime);
    assert!(on(&runtime).is_empty(), "choosing closes them");
    let all = runtime.elements().into_iter();
    let held = all.filter(|one| one.focused).find_map(|one| one.key);
    assert_eq!(held.as_deref(), Some("action-icon"));
}

#[test]
fn the_address_opens_in_a_tab_once_the_command_is_typed() {
    let browser = json!({"serverBrowser": true});
    let mut runtime = able(&browser, &[serving("localhost:5173")]);
    press(&mut runtime, "run-action");
    assert!(calls(&runtime, "preview.open").is_empty());
    typed(&mut runtime, 1);
    let opened = calls(&runtime, "preview.open");
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert_eq!(opened[0].1["threadId"], "t1");
    assert_eq!(opened[0].1["url"], "http://localhost:5173/");
    // What is said again opens nothing again.
    typed(&mut runtime, 1);
    assert_eq!(calls(&runtime, "preview.open").len(), 1);

    // A row whose address changed under the pointer runs and opens nothing.
    press(&mut runtime, "actions");
    press_across(&mut runtime, "run-action-0", |runtime| {
        list_is(runtime, &[serving("https://example.com/")]);
    });
    assert_eq!(ran(&runtime), ["run dev"]);
}

#[test]
fn the_server_of_an_action_is_stopped_from_the_card() {
    let stops = json!({"localServerStop": true});
    let mut runtime = able(&stops, &[serving("http://localhost:5173")]);
    assert!(runtime.find("stop-action").is_none());
    // Another thread's server is not this one's to stop.
    listening(&mut runtime, &found(42, "t2"));
    assert!(runtime.find("stop-action").is_none());
    listening(&mut runtime, &found(42, "t1"));
    // Another process listens by the time the pointer is let go.
    press_across(&mut runtime, "stop-action", |runtime| {
        listening(runtime, &found(43, "t1"));
    });
    assert!(calls(&runtime, "preview.stopLocalServer").is_empty());
    press(&mut runtime, "stop-action");
    // Once, however often it is pressed while it is on its way.
    runtime.click("stop-action");
    settle(&mut runtime);
    let stopped = calls(&runtime, "preview.stopLocalServer");
    assert_eq!(stopped.len(), 1, "{stopped:?}");
    assert_eq!(stopped[0].1, json!({"pid": 43, "port": 5173}));
    let refusal = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The socket closed.".to_owned(),
    };
    answer(&mut runtime, stopped[0].0, Err(refusal));
    assert_eq!(said(&runtime), ["Could not stop server"]);
}

#[test]
fn the_action_run_last_is_first_again_after_a_restart() {
    let home = Home::new();
    let store = || Store::in_home(&home.path().join("home"));
    let started = || {
        let mut runtime = scene("actions");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.load_preferences(store());
        });
        settle(&mut runtime);
        runtime
    };
    let mut runtime = started();
    press(&mut runtime, "actions");
    press(&mut runtime, "run-action-1");
    let mut runtime = started();
    press(&mut runtime, "run-action");
    assert_eq!(ran(&runtime), ["cargo clippy"]);
}

#[test]
fn the_form_is_saved_from_a_window_it_is_taller_than() {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW);
    let mut runtime = host.headless_runtime((SIZE.0, 500.0), Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(name, _)| *name == "actions-icons")
        .expect("a scene");
    fill(&mut runtime.state);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"settings": {}}));
    });
    settle(&mut runtime);
    let (x, _) = runtime.find("action-name").expect("the form");
    // Down, to what stands below.
    runtime.wheel(x, 250.0, -2000.0);
    settle(&mut runtime);
    let (_, y) = runtime.find("save-action").expect("Save");
    assert!(y < 500.0, "Save is below the window at {y}");
    press(&mut runtime, "save-action");
    assert_eq!(saved(&runtime).0, 1);
}

/// Draws until `done`, giving the server the time it takes.
fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&mut Runtime<App>) -> bool) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(start.elapsed() < PATIENCE, "no {what}");
        runtime.frame(FRAME);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn now() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().expect("a time");
    i64::try_from(since.as_millis()).expect("a time")
}

#[test]
fn an_action_is_taken_from_the_file_run_changed_and_deleted_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    std::fs::write(
        home.path().join("project/t3.json"),
        r#"{"scripts": [{"name": "Greet", "command": "echo sum-$((40+2))"}]}"#,
    )
    .expect("a file");
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the card and the settings", |runtime| {
        let loaded = runtime
            .state
            .main()
            .map(|main| main.server_config().loaded());
        loaded == Some(true) && runtime.find("add-first-action").is_some()
    });

    let listed = |runtime: &Runtime<App>| -> Vec<String> {
        let main = runtime.state.main().expect("main");
        let actions = main.project_actions();
        actions.into_iter().map(|action| action.command).collect()
    };
    runtime.click("actions");
    until(&mut runtime, "the offer", |runtime| {
        runtime.find("import-action-0").is_some()
    });
    runtime.click("import-action-0");
    until(&mut runtime, "the action", |runtime| {
        listed(runtime) == ["echo sum-$((40+2))"]
    });

    runtime.click("run-action");
    until(&mut runtime, "what it prints", |runtime| {
        let main = runtime.state.main().expect("main");
        let run = main.view.run.as_deref();
        run.is_some_and(|run| run.detail.output.text.contains("sum-42"))
    });
    runtime.click("close-run");

    runtime.click("actions");
    until(&mut runtime, "the list", |runtime| {
        runtime.find("edit-action-0").is_some()
    });
    runtime.click("edit-action-0");
    runtime.frame(FRAME);
    enter(&mut runtime, " again");
    until(&mut runtime, "the change", |runtime| {
        let main = runtime.state.main().expect("main");
        let actions = main.project_actions();
        actions.iter().any(|action| action.name == "Greet again")
            && runtime.find("action-form").is_none()
    });

    runtime.click("actions");
    until(&mut runtime, "the list", |runtime| {
        runtime.find("edit-action-0").is_some()
    });
    runtime.click("edit-action-0");
    runtime.frame(FRAME);
    // The terminal it ran in stands below the conversation, and the form is taller than what is
    // left beside it.
    let (x, y) = runtime.find("action-name").expect("the form");
    runtime.wheel(x, y, -2000.0);
    runtime.frame(1.0);
    runtime.click("delete-action");
    runtime.frame(FRAME);
    runtime.frame(1.0);
    runtime.click("confirm-delete-action");
    until(&mut runtime, "the action to go", |runtime| {
        listed(runtime).is_empty()
    });
    tokio.block_on(server.kill());
}
