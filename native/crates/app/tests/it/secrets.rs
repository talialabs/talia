//! The card of a secret the agent asks for, against the real server: what is typed goes to it, and
//! the agent goes on.

use rune::{Env, Key, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server as Wire};
use talia_native::{SIZE, host_with};
use talia_native_client::secret::State;
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::until;
use crate::{FRAME, enter, scene, settle, stands};

/// The path of the button a person would press by this name.
fn button(runtime: &Runtime<App>, name: &str) -> String {
    let found = runtime.elements().into_iter().find(|element| {
        element.role == "button" && element.accessible_name.as_deref() == Some(name)
    });
    found
        .unwrap_or_else(|| panic!("no button {name:?} on the screen"))
        .path
}

/// The path of the first field of the card that asks. A secure field tells no name.
fn typed_into(runtime: &Runtime<App>) -> String {
    let found = runtime.elements().into_iter().find(|element| {
        element.path.contains("/secret/fields/field-0/") && element.path.ends_with("/input")
    });
    found.expect("a field on the screen").path
}

/// The states of the cards in the open thread, oldest first.
fn cards(runtime: &Runtime<App>) -> Vec<State> {
    let thread = runtime.state.main().and_then(|main| main.thread());
    let items = thread.into_iter().flat_map(|thread| thread.items.iter());
    items
        .filter_map(|item| match &item.kind {
            Kind::Secret(asked) => Some(asked.state),
            _ => None,
        })
        .collect()
}

fn press(runtime: &mut Runtime<App>, name: &str) {
    let path = button(runtime, name);
    runtime.click(&path);
    settle(runtime);
}

fn choose_field(runtime: &mut Runtime<App>) {
    let path = typed_into(runtime);
    runtime.click(&path);
    settle(runtime);
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(Key::Text(letter.to_string()).into());
    }
    settle(runtime);
}

/// The answers to secret cards that were sent: each one's number and what is in it.
fn sent(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let main = runtime.state.main().expect("the main screen");
    let Wire::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let calls = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "secrets.answerRequest" => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

fn heard(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

fn on_screen(runtime: &Runtime<App>, words: &str) -> bool {
    format!("{:?}", runtime.elements()).contains(words)
}

#[test]
fn what_is_typed_goes_into_one_request_and_a_lost_answer_is_no_refusal() {
    let mut runtime = scene("secret");
    choose_field(&mut runtime);
    type_in(&mut runtime, "hush-4471");
    assert!(sent(&runtime).is_empty());
    assert!(!on_screen(&runtime, "hush-4471"));
    press(&mut runtime, "Save securely");
    let calls = sent(&runtime);
    assert_eq!(calls.len(), 1, "one request");
    let (number, payload) = &calls[0];
    assert_eq!(
        *payload,
        json!({"threadId": "t1", "turnItemId": "waits",
            "answer": {"type": "save", "secret": "hush-4471"}})
    );
    // Nothing is pressed twice while the answer is out.
    press(&mut runtime, "Decline");
    assert_eq!(sent(&runtime).len(), 1);
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The answer of the server was lost.".to_owned(),
    };
    heard(&mut runtime, *number, Err(lost));
    assert!(on_screen(
        &runtime,
        "Could not answer the request. Try again."
    ));
    let notice = runtime.state.main().and_then(|main| main.notice.clone());
    assert_eq!(notice, None);
    // What was typed is still there to send again.
    press(&mut runtime, "Save securely");
    assert_eq!(sent(&runtime).len(), 2);
    // The server refuses with a reason and no sentence.
    for (reason, said) in [
        (
            "already_answered",
            "This secret request was already answered.",
        ),
        ("newer_than_this_app", "Could not answer the request."),
    ] {
        let number = sent(&runtime).last().expect("a request").0;
        let text = json!({"_tag": "SecretRequestError", "reason": reason}).to_string();
        let tag = "SecretRequestError".to_owned();
        heard(&mut runtime, number, Err(Refusal { tag, text }));
        assert!(on_screen(&runtime, said), "{reason}");
        assert!(!on_screen(&runtime, reason), "{reason} as it came");
        press(&mut runtime, "Save securely");
    }
}

#[test]
fn another_thread_leaves_nothing_typed_behind() {
    let mut runtime = scene("secret");
    choose_field(&mut runtime);
    type_in(&mut runtime, "hush-4471");
    let form = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.secrets.form("waits").is_some()
    };
    assert!(form(&runtime));
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_thread("t2");
        }
    });
    assert!(!form(&runtime));
}

fn ask(runtime: &mut Runtime<App>, label: &str) {
    runtime.click("message");
    let words = r#"call request_secret {"label":"LABEL","reason":"To try it","delivery":"file"}"#;
    enter(runtime, &words.replace("LABEL", label));
}

fn at_rest(runtime: &Runtime<App>) -> bool {
    !runtime.state.main().is_some_and(|main| main.is_running())
}

#[test]
fn a_real_server_gets_what_is_typed_and_the_agent_goes_on() {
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
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    ask(&mut runtime, "A token");
    until(&mut runtime, "the card", |runtime| {
        cards(runtime) == [State::Pending]
    });
    runtime.frame(FRAME);
    let typed = "typed-into-the-card-7d31";
    let input = typed_into(&runtime);
    runtime.click(&input);
    for letter in typed.chars() {
        runtime.key(Key::Text(letter.to_string()).into());
    }
    runtime.frame(FRAME);
    let on_screen = format!("{:?}", runtime.elements());
    assert!(!on_screen.contains(typed), "the field shows what is typed");
    runtime.key(Key::Enter.into());
    until(&mut runtime, "the card to be saved", |runtime| {
        cards(runtime) == [State::Saved] && at_rest(runtime)
    });
    let thread = runtime.state.main().and_then(|main| main.thread());
    let items = thread.map(|thread| format!("{:?}", thread.items.iter().collect::<Vec<_>>()));
    assert!(!items.expect("a thread").contains(typed));

    ask(&mut runtime, "Another token");
    until(&mut runtime, "the second card", |runtime| {
        cards(runtime) == [State::Saved, State::Pending]
    });
    // The line over the field says "Saved" for a moment before it shows the next card.
    until(&mut runtime, "the second card's buttons", |runtime| {
        runtime.elements().iter().any(|element| {
            element.role == "button" && element.accessible_name.as_deref() == Some("Decline")
        })
    });
    stands(&mut runtime);
    let decline = button(&runtime, "Decline");
    runtime.click(&decline);
    until(&mut runtime, "the card to be declined", |runtime| {
        cards(runtime) == [State::Saved, State::Declined] && at_rest(runtime)
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
