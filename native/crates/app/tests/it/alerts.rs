//! Notifications and the number on the Dock icon. Nothing here carries an order out: what the
//! system would be told is read from the app.

use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::alerts::{Order, Told, clicked};
use talia_native::app::{App, Main};
use talia_native::scenes::{ALL, NOW};
use talia_native::{SIZE, host_with};
use talia_native_client::alerts::{Facts, Kind, Mode, Preferences};
use talia_native_client::wire::Thread;
use talia_native_client::{Machine, Store};
use talia_native_testing::{Home, Server};

use crate::appearance;
use crate::machines::copy;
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
        join_requests: true,
    };
    store.change_alerts(store.alerts(), chosen).expect("kept");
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
fn says(runtime: &mut Runtime<App>, id: &str, fields: Value) {
    runtime.update(|app, _| says_on(app.main_mut().expect("the main screen"), id, fields));
    settle(runtime);
}

/// The server of this screen says it.
fn says_on(main: &mut Main, id: &str, mut fields: Value) {
    fields["id"] = id.into();
    let thread: Thread = serde_json::from_value(fields).expect("a thread");
    let mut view = main.view.clone();
    let shell = Arc::make_mut(&mut view.shell);
    let row = (shell.threads.iter_mut())
        .find(|row| row.id == thread.id)
        .expect("the thread");
    Arc::make_mut(row).facts = Facts::of(&thread);
    main.show_at_once(view);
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
    std::mem::take(&mut runtime.state.notices.orders)
}

/// A thread of the shown server, which in a scene has no name.
fn told(thread: &str) -> Told {
    of("", thread)
}

fn of(server: &str, thread: &str) -> Told {
    Told {
        server: server.to_owned(),
        thread: thread.to_owned(),
    }
}

fn title_of(runtime: &Runtime<App>, id: &str) -> String {
    let row = main_of(runtime).view.shell.thread(id).expect("the thread");
    row.title.clone()
}

fn posted(body: String, title: &'static str, id: &str) -> Order {
    Order::Post {
        of: told(id),
        title,
        body,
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
            Order::Chime(Kind::Completion),
            posted(body, "Thread completed", "t4"),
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
        [
            Order::Chime(Kind::Input),
            posted(body, "Approval needed", "t2"),
            Order::Badge(2)
        ]
    );
    away(&mut runtime, false);
    let mut taken = orders(&mut runtime);
    taken.sort_by_key(|order| format!("{order:?}"));
    let remove = |id: &str| Order::Remove { of: told(id) };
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
fn sound_only_is_heard_wherever_the_user_is_and_posts_nothing() {
    let (_folder, mut runtime) = device(Mode::Sound);
    a_turn_ends(&mut runtime, "t4");
    assert_eq!(orders(&mut runtime), [Order::Chime(Kind::Completion)]);
    away(&mut runtime, true);
    says(&mut runtime, "t2", running());
    let mut asks = running();
    asks["pendingRuntimeRequest"] =
        json!({"id": "q1", "kind": "command", "createdAt": "2026-12-20T10:01:00Z"});
    says(&mut runtime, "t2", asks);
    assert_eq!(orders(&mut runtime), [Order::Chime(Kind::Input)]);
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
    let remove = Order::Remove { of: told("t4") };
    assert_eq!(orders(&mut runtime), [remove, Order::Badge(0)]);
}

#[test]
fn a_click_opens_the_thread_from_wherever_the_app_is() {
    let (_folder, mut runtime) = device(Mode::Notifications);
    runtime.click("open-settings");
    settle(&mut runtime);
    runtime.update(|app, tx| clicked(app, &told("t4"), tx));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert!(runtime.find("close-settings").is_none());
    // One that has gone leaves the window as it is.
    runtime.update(|app, tx| clicked(app, &told("gone"), tx));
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
    appearance::click(&mut runtime, "notification-mode-trigger");
    settle(&mut runtime);
    // Opened with the mouse, the list begins at what is chosen: Down goes on from there.
    let marked = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let one = all.into_iter().find(|one| one.focused)?;
        one.key.map(|key| key.to_string())
    };
    let options = Mode::ALL.map(|mode| format!("notification-mode-option-{}", mode.word()));
    assert_eq!(marked(&runtime).as_ref(), Some(&options[0]));
    runtime.key(KeyEvent::from(Key::Down));
    settle(&mut runtime);
    assert_eq!(marked(&runtime).as_ref(), Some(&options[1]));
    runtime.click("notification-mode-option-notifications");
    settle(&mut runtime);
    assert_eq!(store.alerts().mode, Mode::Notifications);
    appearance::click(&mut runtime, "only-when-needed");
    settle(&mut runtime);
    assert!(store.alerts().only_when_needed);
    // Finished turns are quiet from now on.
    runtime.click("close-settings");
    away(&mut runtime, true);
    a_turn_ends(&mut runtime, "t4");
    assert_eq!(orders(&mut runtime), []);
}

