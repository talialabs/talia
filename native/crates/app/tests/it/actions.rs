//! A project's actions: the form of one, the question before it is deleted, what the repository's
//! `t3.json` offers, and one round of all of it against the real server.

use std::time::Instant;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, PATIENCE, Server as Talia};

use crate::{FRAME, enter, scene, settle};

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
    assert!(shown.iter().any(|name| name == "Run Lint all"), "{shown:?}");
}

#[test]
fn a_save_the_server_refuses_keeps_what_was_typed() {
    let mut runtime = scene("actions");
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
    let mut runtime = scene("actions");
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
    let wanted = "Import Install: pnpm install --frozen-lockfile";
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
        .offered_actions()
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
    until(&mut runtime, "the card", |runtime| {
        runtime.find("add-first-action").is_some()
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
    runtime.click("delete-action");
    runtime.frame(FRAME);
    runtime.frame(1.0);
    runtime.click("confirm-delete-action");
    until(&mut runtime, "the action to go", |runtime| {
        listed(runtime).is_empty()
    });
    tokio.block_on(server.kill());
}
