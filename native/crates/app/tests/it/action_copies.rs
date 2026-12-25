//! The actions, and the other settings, of a project that two machines have: "Desk" is shown.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::{App, Main, Server};
use talia_native_client::connection::State as Connection;
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::window::main_of;
use crate::{scene, settle};

fn desk<T>(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main) -> T) -> T {
    act(runtime.state.main_mut().expect("the main screen"))
}

fn tower<T>(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main) -> T) -> T {
    act(runtime
        .state
        .scripted_aside("env-tower")
        .expect("the tower"))
}

/// The changes of the settings sent to a server, each with its number.
fn sent(main: &mut Main) -> Vec<(u64, Value)> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let sent = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "server.updateSettings" => {
            Some((*number, call.payload["patch"].clone()))
        }
        _ => None,
    });
    sent.collect()
}

/// The commands of the list that the last change gives the project.
fn commands(main: &mut Main, project: &str) -> Vec<String> {
    let (_, patch) = sent(main).pop().expect("a change");
    let list = &patch["projectSettingsOverrides"][project]["defaultProjectScripts"];
    let list = list.as_array().expect("a list").iter();
    list.map(|one| one["command"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn test_action(command: &str) -> Value {
    json!({"id": "test", "name": "Test", "command": command, "icon": "test",
        "runOnWorktreeCreate": false})
}

/// All projects of the server have this one action.
fn give(main: &mut Main, command: &str) {
    let mut config = main.server_config().value().clone();
    config["settings"]["projectSettingsFolded"] = json!(true);
    config["settings"]["defaultProjectScripts"] = json!([test_action(command)]);
    main.set_config(&config);
}

/// The project's page, where both have the same action.
fn page() -> (Runtime<App>, String) {
    let mut runtime = scene("settings-everywhere-project");
    desk(&mut runtime, |main| give(main, "make test"));
    tower(&mut runtime, |main| give(main, "make test"));
    settle(&mut runtime);
    let (_, project) = main_of(&runtime).project_page().expect("the page");
    let id = project.id.clone();
    (runtime, id)
}

/// The server takes the last change it was sent.
fn takes(main: &mut Main) {
    let (number, patch) = sent(main).pop().expect("a change");
    let mut settings = main.server_config().settings().clone();
    let entries = patch["projectSettingsOverrides"].as_object();
    for (project, entry) in entries.expect("a project's entry") {
        settings["projectSettingsOverrides"][project] = entry.clone();
    }
    let answer = Ok(settings);
    main.heard(Event::Answered { number, answer });
}

fn refuses(main: &mut Main) {
    let (number, _) = sent(main).pop().expect("a change");
    let answer = Err(Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: "The settings file is read only.".to_owned(),
    });
    main.heard(Event::Answered { number, answer });
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let mut all = runtime.elements().into_iter().filter_map(|one| one.text);
    all.any(|text| text.contains(words))
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn open(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main)) {
    desk(runtime, act);
    settle(runtime);
}

/// Writes the open form and saves it.
fn write(runtime: &mut Runtime<App>, name: &str, command: &str) {
    desk(runtime, |main| {
        let form = main.action_form.as_mut().expect("the form");
        form.name = rune::TextEdit::new(name);
        form.command = rune::TextEdit::new(command);
    });
    settle(runtime);
    press(runtime, "save-action");
}

fn titles(runtime: &Runtime<App>) -> Vec<String> {
    let said = main_of(runtime).notices_said().into_iter();
    said.map(|(_, title, _)| title).collect()
}

#[test]
fn a_new_action_says_where_it_goes_and_goes_there_once_it_is_saved_here() {
    let (mut runtime, id) = page();
    open(&mut runtime, Main::new_page_action);
    assert!(shows(&runtime, "Saved on Desk and Tower."));
    write(&mut runtime, "Build", "make all");
    let both = ["make test", "make all"];
    assert_eq!(desk(&mut runtime, |main| commands(main, &id)), both);
    assert!(tower(&mut runtime, sent).is_empty());
    desk(&mut runtime, takes);
    settle(&mut runtime);
    let there = format!("tower-{id}");
    assert_eq!(tower(&mut runtime, |main| commands(main, &there)), both);
    tower(&mut runtime, refuses);
    settle(&mut runtime);
    assert_eq!(titles(&runtime), ["Action not saved on Tower"]);
    assert!(runtime.find("page-actions-differ").is_some());
}

#[test]
fn a_machine_that_was_lost_before_its_answer_may_have_the_action() {
    let (mut runtime, _) = page();
    open(&mut runtime, Main::new_page_action);
    write(&mut runtime, "Build", "make all");
    desk(&mut runtime, takes);
    settle(&mut runtime);
    tower(&mut runtime, |main| {
        let (number, _) = sent(main).pop().expect("a change");
        let answer = Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection was lost.".to_owned(),
        });
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert_eq!(titles(&runtime), ["Action may not be saved on Tower"]);
}

#[test]
fn an_action_that_is_refused_here_goes_nowhere() {
    let (mut runtime, _) = page();
    open(&mut runtime, Main::new_page_action);
    write(&mut runtime, "Build", "make all");
    desk(&mut runtime, refuses);
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
    assert!(runtime.find("action-form").is_some());
}

#[test]
fn a_change_goes_to_every_machine_with_the_same_list() {
    let (mut runtime, id) = page();
    press(&mut runtime, "edit-page-action-0");
    assert!(shows(&runtime, "Saved on Desk and Tower."));
    write(&mut runtime, "Test", "make check");
    desk(&mut runtime, takes);
    settle(&mut runtime);
    let there = format!("tower-{id}");
    let sent_there = tower(&mut runtime, |main| commands(main, &there));
    assert_eq!(sent_there, ["make check"]);
    tower(&mut runtime, takes);
    settle(&mut runtime);
    assert!(runtime.find("page-actions-differ").is_none());

    press(&mut runtime, "edit-page-action-0");
    press(&mut runtime, "delete-action");
    assert!(shows(&runtime, "Deleted on Desk and Tower."));
}

#[test]
fn a_change_stays_here_where_the_other_list_is_another() {
    let (mut runtime, id) = page();
    tower(&mut runtime, |main| give(main, "rm -r out"));
    settle(&mut runtime);
    assert!(shows(&runtime, "The actions on Tower are not these."));
    press(&mut runtime, "edit-page-action-0");
    assert!(shows(&runtime, "Saved on Desk only."));
    write(&mut runtime, "Test", "make check");
    desk(&mut runtime, takes);
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());

    // The way back to the actions of all projects gives no other machine commands unseen.
    assert!(shows(&runtime, "Reset on Desk only."));
    press(&mut runtime, "inherit-defaultProjectScripts");
    assert_eq!(desk(&mut runtime, sent).len(), 2);
    assert!(tower(&mut runtime, sent).is_empty());

    // A new one goes to both, each into its own list.
    open(&mut runtime, Main::new_page_action);
    write(&mut runtime, "Build", "make all");
    desk(&mut runtime, takes);
    settle(&mut runtime);
    let there = format!("tower-{id}");
    let sent_there = tower(&mut runtime, |main| commands(main, &there));
    assert_eq!(sent_there, ["rm -r out", "make all"]);
}

#[test]
fn a_machine_that_is_away_is_named_and_gets_nothing() {
    let (mut runtime, _) = page();
    tower(&mut runtime, |main| {
        main.view.connection = Connection::Connecting { failures: 3 };
    });
    settle(&mut runtime);
    let left_out = "Not connected, so left out: Tower.";
    assert!(shows(&runtime, left_out), "over the defaults");
    open(&mut runtime, Main::new_page_action);
    assert!(shows(&runtime, &format!("Saved on Desk only. {left_out}")));
    write(&mut runtime, "Build", "make all");
    desk(&mut runtime, takes);
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
}

/// It comes back in the moment of the press, when the form still says that it is left out.
#[test]
fn a_machine_that_came_after_the_words_were_drawn_gets_no_command() {
    let (mut runtime, _) = page();
    let connection = |runtime: &mut Runtime<App>, state| {
        tower(runtime, |main| main.view.connection = state);
    };
    connection(&mut runtime, Connection::Connecting { failures: 3 });
    settle(&mut runtime);
    open(&mut runtime, Main::new_page_action);
    desk(&mut runtime, |main| {
        let form = main.action_form.as_mut().expect("the form");
        form.name = rune::TextEdit::new("Build");
        form.command = rune::TextEdit::new("make all");
    });
    settle(&mut runtime);
    connection(&mut runtime, Connection::Connected { failures: 0 });
    runtime.click("save-action");
    settle(&mut runtime);
    desk(&mut runtime, takes);
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
    assert!(runtime.find("page-actions-differ").is_some());
}

/// "Automatically pull" of a project is not given to another folder of the same repository.
#[test]
fn a_setting_goes_to_the_same_folder_of_the_repository_alone() {
    let (mut runtime, id) = page();
    press(&mut runtime, "defaultAutoPull");
    assert_eq!(tower(&mut runtime, sent).len(), 1);
    tower(&mut runtime, |main| {
        takes(main);
        let shell = Arc::make_mut(&mut main.view.shell);
        let mut projects = shell.projects.iter_mut();
        let there = projects.find(|one| one.id == format!("tower-{id}"));
        let there = Arc::make_mut(there.expect("the project"));
        let known = there.repository_identity.take().expect("a repository");
        there.workspace_root = "/home/keeper/whole/part".to_owned();
        there.repository_identity = Some(Identity {
            root_path: Some("/home/keeper/whole".to_owned()),
            ..known
        });
    });
    desk(&mut runtime, takes);
    settle(&mut runtime);
    press(&mut runtime, "defaultAutoPull");
    assert_eq!(desk(&mut runtime, sent).len(), 2);
    assert_eq!(tower(&mut runtime, sent).len(), 1);
}