/// The system was told to post this of a thread.
fn posts(of: Told, title: &'static str) -> impl Fn(&Runtime<App>) -> bool {
    move |runtime| {
        runtime.state.notices.orders.iter().any(|order| {
            matches!(order, Order::Post { of: thread, title: said, body, .. }
                if *thread == of && *said == title && !body.is_empty())
        })
    }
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
        join_requests: true,
    };
    store.change_alerts(store.alerts(), chosen).expect("kept");
    let host = host_with(store.clone(), now);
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
    let id = store.load().expect("a session").environment_id;
    let told = |title: &'static str| posts(of(&id, "one"), title);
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
    appearance::click(&mut runtime, "in-app-notifications");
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

/// Two servers, each with a thread of the same name. The second one's answer waits to be let go.
#[test]
fn a_server_that_is_not_shown_is_told_of_and_counted_too() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new().streaming(), Home::new());
    let serve = |home: &Home, title: &'static str| {
        tokio.block_on(async {
            let server = Server::start(home, 0).await;
            let session = server.pair().await;
            server.create_project(home, &session).await;
            server.create_thread(&session, "one", title).await;
            let link = server.new_pairing_url(&session).await;
            (server, link)
        })
    };
    let (a, link_a) = serve(&first, "First thread");
    let (b, link_b) = serve(&second, "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let chosen = Preferences {
        mode: Mode::Notifications,
        only_when_needed: false,
        in_app: false,
        join_requests: true,
    };
    store.change_alerts(store.alerts(), chosen).expect("kept");
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    let shows = |title: &'static str| {
        move |runtime: &Runtime<App>| {
            let thread = runtime.state.main().and_then(|main| main.thread());
            thread.is_some() && title_of(runtime, "one") == title
        }
    };
    runtime.click("link");
    enter(&mut runtime, &link_a);
    until(&mut runtime, "the first server", shows("First thread"));
    let id_a = store.load().expect("a session").environment_id;
    crate::machines::pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &link_b);
    until(&mut runtime, "the second server", shows("Second thread"));
    let id_b = store.load().expect("a session").environment_id;

    // The second one works while the first is shown, and then the window is left.
    runtime.click("message");
    enter(&mut runtime, "stream Done | .");
    until(&mut runtime, "the answer under way", |runtime| {
        let row = main_of(runtime).view.shell.thread("one");
        row.is_some_and(|row| row.facts.run().1 == Some("running"))
    });
    crate::machines::switch_to(&mut runtime, &id_a);
    until(
        &mut runtime,
        "the first server again",
        shows("First thread"),
    );
    runtime.window_focus(false);
    settle(&mut runtime);
    orders(&mut runtime);
    for number in 1..=3 {
        second.release(number);
    }
    until(
        &mut runtime,
        "the end of the turn of the server that is not shown",
        posts(of(&id_b, "one"), "Thread completed"),
    );
    assert_eq!(orders(&mut runtime).last(), Some(&Order::Badge(1)));

    // One on the shown server is counted with it.
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(
        &mut runtime,
        "the end of the turn of the shown server",
        posts(of(&id_a, "one"), "Thread completed"),
    );
    assert_eq!(orders(&mut runtime).last(), Some(&Order::Badge(2)));

    // A click goes to the server it is of. The window has not come forward by itself here, so
    // both stay counted.
    runtime.update(|app, tx| clicked(app, &of(&id_b, "one"), tx));
    until(&mut runtime, "the second server", shows("Second thread"));
    assert_eq!(orders(&mut runtime), []);

    // A server that is removed takes its notification with it.
    crate::machines::switch_to(&mut runtime, &id_a);
    crate::machines::forget(&mut runtime, &id_b);
    settle(&mut runtime);
    assert_eq!(
        orders(&mut runtime),
        [
            Order::Remove {
                of: of(&id_b, "one")
            },
            Order::Badge(1)
        ]
    );
    // What is clicked of it afterwards leads nowhere.
    runtime.update(|app, tx| clicked(app, &of(&id_b, "one"), tx));
    settle(&mut runtime);
    assert!(shows("First thread")(&runtime));

    // Back at the window nothing is left to look at.
    runtime.window_focus(true);
    settle(&mut runtime);
    assert_eq!(
        orders(&mut runtime),
        [
            Order::Remove {
                of: of(&id_a, "one")
            },
            Order::Badge(0)
        ]
    );
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

