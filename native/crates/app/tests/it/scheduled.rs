//! The scheduled tasks of the settings: the list, the switch, the menu and the question.

use rune::{Env, Key, KeyEvent, Runtime, TextEdit};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::schedule_form::Field;
use talia_native::app::settings::Page;
use talia_native::app::webhook::Hook;
use talia_native::connect_switch_scenes;
use talia_native::scheduled_scenes::{delivery, delivery_list, list};
use talia_native::{SIZE, host_with};
use talia_native_client::connection::State as Connection;
use talia_native_client::schedule_form::Mode;
use talia_native_client::scheduled::Schedule;
use talia_native_client::{Action, Event, NOT_REACHED, News, Refusal, Store};
use talia_native_testing::{Home, PROJECT, Server, call};

use crate::modal_keys::tab_goes_on;
use crate::server::{now, until};
use crate::threads::say_to;
use crate::window::{actions, main_of, toast, toasted};
use crate::{FRAME, enter, goes_on, later, scene, scene_timed, settle};

const SUBSCRIBE: &str = "scheduledTasks.subscribe";

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn follows(runtime: &Runtime<App>) -> Vec<u64> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Follow { number, follow } if follow.method == SUBSCRIBE => Some(*number),
            _ => None,
        })
        .collect()
}

fn unfollowed(runtime: &Runtime<App>, wanted: u64) -> bool {
    (actions(runtime).iter())
        .any(|action| matches!(action, Action::Unfollow { number } if *number == wanted))
}

/// Every call of the scheduled tasks, in order.
fn asked(runtime: &Runtime<App>) -> Vec<(u64, &'static str, Value)> {
    calls_of(actions(runtime))
}

/// What a machine that is not shown was told.
fn aside<'a>(runtime: &'a mut Runtime<App>, environment: &str) -> &'a [Action] {
    let main = runtime.state.scripted_aside(environment).expect("parked");
    match &main.server {
        talia_native::app::Server::Scripted(actions) => actions,
        talia_native::app::Server::Live(_) => panic!("a scene has no server"),
    }
}

