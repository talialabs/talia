//! Notifications and the number on the Dock icon. Nothing here carries an order out: what the
//! system would be told is read from the app.

use std::sync::Arc;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::alerts::{Order, clicked};
use talia_native::scenes::{ALL, NOW};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::alerts::{Facts, Mode, Preferences};
use talia_native_client::wire::Thread;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, settle};

/// The scene of an open thread on a device of its own, which has chosen `mode`.
fn device(mode: Mode) -> (tempfile::TempDir, Runtime<App>) {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("app"));
    let chosen = Preferences {
        mode,
        only_when_needed: false,
        in_app: false,
    };
    store.keep_alerts(chosen).expect("kept");
    let host = host_with(store, || NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = (ALL.iter())
        .find(|(scene, _)| *scene == "tools")
        .expect("the scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    (folder, runtime)
}

/// The server says this of a thread from now on.
fn says(runtime: &mut Runtime<App>, id: &str, mut fields: Value) {
    fields["id"] = id.into();
    let thread: Thread = serde_json::from_value(fields).expect("a thread");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let row = (shell.threads.iter_mut())
            .find(|row| row.id == thread.id)
            .expect("the thread");
        Arc::make_mut(row).facts = Facts::of(&thread);
        main.show_at_once(view);
    });
    settle(runtime);
}

fn running() -> Value {
    json!({"status": "running", "latestRunId": "r9", "activityRunStatus": "running"})
}

fn completed() -> Value {
    json!({
        "status": "completed", "latestRunId": "r9", "activityRunStatus": null,
        "latestRunCompletedAt": "2026-12-20T10:00:00Z",
    })
}

fn away(runtime: &mut Runtime<App>, away: bool) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_viewing(!away);
    });
    settle(runtime);
}

/// What the system was told since last asked.
fn orders(runtime: &mut Runtime<App>) -> Vec<Order> {
    let main = runtime.state.main_mut().expect("the main screen");
    std::mem::take(&mut main.alerts.orders)
}

fn title_of(runtime: &Runtime<App>, id: &str) -> String {
    let row = main_of(runtime).view.shell.thread(id).expect("the thread");
    row.title.clone()
}

fn posted(body: String, title: &'static str, id: &str, sound: bool) -> Order {
    Order::Post {
        thread: id.to_owned(),
        title,
        body,
        sound,
    }
}

/// Ends a turn of `id` while the window is or is not looked at.
fn a_turn_ends(runtime: &mut Runtime<App>, id: &str) {
    says(runtime, id, running());
    says(runtime, id, completed());
}

#[test]
fn a_turn_that_ends_behind_the_users_back_is_posted_and_counted_until_they_look() {
    let (_folder, mut runtime) = device(Mode::WithSound);
    away(&mut runtime, true);
    a_turn_ends(&mut runtime, "t4");
    let body = title_of(&runtime, "t4");
    assert_eq!(
        orders(&mut runtime),
        [
            posted(body, "Thread completed", "t4", true),
            Order::Badge(1)
        ]
    );
    says(&mut runtime, "t2", running());
    let request = json!({"id": "q1", "kind": "command", "createdAt": "2026-12-20T10:01:00Z"});
    let mut asks = running();
    asks["pendingRuntimeRequest"] = request;
    says(&mut runtime, "t2", asks);
    let body = title_of(&runtime, "t2");
    assert_eq!(
        orders(&mut runtime),
        [posted(body, "Approval needed", "t2", true), Order::Badge(2)]
    );
    away(&mut runtime, false);
    let mut taken = orders(&mut runtime);
    taken.sort_by_key(|order| format!("{order:?}"));
    let remove = |id: &str| Order::Remove {
        thread: id.to_owned(),
    };
    assert_eq!(taken, [Order::Badge(0), remove("t2"), remove("t4")]);
}

#[test]
fn a_window_that_is_looked_at_posts_nothing_and_neither_does_one_that_never_chose_to() {
    let (_folder, mut runtime) = device(Mode::Notifications);
    a_turn_ends(&mut runtime, "t4");
    assert_eq!(orders(&mut runtime), []);
    let (_folder, mut runtime) = device(Mode::Off);
    away(&mut runtime, true);
    a_turn_ends(&mut runtime, "t4");
    assert_eq!(orders(&mut runtime), []);
}