/// The window can be left from the pairing screen too, where a server is added.
#[test]
fn a_window_left_on_the_pairing_screen_is_told_of_the_others() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new().streaming(), Home::new());
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&own.path().join("home"));
    let chosen = Preferences {
        mode: Mode::Notifications,
        only_when_needed: false,
        in_app: false,
        join_requests: true,
    };
    store.change_alerts(store.alerts(), chosen).expect("kept");
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    let id = store.load().expect("a session").environment_id;
    runtime.click("message");
    enter(&mut runtime, "stream Done | .");
    until(&mut runtime, "the answer under way", |runtime| {
        let row = main_of(runtime).view.shell.thread("one");
        row.is_some_and(|row| row.facts.run().1 == Some("running"))
    });
    crate::machines::pair_another(&mut runtime);
    runtime.window_focus(false);
    settle(&mut runtime);
    for number in 1..=3 {
        home.release(number);
    }
    until(
        &mut runtime,
        "the end of the turn",
        posts(of(&id, "one"), "Thread completed"),
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

/// What the computer kept of a list says nothing of what happens now: a turn that ended while the
/// app was closed is not news, as in the web app.
#[test]
fn what_ended_while_the_app_was_closed_is_not_posted() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new().streaming(), Home::new());
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let start = |folder: &std::path::Path| {
        let store = Store::in_home(folder);
        let chosen = Preferences {
            mode: Mode::Notifications,
            only_when_needed: false,
            in_app: false,
            join_requests: true,
        };
        store.change_alerts(store.alerts(), chosen).expect("kept");
        let host = host_with(store, now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        runtime
    };
    let status = |status: &'static str| {
        move |runtime: &Runtime<App>| {
            let main = runtime.state.main().filter(|main| !main.view.shell.copied);
            let row = main.and_then(|main| main.view.shell.thread("one"));
            row.is_some_and(|row| row.facts.run().1 == Some(status))
        }
    };
    let folder = own.path().join("home");
    let mut runtime = start(&folder);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "stream Done | .");
    until(&mut runtime, "the answer under way", status("running"));
    // Only what a quit writes: this app is looked at for a while yet.
    runtime.update(talia_native::app::quit);
    // The computer as it was left, while the turn was under way.
    let kept = own.path().join("kept");
    copy(&folder, &kept);
    for number in 1..=3 {
        home.release(number);
    }
    until(&mut runtime, "the end of the turn", status("completed"));
    drop(runtime);

    server.freeze();
    let mut runtime = start(&kept);
    runtime.window_focus(false);
    until(&mut runtime, "the kept list", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.view.shell.copied)
    });
    server.go_on();
    until(&mut runtime, "the server's list", status("completed"));
    assert_eq!(orders(&mut runtime), []);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The message can be of a thread of another server than the one whose screen holds it, and be
/// pressed while a third is shown.
#[test]
fn open_thread_on_a_message_out_of_sight_leads_to_the_thread_s_server() {
    let (_folder, mut runtime) = device(Mode::Off);
    let scene = |app: &mut App| {
        let (_, fill) = (ALL.iter())
            .find(|(scene, _)| *scene == "tools")
            .expect("the scene");
        fill(app);
    };
    runtime.update(|app, tx| {
        let chosen = app.alerts();
        app.choose_alerts(Preferences {
            in_app: true,
            ..chosen
        });
        // The thread's server is out of sight; another one is shown and says what it did.
        app.put_aside_scripted("env-thread");
        scene(app);
        app.name_scripted("env-holder");
        for said in [running(), completed()] {
            let far = app.scripted_aside("env-thread").expect("its screen");
            far.environment = "Thread's".into();
            says_on(far, "t4", said);
            talia_native::app::poll(app, 0.0, tx);
        }
    });
    settle(&mut runtime);
    assert_eq!(toasts(&runtime), ["Thread completed"]);
    runtime.update(|app, _| {
        app.put_aside_scripted("env-holder");
        scene(app);
        app.name_scripted("env");
        app.machines.known = ["env-thread", "env-holder", "env"]
            .map(|id| Machine {
                environment_id: id.to_owned(),
                label: id.to_owned(),
                origin: String::new(),
                current: id == "env",
            })
            .into();
    });
    settle(&mut runtime);
    runtime.click("action");
    for _ in 0..2 {
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(&mut runtime);
    }
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert_eq!(main_of(&runtime).environment, "Thread's");
}