fn calls_of(actions: &[Action]) -> Vec<(u64, &'static str, Value)> {
    (actions.iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method.starts_with("scheduledTasks.") => {
                Some((*number, call.method, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn heard(runtime: &mut Runtime<App>, event: Event) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(event);
    settle(runtime);
}

fn told(runtime: &mut Runtime<App>, value: Value) {
    let number = *follows(runtime).last().expect("followed");
    let news = News::Values(vec![value]);
    heard(runtime, Event::Streamed { number, news });
}

fn said(runtime: &Runtime<App>) -> String {
    let words = (runtime.elements().into_iter())
        .filter_map(|element| element.text.or(element.accessible_name));
    words.collect::<Vec<_>>().join("\n")
}

/// The settings, with nothing but their page to follow the list: the card of a thread follows it
/// too, for its automations.
fn settings() -> Runtime<App> {
    let mut runtime = scene("settings-home");
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_on_card("automations", false);
    main.server = talia_native::app::Server::Scripted(Vec::new());
    runtime
}

/// The scene's page with a stream the server has spoken on.
fn shown() -> Runtime<App> {
    let mut runtime = scene("scheduled");
    told(&mut runtime, list());
    runtime
}

/// Nine in the morning as the app writes it: it follows the computer's clock, which counts to 24 on
/// many.
fn nine() -> &'static str {
    if talia_native_client::time::hour12() {
        "9:00 AM"
    } else {
        "09:00"
    }
}

#[test]
fn the_list_is_followed_only_while_its_page_is_shown() {
    let mut runtime = settings();
    assert!(follows(&runtime).is_empty());
    click(&mut runtime, "nav-scheduled");
    let [first] = follows(&runtime)[..] else {
        panic!("followed once");
    };
    assert!(said(&runtime).contains("Loading scheduled tasks…"));
    told(&mut runtime, list());
    assert!(runtime.find("task-triage").is_some());

    click(&mut runtime, "settings-back");
    assert!(unfollowed(&runtime, first));
    click(&mut runtime, "nav-scheduled");
    let [_, second] = follows(&runtime)[..] else {
        panic!("followed again");
    };
    click(&mut runtime, "close-settings");
    assert!(unfollowed(&runtime, second));
    assert_eq!(main_of(&runtime).settings_page(), None);
}

#[test]
fn the_page_says_when_there_is_nothing_or_no_list() {
    let mut runtime = shown();
    told(&mut runtime, json!({"tasks": [], "timeZone": "Etc/UTC"}));
    assert!(said(&runtime).contains("No scheduled tasks yet"));

    let mut runtime = settings();
    click(&mut runtime, "nav-scheduled");
    let number = follows(&runtime)[0];
    let refusal = Refusal {
        tag: "ScheduledTaskError".to_owned(),
        text: "The scheduler is off.".to_owned(),
    };
    let news = News::Ended(Some(refusal));
    heard(&mut runtime, Event::Streamed { number, news });
    let said = said(&runtime);
    assert!(said.contains("Could not load scheduled tasks"), "{said}");
    assert!(said.contains("The scheduler is off."), "{said}");
}

#[test]
fn an_example_opens_as_a_new_task_that_is_filled_in() {
    let mut runtime = shown();
    told(&mut runtime, json!({"tasks": [], "timeZone": "Etc/UTC"}));
    let page = said(&runtime);
    assert!(page.contains("Start from an example"), "{page}");
    assert!(page.contains("How a run works"), "{page}");

    click(&mut runtime, "template-flaky-tests");
    let editor = main_of(&runtime).task_editor().expect("the dialog");
    assert_eq!(editor.form.mode, Mode::Interval);
    let dialog = said(&runtime);
    assert!(dialog.contains("Watch flaky tests"), "{dialog}");
}

#[test]
fn a_session_that_may_only_read_is_offered_no_example() {
    let mut runtime = scene("scheduled-read-only");
    told(&mut runtime, json!({"tasks": [], "timeZone": "Etc/UTC"}));
    let page = said(&runtime);
    assert!(page.contains("How a run works"), "{page}");
    assert!(runtime.find("template-flaky-tests").is_none());
}

#[test]
fn an_example_is_for_a_machine_that_takes_a_task() {
    let mut runtime = two_machines();
    for environment in ["env-desk", "env-tower"] {
        let screen = if environment == "env-tower" {
            runtime.state.scripted_aside(environment).expect("Tower")
        } else {
            runtime.state.main_mut().expect("Desk")
        };
        screen.set_scheduled(&json!({"tasks": [], "timeZone": "Etc/UTC"}));
    }
    let desk = runtime.state.main_mut().expect("Desk");
    desk.view.connection = Connection::Connecting { failures: 1 };
    settle(&mut runtime);
    for button in ["template-flaky-tests", "new-task"] {
        click(&mut runtime, button);
        let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
        assert!(
            tower.task_editor().is_some(),
            "{button}: the dialog is Tower's"
        );
        click(&mut runtime, "task-form-cancel");
    }
}

#[test]
fn a_gate_script_is_typed_into_the_form_and_saved() {
    let mut runtime = shown();
    click(&mut runtime, "new-task");
    assert!(runtime.find("task-form-gate").is_none());
    click(&mut runtime, "task-form-cancel");

    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["scheduledTaskGateScripts"] = true.into();
    main.set_config(&config);
    settle(&mut runtime);
    click(&mut runtime, "new-task");
    write(&mut runtime, "task-form-title", "Nightly");
    write(&mut runtime, "task-form-prompt", "Run the tests.");
    runtime.update(|_, tx| tx.scroll_into_view("task-form-gate-field"));
    settle(&mut runtime);
    assert!(said(&runtime).contains("runs without asking"));
    write(&mut runtime, "task-form-gate", "test -f ready");
    click(&mut runtime, "task-form-save");
    let [(_, _, payload)] = &asked(&runtime)[..] else {
        panic!("one call: {:?}", asked(&runtime));
    };
    assert_eq!(payload["gateScript"], json!("test -f ready"));
}

#[test]
fn a_task_can_be_given_one_thread_for_all_its_runs() {
    let mut runtime = shown();
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["scheduledTaskThreadModes"] = true.into();
    config["environment"]["capabilities"]["scheduledTaskSendMode"] = true.into();
    main.set_config(&config);
    settle(&mut runtime);
    click(&mut runtime, "new-task");
    assert!(runtime.find("task-form-thread-trigger").is_none());
    click(&mut runtime, "task-form-runs-trigger");
    click(&mut runtime, "task-form-runs-option-continue");
    let dialog = said(&runtime);
    assert!(
        dialog.contains("Later runs continue that conversation."),
        "{dialog}"
    );
    assert!(
        dialog.contains("Waits for the current turn to finish"),
        "{dialog}"
    );
    // The list of threads can be searched.
    click(&mut runtime, "task-form-thread-trigger");
    let searches = (runtime.elements().into_iter())
        .any(|one| one.accessible_name.as_deref() == Some("Search threads"));
    assert!(searches, "{}", said(&runtime));
}

#[test]
fn the_page_is_not_remade_when_the_window_behind_it_changes() {
    let mut runtime = shown();
    let main = runtime.state.main_mut().expect("the main screen");
    main.hide_details(true);
    settle(&mut runtime);
    assert!(runtime.find("details").is_none());
    // Where the runtime has the switch: a control that moves to another place in its tree is a
    // new one to it, and a press on the old one is lost.
    let path = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let switch = all.find(|one| one.key.as_deref() == Some("task-switch-triage"));
        switch.expect("the switch").path
    };
    let before = path(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.hide_details(false);
    settle(&mut runtime);
    assert!(runtime.find("details").is_some());
    assert_eq!(path(&runtime), before);
}

#[test]
fn the_dialog_says_which_machine_the_task_runs_on() {
    let mut runtime = shown();
    let main = runtime.state.main_mut().expect("the main screen");
    main.environment = "Tower".to_owned();
    let named = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let found = all.find(|one| one.key.as_deref() == Some("task-form-machine"));
        found.expect("the machine").accessible_name
    };
    click(&mut runtime, "new-task");
    assert_eq!(named(&runtime).as_deref(), Some("Runs on: Tower"));
    click(&mut runtime, "task-form-cancel");
    click(&mut runtime, "task-menu-triage-trigger");
    click(&mut runtime, "task-edit");
    assert_eq!(named(&runtime).as_deref(), Some("Runs on: Tower"));
}

/// The page on "Desk" with "Tower" beside it, and nothing sent to either yet.
fn two_machines() -> Runtime<App> {
    let mut runtime = settings();
    talia_native::scheduled_scenes::two_machines(&mut runtime.state, false);
    let quiet = || talia_native::app::Server::Scripted(Vec::new());
    runtime.state.main_mut().expect("Desk").server = quiet();
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    // Its card would follow the list for the open thread's automations, before this page does.
    tower.show_on_card("automations", false);
    tower.server = quiet();
    // In the app a press opened the page, and what runs after a press follows the other machines.
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    runtime
}

#[test]
fn a_new_task_is_made_on_the_chosen_machine_and_the_one_shown_before_hears_nothing() {
    let mut runtime = two_machines();
    // Tower has only its own copy, so that the project the task gets can be no other.
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let mut shell = (*tower.view.shell).clone();
    shell.projects.retain(|project| project.id == "far-p1");
    tower.view.shell = std::sync::Arc::new(shell);
    click(&mut runtime, "new-task");
    write(&mut runtime, "task-form-title", "Nightly");
    click(&mut runtime, "task-form-machine-trigger");
    click(&mut runtime, "task-form-machine-option-env-tower");
    write(&mut runtime, "task-form-prompt", "Run the tests.");
    // Only the dialog goes there: the window stays.
    assert_eq!(main_of(&runtime).environment, "Desk");
    // What was typed stays; the project is the chosen machine's.
    click(&mut runtime, "task-form-checkout");
    click(&mut runtime, "task-form-save");
    let tower = calls_of(aside(&mut runtime, "env-tower"));
    let [(_, method, payload)] = &tower[..] else {
        panic!("one call: {tower:?}");
    };
    assert_eq!(*method, "scheduledTasks.upsert");
    assert_eq!(
        (&payload["title"], &payload["prompt"], &payload["projectId"]),
        (
            &json!("Nightly"),
            &json!("Run the tests."),
            &json!("far-p1")
        )
    );
    assert!(asked(&runtime).is_empty(), "{:?}", asked(&runtime));
}

/// Answers the last call of the scheduled tasks that Tower, not shown, was told.
fn tower_answers(runtime: &mut Runtime<App>) {
    let (number, ..) = *calls_of(aside(runtime, "env-tower")).last().expect("asked");
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let answer = Ok(json!({}));
    tower.heard(Event::Answered { number, answer });
    settle(runtime);
}

/// [`two_machines`], where Tower has one task of its own.
fn with_towers_task() -> Runtime<App> {
    let mut runtime = two_machines();
    let mut task = list()["tasks"][1].clone();
    task["id"] = "backup".into();
    task["title"] = "Back up the tower".into();
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    tower.set_scheduled(&json!({"timeZone": "Etc/UTC", "tasks": [task]}));
    settle(&mut runtime);
    runtime
}

#[test]
fn the_page_lists_every_machine_and_each_row_reaches_its_own() {
    let mut runtime = with_towers_task();
    let shown = said(&runtime);
    for words in [
        "Scheduled tasks",
        "Desk",
        "Tower",
        "Back up the tower",
        "Triage new issues",
    ] {
        assert!(shown.contains(words), "{words}: {shown}");
    }
    let last = |runtime: &mut Runtime<App>| {
        let calls = calls_of(aside(runtime, "env-tower"));
        calls
            .last()
            .map(|(_, method, payload)| (*method, payload.clone()))
    };

    click(&mut runtime, "task-switch-backup@env-tower");
    assert_eq!(
        last(&mut runtime),
        Some((
            "scheduledTasks.setEnabled",
            json!({"id": "backup", "enabled": false})
        ))
    );
    tower_answers(&mut runtime);

    click(&mut runtime, "task-menu-backup@env-tower-trigger");
    click(&mut runtime, "task-run");
    assert_eq!(
        last(&mut runtime),
        Some(("scheduledTasks.runNow", json!({"id": "backup"})))
    );
    tower_answers(&mut runtime);

    click(&mut runtime, "task-menu-backup@env-tower-trigger");
    click(&mut runtime, "task-delete");
    assert!(said(&runtime).contains("Delete \"Back up the tower\"?"));
    // Not by a press that was on its way when the question came.
    click(&mut runtime, "task-delete-yes");
    assert!(runtime.find("delete-task").is_some());
    say_to(&mut runtime, "task-delete-yes");
    assert_eq!(
        last(&mut runtime),
        Some(("scheduledTasks.delete", json!({"id": "backup"})))
    );
    tower_answers(&mut runtime);
    // The shown machine heard none of it.
    assert!(asked(&runtime).is_empty(), "{:?}", asked(&runtime));
    assert_eq!(main_of(&runtime).environment, "Desk");

    // Its dialog is of Tower, which the save then reaches. The window stays, also after Cancel.
    for button in ["task-form-cancel", "task-form-save"] {
        click(&mut runtime, "task-menu-backup@env-tower-trigger");
        click(&mut runtime, "task-edit");
        assert!(said(&runtime).contains("Triage new issues"));
        click(&mut runtime, "task-form-checkout");
        click(&mut runtime, button);
        assert_eq!(main_of(&runtime).environment, "Desk");
    }
    let (method, payload) = last(&mut runtime).expect("saved");
    assert_eq!(method, "scheduledTasks.upsert");
    assert_eq!(
        (&payload["id"], &payload["title"]),
        (&json!("backup"), &json!("Back up the tower"))
    );
    assert!(asked(&runtime).is_empty(), "{:?}", asked(&runtime));
}

#[test]
fn a_thread_of_another_machine_is_not_left_behind_the_page() {
    let mut runtime = two_machines();
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let thread = tower.view.shell.threads[0].id.clone();
    let mut task = list()["tasks"][1].clone();
    task["id"] = "backup".into();
    task["threadId"] = thread.clone().into();
    task["threadMode"] = "continue".into();
    tower.set_scheduled(&json!({"timeZone": "Etc/UTC", "tasks": [task]}));
    settle(&mut runtime);
    click(&mut runtime, "task-thread-backup@env-tower");
    assert_eq!(main_of(&runtime).environment, "Tower");
    assert_eq!(main_of(&runtime).settings_page(), None);
    assert_eq!(main_of(&runtime).thread_id(), Some(thread.as_str()));
    let desk = runtime.state.scripted_aside("env-desk").expect("Desk");
    assert_eq!(desk.settings_page(), None);
}

#[test]
fn a_run_that_got_no_answer_is_still_said_when_its_machine_is_back() {
    let mut runtime = with_towers_task();
    click(&mut runtime, "task-menu-backup@env-tower-trigger");
    click(&mut runtime, "task-run");
    let (number, ..) = *calls_of(aside(&mut runtime, "env-tower"))
        .last()
        .expect("asked");
    // The connection breaks: what was asked is answered first, then the machine is away.
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let connected = tower.view.connection.clone();
    let answer = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection closed.".to_owned(),
    });
    tower.heard(Event::Answered { number, answer });
    let words = "Tower: No answer came; it may have been done";
    let waiting = talia_native_client::connection::State::Waiting {
        failures: 1,
        reason: "Connection refused".into(),
    };
    for connection in [waiting, connected] {
        let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
        tower.view.connection = connection;
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(&mut runtime);
        let shown = said(&runtime);
        assert!(shown.contains(words), "{shown}");
    }
    // It goes with the page.
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-scheduled");
    let shown = said(&runtime);
    assert!(!shown.contains(words), "{shown}");
}

