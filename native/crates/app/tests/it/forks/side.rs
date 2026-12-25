//! Side chats beside their thread.

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::{App, Main};
use talia_native::{SIZE, host_with};
use talia_native_client::connection::State as Connection;
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, beside, enter, scene, settle};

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
    for letter in "And the horn?".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    // A held Return sends nothing.
    runtime.repeat_key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let chat = main_of(&runtime).side_chat(ASIDE).expect("the side chat");
    assert_eq!(&*chat.field.text, "And the horn?");
    runtime.key(KeyEvent::from(Key::Enter));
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
    // The one in the pill, which has to have come and stood.
    settle(&mut runtime);
    crate::stands(&mut runtime);
    runtime.click("approve");
    until(&mut runtime, "the turn to go on", |runtime| {
        runtime.find("approve").is_none() && !main_of(runtime).side_running(ASIDE)
    });
    assert_eq!(beside::notice(&runtime), None);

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
    let words = beside::talk(&runtime, Main::draft_words);
    assert!(words.contains("](t3-context://v1/thread/"), "{words}");
    // A chip is there once, however often it is added.
    runtime.click("add-to-chat");
    settle(&mut runtime);
    assert_eq!(beside::talk(&runtime, Main::draft_words), words);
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
    assert_eq!(beside::notice(&runtime), None);
    settle(&mut runtime);
    let elements = runtime.elements();
    assert!(
        elements.iter().all(|element| {
            (element.accessible_name.as_deref()).is_none_or(|name| !name.contains("t3-context"))
        }),
        "the message shows the title, not the link"
    );

    // Closing its tab puts it away.
    let tab = beside::tab(&runtime, &format!("side:{ASIDE}")).expect("its tab");
    runtime.click(&format!("{tab}/tab/close"));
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

    // From a new tab.
    settle(&mut runtime);
    beside::new_tab(&mut runtime);
    runtime.click("open:s");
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
    assert_eq!(beside::notice(&runtime), None);

    // Of a selection, with the quote waiting in its field.
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("one"));
    settle(&mut runtime);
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
    assert_eq!(beside::talk(&runtime, Main::draft_words), "");
    drop(runtime);
    tokio.block_on(server.kill());
}

fn set_up(tokio: &tokio::runtime::Runtime, home: &Home) -> (Runtime<App>, Server) {
    let (server, link) = tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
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
    (runtime, server)
}

/// Makes a side chat from a new tab beside the thread, and gives its id.
fn make(runtime: &mut Runtime<App>) -> String {
    let before = side_ids(runtime);
    settle(runtime);
    beside::new_tab(runtime);
    runtime.click("open:s");
    until(runtime, "the side chat", |runtime| {
        side_ids(runtime).len() > before.len()
    });
    settle(runtime);
    { side_ids(runtime).into_iter() }
        .find(|id| !before.contains(id))
        .expect("a new one")
}

fn side_ids(runtime: &Runtime<App>) -> Vec<String> {
    let lines = main_of(runtime).side_chats();
    lines.into_iter().map(|line| line.thread).collect()
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.text.is_some_and(|text| text.contains(words)))
}

fn says(runtime: &mut Runtime<App>, field: &str, words: &str) {
    runtime.click(field);
    enter(runtime, words);
}

#[test]
fn half_an_answer_in_a_side_chat_comes_back_after_a_choice_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server) = set_up(&tokio, &home);
    let made = make(&mut runtime);
    let field = format!("side-field-{made}");
    says(&mut runtime, &field, "wonder Which colour?");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("side-choice:1").is_some()
    });
    settle(&mut runtime);
    runtime.click(&field);
    for letter in "Green".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    let written = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat(&made);
        chat.map(|chat| chat.field.text.to_string())
    };
    assert_eq!(written(&runtime).as_deref(), Some("Green"));
    runtime.click("side-choice:1");
    settle(&mut runtime);
    let said = main_of(&runtime).notices_said();
    let aside = "Your typed text was set aside";
    assert!(said.iter().any(|(_, title, _)| title == aside), "{said:?}");
    until(&mut runtime, "the end of the question", |runtime| {
        runtime.find("side-question").is_none() && !main_of(runtime).side_running(&made)
    });
    assert_eq!(written(&runtime).as_deref(), Some("Green"));
    drop(server);
}

