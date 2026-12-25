//! Background tasks and monitors: seeing and stopping them.

use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::{App, Main};
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

fn title(runtime: &Runtime<App>) -> Option<String> {
    let (_, own) = runtime.state.main()?.background_lines();
    Some(own?.title)
}

fn reads(runtime: &Runtime<App>, words: &str) -> bool {
    { runtime.elements().into_iter() }
        .any(|element| element.text.is_some_and(|text| text.contains(words)))
}

fn names(runtime: &rune::Runtime<talia_native::app::App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements
        .filter_map(|element| element.accessible_name)
        .collect()
}

fn stops(runtime: &rune::Runtime<talia_native::app::App>) -> Vec<(u64, serde_json::Value)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.payload["type"] == "thread.stop" => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn followed(runtime: &rune::Runtime<talia_native::app::App>) -> Vec<(String, bool)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Details { item, open } => Some((item.clone(), *open)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_command_that_still_runs_is_named_with_its_time() {
    let mut runtime = scene("background");
    let (user, own) = main_of(&runtime).background_lines();
    assert!(user.is_none());
    let own = own.expect("a line");
    assert_eq!(own.title, "Running pnpm dev --port 4000");
    let closed = "Running pnpm dev --port 4000 1m 23s";
    assert!(names(&runtime).iter().any(|name| name == closed));
    runtime.click("pill-line");
    settle(&mut runtime);
    assert!(runtime.find("background-line").is_some());
    assert!(runtime.find("background-line-stop").is_some());
}

#[test]
fn details_show_each_one_and_follow_what_it_prints() {
    let mut runtime = scene("background-two");
    assert!(runtime.find("background-work").is_none());
    assert!(followed(&runtime).is_empty());
    runtime.click("background-line-details");
    settle(&mut runtime);
    assert!(runtime.find("background-work").is_some());
    assert_eq!(followed(&runtime), [("item-serve".to_owned(), true)]);
    let shown = runtime.elements();
    let window = { shown.iter() }.find(|one| one.role == "dialog");
    let name = window.and_then(|window| window.accessible_name.clone());
    assert_eq!(name.as_deref(), Some("Background work"));
    runtime.click("background-work-close");
    settle(&mut runtime);
    assert!(runtime.find("background-work").is_none());
    assert_eq!(followed(&runtime)[1], ("item-serve".to_owned(), false));

    // Escape closes it as well, and leaves the pill as it was.
    runtime.click("background-line-details");
    settle(&mut runtime);
    assert!(runtime.find("background-work").is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("background-work").is_none());
    assert!(runtime.find("background-line-details").is_some());
}

/// Its thread is left and gone back to: the window was closed with it.
#[test]
fn the_window_does_not_come_back_with_its_thread() {
    let mut runtime = scene("background-open");
    assert!(runtime.find("background-work").is_some());
    let others = main_of(&runtime).view.shell.threads.clone();
    let other = { others.iter() }.find(|row| row.id != "t1" && row.runs_under.is_none());
    let other = other.expect("another thread").id.clone();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(&other);
    main.open_thread("t1");
    main.open_background_work(false);
    assert!(main.background_open(false));
    // Back and forward are ways that choose no thread.
    for (back, thread) in [(true, other.as_str()), (false, "t1")] {
        let main = runtime.state.main_mut().expect("the main screen");
        main.go(back);
        assert_eq!(main.thread_id(), Some(thread));
        assert!(!main.background_open(false));
        settle(&mut runtime);
        assert!(runtime.find("background-work").is_none());
    }
}

/// What runs next is not what the window was opened for.
#[test]
fn the_window_of_what_has_ended_does_not_come_back() {
    let mut runtime = scene("background-open");
    assert!(runtime.find("background-work").is_some());
    let was = main_of(&runtime).view.clone();
    let mut over = was.clone();
    let thread = Arc::make_mut(over.thread.as_mut().expect("a thread"));
    thread.work = Arc::default();
    for view in [over, was] {
        runtime.update(move |app, _| {
            app.main_mut().expect("the main screen").show_at_once(view);
        });
        settle(&mut runtime);
        assert!(runtime.find("background-work").is_none());
    }
    assert!(title(&runtime).is_some());
}

#[test]
fn a_stop_is_sent_once_and_a_refused_one_is_offered_again() {
    let mut runtime = scene("background-two");
    runtime.click("background-line-stop");
    settle(&mut runtime);
    assert!(names(&runtime).iter().any(|name| name == "Stopping..."));
    runtime.click("background-line-stop");
    settle(&mut runtime);
    let sent = stops(&runtime);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].1["threadId"], "t1");
    let number = sent[0].0;
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let answer = Err(Refusal {
            tag: String::new(),
            text: "The server is restarting.".into(),
        });
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert_eq!(
        main_of(&runtime).notice.as_deref(),
        Some("The server is restarting.")
    );
    assert!(names(&runtime).iter().any(|name| name == "Stop"));
}

#[test]
fn an_accepted_stop_stays_under_way_while_the_work_is_listed_but_not_for_ever() {
    let mut runtime = scene("background-stopping");
    let number = stops(&runtime)[0].0;
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let answer = Ok(json!({"sequence": 1}));
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    let asked = talia_native::scenes::NOW;
    let main = main_of(&runtime);
    assert!(main.background_stopping(asked + 9_999));
    assert!(!main.background_stopping(asked + 10_000));
}

#[test]
fn what_an_agent_leaves_running_is_seen_and_stopped() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().streaming();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "keep running");

    until(
        &mut runtime,
        "what runs, once the turn is over",
        |runtime| {
            let ended = !runtime.state.main().is_some_and(Main::is_running);
            ended && title(runtime).as_deref() == Some("Waiting on 1 command and 1 monitor")
        },
    );
    runtime.click("pill-line");
    runtime.frame(FRAME);
    runtime.click("background-line-details");
    until(&mut runtime, "the two in the details", |runtime| {
        let said = names(runtime);
        runtime.find("background-work").is_some()
            && said.iter().any(|name| name == "Stop")
            && reads(runtime, "pnpm dev --port 4000")
            && reads(runtime, "Watch the signal log")
    });
    runtime.click("background-work-close");
    runtime.frame(FRAME);
    runtime.click("background-line-stop");
    until(&mut runtime, "the work to be gone", |runtime| {
        title(runtime).is_none()
    });
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.notice, None);

    // Left to itself, it ends and says so.
    runtime.click("message");
    enter(&mut runtime, "keep running");
    until(&mut runtime, "what runs again", |runtime| {
        title(runtime).is_some() && !runtime.state.main().is_some_and(Main::is_running)
    });
    home.release(1);
    until(&mut runtime, "word of what has ended", |runtime| {
        // Of several at once the server writes one line, which the web app reads so.
        reads(runtime, "Background task finished: Serve the logbook")
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
