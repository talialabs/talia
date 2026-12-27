//! A thread that is on the disk, against a real server: only what is new comes over the line, and it
//! is what a client without a copy gets.

use std::sync::atomic::Ordering;

use serde_json::json;
use talia_native_client::connection::State;
use talia_native_client::{Action, Client, Session, Store};
use talia_native_testing::{Home, Server, call};

use crate::packed::relay;
use crate::{ONE_AT_A_TIME, THREAD, answered, send, thread, until};

/// The thread as a client shows it once the server has said that this is all, and how much came until
/// then, not packed.
async fn opened(server: &Server, session: &Session, store: Option<&Store>) -> (String, usize) {
    let (port, passed) = relay(server.port(), true).await;
    let session = Session {
        origin: format!("http://127.0.0.1:{port}"),
        ..session.clone()
    };
    let client = match store {
        Some(store) => Client::start_keeping(session, store.clone(), || {}),
        None => Client::start(session, || {}),
    };
    let mut client = client.expect("a thread");
    client.act(Action::Open(Some(THREAD.to_owned())));
    let view = until(&mut client, "all of the thread", |view| {
        // The list is the server's, so the thread was asked for as well.
        matches!(view.connection, State::Connected { .. })
            && view.shell.loaded
            && !view.shell.copied
            && thread(view).is_some_and(|thread| !thread.behind)
    })
    .await;
    let thread = thread(&view).expect("just seen");
    let shown = format!("{:?} {:?}", thread.items, thread.runs);
    written(&client).await;
    (shown, passed.came.load(Ordering::Relaxed))
}

/// All that waits is on the disk.
async fn written(client: &Client) {
    let (done, waits) = std::sync::mpsc::channel();
    client.act(Action::Keep(done));
    let waiting = tokio::task::spawn_blocking(move || waits.recv());
    // An error where nothing is kept.
    let _ = waiting.await.expect("no panic");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_on_the_disk_costs_only_what_is_new() {
    let _one = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    // Of one that does not say which release it is, all comes each time.
    let server = Server::start_release(&home, 0, "0.1.0").await;
    let session = server.pair().await;
    server.create_project(&home, &session).await;
    server.create_thread(&session, THREAD, "First thread").await;
    let store = Store::in_home(&home.path().join("home"));
    store.save(&session).expect("it is kept");
    let session = store.load().expect("it is there");

    // A message has 120,000 characters at most.
    let long = "lamp ".repeat(20_000);
    let say = async |words: &str| {
        let mut client = Client::start(session.clone(), || {}).expect("a thread");
        client.act(Action::Open(Some(THREAD.to_owned())));
        until(&mut client, "a connection", |view| view.shell.loaded).await;
        send(&client, words);
        let answer = format!("You said: {words}");
        until(&mut client, "an answer", |view| answered(view, &answer)).await;
    };
    say(long.trim()).await;
    // The first time all of it comes.
    let (first, whole) = opened(&server, &session, Some(&store)).await;
    assert!(whole > long.len(), "{whole} bytes");

    // Nothing is new.
    let (again, came) = opened(&server, &session, Some(&store)).await;
    assert_eq!(again, first);
    assert!(came + long.len() < whole, "{came} bytes, {whole} at first");

    // Another device goes on with it.
    say("And the buoys?").await;
    let (kept, came) = opened(&server, &session, Some(&store)).await;
    let (fresh, whole) = opened(&server, &session, None).await;
    assert_eq!(kept, fresh);
    assert_ne!(kept, first);
    assert!(
        came + long.len() < whole,
        "{came} bytes, {whole} without a copy"
    );

    // And takes it away.
    let gone = json!({"type": "thread.delete", "commandId": "gone", "threadId": THREAD});
    call(&session, "orchestration.dispatchCommand", &gone).await;
    let mut client =
        Client::start_keeping(session.clone(), store.clone(), || {}).expect("a thread");
    client.act(Action::Open(Some(THREAD.to_owned())));
    until(&mut client, "that it is gone", |view| {
        { view.thread.as_ref() }.is_some_and(|thread| thread.put_away || thread.problem.is_some())
    })
    .await;
    server.kill().await;
}