#[test]
fn a_side_chat_asks_shows_its_steps_and_is_deleted_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server) = set_up(&tokio, &home);
    let made = make(&mut runtime);
    let field = format!("side-field-{made}");
    let idle = |runtime: &Runtime<App>| !main_of(runtime).side_running(&made);
    let last = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat(&made);
        let rows = chat.into_iter().flat_map(|chat| &chat.rows);
        let said = rows.filter_map(|row| match row {
            Row::Item(item) | Row::Member(item) | Row::Answer(item) => match &item.kind {
                Kind::Assistant { text, .. } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        });
        said.last().unwrap_or_default()
    };

    // A question is answered where it is asked.
    says(&mut runtime, &field, "wonder Which colour?");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("side-choice:1").is_some()
    });
    runtime.click("side-choice:1");
    until(&mut runtime, "what the agent heard", |runtime| {
        last(runtime) == r#"They said: {"Which colour?":"Blue"}"# && idle(runtime)
    });
    assert!(runtime.find("side-question").is_none());
    assert_eq!(beside::talk(&runtime, Main::draft_words), "");

    // A step opens with what it printed. The words are not typed as fast as a double press.
    runtime.frame(1.0);
    says(&mut runtime, &field, "use a tool");
    until(&mut runtime, "the answer", |runtime| {
        last(runtime) == "It said hi." && idle(runtime) && runtime.find("fold").is_some()
    });
    runtime.click("fold");
    settle(&mut runtime);
    let command = (main_of(&runtime).side_chat(&made).into_iter())
        .flat_map(|chat| &chat.rows)
        .find_map(|row| match row {
            Row::Item(item) | Row::Member(item) if matches!(item.kind, Kind::Tool(_)) => {
                Some(item.id.clone())
            }
            _ => None,
        })
        .expect("a command");
    runtime.click(&format!("{command}/work"));
    until(&mut runtime, "its output", |runtime| {
        shows(runtime, "hi") && !shows(runtime, "Loading output")
    });

    // A quote's link becomes a chip, as in the thread's field.
    settle(&mut runtime);
    runtime.click(&field);
    let link =
        "[Assistant quote](t3-citation://v1/environment/t/m?text=hi&start=0&end=2&prefix=&suffix=)";
    for letter in link.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    let chips = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat(&made);
        chat.map_or(0, |chat| chat.field.pills().count())
    };
    assert_eq!(chips(&runtime), 1);

    // It was written to, so it stays when its tab goes. An unused one goes with its tab.
    let unused = make(&mut runtime);
    let cross = beside::cross(&runtime, &format!("side:{unused}"));
    runtime.click(&cross);
    until(&mut runtime, "the unused one gone", |runtime| {
        side_ids(runtime) == std::slice::from_ref(&made)
    });
    settle(&mut runtime);

    // Deleting is asked about first.
    runtime.click("delete-side");
    settle(&mut runtime);
    runtime.click("keep-side");
    settle(&mut runtime);
    assert_eq!(side_ids(&runtime), std::slice::from_ref(&made));
    runtime.click("delete-side");
    settle(&mut runtime);
    runtime.click("delete-side-confirm");
    until(&mut runtime, "it gone", |runtime| {
        side_ids(runtime).is_empty() && runtime.find(&field).is_none()
    });
    assert_eq!(beside::notice(&runtime), None);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_side_chat_the_list_never_got_does_not_bar_the_next_one() {
    let mut runtime = scene("tools");
    let asked = |runtime: &Runtime<App>| {
        let forks = actions(runtime).iter().filter_map(|action| match action {
            Action::Call { number, call } if call.payload["type"] == "thread.fork" => Some(*number),
            _ => None,
        });
        forks.collect::<Vec<_>>()
    };
    let new = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.new_side_chat(String::new());
        });
        settle(runtime);
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["sideChats"] = json!(true);
        main.set_config(&config);
    });
    new(&mut runtime);
    // One at a time: while the server makes it, no other is asked for.
    new(&mut runtime);
    let first = asked(&runtime);
    assert_eq!(first.len(), 1);

    // The server says yes, and the connection goes before the list has the thread.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number: first[0],
            answer: Ok(json!({"sequence": 9})),
        });
        let mut view = main.view.clone();
        view.connection = Connection::Waiting {
            failures: 1,
            reason: "The connection broke.".to_owned(),
        };
        main.show_at_once(view.clone());
        view.connection = Connection::Connected { failures: 0 };
        main.show_at_once(view);
    });
    settle(&mut runtime);
    new(&mut runtime);
    assert_eq!(asked(&runtime).len(), 2);

    // Only the answer is lost: that is not a failure, and bars no other.
    let second = asked(&runtime)[1];
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number: second,
            answer: Err(Refusal {
                tag: NOT_REACHED.to_owned(),
                text: "The connection broke.".to_owned(),
            }),
        });
    });
    settle(&mut runtime);
    assert_eq!(
        beside::notice(&runtime).as_deref(),
        Some("It is not known whether the side chat was started. The connection broke.")
    );
    new(&mut runtime);
    assert_eq!(asked(&runtime).len(), 3);
}

/// A frame between the words and Return, so that the list of commands is the one of the words.
fn type_then_enter(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

#[test]
fn an_archived_fork_is_still_in_the_lineage_on_the_real_server() {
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
    // `/fork` with nothing to fork from says so and keeps the words.
    type_then_enter(&mut runtime, "/fork");
    assert_eq!(
        beside::notice(&runtime).as_deref(),
        Some("Cannot fork from the last response.")
    );
    for _ in 0.."/fork".len() {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    enter(&mut runtime, "Is the lamp on?");
    until(
        &mut runtime,
        "the answer and the end of its turn",
        |runtime| runtime.find("fork-answer").is_some(),
    );
    settle(&mut runtime);
    runtime.click("message");
    // The list of commands offers it, and Enter takes the row; a second sends nothing.
    type_then_enter(&mut runtime, "/fork");
    until(&mut runtime, "the fork", |runtime| {
        let main = runtime.state.main();
        let row = main.and_then(|main| main.thread_row());
        row.is_some_and(|row| row.title == "First thread fork")
    });
    let fork = main_of(&runtime).thread_id().expect("the fork").to_owned();
    let archive =
        json!({"type": "thread.archive", "commandId": "command-archive", "threadId": fork});
    let dispatch = "orchestration.dispatchCommand";
    tokio.block_on(talia_native_testing::call(&session, dispatch, &archive));
    until(&mut runtime, "it out of the list", |runtime| {
        main_of(runtime).view.shell.thread(&fork).is_none()
    });
    runtime.update(|app, _| app.main_mut().expect("the main screen").open_thread("one"));
    let entry = format!("relative-{fork}");
    until(&mut runtime, "the archived fork", |runtime| {
        runtime.find(&entry).is_some()
    });
    settle(&mut runtime);
    let said = runtime.elements().iter().any(|one| {
        (one.accessible_name.as_deref()).is_some_and(|name| name.starts_with("First thread fork"))
    });
    assert!(said, "its title is known");
    assert!(shows(&runtime, "Fork"));
    drop(runtime);
    tokio.block_on(server.kill());
}
