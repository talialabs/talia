//! The actions, and the other settings, of a project that two machines have: "Desk" is shown.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Main, Server};
use talia_native::scenes::NOW;
use talia_native_client::connection::State as Connection;
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::window::main_of;
use crate::{SIZE, scene_in, settle};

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
    page_in(SIZE)
}

fn page_in(size: (f32, f32)) -> (Runtime<App>, String) {
    let mut runtime = scene_in("settings-everywhere-project", size, || NOW);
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

/// Scrolls what is named into view, as a person does before pressing it.
fn show(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    let named = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_into_view(named));
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    show(runtime, key);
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

/// Whether the page is scrolled so that all of this is seen.
fn in_sight(runtime: &Runtime<App>, key: &str) -> bool {
    let place = |key: &str| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some(key));
        one.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let ([_, top, _, high], [_, from, _, all]) = (place(key), place("settings-content"));
    top >= from - 0.5 && top + high <= from + all + 0.5
}

/// Return in the first field saves as the button does, which may be further down than is seen.
#[test]
fn the_machines_are_in_sight_when_an_action_is_saved() {
    for size in [SIZE, (640.0, 420.0)] {
        let (mut runtime, _) = page_in(size);
        press(&mut runtime, "add-page-action");
        assert!(in_sight(&runtime, "action-goes"), "at the name, {size:?}");
        desk(&mut runtime, |main| {
            let form = main.action_form.as_mut().expect("the form");
            form.command = rune::TextEdit::new("make all");
        });
        for letter in ["C", "I"] {
            runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
        }
        settle(&mut runtime);
        let form = main_of(&runtime).page_form().expect("the form");
        assert_eq!(form.name.text, "CI", "the name has the keyboard");
        assert!(in_sight(&runtime, "action-goes"), "written, {size:?}");
        if size == SIZE {
            show(&mut runtime, "save-action");
            assert!(in_sight(&runtime, "action-goes"), "at the button");
        }
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        assert_eq!(desk(&mut runtime, sent).len(), 1, "{size:?}");
    }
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

/// Nobody may have read words that changed while the form was open, however long before the press.
#[test]
fn a_machine_that_comes_while_the_form_is_open_gets_no_command() {
    let (mut runtime, _) = page();
    let connection = |runtime: &mut Runtime<App>, state| {
        tower(runtime, |main| main.view.connection = state);
        settle(runtime);
    };
    connection(&mut runtime, Connection::Connecting { failures: 3 });
    open(&mut runtime, Main::new_page_action);
    connection(&mut runtime, Connection::Connected { failures: 0 });
    let late = "Saved on Desk only. Left out until this is opened again: Tower.";
    assert!(shows(&runtime, late));
    write(&mut runtime, "Build", "make all");
    desk(&mut runtime, takes);
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
    assert!(runtime.find("page-actions-differ").is_some());

    // The next form names it from the start.
    open(&mut runtime, Main::new_page_action);
    assert!(shows(&runtime, "Saved on Desk and Tower."));
}

/// Its form said that it is left out, and may have been believed.
#[test]
fn a_machine_that_was_away_while_the_form_is_open_gets_no_command() {
    let (mut runtime, _) = page();
    open(&mut runtime, Main::new_page_action);
    assert!(shows(&runtime, "Saved on Desk and Tower."));
    for state in [
        Connection::Connecting { failures: 3 },
        Connection::Connected { failures: 0 },
    ] {
        tower(&mut runtime, |main| main.view.connection = state);
        settle(&mut runtime);
    }
    let late = "Saved on Desk only. Left out until this is opened again: Tower.";
    assert!(shows(&runtime, late));
    write(&mut runtime, "Build", "make all");
    desk(&mut runtime, takes);
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
}

/// As for the form: the list of `t3.json` stays open for as long as the person likes.
#[test]
fn a_machine_that_comes_while_the_imports_are_open_gets_none() {
    let (mut runtime, _) = page();
    tower(&mut runtime, |main| {
        main.view.connection = Connection::Connecting { failures: 3 };
    });
    settle(&mut runtime);
    open(&mut runtime, Main::toggle_import_scripts);
    desk(&mut runtime, |main| {
        let Server::Scripted(actions) = &main.server else {
            panic!("a scene has no server");
        };
        let asked = actions.iter().rev().find_map(|action| match action {
            Action::Call { number, call } if call.method == "projects.readFile" => Some(*number),
            _ => None,
        });
        let file = r#"{"scripts": [{"name": "Dev", "command": "npm run dev"}]}"#;
        let number = asked.expect("t3.json was read");
        let answer = Ok(json!({"contents": file, "truncated": false}));
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    let left_out = "Not connected, so left out: Tower.";
    assert!(shows(
        &runtime,
        &format!("Imported on Desk only. {left_out}")
    ));
    tower(&mut runtime, |main| {
        main.view.connection = Connection::Connected { failures: 0 };
    });
    settle(&mut runtime);
    assert!(shows(&runtime, "Imported on Desk only. Left out until"));
    press(&mut runtime, "import-action-0");
    desk(&mut runtime, takes);
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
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

/// The page, where "Tower" has another action, with the question whether to replace it. It was on
/// the screen long enough for an answer.
fn asked() -> (Runtime<App>, String) {
    let (mut runtime, id) = page();
    tower(&mut runtime, |main| give(main, "rm -r out"));
    settle(&mut runtime);
    press(&mut runtime, "same-actions-open");
    runtime.frame(1.0);
    assert!(shows(&runtime, "The list of Desk goes to Tower"));
    (runtime, id)
}

#[test]
fn lists_are_made_the_same_after_a_question_that_shows_both() {
    let (mut runtime, id) = page();
    tower(&mut runtime, |main| give(main, "rm -r out"));
    settle(&mut runtime);
    show(&mut runtime, "same-actions-open");
    runtime.click("same-actions-open");
    runtime.frame(0.01);
    // At once: the second press of a double click.
    runtime.click("replace-actions");
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
    for words in ["Tower gets", "make test", "Tower loses", "rm -r out"] {
        assert!(shows(&runtime, words), "{words}");
    }
    assert!(shows(&runtime, "cannot be brought back"));

    // No is an answer.
    runtime.frame(1.0);
    runtime.click("leave-actions");
    settle(&mut runtime);
    assert!(runtime.find("same-actions").is_none());
    assert!(tower(&mut runtime, sent).is_empty());

    press(&mut runtime, "same-actions-open");
    runtime.frame(1.0);
    runtime.click("replace-actions");
    settle(&mut runtime);
    let there = format!("tower-{id}");
    assert_eq!(tower(&mut runtime, sent).len(), 1);
    let given = tower(&mut runtime, |main| commands(main, &there));
    assert_eq!(given, ["make test"]);
    assert!(desk(&mut runtime, sent).is_empty(), "nothing changes here");
    assert!(runtime.find("same-actions").is_none());
    tower(&mut runtime, takes);
    settle(&mut runtime);
    assert!(runtime.find("page-actions-differ").is_none());
}

/// What would be lost is not what the question showed.
#[test]
fn a_list_that_changed_under_the_question_is_not_replaced() {
    let (mut runtime, _) = asked();
    tower(&mut runtime, |main| give(main, "rm -r all"));
    settle(&mut runtime);
    assert!(runtime.find("same-actions-late").is_some());
    assert!(shows(&runtime, "No machine is left"));
    runtime.click("replace-actions");
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());

    // Asked again it is, with what is there now.
    runtime.click("leave-actions");
    settle(&mut runtime);
    press(&mut runtime, "same-actions-open");
    assert!(shows(&runtime, "rm -r all"));
    assert!(runtime.find("same-actions-late").is_none());
}

/// It changed after the yes, before the change was made.
#[test]
fn a_list_that_changed_after_the_answer_is_not_replaced() {
    let (mut runtime, _) = asked();
    // A click would send it at once.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.replace_actions();
        let main = app.scripted_aside("env-tower").expect("the tower");
        give(main, "rm -r all");
    });
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
    assert_eq!(titles(&runtime), ["Actions not saved on Tower"]);
}

#[test]
fn a_machine_that_was_away_under_the_question_gets_no_list() {
    let (mut runtime, _) = asked();
    tower(&mut runtime, |main| {
        main.view.connection = Connection::Connecting { failures: 3 };
    });
    settle(&mut runtime);
    assert!(runtime.find("same-actions-away").is_some());
    tower(&mut runtime, |main| {
        main.view.connection = Connection::Connected { failures: 0 };
    });
    settle(&mut runtime);
    assert!(runtime.find("same-actions-late").is_some());
    runtime.click("replace-actions");
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
}

/// The commands that would go are not those that were shown.
#[test]
fn nothing_is_given_once_the_own_list_changed() {
    let (mut runtime, _) = asked();
    desk(&mut runtime, |main| give(main, "make check"));
    settle(&mut runtime);
    assert!(shows(&runtime, "The actions on Desk were changed just now"));
    runtime.click("replace-actions");
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
}

/// Also an action that only a newer app can read is seen before a machine gets it.
#[test]
fn an_action_that_cannot_be_read_is_shown_as_it_is() {
    let (mut runtime, _) = page();
    desk(&mut runtime, |main| {
        let mut config = main.server_config().value().clone();
        config["settings"]["defaultProjectScripts"] = json!([test_action("make test"), {"id": "new", "steps": ["make lamp"]},
                {"id": "more", "name": "More", "command": "make", "runOnPush": true}]);
        main.set_config(&config);
    });
    settle(&mut runtime);
    press(&mut runtime, "same-actions-open");
    assert!(shows(&runtime, "make lamp"));
    assert!(shows(&runtime, "runOnPush: true"));
}

/// The same, between the yes and the sending.
#[test]
fn nothing_is_given_once_the_own_list_changed_after_the_answer() {
    let (mut runtime, _) = asked();
    // A click would send it at once.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.replace_actions();
        give(main, "make check");
    });
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
    assert_eq!(titles(&runtime), ["Actions not saved on Tower"]);
}