#[test]
fn another_machine_is_followed_only_while_the_page_is_shown_and_it_is_connected() {
    let mut runtime = two_machines();
    let following = |runtime: &mut Runtime<App>| {
        (aside(runtime, "env-tower").iter()).fold(None, |following, action| match action {
            Action::Follow { number, follow } if follow.method == SUBSCRIBE => Some(*number),
            Action::Unfollow { number } if Some(*number) == following => None,
            _ => following,
        })
    };
    assert!(following(&mut runtime).is_some());
    click(&mut runtime, "settings-back");
    assert!(following(&mut runtime).is_none());

    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    tower.view.connection = talia_native_client::connection::State::Waiting {
        failures: 2,
        reason: "Connection refused".into(),
    };
    click(&mut runtime, "nav-scheduled");
    assert!(following(&mut runtime).is_none());
    assert!(
        said(&runtime).contains("Not connected: Tower"),
        "{}",
        said(&runtime)
    );
    assert!(runtime.find("task-machine-env-tower").is_none());
}

#[test]
fn the_thread_list_of_another_machines_task_is_searched_and_pressed() {
    let mut runtime = two_machines();
    let main = runtime.state.main_mut().expect("Desk");
    let mut row = (*main.view.shell.threads[0]).clone();
    row.id = "far-t".to_owned();
    row.title = "Tide report".to_owned();
    row.project_id = "far-p1".to_owned();
    row.listed = true;
    row.delegated = false;
    row.moved_to = None;
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let mut shell = (*tower.view.shell).clone();
    shell.projects.retain(|project| project.id == "far-p1");
    shell.threads = vec![std::sync::Arc::new(row)];
    tower.view.shell = std::sync::Arc::new(shell);
    let mut config = tower.server_config().value().clone();
    config["environment"]["capabilities"]["scheduledTaskThreadModes"] = true.into();
    tower.set_config(&config);

    click(&mut runtime, "new-task");
    click(&mut runtime, "task-form-machine-trigger");
    click(&mut runtime, "task-form-machine-option-env-tower");
    click(&mut runtime, "task-form-runs-trigger");
    click(&mut runtime, "task-form-runs-option-continue");
    click(&mut runtime, "task-form-thread-trigger");
    for letter in ["q", "q"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    }
    settle(&mut runtime);
    let dialog = said(&runtime);
    assert!(dialog.contains("No threads found."), "{dialog}");
    for _ in 0..2 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    settle(&mut runtime);
    click(&mut runtime, "task-form-thread-option-far-t");
    assert!(runtime.find("task-form-thread-model").is_some());
}

/// The dialog of a stored task of Tower, where each run goes on in one thread.
fn towers_task_goes_on() -> Runtime<App> {
    let mut runtime = with_towers_task();
    let main = runtime.state.main_mut().expect("Desk");
    let mut row = (*main.view.shell.threads[0]).clone();
    row.id = "far-t".to_owned();
    // The project of the stored task.
    row.project_id = "p1".to_owned();
    row.listed = true;
    row.delegated = false;
    row.moved_to = None;
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let mut shell = (*tower.view.shell).clone();
    shell.threads = vec![std::sync::Arc::new(row)];
    tower.view.shell = std::sync::Arc::new(shell);
    let mut config = tower.server_config().value().clone();
    config["environment"]["capabilities"]["scheduledTaskThreadModes"] = true.into();
    tower.set_config(&config);

    click(&mut runtime, "task-menu-backup@env-tower-trigger");
    click(&mut runtime, "task-edit");
    click(&mut runtime, "task-form-runs-trigger");
    click(&mut runtime, "task-form-runs-option-continue");
    runtime
}

#[test]
fn the_thread_list_of_a_stored_task_of_another_machine_answers_a_press() {
    let mut runtime = towers_task_goes_on();
    click(&mut runtime, "task-form-thread-trigger");
    click(&mut runtime, "task-form-thread-option-far-t");
    assert!(runtime.find("task-form-thread-model").is_some());
}

/// Nobody closes the list then, and what its page does no longer finds the machine. A list that is
/// still counted would hold keys back until a restart.
#[test]
fn a_list_that_goes_with_its_machine_is_not_open_any_more() {
    let mut runtime = towers_task_goes_on();
    let listed = |runtime: &Runtime<App>| runtime.state.main().expect("Desk").is_listed_over();
    tab_goes_on(&mut runtime, "task-form-thread");
    click(&mut runtime, "task-form-thread-trigger");
    assert!(listed(&runtime));
    runtime.update(|app, tx| app.remove_machine("env-tower", tx));
    settle(&mut runtime);
    assert!(runtime.find("task-form-thread-content").is_none());
    assert!(!listed(&runtime));
}

#[test]
fn only_a_new_task_can_be_given_to_another_machine_and_only_to_a_connected_one() {
    let mut runtime = two_machines();
    click(&mut runtime, "task-menu-triage-trigger");
    click(&mut runtime, "task-edit");
    assert!(runtime.find("task-form-machine").is_some());
    assert!(runtime.find("task-form-machine-trigger").is_none());
    click(&mut runtime, "task-form-cancel");

    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    tower.view.connection = talia_native_client::connection::State::Waiting {
        failures: 2,
        reason: "Connection refused".into(),
    };
    click(&mut runtime, "new-task");
    assert!(runtime.find("task-form-machine").is_some());
    assert!(runtime.find("task-form-machine-trigger").is_none());
}

#[test]
fn a_switch_sends_once_and_says_a_refusal() {
    let mut runtime = shown();
    click(&mut runtime, "task-switch-triage");
    // A second press while the first is under way sends nothing.
    click(&mut runtime, "task-switch-triage");
    let [(number, method, payload)] = &asked(&runtime)[..] else {
        panic!("one call: {:?}", asked(&runtime));
    };
    assert_eq!(
        (*method, payload),
        (
            "scheduledTasks.setEnabled",
            &json!({"id": "triage", "enabled": false})
        )
    );
    let answer = Err(Refusal {
        tag: "ScheduledTaskError".to_owned(),
        text: "The task is gone.".to_owned(),
    });
    let number = *number;
    heard(&mut runtime, Event::Answered { number, answer });
    assert!(said(&runtime).contains("Could not update scheduled task: The task is gone."));
    // The switch can be pressed again, and the paused task is switched on.
    click(&mut runtime, "task-switch-flaky");
    assert_eq!(
        asked(&runtime)[1].2,
        json!({"id": "flaky", "enabled": true})
    );
}

#[test]
fn the_menu_runs_a_task_and_deletes_only_after_the_question() {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-triage-trigger");
    click(&mut runtime, "task-run");
    assert_eq!(asked(&runtime)[0].1, "scheduledTasks.runNow");
    assert_eq!(asked(&runtime)[0].2, json!({"id": "triage"}));

    click(&mut runtime, "task-menu-flaky-trigger");
    click(&mut runtime, "task-delete");
    assert!(said(&runtime).contains("Delete \"Nightly flaky test run\"?"));
    click(&mut runtime, "task-delete-no");
    assert_eq!(asked(&runtime).len(), 1);
    assert!(runtime.find("delete-task").is_none());

    click(&mut runtime, "task-menu-flaky-trigger");
    click(&mut runtime, "task-delete");
    say_to(&mut runtime, "task-delete-yes");
    assert_eq!(asked(&runtime)[1].1, "scheduledTasks.delete");
    assert_eq!(asked(&runtime)[1].2, json!({"id": "flaky"}));
}

#[test]
fn a_refusal_after_the_page_closed_is_a_notice_with_the_tasks_title() {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-flaky-trigger");
    click(&mut runtime, "task-delete");
    say_to(&mut runtime, "task-delete-yes");
    let number = asked(&runtime)[0].0;
    click(&mut runtime, "close-settings");
    let answer = Err(Refusal {
        tag: "ScheduledTaskError".to_owned(),
        text: "The task is running.".to_owned(),
    });
    heard(&mut runtime, Event::Answered { number, answer });
    let why = "\"Nightly flaky test run\": The task is running.";
    let said = toast("Could not update scheduled task", why);
    assert_eq!(toasted(&runtime), said);
}

#[test]
fn a_change_without_an_answer_may_have_been_made() {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-triage-trigger");
    click(&mut runtime, "task-run");
    let number = asked(&runtime)[0].0;
    let answer = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection closed.".to_owned(),
    });
    heard(&mut runtime, Event::Answered { number, answer });
    let said = said(&runtime);
    assert!(
        said.contains("No answer came; it may have been done"),
        "{said}"
    );
    assert!(!said.contains("Could not update"), "{said}");
}

