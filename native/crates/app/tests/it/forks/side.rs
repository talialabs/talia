//! Side chats beside their thread.

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, settle};

const ASIDE: &str = "thread-aside";

/// What the agent said, as the panel's side chat shows it.
fn side_answers(runtime: &Runtime<App>) -> Vec<String> {
    let chat = main_of(runtime).side_chat(ASIDE);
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

fn thread_answers(runtime: &Runtime<App>) -> usize {
    let thread = main_of(runtime).thread();
    let items = thread.into_iter().flat_map(|thread| thread.items.iter());
    items
        .filter(|item| matches!(item.kind, Kind::Assistant { .. }))
        .count()
}

#[test]
fn a_side_chat_is_read_and_written_beside_its_thread_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(
        &mut runtime,
        "the answer and the end of its turn",
        |runtime| runtime.find("fork-answer").is_some(),
    );

    // Made as the web app makes one.
    let fork = json!({
        "type": "thread.fork", "commandId": "command-aside",
        "createdBy": "user", "creationSource": "web",
        "sourceThreadId": "one", "targetThreadId": ASIDE,
        "sourcePoint": {"type": "latest_stable"}, "sideChat": true, "title": "An aside",
    });
    let dispatch = "orchestration.dispatchCommand";
    tokio.block_on(talia_native_testing::call(&session, dispatch, &fork));
    let entry = format!("side-{ASIDE}");
    until(&mut runtime, "the card to list it", |runtime| {
        runtime.find(&entry).is_some()
    });
    settle(&mut runtime);
    runtime.click(&entry);
    let field = format!("side-field-{ASIDE}");
    until(&mut runtime, "the side chat beside its thread", |runtime| {
        runtime.find(&field).is_some()
    });
    assert_eq!(main_of(&runtime).thread_id(), Some("one"));

    // What is written there stays there. The parent's history is the agent's to know, not shown.
    settle(&mut runtime);
    assert!(side_answers(&runtime).is_empty());
    runtime.click(&field);
    enter(&mut runtime, "And the horn?");
    until(&mut runtime, "its own answer", |runtime| {
        (side_answers(runtime).last()).is_some_and(|said| said.ends_with("And the horn?"))
    });
    assert_eq!(side_answers(&runtime).len(), 1);
    assert_eq!(thread_answers(&runtime), 1);
    until(&mut runtime, "the end of its turn", |runtime| {
        !main_of(runtime).side_running(ASIDE)
    });

    // It asks before it goes on, and is answered where it is.
    settle(&mut runtime);
    runtime.click(&field);
    enter(&mut runtime, "need a permission");
    until(&mut runtime, "the card to approve", |runtime| {
        runtime.find("approve").is_some()
    });
    runtime.click("approve");
    until(&mut runtime, "the turn to go on", |runtime| {
        runtime.find("approve").is_none() && !main_of(runtime).side_running(ASIDE)
    });
    assert_eq!(main_of(&runtime).notice, None);

    // A link to it, such as a row or a search's find, opens it beside its thread.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_surface(&format!("side:{ASIDE}"));
        main.open_thread(ASIDE);
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("one"));
    assert!(runtime.find(&field).is_some());

    // Its result goes back with the thread's next message, and the agent is told where to look.
    runtime.click("add-to-chat");
    settle(&mut runtime);
    let words = main_of(&runtime).draft_words();
    assert!(words.contains("](t3-context://v1/thread/"), "{words}");
    // A chip is there once, however often it is added.
    runtime.click("add-to-chat");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).draft_words(), words);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "an answer to it", |runtime| {
        thread_answers(runtime) == 2
    });
    let heard = (main_of(&runtime).thread().into_iter())
        .flat_map(|thread| thread.items.iter())
        .filter_map(|item| match &item.kind {
            Kind::Assistant { text, .. } => Some(text.clone()),
            _ => None,
        })
        .next_back()
        .expect("an answer");
    assert!(heard.contains(ASIDE), "{heard}");
    assert_eq!(main_of(&runtime).notice, None);
    settle(&mut runtime);
    let elements = runtime.elements();
    assert!(
        elements.iter().all(|element| {
            (element.accessible_name.as_deref()).is_none_or(|name| !name.contains("t3-context"))
        }),
        "the message shows the title, not the link"
    );

    // Closing its tab puts it away.
    runtime.click(&format!("tab:side:{ASIDE}/close"));
    settle(&mut runtime);
    assert!(runtime.find(&field).is_none());
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_side_chat_is_made_from_the_menu_and_from_a_selection_on_the_real_server() {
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
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(
        &mut runtime,
        "the answer and the end of its turn",
        |runtime| runtime.find("fork-answer").is_some(),
    );

    // From the panel's list of what can be opened.
    runtime.update(|app, _| app.main_mut().expect("the main screen").toggle_panel());
    until(&mut runtime, "what can be opened", |runtime| {
        runtime.find("open:side:").is_some()
    });
    runtime.click("open:side:");
    until(&mut runtime, "the side chat", |runtime| {
        main_of(runtime).side_chats().len() == 1 && main_of(runtime).surface().is_some()
    });
    let made = main_of(&runtime).side_chats()[0].thread.clone();
    settle(&mut runtime);
    enter(&mut runtime, "And the horn?");
    until(&mut runtime, "its answer", |runtime| {
        let chat = main_of(runtime).side_chat(&made);
        chat.is_some_and(|chat| chat.rows.iter().any(|row| matches!(row, Row::Answer(_))))
    });
    assert_eq!(main_of(&runtime).notice, None);

    // Of a selection, with the quote waiting in its field.
    let answer = (main_of(&runtime).thread().expect("the thread").items.iter())
        .find(|item| matches!(item.kind, Kind::Assistant { .. }))
        .map(|item| format!("text:{}", item.id))
        .expect("an answer");
    runtime.update(|_, tx| tx.select_all_text(answer.as_str()));
    // What listens for the selection hears of it a frame later.
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    until(&mut runtime, "the toolbar", |runtime| {
        runtime.find("ask-side").is_some()
    });
    runtime.click("ask-side");
    until(&mut runtime, "the second side chat", |runtime| {
        main_of(runtime).side_chats().len() == 2
    });
    settle(&mut runtime);
    let second = { main_of(&runtime).side_chats().into_iter() }
        .map(|line| line.thread)
        .find(|thread| *thread != made)
        .expect("a second side chat");
    let quoted = main_of(&runtime)
        .side_chat(&second)
        .map(|chat| chat.field.text.clone());
    assert!(quoted.is_some_and(|words| !words.trim().is_empty()));
    assert_eq!(main_of(&runtime).draft_words(), "");
    drop(runtime);
    tokio.block_on(server.kill());
}
