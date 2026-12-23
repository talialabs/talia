//! `/side` in the message field, and what is written in a side chat's field being kept.

use std::sync::Arc;

use rune::{Env, Key, KeyEvent, QuitReason, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, beside, enter, scene, settle};

use super::{answered, asked};

/// A thread of a server that has side chats.
pub(super) fn offered() -> Runtime<App> {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["sideChats"] = json!(true);
        main.set_config(&config);
    });
    runtime
}

/// Typed into the message field and sent with Return.
fn say(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("message");
    enter(runtime, words);
    settle(runtime);
}

fn draft(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft_words()
}

/// What is said at the conversation's field, also of a side chat beside it.
fn notice(runtime: &Runtime<App>) -> String {
    beside::notice(runtime).unwrap_or_default()
}

/// The messages that were sent, by thread.
fn sent(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Send { thread, message } => Some((thread.clone(), message.text.clone())),
        _ => None,
    });
    sent.collect()
}

/// The list has the side chat that was asked for.
pub(super) fn list(runtime: &mut Runtime<App>, child: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let parent = main.thread_id().expect("a thread").to_owned();
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let mut row = (**shell.thread(&parent).expect("its row")).clone();
        child.clone_into(&mut row.id);
        row.kin.side_chat = true;
        row.kin.parent = Some(parent);
        shell.threads.push(Arc::new(row));
        main.show_at_once(view);
    });
    settle(runtime);
}

fn child(payload: &Value) -> String {
    let child = payload["targetThreadId"].as_str().expect("an id");
    child.to_owned()
}

#[test]
fn a_side_command_starts_a_side_chat_and_sends_it_the_rest() {
    for command in ["/side why is that", "/BTW why is that"] {
        let mut runtime = offered();
        say(&mut runtime, command);
        let (number, payload) = asked(&runtime);
        assert_eq!(payload["type"], "thread.fork");
        assert_eq!(payload["sideChat"], true);
        assert_eq!(payload["sourceThreadId"], "t1");
        assert_eq!(draft(&runtime), "");
        assert!(sent(&runtime).is_empty());

        answered(&mut runtime, number, Ok(json!({"sequence": 1})));
        let child = child(&payload);
        list(&mut runtime, &child);
        assert_eq!(sent(&runtime), [(child.clone(), "why is that".to_owned())]);
        assert!(runtime.find(&format!("side-field-{child}")).is_some());
    }
    // Alone it opens an empty one. The menu takes the first Return.
    let mut runtime = offered();
    say(&mut runtime, "/side");
    assert_eq!(draft(&runtime), "/side ");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let (number, payload) = asked(&runtime);
    answered(&mut runtime, number, Ok(json!({"sequence": 1})));
    list(&mut runtime, &child(&payload));
    assert!(sent(&runtime).is_empty());
    assert_eq!(draft(&runtime), "");
}

#[test]
fn a_side_command_that_starts_nothing_keeps_its_words() {
    for (refusal, said) in [
        (
            Refusal {
                tag: "OrchestrationV2DispatchCommandError".into(),
                text: "Thread t1 was deleted.".into(),
            },
            "Could not start a side chat. Thread t1 was deleted.",
        ),
        (
            Refusal {
                tag: NOT_REACHED.into(),
                text: "The connection broke.".into(),
            },
            "It is not known whether the side chat was started. The connection broke.",
        ),
    ] {
        let mut runtime = offered();
        say(&mut runtime, "/side why is that");
        let (number, payload) = asked(&runtime);
        answered(&mut runtime, number, Err(refusal));
        assert_eq!(draft(&runtime), "/side why is that");
        assert_eq!(notice(&runtime), said);
        // Should it be there after all, nothing goes to it by itself.
        list(&mut runtime, &child(&payload));
        assert!(sent(&runtime).is_empty());
    }
}