/// Its list may have been changed from elsewhere, which cannot be known here.
#[test]
fn nothing_is_given_from_a_machine_that_was_away() {
    let (mut runtime, _) = asked();
    for state in [
        Connection::Connecting { failures: 3 },
        Connection::Connected { failures: 0 },
    ] {
        desk(&mut runtime, |main| main.view.connection = state);
        settle(&mut runtime);
    }
    assert!(runtime.find("same-actions-problem").is_some());
    runtime.click("replace-actions");
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
}

/// The own server may refuse the list that the page shows already.
#[test]
fn a_list_that_is_not_saved_yet_is_not_given() {
    let (mut runtime, _) = page();
    open(&mut runtime, Main::new_page_action);
    write(&mut runtime, "Build", "make all");
    desk(&mut runtime, takes);
    settle(&mut runtime);
    let given = tower(&mut runtime, sent).len();
    tower(&mut runtime, refuses);
    settle(&mut runtime);
    press(&mut runtime, "inherit-defaultProjectScripts");
    tower(&mut runtime, |main| give(main, "rm -r out"));
    settle(&mut runtime);
    press(&mut runtime, "same-actions-open");
    assert!(runtime.find("same-actions").is_none(), "not answered");
    assert_eq!(tower(&mut runtime, sent).len(), given);
}

