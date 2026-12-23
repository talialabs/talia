//! Coming back to a long thread: the message goes behind a compaction, unless the user keeps the
//! whole history. A real server with the made-up agent.

use std::sync::atomic::{AtomicI64, Ordering};

use rune::{Env, Runtime};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::thread::Kind;
use talia_native_client::time::Millis;
use talia_native_client::turns::resume::Mode;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::{FRAME, enter};

/// How far the app's clock is ahead of the server's.
static AHEAD: AtomicI64 = AtomicI64::new(0);

fn later() -> Millis {
    now() + AHEAD.load(Ordering::SeqCst)
}

/// What stands on the chip, while there is one, and whether it compacts.
fn chip(runtime: &mut Runtime<App>) -> Option<(String, bool)> {
    let tree = runtime.accessibility_tree();
    tree.nodes.into_iter().find_map(|(_, node)| {
        let label = node.label()?;
        (label.ends_with("tokens of history before sending")).then(|| {
            (
                label.to_owned(),
                format!("{:?}", node.toggled()) == "Some(True)",
            )
        })
    })
}

fn offered(runtime: &Runtime<App>) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| one.key.as_deref() == Some("compact-first"))
}

fn named(runtime: &Runtime<App>, name: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| one.label.as_deref() == Some(name))
}

/// The messages of the user and the lines of compactions, in the order of the conversation.
fn said(runtime: &Runtime<App>) -> Vec<String> {
    let thread = runtime.state.main().and_then(Main::thread);
    let items = thread.into_iter().flat_map(|thread| thread.items.iter());
    items
        .filter_map(|item| match &item.kind {
            Kind::User { text, .. } => Some(text.clone()),
            Kind::Compaction { words, .. } => Some(format!("[{words}]")),
            _ => None,
        })
        .collect()
}

fn idle(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main();
    main.is_some_and(|main| !main.is_running() && main.compact_unavailable().is_none())
}

fn send(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("message");
    enter(runtime, words);
    until(runtime, "the message", |runtime| {
        said(runtime).iter().any(|one| one == words)
    });
}

#[test]
fn a_message_to_a_long_idle_thread_goes_once_behind_one_compaction() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().compacting().heavy();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, later);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the commands of the agent", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.compact_unavailable() == Some("Nothing to compact yet"))
    });
    // Only the made-up agent's answers in pieces say that the history is large.
    send(&mut runtime, "stream lamp");
    home.release(1);
    until(&mut runtime, "the answer", idle);
    assert!(!offered(&runtime), "the cache still holds the history");

    AHEAD.store(2 * 60 * 60_000, Ordering::SeqCst);
    until(&mut runtime, "the offer", offered);
    let label = "Compact 250k tokens of history before sending";
    assert_eq!(chip(&mut runtime), Some((label.to_owned(), true)));

    // Kept whole, the message goes as it is.
    runtime.click("compact-first");
    assert_eq!(chip(&mut runtime), Some((label.to_owned(), false)));
    runtime.click("message");
    assert!(!named(&runtime, "Compact and send"));
    send(&mut runtime, "stream door");
    home.release(1);
    until(&mut runtime, "the second answer", idle);
    assert_eq!(said(&runtime), ["stream lamp", "stream door"]);

    until(&mut runtime, "the offer again", offered);
    assert_eq!(
        chip(&mut runtime),
        Some((label.to_owned(), false)),
        "as chosen"
    );
    runtime.click("compact-first");
    assert_eq!(chip(&mut runtime), Some((label.to_owned(), true)));
    runtime.click("message");
    for letter in "stream window".chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_string())));
    }
    runtime.frame(FRAME);
    assert!(named(&runtime, "Compact and send"), "the button says it");
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    until(&mut runtime, "the compaction", |runtime| {
        said(runtime).iter().any(|one| one.starts_with('['))
    });
    // The compaction, and then the message's own turn.
    home.release(1);
    let line = "[Context compacted before sending 37.3K \u{2192} 4.84K tokens]";
    until(&mut runtime, "the compaction's end", |runtime| {
        said(runtime).iter().any(|one| one == line)
    });
    home.release(1);
    until(&mut runtime, "the message behind it", |runtime| {
        said(runtime)
            .last()
            .is_some_and(|one| one == "stream window")
            && idle(runtime)
    });
    assert_eq!(
        said(&runtime),
        ["stream lamp", "stream door", line, "stream window"]
    );

    // With "Never" nothing is offered.
    until(&mut runtime, "the offer a third time", offered);
    let settings = |runtime: &mut Runtime<App>, change: fn(&mut Main)| {
        runtime.update(move |app, _| change(app.main_mut().expect("paired")));
    };
    settings(&mut runtime, |main| main.open_settings(Page::Providers));
    until(&mut runtime, "what the session may do", |runtime| {
        runtime.state.main().is_some_and(Main::may_write_settings)
    });
    settings(&mut runtime, |main| main.set_idle_compaction(Mode::Off));
    until(&mut runtime, "the setting", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.idle_compaction() == Mode::Off)
    });
    settings(&mut runtime, Main::close_settings);
    until(&mut runtime, "no offer", |runtime| !offered(runtime));
    drop(runtime);
    tokio.block_on(server.kill());
}