#[test]
fn a_list_that_is_no_longer_followed_says_so_over_the_old_one() {
    let mut runtime = shown();
    let number = *follows(&runtime).last().expect("followed");
    let refusal = Refusal {
        tag: "ScheduledTaskError".to_owned(),
        text: "The scheduler is off.".to_owned(),
    };
    let news = News::Ended(Some(refusal));
    heard(&mut runtime, Event::Streamed { number, news });
    let said = said(&runtime);
    assert!(
        said.contains("Could not load scheduled tasks: The scheduler is off."),
        "{said}"
    );
    assert!(runtime.find("task-triage").is_some());
}

#[test]
fn a_task_that_is_gone_takes_its_question_with_it() {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-flaky-trigger");
    click(&mut runtime, "task-delete");
    let mut left = list();
    left["tasks"]
        .as_array_mut()
        .expect("tasks")
        .retain(|task| task["id"] != "flaky");
    told(&mut runtime, left);
    assert!(runtime.find("delete-task").is_none());
    assert!(runtime.find("task-flaky").is_none());
}

#[test]
fn a_webhook_task_has_no_run_now() {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-deploy-trigger");
    assert!(runtime.find("task-edit").is_some());
    assert!(runtime.find("task-delete").is_some());
    assert!(runtime.find("task-run").is_none());
}

/// Scrolls the dialog's fields to one of them.
fn show(runtime: &mut Runtime<App>, key: &'static str) {
    runtime.update(move |_, tx| tx.scroll_into_view(key.to_owned()));
    settle(runtime);
}

/// The dialog of the webhook's task.
fn hooked() -> Runtime<App> {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-deploy-trigger");
    click(&mut runtime, "task-edit");
    runtime
}

#[test]
fn a_new_webhook_task_has_a_prompt_and_its_address_after_the_save() {
    let mut runtime = shown();
    click(&mut runtime, "new-task");
    write(&mut runtime, "task-form-title", "Triage hooks");
    click(&mut runtime, "task-form-webhook");
    assert!(said(&runtime).contains("The URL appears after you save."));
    assert!(runtime.find("webhook-copy").is_none());
    put(&mut runtime, Field::Hook(Hook::MaxAge), "0");
    click(&mut runtime, "task-form-save");
    assert!(said(&runtime).contains("Enter whole minutes from 1 to 1440, or leave it blank."));
    put(&mut runtime, Field::Hook(Hook::MaxAge), "");
    show(&mut runtime, "task-form-signature");
    click(&mut runtime, "task-form-signature");
    click(&mut runtime, "task-form-save");
    assert!(said(&runtime).contains("Enter the signature header and secret."));
    assert!(asked(&runtime).is_empty());
    put(&mut runtime, Field::Hook(Hook::Secret), "made-up-secret");
    show(&mut runtime, "task-form-add-filter");
    click(&mut runtime, "task-form-add-filter");
    put(&mut runtime, Field::Hook(Hook::Path(0)), "body.action");
    put(&mut runtime, Field::Hook(Hook::Value(0)), "opened");
    click(&mut runtime, "task-form-save");
    let [(_, method, payload)] = &asked(&runtime)[..] else {
        panic!("one call: {:?}", asked(&runtime));
    };
    assert_eq!(*method, "scheduledTasks.upsert");
    assert_eq!(payload["prompt"], "Handle this webhook:\n{{body}}");
    assert_eq!(
        payload["schedule"],
        json!({"type": "webhook", "maxDeliveryAgeMinutes": null,
            "signature": {"header": "x-hub-signature-256", "encoding": "hex",
                "prefix": "sha256=", "secret": "made-up-secret"},
            "filters": [{"path": "body.action", "op": "equals", "value": "opened"}]})
    );
    // The secret is in no log of the call.
    let logged = format!("{:?}", actions(&runtime));
    assert!(!logged.contains("made-up-secret"), "{logged}");
}

#[test]
fn the_address_is_copied_on_a_press_and_is_in_no_words_of_the_page() {
    let mut runtime = hooked();
    let board = rune::clipboard::memory();
    runtime.use_clipboard(&board);
    let url = "http://127.0.0.1:3773/api/hooks/deploy/made-up-token";
    runtime.state.main_mut().expect("main").origin = "http://127.0.0.1:3773".to_owned();
    settle(&mut runtime);
    assert!(said(&runtime).contains("Only this computer can call this address."));
    assert!(
        !said(&runtime).contains("made-up-token"),
        "{}",
        said(&runtime)
    );
    assert!(board.text().is_none());
    click(&mut runtime, "webhook-copy");
    assert_eq!(
        board.text().map(|text| text.to_string()).as_deref(),
        Some(url)
    );
    assert!(said(&runtime).contains("Copied"));
}

#[test]
fn a_public_address_says_what_becomes_of_requests_while_the_machine_is_off() {
    let (held, live) = ("Held for up to 24 hours", "Requests fail while");
    for (name, holds, words, other) in [
        ("scheduled-webhook-held", true, held, live),
        ("scheduled-webhook-live", false, live, held),
    ] {
        let mut runtime = scene_timed(name, goes_on);
        settle(&mut runtime);
        assert!(said(&runtime).contains(words), "{name}: {}", said(&runtime));
        assert!(!said(&runtime).contains(other), "{name}");
        // The machine is asked again while the dialog is open, and not after it.
        let asks = |runtime: &Runtime<App>| connect_switch_scenes::asked(main_of(runtime)).len();
        let mut state = connect_switch_scenes::linked();
        state["holdWebhooksWhileOffline"] = holds.into();
        // The machine is asked once it has said that this session may read it.
        let first = asks(&runtime);
        let main = runtime.state.main_mut().expect("the main screen");
        connect_switch_scenes::may_everything(main, "loopback-browser");
        settle(&mut runtime);
        assert_eq!(asks(&runtime), first + 1, "{name}");
        let main = runtime.state.main_mut().expect("the main screen");
        connect_switch_scenes::says(main, &state);
        settle(&mut runtime);
        let before = asks(&runtime);
        later(31.0);
        settle(&mut runtime);
        assert_eq!(asks(&runtime), before + 1, "{name}");
        let main = runtime.state.main_mut().expect("the main screen");
        connect_switch_scenes::says(main, &connect_switch_scenes::unlinked());
        settle(&mut runtime);
        assert!(runtime.find("webhook-copy").is_some());
        assert!(!said(&runtime).contains("Sharing & access."), "{name}");
        let main = runtime.state.main_mut().expect("the main screen");
        main.close_task_editor();
        settle(&mut runtime);
        later(31.0);
        settle(&mut runtime);
        assert_eq!(asks(&runtime), before + 1, "{name}");
    }
    // One at home has nobody who could hold its requests.
    assert!(!said(&hooked()).contains("while this environment is offline"));
}

#[test]
fn a_rotation_asks_first_and_says_a_refusal() {
    let mut runtime = hooked();
    click(&mut runtime, "webhook-rotate");
    assert!(said(&runtime).contains("The current URL stops working."));
    click(&mut runtime, "webhook-rotate-no");
    assert!(asked(&runtime).is_empty());
    click(&mut runtime, "webhook-rotate");
    say_to(&mut runtime, "webhook-rotate-yes");
    // Not twice while the first is under way.
    click(&mut runtime, "webhook-rotate");
    assert!(runtime.find("rotate-webhook").is_none());
    let [(number, method, payload)] = &asked(&runtime)[..] else {
        panic!("one call: {:?}", asked(&runtime));
    };
    assert_eq!(
        (*method, payload),
        (
            "scheduledTasks.rotateWebhookToken",
            &json!({"id": "deploy"})
        )
    );
    let number = *number;
    let answer = Err(Refusal {
        tag: "ScheduledTaskError".to_owned(),
        text: "The task is gone.".to_owned(),
    });
    heard(&mut runtime, Event::Answered { number, answer });
    let said = toast("Could not rotate webhook URL", "The task is gone.");
    assert_eq!(toasted(&runtime), said);
    assert_eq!(disabled(&runtime, "webhook-rotate"), Some(false));
}

/// Its address would last longer than what the machine lets this device in for. Another schedule may stay.
#[test]
fn no_webhook_is_made_or_changed_while_talia_connect_is_out() {
    let why = talia_native_client::webhook::WITHOUT_CONNECT;
    for (name, is_out) in [
        ("scheduled-webhook", false),
        ("scheduled-webhook-out", true),
    ] {
        let mut runtime = scene_timed(name, goes_on);
        settle(&mut runtime);
        assert_eq!(said(&runtime).contains(why), is_out, "{name}");
        for button in ["webhook-rotate", "task-form-save"] {
            assert_eq!(disabled(&runtime, button), Some(is_out), "{name} {button}");
        }
        click(&mut runtime, "task-form-at-time");
        assert!(!said(&runtime).contains(why), "{name}");
        assert_eq!(disabled(&runtime, "task-form-save"), Some(false), "{name}");
    }
}

