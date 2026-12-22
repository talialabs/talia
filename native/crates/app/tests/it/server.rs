//! The whole path: pair, open a thread, send, see the answer, stop.

use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::thread::{Kind, RunStatus};
use talia_native_client::time::Millis;
use talia_native_testing::{Home, PATIENCE, Server};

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
    runtime.key(KeyEvent::from(Key::Escape));
    drop(runtime);
    tokio.block_on(server.kill());
}
