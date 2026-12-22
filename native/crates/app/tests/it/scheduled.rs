//! The scheduled tasks of the settings: the list, the switch, the menu and the question.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::scheduled_scenes::list;
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, News, Refusal, Store};
use talia_native_testing::{Home, PROJECT, Server, call};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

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
    (actions(runtime).iter())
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

/// The scene's page with a stream the server has spoken on.
fn shown() -> Runtime<App> {
    let mut runtime = scene("scheduled");
    told(&mut runtime, list());
    runtime
}

#[test]
fn the_list_is_followed_only_while_its_page_is_shown() {
    let mut runtime = scene("settings");
    assert!(follows(&runtime).is_empty());
    click(&mut runtime, "nav-scheduled");
    let [first] = follows(&runtime)[..] else {
        panic!("followed once");
    };
    assert!(said(&runtime).contains("Loading scheduled tasks…"));
    told(&mut runtime, list());
    assert!(runtime.find("task-triage").is_some());

    click(&mut runtime, "nav-threads");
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

    let mut runtime = scene("settings");
    click(&mut runtime, "nav-scheduled");
    let number = follows(&runtime)[0];
    let refusal = Refusal {
        tag: "Unavailable".to_owned(),
        text: "The scheduler is off.".to_owned(),
    };
    let news = News::Ended(Some(refusal));
    heard(&mut runtime, Event::Streamed { number, news });
    let said = said(&runtime);
    assert!(said.contains("Could not load scheduled tasks"), "{said}");
    assert!(said.contains("The scheduler is off."), "{said}");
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
    click(&mut runtime, "task-delete-yes");
    assert_eq!(asked(&runtime)[1].1, "scheduledTasks.delete");
    assert_eq!(asked(&runtime)[1].2, json!({"id": "flaky"}));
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
    assert!(runtime.find("task-delete").is_some());
    assert!(runtime.find("task-run").is_none());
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
    assert!(words.contains("Daily at 9:00 AM"), "{words}");

    let press = |runtime: &mut Runtime<App>, key: &str| {
        let key = key.to_owned();
        until(runtime, &key, |runtime| {
            (runtime.elements().into_iter())
                .any(|one| one.key.as_deref() == Some(key.as_str()) && !one.disabled)
        });
        runtime.click(&key);
        runtime.frame(FRAME);
    };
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
    press(&mut runtime, "task-delete-yes");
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