#[test]
fn one_read_on_another_device_is_taken_back() {
    let (_folder, mut runtime) = device(Mode::Notifications);
    away(&mut runtime, true);
    a_turn_ends(&mut runtime, "t4");
    assert_eq!(orders(&mut runtime).len(), 2);
    let mut read = completed();
    read["lastVisitedAt"] = "2026-12-20T10:00:05Z".into();
    says(&mut runtime, "t4", read);
    let remove = Order::Remove {
        thread: "t4".to_owned(),
    };
    assert_eq!(orders(&mut runtime), [remove, Order::Badge(0)]);
}

#[test]
fn a_click_opens_the_thread_from_wherever_the_app_is() {
    let (_folder, mut runtime) = device(Mode::Notifications);
    runtime.click("open-settings");
    settle(&mut runtime);
    runtime.update(|app, tx| clicked(app, "t4", tx));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert!(runtime.find("close-settings").is_none());
    // One that has gone leaves the window as it is.
    runtime.update(|app, tx| clicked(app, "gone", tx));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
}

#[test]
fn the_settings_start_off_and_keep_what_is_chosen() {
    let (folder, mut runtime) = device(Mode::Off);
    let store = Store::new(folder.path().join("app"));
    runtime.click("open-settings");
    settle(&mut runtime);
    runtime.click("nav-general");
    settle(&mut runtime);
    // Nothing to narrow while there are no notifications.
    assert!(runtime.find("only-when-needed").is_none());
    runtime.click("notification-mode-trigger");
    settle(&mut runtime);
    runtime.click("notification-mode-option-notifications");
    settle(&mut runtime);
    assert_eq!(store.alerts().mode, Mode::Notifications);
    runtime.click("only-when-needed");
    settle(&mut runtime);
    assert!(store.alerts().only_when_needed);
    // Finished turns are quiet from now on.
    runtime.click("close-settings");
    away(&mut runtime, true);
    a_turn_ends(&mut runtime, "t4");
    assert_eq!(orders(&mut runtime), []);
}

#[test]
fn a_real_servers_turns_and_approvals_are_posted() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let chosen = Preferences {
        mode: Mode::Notifications,
        only_when_needed: false,
        in_app: false,
    };
    store.keep_alerts(chosen).expect("kept");
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread().is_some())
    });
    let told = |title: &'static str| {
        move |runtime: &Runtime<App>| {
            runtime.state.main().is_some_and(|main| {
                main.alerts.orders.iter().any(|order| {
                    matches!(order, Order::Post { title: said, thread, body, .. }
                        if *said == title && thread == "one" && !body.is_empty())
                })
            })
        }
    };
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    away(&mut runtime, true);
    until(
        &mut runtime,
        "the end of the turn",
        told("Thread completed"),
    );
    away(&mut runtime, false);
    orders(&mut runtime);
    enter(&mut runtime, "need a permission");
    away(&mut runtime, true);
    until(&mut runtime, "the approval", told("Approval needed"));
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The titles of the messages in the window.
fn toasts(runtime: &Runtime<App>) -> Vec<String> {
    let said = main_of(runtime).notices_said().into_iter();
    said.map(|(_, title, _)| title).collect()
}

#[test]
fn another_thread_that_ends_is_told_in_the_window_with_open_thread() {
    let (folder, mut runtime) = device(Mode::Off);
    let store = Store::new(folder.path().join("app"));
    runtime.click("open-settings");
    settle(&mut runtime);
    runtime.click("nav-general");
    settle(&mut runtime);
    runtime.click("in-app-notifications");
    settle(&mut runtime);
    assert!(store.alerts().in_app);
    runtime.click("close-settings");
    settle(&mut runtime);

    a_turn_ends(&mut runtime, "t4");
    assert_eq!(toasts(&runtime), ["Thread completed"]);
    assert_eq!(orders(&mut runtime), [], "no system notification besides");
    runtime.click("notice-1/content/words/actions/action");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert!(toasts(&runtime).is_empty());

    // The open thread is seen; one that has been read elsewhere goes again.
    a_turn_ends(&mut runtime, "t4");
    assert!(toasts(&runtime).is_empty());
    a_turn_ends(&mut runtime, "t2");
    assert_eq!(toasts(&runtime), ["Thread completed"]);
    let mut read = completed();
    read["lastVisitedAt"] = "2026-12-20T10:00:05Z".into();
    says(&mut runtime, "t2", read);
    assert!(toasts(&runtime).is_empty());

    // Behind the user's back there is nothing to see in the window.
    away(&mut runtime, true);
    a_turn_ends(&mut runtime, "t3");
    assert!(toasts(&runtime).is_empty());
}
