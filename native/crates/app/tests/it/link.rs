//! The card of a machine the agent asks to be linked to, and its dialog; against made-up answers,
//! and the real server.

use rune::{Env, Key, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::link_request::{METHOD, State};
use talia_native_client::thread::Kind;
use talia_native_client::{NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::mcp_sign_in::{heard, on_screen, path, press, sent};
use crate::server::until;
use crate::{FRAME, enter, scene, settle, stands};

const CODE: &str = "PAIR-hush-9920";
const UNANSWERED: &str = "Could not answer the request. Try again.";

fn open(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main().expect("the main screen");
    main.link_cards.dialog().is_some()
}

fn typed(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("the main screen");
    let dialog = main.link_cards.dialog().expect("a dialog");
    dialog.code.text.clone()
}

/// Clicks into the masked field and types the code.
fn paste(runtime: &mut Runtime<App>) {
    let field = path(runtime, "field for the code", |element| {
        element.path.contains("/code") && element.path.ends_with("/input")
    });
    runtime.click(&field);
    for letter in CODE.chars() {
        runtime.key(Key::Text(letter.to_string()).into());
    }
    settle(runtime);
}

#[test]
fn the_code_goes_into_one_request_and_nowhere_else() {
    let mut runtime = scene("link-dialog");
    // The dialog says which machine gets the code.
    assert!(on_screen(&runtime, "https://studio.tail.example"));
    press(&mut runtime, "Link");
    assert_eq!(sent(&runtime, METHOD).len(), 0, "nothing without a code");
    paste(&mut runtime);
    assert_eq!(typed(&runtime), CODE);
    assert!(!on_screen(&runtime, CODE), "the field shows the code");
    press(&mut runtime, "Link");
    let calls = sent(&runtime, METHOD);
    assert_eq!(calls.len(), 1, "one request");
    assert_eq!(
        calls[0].1,
        json!({"threadId": "t1", "turnItemId": "waits", "answer": {"type": "link",
            "urls": ["https://studio.tail.example/pair"], "access": "approval-required",
            "pairingCode": CODE}})
    );
    // While it is made the dialog stays: closing it would not stop it.
    runtime.key(Key::Escape.into());
    settle(&mut runtime);
    assert!(open(&runtime));
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: format!("lost {CODE}"),
    };
    heard(&mut runtime, METHOD, Err(lost));
    assert!(on_screen(&runtime, UNANSWERED));
    assert!(!on_screen(&runtime, CODE));
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.notice, None);
    assert_eq!(
        sent(&runtime, METHOD).len(),
        1,
        "never sent again by itself"
    );
    // The server refuses with a reason and no sentence.
    press(&mut runtime, "Link");
    let text = json!({"_tag": "PeerLinkRequestError", "reason": "already_answered"});
    let refused = Refusal {
        tag: "PeerLinkRequestError".to_owned(),
        text: text.to_string(),
    };
    heard(&mut runtime, METHOD, Err(refused));
    assert!(on_screen(
        &runtime,
        "This link request was already answered."
    ));
    assert!(!on_screen(&runtime, "already_answered"));
    press(&mut runtime, "Cancel");
    assert!(!open(&runtime));
    // A new dialog starts empty.
    press(&mut runtime, "Review link…");
    assert_eq!(typed(&runtime), "");
}

#[test]
fn another_thread_wipes_the_code_and_decline_sends_no_code() {
    let mut runtime = scene("link-dialog");
    paste(&mut runtime);
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_thread("t2");
        }
    });
    settle(&mut runtime);
    assert!(!open(&runtime));

    let mut runtime = scene("link");
    stands(&mut runtime);
    press(&mut runtime, "Decline");
    let calls = sent(&runtime, METHOD);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"threadId": "t1", "turnItemId": "waits", "answer": {"type": "decline"}})
    );
}

fn cards(runtime: &Runtime<App>) -> Vec<State> {
    let thread = runtime.state.main().and_then(|main| main.thread());
    let items = thread.into_iter().flat_map(|thread| thread.items.iter());
    items
        .filter_map(|item| match &item.kind {
            Kind::Link(asked) => Some(asked.state.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_real_servers_link_is_declined_from_the_card_and_the_agent_goes_on() {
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
        r#"call t3_environment_link {"hint":"the studio machine"}"#,
    );
    // Asking does not wait: the agent ends its turn, and the thread waits for the user.
    until(&mut runtime, "the card", |runtime| {
        cards(runtime) == [State::Pending] && on_screen(runtime, "t3_environment_link returned")
    });
    runtime.frame(FRAME);
    assert!(on_screen(&runtime, "Machine: the studio machine"));
    stands(&mut runtime);
    press(&mut runtime, "Decline");
    until(&mut runtime, "the agent to hear it", |runtime| {
        cards(runtime) == [State::Declined]
            && on_screen(runtime, "Declined to link a machine")
            && !runtime.state.main().is_some_and(|main| main.is_running())
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