/// Whoever reads its address on that network could call it.
#[test]
fn no_webhook_is_made_or_changed_over_the_port_at_home() {
    let why = talia_native_client::webhook::UNENCRYPTED;
    let mut runtime = scene_timed("scheduled-webhook-at-home", goes_on);
    settle(&mut runtime);
    assert!(said(&runtime).contains(why));
    assert!(said(&runtime).contains("The URL is not shown over the local network."));
    assert_eq!(disabled(&runtime, "task-form-save"), Some(true));
    click(&mut runtime, "task-form-at-time");
    assert!(!said(&runtime).contains(why));
    assert_eq!(disabled(&runtime, "task-form-save"), Some(false));
}

#[test]
fn a_tasks_thread_opens_from_its_row() {
    let mut runtime = shown();
    let mut bound = list();
    bound["tasks"][0]["threadId"] = "t2".into();
    bound["tasks"][0]["threadMode"] = "continue".into();
    told(&mut runtime, bound);
    click(&mut runtime, "task-thread-dependencies");
    assert_eq!(main_of(&runtime).settings_page(), None);
    assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
}

/// Clicks a field and types into it.
fn write(runtime: &mut Runtime<App>, key: &str, words: &str) {
    click(runtime, key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Puts other text where a field has some.
fn put(runtime: &mut Runtime<App>, field: Field, words: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    let editor = main.task_editor_mut().expect("the dialog");
    *editor.field_mut(field).expect("the field") = TextEdit::new(words);
    settle(runtime);
}

#[test]
fn without_a_connection_a_task_cannot_be_saved_and_escape_waits_for_a_save() {
    let mut runtime = shown();
    click(&mut runtime, "new-task");
    write(&mut runtime, "task-form-title", "Nightly");
    write(&mut runtime, "task-form-prompt", "Run the tests.");
    let main = runtime.state.main_mut().expect("the main screen");
    main.view.connection = Connection::Connecting { failures: 1 };
    settle(&mut runtime);
    assert_eq!(disabled(&runtime, "task-form-save"), Some(true));
    assert!(said(&runtime).contains("Reconnect this environment before saving."));
    // Return saves as the button does, and as little.
    runtime.click("task-form-title");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(asked(&runtime).is_empty());

    let main = runtime.state.main_mut().expect("the main screen");
    main.view.connection = Connection::Connected { failures: 0 };
    settle(&mut runtime);
    click(&mut runtime, "task-form-save");
    assert_eq!(asked(&runtime).len(), 1);
    // The dialog stays for the answer.
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("task-form").is_some());
}

fn disabled(runtime: &Runtime<App>, key: &str) -> Option<bool> {
    let found =
        { runtime.elements().into_iter() }.find(|element| element.key.as_deref() == Some(key));
    found.map(|element| element.disabled)
}

#[test]
fn a_task_begun_before_the_providers_are_known_gets_its_model_when_they_are() {
    let mut runtime = shown();
    let known = main_of(&runtime).server_config().value().clone();
    let mut early = known.clone();
    early["providers"] = json!([]);
    let model = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        assert!(main.task_editor().is_some());
        main.form_model()
    };
    runtime.update(|app, _| app.main_mut().expect("main").set_config(&early));
    click(&mut runtime, "new-task");
    assert!(model(&runtime).is_none());
    runtime.update(|app, _| app.main_mut().expect("main").set_config(&known));
    settle(&mut runtime);
    assert!(model(&runtime).is_some());
}

/// The default for all is on Claude's account, which `project` has off.
fn claude_off(runtime: &mut Runtime<App>, project: &str) {
    let mut config = main_of(runtime).server_config().value().clone();
    let settings = &mut config["settings"];
    settings["defaultModelSelection"] =
        json!({"instanceId": "claudeAgent", "model": "claude-opus-5-5"});
    settings["projectSettingsOverrides"] =
        json!({project: {"providerInstances": {"claudeAgent": {"enabled": false}}}});
    runtime.update(move |app, _| app.main_mut().expect("main").set_config(&config));
    settle(runtime);
}

/// The accounts in the list of models, which is opened and closed again.
fn accounts(runtime: &mut Runtime<App>) -> Vec<String> {
    click(runtime, "task-form-model-trigger");
    let keys = runtime.elements().into_iter().filter_map(|one| one.key);
    let tabs = keys.filter_map(|key| key.strip_prefix("models-tab:").map(str::to_owned));
    let tabs = tabs.collect();
    runtime.key(KeyEvent::from(Key::Escape));
    settle(runtime);
    tabs
}

fn saved_account(runtime: &mut Runtime<App>) -> Value {
    click(runtime, "task-form-save");
    let (_, method, payload) = asked(runtime).pop().expect("a save");
    assert_eq!(method, "scheduledTasks.upsert");
    payload["modelSelection"]["instanceId"].clone()
}

/// The server refuses every run on an account that is off for the project.
#[test]
fn a_new_task_starts_on_an_account_that_its_project_has_on() {
    let mut runtime = shown();
    claude_off(&mut runtime, "p1");
    click(&mut runtime, "new-task");
    let accounts = accounts(&mut runtime);
    assert!(accounts.contains(&"codex".to_owned()), "{accounts:?}");
    assert!(!accounts.contains(&"claudeAgent".to_owned()));
    write(&mut runtime, "task-form-title", "Count");
    write(&mut runtime, "task-form-prompt", "Count the lamps.");
    click(&mut runtime, "task-form-checkout");
    assert_eq!(saved_account(&mut runtime), "codex");
}

#[test]
fn another_project_of_a_task_that_has_the_account_off_gets_another_model() {
    let mut runtime = shown();
    claude_off(&mut runtime, "p2");
    click(&mut runtime, "new-task");
    write(&mut runtime, "task-form-title", "Count");
    write(&mut runtime, "task-form-prompt", "Count the lamps.");
    click(&mut runtime, "task-form-checkout");
    choose_project(&mut runtime, "p2");
    assert!(!accounts(&mut runtime).contains(&"claudeAgent".to_owned()));
    choose_project(&mut runtime, "p1");
    assert!(accounts(&mut runtime).contains(&"claudeAgent".to_owned()));
    assert_eq!(saved_account(&mut runtime), "claudeAgent");
}

fn choose_project(runtime: &mut Runtime<App>, project: &'static str) {
    runtime.update(move |app, _| app.main_mut().expect("main").choose_task_project(project));
    settle(runtime);
}

/// The model that a task starts with is nobody's choice: another project has its own.
#[test]
fn a_task_that_nobody_chose_a_model_for_starts_as_its_project_does() {
    let mut runtime = shown();
    claude_off(&mut runtime, "p1");
    click(&mut runtime, "new-task");
    let account = |runtime: &Runtime<App>| {
        let model = main_of(runtime).form_model().expect("a model");
        model.instance_id
    };
    assert_eq!(account(&runtime), "codex");
    choose_project(&mut runtime, "p2");
    assert_eq!(account(&runtime), "claudeAgent");
    // "Automatic" of the project's own still lets the one for all go first.
    let mut config = main_of(&runtime).server_config().value().clone();
    config["settings"]["defaultModelSelection"] =
        json!({"instanceId": "codex", "model": "gpt-6-sol"});
    config["settings"]["projectSettingsOverrides"]["p2"] = json!({"defaultModelSelection": null});
    runtime.update(move |app, _| app.main_mut().expect("main").set_config(&config));
    settle(&mut runtime);
    assert_eq!(account(&runtime), "codex");
}

/// The one that is shown already is no choice.
#[test]
fn the_model_that_a_task_starts_with_can_be_pressed_and_stays_the_projects() {
    let mut runtime = shown();
    claude_off(&mut runtime, "p1");
    click(&mut runtime, "new-task");
    let account = |runtime: &Runtime<App>| {
        let model = main_of(runtime).form_model().expect("a model");
        model.instance_id
    };
    assert_eq!(account(&runtime), "codex");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let shown = main.form_model().expect("a model");
        main.choose_task_model(shown);
    });
    choose_project(&mut runtime, "p2");
    assert_eq!(account(&runtime), "claudeAgent");
}

#[test]
fn a_choice_outlives_a_save_that_did_not_go_through() {
    let mut runtime = shown();
    claude_off(&mut runtime, "p2");
    click(&mut runtime, "new-task");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut chosen = main.form_model().expect("a model");
        chosen.model = "claude-sonnet-5-5".to_owned();
        main.choose_task_model(chosen);
    });
    choose_project(&mut runtime, "p2");
    click(&mut runtime, "task-form-save");
    assert!(said(&runtime).contains("Add a title, prompt, project, and model."));
    choose_project(&mut runtime, "p1");
    let model = main_of(&runtime).form_model().expect("a model");
    assert_eq!(model.instance_id, "claudeAgent");
    assert_eq!(model.model, "claude-sonnet-5-5");
}

