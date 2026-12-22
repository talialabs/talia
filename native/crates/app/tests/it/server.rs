//! The whole path: pair, open a thread, send, see the answer, stop.

use std::time::{Duration, Instant};

use rune::{Env, Runtime};
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::thread::{Kind, RunStatus, ToolKind};
use talia_native_client::time::Millis;
use talia_native_testing::{Home, PATIENCE, Server, call};

use crate::{FRAME, enter};

fn now() -> Millis {
    talia_native::clock()
}

/// Draws as a screen would until `done`. The server needs real time for its part.
fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(start.elapsed() < PATIENCE, "{what} did not happen");
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn has_answer(runtime: &Runtime<App>, wanted: &str) -> bool {
    let thread = runtime.state.main().and_then(|main| main.thread());
    thread.is_some_and(|thread| {
        let mut texts = { thread.items.iter() }.filter_map(|item| match &item.kind {
            Kind::Assistant { text, .. } => Some(text.as_str()),
            _ => None,
        });
        texts.any(|text| text == wanted)
    })
}

#[test]
fn pair_send_read_and_stop() {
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
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);

    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "pairing", |runtime| {
        if let Screen::Pairing(pairing) = &runtime.state.screen {
            let refused = matches!(pairing.phase, talia_native::app::Phase::Refused(_));
            assert!(!refused, "{:?}", pairing.phase);
        }
        runtime.state.main().is_some()
    });
    assert!(store.load().is_some());

    // The only thread opens by itself.
    until(&mut runtime, "opening the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "an answer", |runtime| {
        has_answer(runtime, "You said: Is the lamp on?")
    });
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });

    enter(&mut runtime, "wait for me");
    until(&mut runtime, "a running turn", |runtime| {
        let main = runtime.state.main();
        let runs = main.is_some_and(|main| main.is_running() && main.works_since().is_some());
        runs && runtime.find("stop").is_some()
    });
    runtime.click("stop");
    until(&mut runtime, "a stopped turn", |runtime| {
        let main = runtime.state.main();
        let last = main.and_then(|main| main.thread()?.runs.last().map(|run| run.status));
        last == Some(RunStatus::Interrupted)
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The thread's row for the only command, once it is there.
fn command_of(runtime: &Runtime<App>) -> Option<String> {
    let thread = runtime.state.main()?.thread()?;
    let mut items = thread.items.iter();
    let command = items
        .find(|item| matches!(&item.kind, Kind::Tool(tool) if tool.kind == ToolKind::Command))?;
    Some(command.id.clone())
}

fn pending(runtime: &Runtime<App>) -> Option<String> {
    let main = runtime.state.main()?;
    Some(main.approvals().next()?.request.clone())
}

fn answered(runtime: &Runtime<App>, wanted: &str, times: usize) -> bool {
    let thread = runtime.state.main().and_then(|main| main.thread());
    thread.is_some_and(|thread| {
        let said = thread
            .items
            .iter()
            .filter(|item| matches!(&item.kind, Kind::Assistant { text, .. } if text == wanted));
        said.count() == times
    })
}

#[test]
fn output_approvals_and_questions() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server
            .create_thread_in(&session, "one", "First thread", "approval-required")
            .await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    // The command's output is not in the thread until its row is opened.
    runtime.click("message");
    enter(&mut runtime, "use a tool");
    until(&mut runtime, "the answer", |runtime| {
        answered(runtime, "It said hi.", 1)
    });
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });
    // The work of a turn that is over is folded.
    until(&mut runtime, "the fold", |runtime| {
        runtime.find("fold").is_some()
    });
    runtime.click("fold");
    until(&mut runtime, "the command", |runtime| {
        command_of(runtime).is_some_and(|id| runtime.find(&format!("{id}/work")).is_some())
    });
    let command = command_of(&runtime).expect("a command");
    runtime.click(&format!("{command}/work"));
    until(&mut runtime, "its output", |runtime| {
        let main = runtime.state.main();
        let detail = main.and_then(|main| main.view.details.get(&command));
        detail.is_some_and(|detail| detail.output.text == "hi")
    });
    runtime.click(&format!("{command}/work"));

    // An approval pauses the turn; allowing it lets the agent go on.
    runtime.click("message");
    enter(&mut runtime, "need a permission");
    until(&mut runtime, "the card", |runtime| {
        pending(runtime).is_some() && runtime.find("approve").is_some()
    });
    until(&mut runtime, "the pause", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.is_running() && main.works_since().is_none())
    });
    runtime.click("approve");
    until(&mut runtime, "the allowed turn", |runtime| {
        answered(runtime, "I was allowed to.", 1) && pending(runtime).is_none()
    });

    // A message while it waits declines it.
    runtime.click("message");
    enter(&mut runtime, "need a permission");
    until(&mut runtime, "the second card", |runtime| {
        pending(runtime).is_some()
    });
    runtime.click("message");
    enter(&mut runtime, "Better not");
    until(&mut runtime, "the refusal", |runtime| {
        answered(runtime, "I was not allowed to.", 1) && pending(runtime).is_none()
    });
    until(&mut runtime, "the end of that", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });

    // Another device answers: the card goes.
    runtime.click("message");
    enter(&mut runtime, "need a permission");
    until(&mut runtime, "the third card", |runtime| {
        pending(runtime).is_some()
    });
    let request = pending(&runtime).expect("a request");
    let answer = serde_json::json!({
        "type": "runtime-request.respond", "commandId": "command-elsewhere",
        "threadId": "one", "requestId": request, "decision": "decline",
    });
    tokio.block_on(call(&session, "orchestration.dispatchCommand", &answer));
    until(&mut runtime, "the card to go", |runtime| {
        pending(runtime).is_none() && runtime.find("approve").is_none()
    });
    until(&mut runtime, "the end of that too", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });

    // A question, answered by clicking.
    runtime.click("message");
    enter(&mut runtime, "wonder Which colour?");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("choice:1").is_some()
    });
    runtime.click("choice:1");
    until(&mut runtime, "the answer of the agent", |runtime| {
        answered(runtime, r#"They said: {"Which colour?":"Blue"}"#, 1)
    });
    assert!(runtime.find("question").is_none());
    drop(runtime);
    tokio.block_on(server.kill());
}