/// It may refuse the list: until it has answered, a change of an action that both have is not for
/// it.
#[test]
fn a_machine_that_was_given_the_list_does_not_count_as_having_it() {
    let (mut runtime, id) = asked();
    runtime.click("replace-actions");
    settle(&mut runtime);
    assert!(runtime.find("page-actions-differ").is_none());
    press(&mut runtime, "edit-page-action-0");
    assert!(shows(&runtime, "Saved on Desk only."));
    press(&mut runtime, "cancel-action");
    tower(&mut runtime, refuses);
    settle(&mut runtime);
    assert_eq!(titles(&runtime), ["Actions not saved on Tower"]);
    assert!(runtime.find("page-actions-differ").is_some());
    let there = format!("tower-{id}");
    let given = tower(&mut runtime, |main| commands(main, &there));
    assert_eq!(given, ["make test"], "and no more");
}

/// Two that look alike by name and command are not the same.
#[test]
fn what_an_action_does_by_itself_is_said() {
    let (mut runtime, _) = page();
    desk(&mut runtime, |main| {
        let mut config = main.server_config().value().clone();
        let mut action = test_action("make test");
        action["runOnWorktreeCreate"] = json!(true);
        action["async"] = json!(false);
        config["settings"]["defaultProjectScripts"] = json!([action]);
        main.set_config(&config);
    });
    settle(&mut runtime);
    press(&mut runtime, "same-actions-open");
    assert!(shows(&runtime, "Runs by itself in every new worktree"));
    assert!(shows(&runtime, "The agent waits until it has finished"));
}

/// Loses the connection and has it again; its server has not said its settings since.
fn back_again(main: &mut Main) {
    for connection in [
        Connection::Connecting { failures: 1 },
        Connection::Connected { failures: 0 },
    ] {
        let mut view = main.view.clone();
        view.connection = connection;
        main.show_at_once(view);
    }
}

/// What the page shows of a machine that has just come back is what it had before.
#[test]
fn lists_from_before_a_lost_connection_are_not_asked_about() {
    type Act = fn(&mut Main);
    let on_desk = |runtime: &mut Runtime<App>, act: Act| desk(runtime, act);
    let on_tower = |runtime: &mut Runtime<App>, act: Act| tower(runtime, act);
    let both: [fn(&mut Runtime<App>, Act); 2] = [on_desk, on_tower];
    for who in both {
        let (mut runtime, _) = page();
        tower(&mut runtime, |main| give(main, "rm -r out"));
        who(&mut runtime, back_again);
        settle(&mut runtime);
        press(&mut runtime, "same-actions-open");
        assert!(runtime.find("same-actions").is_none());

        // The server has spoken.
        who(&mut runtime, |main| give(main, "make new"));
        settle(&mut runtime);
        press(&mut runtime, "same-actions-open");
        assert!(shows(&runtime, "make new"));
    }
}