#[test]
fn a_task_on_an_account_that_was_switched_off_since_is_saved_on_another() {
    let mut runtime = shown();
    let task = list()["tasks"].as_array().and_then(|all| {
        let task = all.iter().find(|task| task["id"] == "triage")?;
        Some(task.clone())
    });
    let task = task.expect("the task");
    assert_eq!(task["modelSelection"]["instanceId"], "claudeAgent");
    let project = task["projectId"].as_str().expect("a project").to_owned();
    claude_off(&mut runtime, &project);
    click(&mut runtime, "task-menu-triage-trigger");
    click(&mut runtime, "task-edit");
    assert_eq!(saved_account(&mut runtime), "codex");
}

/// The web app's form takes no press beside it: "a stray click outside would discard the unsaved
/// draft". Escape and Cancel still close it.
#[test]
fn a_press_beside_the_task_form_or_the_settings_closes_neither() {
    let mut runtime = shown();
    click(&mut runtime, "new-task");
    write(&mut runtime, "task-form-title", "Count");
    write(&mut runtime, "task-form-prompt", "Count the lamps.");
    runtime.pointer_down(5.0, 5.0);
    runtime.pointer_up(5.0, 5.0);
    settle(&mut runtime);
    let editor = main_of(&runtime).task_editor().expect("the form");
    let words = editor.field(Field::Prompt).map(|typed| typed.text.as_str());
    assert_eq!(words, Some("Count the lamps."));
    assert!(main_of(&runtime).settings_page().is_some());

    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(main_of(&runtime).task_editor().is_none());
    assert!(main_of(&runtime).settings_page().is_some());

    runtime.pointer_down(5.0, 5.0);
    runtime.pointer_up(5.0, 5.0);
    settle(&mut runtime);
    assert!(main_of(&runtime).settings_page().is_some());
}

#[test]
fn a_new_task_is_saved_once_and_closes_when_the_server_took_it() {
    let mut runtime = shown();
    click(&mut runtime, "new-task");
    click(&mut runtime, "task-form-save");
    assert!(said(&runtime).contains("Add a title, prompt, project, and model."));
    assert!(asked(&runtime).is_empty());

    write(&mut runtime, "task-form-title", "Count");
    write(&mut runtime, "task-form-prompt", "Count the lamps.");
    click(&mut runtime, "task-form-interval");
    put(&mut runtime, Field::Minutes, "30");
    click(&mut runtime, "task-form-checkout");
    click(&mut runtime, "task-form-save");
    click(&mut runtime, "task-form-save");
    let [(number, method, payload)] = &asked(&runtime)[..] else {
        panic!("one call: {:?}", asked(&runtime));
    };
    assert_eq!(*method, "scheduledTasks.upsert");
    assert_eq!(payload["title"], "Count");
    assert_eq!(payload["prompt"], "Count the lamps.");
    assert_eq!(
        payload["schedule"],
        json!({"type": "interval", "everyMs": 1_800_000})
    );
    assert_eq!(payload["workspaceStrategy"], json!({"type": "root"}));
    assert_eq!(payload["projectId"], "p1");
    assert!(payload.get("id").is_none());
    let number = *number;
    let answer = Ok(json!({"task": {}}));
    heard(&mut runtime, Event::Answered { number, answer });
    assert!(runtime.find("task-form").is_none());
}

#[test]
fn an_edit_keeps_the_dialog_when_the_server_refuses() {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-triage-trigger");
    click(&mut runtime, "task-edit");
    put(&mut runtime, Field::Title, "Triage");
    click(&mut runtime, "task-form-enabled");
    click(&mut runtime, "task-form-save");
    let [(number, _, payload)] = &asked(&runtime)[..] else {
        panic!("one call: {:?}", asked(&runtime));
    };
    assert_eq!(payload["id"], "triage");
    assert_eq!(payload["requireExisting"], true);
    assert_eq!(payload["title"], "Triage");
    assert_eq!(payload["enabled"], false);
    let number = *number;
    let answer = Err(Refusal {
        tag: "ScheduledTaskError".to_owned(),
        text: "No such model.".to_owned(),
    });
    heard(&mut runtime, Event::Answered { number, answer });
    assert!(said(&runtime).contains("Could not save scheduled task: No such model."));
    assert_eq!(disabled(&runtime, "task-form-save"), Some(false));

    // The task goes away meanwhile.
    let mut left = list();
    left["tasks"]
        .as_array_mut()
        .expect("tasks")
        .retain(|task| task["id"] != "triage");
    told(&mut runtime, left);
    assert!(said(&runtime).contains("This scheduled task no longer exists."));
    assert_eq!(disabled(&runtime, "task-form-save"), Some(true));
    click(&mut runtime, "task-form-cancel");
    assert!(runtime.find("task-form").is_none());
}

#[test]
fn a_save_without_an_answer_may_have_been_made() {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-dependencies-trigger");
    click(&mut runtime, "task-edit");
    click(&mut runtime, "task-form-save");
    let number = asked(&runtime)[0].0;
    let answer = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection closed.".to_owned(),
    });
    heard(&mut runtime, Event::Answered { number, answer });
    let said = said(&runtime);
    assert!(said.contains("it may have been saved"), "{said}");
    assert!(!said.contains("Could not save"), "{said}");
}

#[test]
fn a_save_refused_after_the_dialog_closed_is_a_notice() {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-dependencies-trigger");
    click(&mut runtime, "task-edit");
    click(&mut runtime, "task-form-save");
    let number = asked(&runtime)[0].0;
    let title = asked(&runtime)[0].2["title"]
        .as_str()
        .expect("a title")
        .to_owned();
    // Escape waits for the answer; the dialog goes with its page.
    runtime.update(|app, _| app.main_mut().expect("the screen").close_settings());
    settle(&mut runtime);
    click(&mut runtime, "open-settings");
    click(&mut runtime, "nav-scheduled");
    told(&mut runtime, list());
    assert!(runtime.find("task-form").is_none());
    // Another dialog, which the answer is not about.
    click(&mut runtime, "new-task");
    let answer = Err(Refusal {
        tag: "ScheduledTaskError".to_owned(),
        text: "The disk is full.".to_owned(),
    });
    heard(&mut runtime, Event::Answered { number, answer });
    let words = format!("\"{title}\": Could not save scheduled task: The disk is full.");
    assert_eq!(toasted(&runtime), toast(&words, ""));
    // The message over the window says it; the form that is open now does not.
    let in_form = runtime.elements().into_iter().any(|element| {
        let words = element.text.or(element.accessible_name).unwrap_or_default();
        element.path.contains("task-form") && words.contains("The disk is full.")
    });
    assert!(!in_form);
}

#[test]
fn a_real_server_takes_a_new_task_and_its_edit() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the project", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| !main.view.shell.projects.is_empty())
            && main.is_some_and(|main| main.server_config().loaded())
    });
    let main = runtime.state.main_mut().expect("connected");
    main.open_settings(Page::Scheduled);
    let first = |runtime: &Runtime<App>| {
        let list = runtime.state.main()?.scheduled()?;
        list.tasks.first().cloned()
    };
    until(&mut runtime, "what this session may do", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(talia_native::app::Main::may_operate)
    });
    press(&mut runtime, "new-task");
    until(&mut runtime, "the dialog", |runtime| {
        runtime.find("task-form-title").is_some()
    });
    write(&mut runtime, "task-form-title", "Count");
    write(&mut runtime, "task-form-prompt", "Count the lamps.");
    press(&mut runtime, "task-form-checkout");
    // The server looks at its providers after it has answered.
    until(&mut runtime, "the model", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.form_model().is_some())
    });
    press(&mut runtime, "task-form-save");
    until(&mut runtime, "the task", |runtime| first(runtime).is_some());
    until(&mut runtime, "the dialog closing", |runtime| {
        runtime.find("task-form").is_none()
    });
    assert!(
        said(&runtime).contains(&format!("Weekdays at {}", nine())),
        "{}",
        said(&runtime)
    );

    let id = first(&runtime).expect("just seen").id;
    press(&mut runtime, &format!("task-menu-{id}-trigger"));
    press(&mut runtime, "task-edit");
    press(&mut runtime, "task-form-interval");
    put(&mut runtime, Field::Minutes, "30");
    press(&mut runtime, "task-form-save");
    until(&mut runtime, "the edit", |runtime| {
        runtime.find("task-form").is_none()
            && first(runtime).is_some_and(|task| {
                task.schedule
                    == Schedule::Interval {
                        every_ms: 1_800_000,
                    }
            })
    });
    drop(server);
}

