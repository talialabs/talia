//! What is written for a side chat is a draft like any other: on disk, there again after a
//! restart, after the server is paired again and after a send that did not arrive, and shown in
//! its pane.

use rune::{Env, Key, KeyEvent, QuitReason, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, settle};

use super::answered;

fn start(store: &Store) -> Runtime<App> {
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

fn pair(runtime: &mut Runtime<App>, link: &str) {
    runtime.click("link");
    enter(runtime, link);
}

/// Brings up the pane of the side chat, which the app may have left open or not.
fn open_side(runtime: &mut Runtime<App>, chat: &str) {
    until(runtime, "the thread and its side chat", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && !main.side_chats().is_empty())
    });
    settle(runtime);
    if runtime.find(&format!("side-field-{chat}")).is_none() {
        runtime.click(&format!("side-{chat}"));
        settle(runtime);
    }
}

/// The words and the number of files that the side chat's pane shows.
fn shown(runtime: &Runtime<App>, chat: &str) -> (String, usize) {
    let main = main_of(runtime);
    let words = main.side_chat(chat).map(|chat| chat.field.text.clone());
    let files = main.files_for(chat).len();
    // The chip in the words says all that a row over the field would.
    assert!(runtime.find("attached").is_none());
    (words.unwrap_or_default(), files)
}

fn holds(runtime: &mut Runtime<App>, chat: &str, words: &str) {
    until(runtime, "the draft in the side pane", |runtime| {
        let main = main_of(runtime);
        let kept = main.side_chat(chat);
        kept.is_some_and(|kept| kept.field.text == words) && main.files_for(chat).len() == 1
    });
    assert_eq!(shown(runtime, chat), (words.to_owned(), 1));
}

#[test]
fn a_side_draft_outlives_a_restart_a_message_on_its_way_and_a_new_pairing() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let mut links = Vec::new();
        for _ in 0..2 {
            links.push(server.new_pairing_url(&session).await);
        }
        (server, links)
    });
    let store = Store::in_home(&own.path().join("home"));
    let mut runtime = start(&store);
    pair(&mut runtime, &links[0]);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "the end of the turn", |runtime| {
        runtime.find("fork-answer").is_some()
    });
    runtime.click("message");
    enter(&mut runtime, "/side And the horn?");
    until(&mut runtime, "the side chat at rest", |runtime| {
        let main = main_of(runtime);
        let chats = main.side_chats();
        let line = chats.first().filter(|line| !line.running);
        line.is_some_and(|line| main.side_chat(&line.thread).is_some())
    });
    let chat = main_of(&runtime).side_chats()[0].thread.clone();
    let field = format!("side-field-{chat}");
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.attach_file_to(&chat, "notes.txt", b"the lamp".to_vec());
    });
    until(&mut runtime, "the file on the server", |runtime| {
        main_of(runtime).files_ready_of(&chat)
    });
    runtime.click(&field);
    for letter in "half written".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.request_quit(QuitReason::User);
    drop(runtime);

    // After a restart.
    let mut runtime = start(&store);
    open_side(&mut runtime, &chat);
    holds(&mut runtime, &chat, "notes.txt · 8 B half written");

    // The same server paired again.
    crate::machines::pair_another(&mut runtime);
    pair(&mut runtime, &links[1]);
    open_side(&mut runtime, &chat);
    holds(&mut runtime, &chat, "notes.txt · 8 B half written");

    // Sent, and the app is closed before it has heard of it.
    runtime.click(&field);
    runtime.key(KeyEvent::from(Key::Enter));
    // One frame: the key is taken, and no answer is waited for.
    runtime.frame(FRAME);
    assert_eq!(shown(&runtime, &chat).0, "");
    runtime.request_quit(QuitReason::User);
    drop(runtime);
    let mut runtime = start(&store);
    open_side(&mut runtime, &chat);
    holds(&mut runtime, &chat, "notes.txt · 8 B half written");
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_side_message_that_did_not_arrive_is_in_its_pane_again() {
    let mut runtime = super::side_command::offered();
    runtime.click("message");
    enter(&mut runtime, "/side one");
    settle(&mut runtime);
    let (number, payload) = super::asked(&runtime);
    answered(&mut runtime, number, Ok(json!({"sequence": 1})));
    let chat = payload["targetThreadId"]
        .as_str()
        .expect("an id")
        .to_owned();
    super::side_command::list(&mut runtime, &chat);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.attach_file_to(&chat, "notes.txt", b"the lamp".to_vec());
    });
    // The upload is answered.
    let (number, _) = super::asked(&runtime);
    answered(
        &mut runtime,
        number,
        Ok(json!({"attachmentId": "file-1", "relativeUrl": "/api/attachments/upload/t.s"})),
    );
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        if let Some(field) = main.side_field(&chat) {
            // Behind the chip of the file.
            field.insert("why");
        }
    });
    let number = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Upload { number, .. } => Some(*number),
            _ => None,
        });
    if let Some(number) = number {
        answered(&mut runtime, number, Ok(json!({})));
    }
    settle(&mut runtime);
    assert!(main_of(&runtime).files_ready_of(&chat));
    runtime.click(&format!("side-field-{chat}"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(shown(&runtime, &chat), (String::new(), 0));
    let message = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Send { message, .. } if message.text.ends_with(" why") => Some(message.clone()),
            _ => None,
        });
    let message = message.expect("the message");
    assert_eq!(message.files.len(), 1);
    let not_sent = Event::NotSent {
        thread: chat.clone(),
        message,
        reason: "The server said no.".into(),
        maybe_arrived: false,
    };
    runtime.update(|app, _| app.main_mut().expect("the main screen").heard(not_sent));
    settle(&mut runtime);
    let words = "notes.txt · 8 B why".to_owned();
    assert_eq!(shown(&runtime, &chat), (words, 1));
}

#[test]
fn a_file_dropped_on_the_side_field_is_mentioned_after_what_stands_there() {
    let mut runtime = super::side_command::offered();
    runtime.click("message");
    enter(&mut runtime, "/side one");
    settle(&mut runtime);
    let (number, payload) = super::asked(&runtime);
    answered(&mut runtime, number, Ok(json!({"sequence": 1})));
    let chat = payload["targetThreadId"]
        .as_str()
        .expect("an id")
        .to_owned();
    super::side_command::list(&mut runtime, &chat);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        if let Some(field) = main.side_field(&chat) {
            field.insert("read ");
        }
        main.add_to_side_message(&chat, "src/lamp.rs");
    });
    let main = main_of(&runtime);
    let kept = main.side_chat(&chat).expect("the side chat");
    let words = talia_native::app::quotes::written(&kept.field);
    assert_eq!(words, "read [lamp.rs](src/lamp.rs) ");
    assert_eq!(main.draft_words(), "");
}