#[test]
fn a_side_chat_starts_none() {
    let mut runtime = offered();
    say(&mut runtime, "/side one");
    let (number, payload) = asked(&runtime);
    answered(&mut runtime, number, Ok(json!({"sequence": 1})));
    let child = child(&payload);
    list(&mut runtime, &child);
    let before = actions(&runtime).len();
    let field = format!("side-field-{child}");
    runtime.click(&field);
    enter(&mut runtime, "/side again");
    settle(&mut runtime);
    let said = main_of(&runtime).notices_said();
    assert_eq!(
        said.last().map(|(_, title, _)| title.as_str()),
        Some("Side chat not started. Side chats cannot start side chats.")
    );
    let kept = main_of(&runtime).side_chat(&child).expect("the side chat");
    assert_eq!(kept.field.text, "/side again");
    let new = &actions(&runtime)[before..];
    assert!(
        !new.iter()
            .any(|action| matches!(action, Action::Send { .. } | Action::Call { .. }))
    );
}

fn side_said(runtime: &Runtime<App>, chat: &str) -> Vec<String> {
    let chat = main_of(runtime).side_chat(chat);
    let rows = chat.into_iter().flat_map(|chat| &chat.rows);
    let said = rows.filter_map(|row| match row {
        Row::Item(item) | Row::Member(item) | Row::Answer(item) => match &item.kind {
            Kind::Assistant { text, .. } => Some(text.clone()),
            _ => None,
        },
        _ => None,
    });
    said.collect()
}

#[test]
fn a_side_command_is_answered_and_the_side_field_is_kept_over_a_restart() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, session) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        (server, session)
    });
    let store = Store::new(own.path().join("app"));
    store.save(&session).expect("a session file");
    let start = |store: &Store| {
        let host = host_with(store.clone(), now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        runtime
    };
    let mut runtime = start(&store);
    let ready = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    };
    until(&mut runtime, "the thread", ready);
    say(&mut runtime, "Is the lamp on?");
    until(
        &mut runtime,
        "the answer and the end of its turn",
        |runtime| runtime.find("fork-answer").is_some(),
    );
    say(&mut runtime, "/side And the horn?");
    until(&mut runtime, "the side chat and its answer", |runtime| {
        let chats = main_of(runtime).side_chats();
        chats.first().is_some_and(|line| {
            let said = side_said(runtime, &line.thread);
            said.last()
                .is_some_and(|said| said.ends_with("And the horn?"))
        })
    });
    let chat = main_of(&runtime).side_chats()[0].thread.clone();
    let field = format!("side-field-{chat}");
    until(&mut runtime, "the end of its turn", |runtime| {
        !main_of(runtime).side_running(&chat)
    });
    settle(&mut runtime);
    runtime.click(&field);
    for letter in "not sent yet".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.request_quit(QuitReason::User);
    drop(runtime);

    let mut runtime = start(&store);
    until(&mut runtime, "the thread again", ready);
    until(&mut runtime, "the card or the pane", |runtime| {
        !main_of(runtime).side_chats().is_empty()
    });
    settle(&mut runtime);
    if runtime.find(&field).is_none() {
        runtime.click(&format!("side-{chat}"));
    }
    until(&mut runtime, "the words in their field", |runtime| {
        let kept = main_of(runtime).side_chat(&chat);
        kept.is_some_and(|kept| kept.field.text == "not sent yet")
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_refused_first_message_of_a_side_chat_returns_to_it() {
    let mut runtime = offered();
    say(&mut runtime, "/side why is that");
    let (number, payload) = asked(&runtime);
    answered(&mut runtime, number, Ok(json!({"sequence": 1})));
    let child = child(&payload);
    list(&mut runtime, &child);
    let message = actions(&runtime).iter().find_map(|action| match action {
        Action::Send { message, .. } => Some(message.clone()),
        _ => None,
    });
    let not_sent = Event::NotSent {
        thread: child.clone(),
        message: message.expect("a message"),
        reason: "The server said no.".into(),
        maybe_arrived: false,
    };
    runtime.update(|app, _| app.main_mut().expect("the main screen").heard(not_sent));
    settle(&mut runtime);
    let kept = main_of(&runtime).side_chat(&child).expect("the side chat");
    assert_eq!(kept.field.text, "why is that");
    assert_eq!(draft(&runtime), "");
}