/// Presses a control once the screen shows that it can be pressed.
fn press(runtime: &mut Runtime<App>, key: &str) {
    until(runtime, key, |runtime| {
        disabled(runtime, key) == Some(false)
    });
    runtime.click(key);
    runtime.frame(FRAME);
}

#[test]
fn a_real_server_runs_pauses_and_deletes_a_task() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let task = json!({
            "title": "Count the lamps", "prompt": "Count the lamps.", "enabled": true,
            "schedule": {"type": "fixed_time", "timeOfDay": "09:00"}, "projectId": PROJECT,
            "threadMode": "new_thread", "workspaceStrategy": {"type": "root"},
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "interactionMode": "default",
        });
        call(&session, "scheduledTasks.upsert", &task).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the connection", |runtime| {
        runtime.find("open-settings").is_some()
    });
    runtime
        .state
        .main_mut()
        .expect("connected")
        .open_settings(Page::Scheduled);
    let task = |runtime: &Runtime<App>| {
        let list = runtime.state.main()?.scheduled()?;
        list.tasks.first().cloned()
    };
    until(&mut runtime, "the task", |runtime| task(runtime).is_some());
    let id = task(&runtime).expect("just seen").id;
    let words = said(&runtime);
    assert!(words.contains("Count the lamps"), "{words}");
    assert!(words.contains(&format!("Daily at {}", nine())), "{words}");

    until(&mut runtime, "what this session may do", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(talia_native::app::Main::may_operate)
    });
    press(&mut runtime, &format!("task-menu-{id}-trigger"));
    press(&mut runtime, "task-run");
    until(&mut runtime, "the run", |runtime| {
        task(runtime).is_some_and(|task| task.run.label().is_some())
    });
    press(&mut runtime, &format!("task-switch-{id}"));
    until(&mut runtime, "the pause", |runtime| {
        task(runtime).is_some_and(|task| !task.enabled)
    });
    press(&mut runtime, &format!("task-menu-{id}-trigger"));
    press(&mut runtime, "task-delete");
    say_to(&mut runtime, "task-delete-yes");
    until(&mut runtime, "the deletion", |runtime| {
        let main = runtime.state.main();
        let list = main.and_then(|main| main.scheduled());
        list.is_some_and(|list| list.tasks.is_empty())
    });
    assert_eq!(
        runtime.state.main().expect("connected").scheduled_problem(),
        None
    );
    drop(server);
}

/// The last call of `method`, answered.
fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let asked = asked(runtime).into_iter().rev();
    let number = { asked }.find(|one| one.1 == method).expect("asked").0;
    heard(runtime, Event::Answered { number, answer });
}

#[test]
fn a_webhooks_deliveries_are_listed_and_one_is_shown_as_plain_text() {
    let mut runtime = shown();
    click(&mut runtime, "task-menu-deploy-trigger");
    click(&mut runtime, "task-deliveries");
    assert!(said(&runtime).contains("Loading deliveries…"));
    assert_eq!(
        asked(&runtime)[0].2,
        json!({"id": "deploy", "acceptAnyOutcome": true})
    );
    let listed = "scheduledTasks.listWebhookDeliveries";
    answer(&mut runtime, listed, Ok(delivery_list()));
    let words = said(&runtime);
    for expected in [
        "Ran",
        "Filtered",
        "1 empty placeholder",
        "body.action is not",
    ] {
        assert!(words.contains(expected), "{expected}: {words}");
    }

    click(&mut runtime, "delivery-d1");
    assert!(said(&runtime).contains("Loading delivery…"));
    assert_eq!(
        asked(&runtime)[1].2,
        json!({"id": "deploy", "deliveryId": "d1", "acceptAnyOutcome": true})
    );
    let method = "scheduledTasks.getWebhookDelivery";
    answer(&mut runtime, method, Ok(delivery()));
    let words = said(&runtime);
    // The body as it came: its stars and its address are words.
    for expected in [
        "{\"action\": \"**done**\", \"see\": \"https://example.test\"}",
        "Signature verified",
        "Prompt sent to the agent",
        "Empty placeholders: body.sha",
        "x-event: deploy",
        "env=staging",
    ] {
        assert!(words.contains(expected), "{expected}: {words}");
    }
    let open = main_of(&runtime).deliveries().expect("open");
    let held = format!("{:?}", open.one().expect("read"));
    assert!(!held.contains("example.test"), "{held}");
    assert!(!held.contains("x-event"), "{held}");

    click(&mut runtime, "deliveries-back");
    assert!(runtime.find("delivery-d2").is_some());
    click(&mut runtime, "deliveries-refresh");
    // Not twice while the list is on its way, and the old one stays.
    click(&mut runtime, "deliveries-refresh");
    assert_eq!(asked(&runtime).len(), 3);
    assert!(runtime.find("delivery-d1").is_some());
    let refusal = Refusal {
        tag: "ScheduledTaskError".to_owned(),
        text: "The log is gone.".to_owned(),
    };
    answer(&mut runtime, listed, Err(refusal));
    assert!(said(&runtime).contains("The log is gone."));
    click(&mut runtime, "deliveries-done");
    assert!(runtime.find("deliveries").is_none());
}

#[test]
fn a_session_that_may_not_operate_changes_nothing() {
    let mut runtime = scene("scheduled-read-only");
    told(&mut runtime, list());
    for key in ["new-task", "task-switch-triage"] {
        assert_eq!(disabled(&runtime, key), Some(true), "{key}");
    }
    // Off, and not at work for ever: Tab passes it over.
    // The key is that of the row which the menu puts around the button.
    let mut actions = runtime.elements();
    actions.retain(|one| { one.label.as_deref() }.is_some_and(|it| it.starts_with("Actions for ")));
    assert!(!actions.is_empty());
    for one in actions {
        let state = (one.disabled, one.busy, one.focusable);
        assert_eq!(state, (true, false, false), "{:?}", one.label);
    }
    click(&mut runtime, "task-menu-deploy-trigger");
    assert!(runtime.find("task-delete").is_none());
    // Opened from elsewhere, the dialog saves and rotates nothing.
    let main = runtime.state.main_mut().expect("main");
    main.run_task("triage");
    main.edit_task("deploy");
    settle(&mut runtime);
    assert_eq!(disabled(&runtime, "task-form-save"), Some(true));
    assert_eq!(disabled(&runtime, "webhook-rotate"), Some(true));
    let main = runtime.state.main_mut().expect("main");
    main.save_task();
    settle(&mut runtime);
    assert!(asked(&runtime).is_empty());
}

#[test]
fn the_tasks_of_the_chosen_project_are_listed_and_a_new_one_starts_in_it() {
    let mut runtime = shown();
    let main = runtime.state.main_mut().expect("the main screen");
    let project = main
        .scheduled_task("dependencies")
        .expect("listed")
        .project
        .clone();
    let other = (main.view.shell.projects.iter())
        .find(|one| one.id != project)
        .map(|one| one.id.clone())
        .expect("another project");
    main.set_settings_scope(Some(other.clone()));
    settle(&mut runtime);
    assert!(runtime.find("task-menu-dependencies-trigger").is_none());
    click(&mut runtime, "new-task");
    write(&mut runtime, "task-form-title", "Nightly");
    write(&mut runtime, "task-form-prompt", "Run the tests.");
    click(&mut runtime, "task-form-save");
    let [(_, _, payload)] = &asked(&runtime)[..] else {
        panic!("one call: {:?}", asked(&runtime));
    };
    assert_eq!(payload["projectId"], json!(other));
}

#[test]
fn the_tasks_of_one_checkout_are_listed_until_all_are_chosen_again() {
    let mut runtime = shown();
    let main = runtime.state.main_mut().expect("the main screen");
    let project = main
        .scheduled_task("dependencies")
        .expect("listed")
        .project
        .clone();
    // A second checkout of the same repository, with a task of its own.
    let mut shell = (*main.view.shell).clone();
    let at = shell.projects.iter().position(|one| one.id == project);
    let at = at.expect("the project");
    let mut copy = (*shell.projects[at]).clone();
    copy.id = "second".to_owned();
    copy.workspace_root = "/desk/second".to_owned();
    shell.projects.push(std::sync::Arc::new(copy));
    let identity = talia_native::app::links::identity("github", "github.com/harbour/lighthouse");
    for one in &mut shell.projects {
        if one.id == project || one.id == "second" {
            std::sync::Arc::make_mut(one).repository_identity = Some(identity.clone());
        }
    }
    main.view.shell = std::sync::Arc::new(shell);
    main.set_settings_scope(Some(project));
    let mut all = list();
    let mut task = all["tasks"][1].clone();
    task["id"] = "paint".into();
    task["title"] = "Paint the buoys".into();
    task["projectId"] = "second".into();
    all["tasks"].as_array_mut().expect("tasks").push(task);
    main.set_scheduled(&all);
    settle(&mut runtime);
    let shown = said(&runtime);
    assert!(shown.contains("Paint the buoys") && shown.contains("Triage new issues"));

    click(&mut runtime, "settings-checkout-trigger");
    click(&mut runtime, "settings-checkout-option-second");
    let shown = said(&runtime);
    assert!(shown.contains("Paint the buoys"), "{shown}");
    assert!(!shown.contains("Triage new issues"), "{shown}");

    click(&mut runtime, "settings-checkout-trigger");
    click(&mut runtime, "settings-checkout-option-all-checkouts");
    let shown = said(&runtime);
    assert!(shown.contains("Paint the buoys") && shown.contains("Triage new issues"));
}

