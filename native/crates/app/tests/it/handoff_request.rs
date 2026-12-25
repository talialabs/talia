//! The card of a thread the agent asks to move; against made-up answers, and the real server.

use rune::{Env, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::handoff::Known;
use talia_native_client::handoff_request::{CANCEL, State};
use talia_native_client::thread::Kind;
use talia_native_client::{NOT_CONNECTED, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::mcp_sign_in::{heard, on_screen, press, sent};
use crate::server::until;
use crate::{FRAME, enter, scene, settle};

const UNANSWERED: &str = "The server did not answer. Try again.";
const START: &str = "threadHandoff.start";

#[test]
fn a_move_names_the_machine_and_project_and_a_lost_answer_is_no_refusal() {
    let mut runtime = scene("handoff-card");
    assert!(on_screen(&runtime, "Studio"));
    // The machine wants a project, so there is nothing to move to yet.
    press(&mut runtime, "Move");
    assert_eq!(sent(&runtime, START).len(), 0);
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            let list = talia_native::app::handoff_request::List::Project;
            main.choose_handoff("waits", list, "tides");
        }
    });
    settle(&mut runtime);
    press(&mut runtime, "Move");
    let calls = sent(&runtime, START);
    assert_eq!(calls.len(), 1, "one request");
    assert_eq!(
        calls[0].1,
        json!({"threadId": "t1", "turnItemId": "waits", "environmentId": "studio",
            "projectId": "tides"})
    );
    // While it is on its way nothing else is sent.
    press(&mut runtime, "Not now");
    assert_eq!(sent(&runtime, CANCEL).len(), 0);
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "socket closed".to_owned(),
    };
    heard(&mut runtime, START, Err(lost));
    assert!(on_screen(&runtime, "It may have been done."));
    assert!(!on_screen(&runtime, "Try again."));
    assert!(!on_screen(&runtime, "socket closed"));
    // Only what was never sent is to be tried again.
    press(&mut runtime, "Not now");
    let unsent = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: NOT_CONNECTED.to_owned(),
    };
    heard(&mut runtime, CANCEL, Err(unsent));
    assert!(on_screen(&runtime, UNANSWERED));
    press(&mut runtime, "Not now");
    let calls = sent(&runtime, CANCEL);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1, json!({"threadId": "t1", "turnItemId": "waits"}));
}

fn refused(runtime: &mut Runtime<App>, words: &str) {
    let refusal = Refusal {
        tag: "ThreadHandoffError".to_owned(),
        text: words.to_owned(),
    };
    heard(runtime, START, Err(refusal));
}

#[test]
fn a_project_the_agent_named_is_shown_and_can_be_changed() {
    let mut runtime = scene("handoff-card-named");
    let named = "Into the project tides (/work/tides), chosen by the agent";
    assert!(on_screen(&runtime, named));
    assert!(on_screen(
        &runtime,
        "Pick up the tide tables where they were left."
    ));
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            let list = talia_native::app::handoff_request::List::Project;
            main.choose_handoff("waits", list, "charts");
        }
    });
    settle(&mut runtime);
    assert!(on_screen(
        &runtime,
        "Into the project charts (/work/charts)"
    ));
    assert!(!on_screen(&runtime, "chosen by the agent"));
    press(&mut runtime, "Move");
    let calls = sent(&runtime, START);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["projectId"], "charts");
    // A refusal is on the card and also stays as a notice.
    refused(&mut runtime, "Studio has no room.");
    assert!(on_screen(&runtime, "Studio has no room."));
    assert!(on_screen(&runtime, "Could not move"));
}

#[test]
fn a_card_that_is_come_back_to_waits_for_its_answer_and_hears_it() {
    let mut runtime = scene("handoff-card-named");
    press(&mut runtime, "Move");
    assert_eq!(sent(&runtime, START).len(), 1);
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            // Again, as after a press that came twice.
            main.move_thread("waits", &Known::default());
            main.decline_handoff("waits");
        }
    });
    settle(&mut runtime);
    assert_eq!(sent(&runtime, START).len(), 1, "one answer only");
    assert_eq!(sent(&runtime, CANCEL).len(), 0);
}

#[test]
fn a_policy_that_turns_links_off_turns_the_card_off() {
    let mut runtime = scene("handoff-card");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        let mut config = main.server_config().value().clone();
        config["managedPolicy"]["limits"]["linkedEnvironments"] = json!(false);
        main.set_config(&config);
    });
    settle(&mut runtime);
    assert!(on_screen(&runtime, "can move it or decline"));
    press(&mut runtime, "Not now");
    assert_eq!(sent(&runtime, CANCEL).len(), 0);
}

fn cards(runtime: &Runtime<App>) -> Vec<State> {
    let thread = runtime.state.main().and_then(|main| main.thread());
    let items = thread.into_iter().flat_map(|thread| thread.items.iter());
    items
        .filter_map(|item| match &item.kind {
            Kind::Handoff(asked) => Some(asked.state.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_real_servers_move_is_declined_from_the_card() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, pairing) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let pairing = server.new_pairing_url(&session).await;
        (server, pairing)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &pairing);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("message");
    enter(
        &mut runtime,
        r#"call t3_thread_handoff {"continuationPrompt":"carry on"}"#,
    );
    // No machine is linked, so the card can only be declined.
    until(&mut runtime, "the card and its machines", |runtime| {
        let main = runtime.state.main();
        cards(runtime) == [State::Pending]
            && main.is_some_and(|main| !main.is_running())
            && on_screen(runtime, "Choose a machine")
    });
    runtime.frame(FRAME);
    press(&mut runtime, "Not now");
    until(&mut runtime, "the card to be declined", |runtime| {
        cards(runtime) == [State::Declined]
    });
    // The agent's thread goes on.
    runtime.click("message");
    enter(&mut runtime, "call t3_thread_list {}");
    until(&mut runtime, "the next turn", |runtime| {
        let main = runtime.state.main();
        on_screen(runtime, "t3_thread_list") && main.is_some_and(|main| !main.is_running())
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
