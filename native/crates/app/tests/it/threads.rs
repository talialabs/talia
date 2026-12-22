//! Starting threads and what is done with one in the list.

use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::threads::Stage;
use talia_native::{SIZE, host_with};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{ThreadRow, ThreadState};
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Call, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

/// The newest request of a kind, and its number.
fn asked(runtime: &Runtime<App>, method: &str) -> Option<(u64, Call)> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some((*number, call.clone())),
            _ => None,
        })
}

fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let (number, _) = asked(runtime, method).expect(method);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn opened(runtime: &Runtime<App>) -> Option<Option<String>> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Open(thread) => Some(thread.clone()),
            _ => None,
        })
}

/// Presses the new-thread button, types a message and presses Return.
fn write_and_send(runtime: &mut Runtime<App>, words: &str) -> String {
    runtime.click("new-thread");
    settle(runtime);
    let id = main_of(runtime)
        .thread_id()
        .expect("a new thread")
        .to_owned();
    // Nothing is streamed for a thread the server has not got.
    assert_eq!(opened(runtime), Some(None));
    runtime.click("message");
    enter(runtime, words);
    settle(runtime);
    id
}

#[test]
fn a_new_thread_starts_with_the_message_that_was_typed() {
    let mut runtime = scene("tools");
    let id = write_and_send(&mut runtime, "Light the lamp");
    let (_, launch) = asked(&runtime, "orchestration.launchThread").expect("a launch");
    assert_eq!(launch.payload["threadId"], id.as_str());
    assert_eq!(launch.payload["projectId"], "p1");
    assert_eq!(launch.payload["initialMessage"]["text"], "Light the lamp");
    assert_eq!(launch.payload["workspaceStrategy"], json!({"type": "root"}));
    assert_eq!(launch.payload["runtimeMode"], "full-access");
    assert!(runtime.find("sent-message").is_some());
    assert!(main_of(&runtime).draft.text.is_empty());

    answer(&mut runtime, "orchestration.launchThread", Ok(json!({})));
    assert_eq!(opened(&runtime), Some(Some(id)));
    assert!(runtime.find("sent-message").is_none());
}

#[test]
fn a_launch_that_is_refused_gives_the_message_back() {
    let mut runtime = scene("tools");
    write_and_send(&mut runtime, "Light the lamp");
    let refusal = Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    };
    answer(&mut runtime, "orchestration.launchThread", Err(refusal));
    let main = main_of(&runtime);
    assert_eq!(&*main.draft.text, "Light the lamp");
    assert_eq!(
        main.notice.as_deref(),
        Some("Not sent. The server is full.")
    );
    let draft = main.new_draft().expect("still a new thread");
    assert_eq!(draft.stage, Stage::Writing);
}

/// What the client publishes after a reconnect.
fn connected(runtime: &mut Runtime<App>, listed: Option<&str>) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    view.connection = Connection::Connected { failures: 0 };
    if let Some(id) = listed {
        let mut shell = (*view.shell).clone();
        let row = ThreadRow::sample(id, "Light the lamp", "Lighthouse", ThreadState::Working, 0);
        shell.threads.insert(0, Arc::new(row));
        view.shell = Arc::new(shell);
    }
    main.show_at_once(view);
    settle(runtime);
}

#[test]
fn a_launch_without_an_answer_is_sent_again_as_it_was() {
    let lost = || {
        Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection broke.".into(),
        })
    };
    let launches = |runtime: &Runtime<App>| {
        let all = actions(runtime).iter();
        all.filter(|action| {
            matches!(action, Action::Call { call, .. } if call.method == "orchestration.launchThread")
        })
        .count()
    };
    let mut runtime = scene("tools");
    let id = write_and_send(&mut runtime, "Light the lamp");
    let (_, first) = asked(&runtime, "orchestration.launchThread").expect("a launch");
    answer(&mut runtime, "orchestration.launchThread", lost());
    // Still on its way: the words are not back, and nothing says that it failed.
    assert!(runtime.find("sent-message").is_some());
    assert!(main_of(&runtime).draft.text.is_empty());
    assert_eq!(main_of(&runtime).notice, None);

    connected(&mut runtime, None);
    let (_, again) = asked(&runtime, "orchestration.launchThread").expect("a launch");
    assert_eq!(launches(&runtime), 2);
    assert_eq!(again.payload, first.payload);
    // While it is on its way, another change of the view sends nothing.
    connected(&mut runtime, None);
    assert_eq!(launches(&runtime), 2);

    // The server had done it, and the list says so before it is asked a third time.
    answer(&mut runtime, "orchestration.launchThread", lost());
    connected(&mut runtime, Some(&id));
    assert_eq!(launches(&runtime), 2);
    assert_eq!(opened(&runtime), Some(Some(id)));
    assert!(main_of(&runtime).new_draft().is_none());
}

#[test]
fn a_new_threads_message_stays_while_another_thread_is_open() {
    let mut runtime = scene("tools");
    runtime.click("new-thread");
    settle(&mut runtime);
    let id = main_of(&runtime)
        .thread_id()
        .expect("a new thread")
        .to_owned();
    runtime.click("message");
    for letter in "Half".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("the main screen").open_thread("t2"));
    settle(&mut runtime);
    assert!(main_of(&runtime).draft.text.is_empty());
    // The key brings the same one back.
    let mut new = KeyEvent::from(Key::Text("n".into()));
    new.mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    runtime.update(|app, _| app.main_mut().expect("the main screen").go(true));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some(id.as_str()));
    assert_eq!(&*main_of(&runtime).draft.text, "Half");
    runtime.key(new);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some(id.as_str()));
}

#[test]
fn a_new_worktree_starts_from_the_default_branch() {
    let mut runtime = scene("new-thread");
    runtime.click("message");
    enter(&mut runtime, "Go");
    settle(&mut runtime);
    let (_, launch) = asked(&runtime, "orchestration.launchThread").expect("a launch");
    assert_eq!(
        launch.payload["workspaceStrategy"],
        json!({"type": "worktree", "baseRef": "main", "startFromOrigin": true})
    );
}

#[test]
fn a_thread_is_started_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the project", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| !main.view.shell.projects.is_empty())
    });

    runtime.click("new-thread");
    until(&mut runtime, "what to run it with", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.selection().is_some_and(|one| !one.model.is_empty()))
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "an answer in the new thread", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        assert_eq!(main.notice, None);
        main.thread().is_some_and(|thread| {
            thread.items.iter().any(|item| {
                matches!(&item.kind, Kind::Assistant { text, .. } if text == "You said: Is the lamp on?")
            })
        })
    });
    until(&mut runtime, "the thread in the list", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.new_draft().is_none() && main.thread_row().is_some_and(|row| !row.title.is_empty())
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