/// Tower gets a project of its own, "Buoys", beside those it has.
fn add_buoys(runtime: &mut Runtime<App>) {
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let mut shell = (*tower.view.shell).clone();
    let mut project = (*shell.projects[0]).clone();
    project.id = "buoys".to_owned();
    project.title = "Buoys".to_owned();
    project.workspace_root = "/tower/buoys".to_owned();
    project.repository_identity = None;
    shell.projects.push(std::sync::Arc::new(project));
    tower.view.shell = std::sync::Arc::new(shell);
    settle(runtime);
}

#[test]
fn a_project_that_only_another_machine_has_can_be_chosen() {
    let mut runtime = two_machines();
    add_buoys(&mut runtime);
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let mut task = list()["tasks"][1].clone();
    task["id"] = "paint".into();
    task["title"] = "Paint the buoys".into();
    task["projectId"] = "buoys".into();
    tower.set_scheduled(&json!({"timeZone": "Etc/UTC", "tasks": [task]}));
    settle(&mut runtime);
    click(&mut runtime, "settings-scope-trigger");
    click(&mut runtime, "settings-scope-option-buoys");
    let shown = said(&runtime);
    assert!(shown.contains("Paint the buoys"), "{shown}");
    assert!(!shown.contains("Triage new issues"), "{shown}");
    assert!(!shown.contains("Unavailable project"), "{shown}");
    click(&mut runtime, "new-task");
    write(&mut runtime, "task-form-title", "Nightly");
    write(&mut runtime, "task-form-prompt", "Run the tests.");
    click(&mut runtime, "task-form-save");
    let tower = calls_of(aside(&mut runtime, "env-tower"));
    let [(_, _, payload)] = &tower[..] else {
        panic!("one call: {tower:?}");
    };
    assert_eq!(payload["projectId"], json!("buoys"));
}

#[test]
fn the_chosen_project_stays_when_a_new_task_moves_a_second_time() {
    let mut runtime = settings();
    talia_native::scheduled_scenes::three_machines(&mut runtime.state, false);
    let quiet = || talia_native::app::Server::Scripted(Vec::new());
    runtime.state.main_mut().expect("Desk").server = quiet();
    for machine in ["env-tower", "env-mill"] {
        let there = runtime.state.scripted_aside(machine).expect("parked");
        there.show_on_card("automations", false);
        there.server = quiet();
    }
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    click(&mut runtime, "settings-scope-trigger");
    // Mill's other project has the id of Desk's copy, so the machine is named too.
    click(&mut runtime, "settings-scope-option-env-desk/p1");
    click(&mut runtime, "new-task");
    write(&mut runtime, "task-form-title", "Nightly");
    write(&mut runtime, "task-form-prompt", "Run the tests.");
    for machine in ["env-tower", "env-mill"] {
        click(&mut runtime, "task-form-machine-trigger");
        click(&mut runtime, &format!("task-form-machine-option-{machine}"));
    }
    click(&mut runtime, "task-form-save");
    let mill = calls_of(aside(&mut runtime, "env-mill"));
    let [(_, _, payload)] = &mill[..] else {
        panic!("one call: {mill:?}");
    };
    assert_eq!(payload["projectId"], json!("mill-p1"));
}

#[test]
fn a_new_task_offers_only_the_machines_and_projects_of_the_chosen_one() {
    let mut runtime = two_machines();
    add_buoys(&mut runtime);
    click(&mut runtime, "settings-scope-trigger");
    click(&mut runtime, "settings-scope-option-buoys");
    click(&mut runtime, "new-task");
    assert!(runtime.find("task-form").is_some());
    assert!(runtime.find("task-form-machine-trigger").is_none());
    click(&mut runtime, "task-form-project-trigger");
    assert!(runtime.find("task-form-project-option-buoys").is_some());
    assert!(runtime.find("task-form-project-option-far-p1").is_none());
}

/// A machine's copy of "Lighthouse" gets a second checkout, "second", of the same repository.
fn add_checkout(main: &mut talia_native::app::Main, project: &str) {
    let identity = talia_native::app::links::identity("github", "github.com/harbour/lighthouse");
    let mut shell = (*main.view.shell).clone();
    let at = shell.projects.iter().position(|one| one.id == project);
    let at = at.expect("the project");
    std::sync::Arc::make_mut(&mut shell.projects[at]).repository_identity = Some(identity);
    let mut copy = (*shell.projects[at]).clone();
    copy.id = "second".to_owned();
    copy.workspace_root = "/second/lighthouse-2".to_owned();
    shell.projects.push(std::sync::Arc::new(copy));
    main.view.shell = std::sync::Arc::new(shell);
}

/// On the page of the threads: "Lighthouse", and its checkout "second".
fn pick_second_checkout(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_settings_scope(Some("p1".to_owned()));
    settle(runtime);
    click(runtime, "settings-checkout-trigger");
    click(runtime, "settings-checkout-option-second");
}

#[test]
fn another_picked_machine_drops_the_picked_checkout() {
    let mut runtime = two_machines();
    add_checkout(runtime.state.main_mut().expect("Desk"), "p1");
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-threads");
    pick_second_checkout(&mut runtime);
    click(&mut runtime, "settings-machine-trigger");
    click(&mut runtime, "settings-machine-option-all");
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-scheduled");
    let shown = said(&runtime);
    assert!(shown.contains("Triage new issues"), "{shown}");
}

#[test]
fn a_checkout_of_another_machine_does_not_narrow_the_tasks() {
    let mut runtime = two_machines();
    add_checkout(runtime.state.main_mut().expect("Desk"), "p1");
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    add_checkout(tower, "far-p1");
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-threads");
    click(&mut runtime, "settings-machine-trigger");
    click(&mut runtime, "settings-machine-option-env-tower");
    click(&mut runtime, "settings-scope-trigger");
    click(&mut runtime, "settings-scope-option-far-p1");
    click(&mut runtime, "settings-checkout-trigger");
    click(&mut runtime, "settings-checkout-option-second");
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-scheduled");
    let shown = said(&runtime);
    assert!(shown.contains("Triage new issues"), "{shown}");
    assert!(!shown.contains("Unavailable checkout"), "{shown}");
}

#[test]
fn the_page_leaves_the_project_that_another_page_was_set_to() {
    let mut runtime = two_machines();
    add_buoys(&mut runtime);
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-threads");
    click(&mut runtime, "settings-machine-trigger");
    click(&mut runtime, "settings-machine-option-env-tower");
    click(&mut runtime, "settings-scope-trigger");
    click(&mut runtime, "settings-scope-option-buoys");
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-scheduled");
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-threads");
    let shown = said(&runtime);
    assert!(shown.contains("Buoys"), "{shown}");
}

#[test]
fn a_project_of_another_machine_does_not_follow_to_a_page_of_a_picked_one() {
    let mut runtime = two_machines();
    add_buoys(&mut runtime);
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-threads");
    click(&mut runtime, "settings-machine-trigger");
    click(&mut runtime, "settings-machine-option-env-desk");
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-scheduled");
    click(&mut runtime, "settings-scope-trigger");
    click(&mut runtime, "settings-scope-option-buoys");
    click(&mut runtime, "settings-back");
    click(&mut runtime, "nav-threads");
    let shown = said(&runtime);
    assert!(!shown.contains("Unavailable project"), "{shown}");
    assert!(shown.contains("All projects"), "{shown}");
}

#[test]
fn no_task_is_made_for_a_chosen_project_that_was_deleted() {
    let mut runtime = shown();
    let main = runtime.state.main_mut().expect("the main screen");
    let project = main.scheduled_task("dependencies").expect("listed");
    let project = project.project.clone();
    main.set_settings_scope(Some(project.clone()));
    settle(&mut runtime);
    assert_eq!(disabled(&runtime, "new-task"), Some(false));
    let main = runtime.state.main_mut().expect("the main screen");
    let mut shell = (*main.view.shell).clone();
    shell.projects.retain(|one| one.id != project);
    main.view.shell = std::sync::Arc::new(shell);
    settle(&mut runtime);
    assert_eq!(disabled(&runtime, "new-task"), Some(true));
    assert!(runtime.find("no-matching-tasks").is_some());
}
