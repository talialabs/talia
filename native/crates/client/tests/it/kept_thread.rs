//! A thread that is on the disk, against a real server: only what is new comes over the line, and it
//! is what a client without a copy gets.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde_json::json;
use talia_native_client::connection::State;
use talia_native_client::{Action, Client, Session, Store, View, Wake};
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

/// Another device sends this and waits for the answer.
async fn say(session: &Session, words: &str) {
    let mut client = Client::start(session.clone(), || {}).expect("a thread");
    client.act(Action::Open(Some(THREAD.to_owned())));
    until(&mut client, "a connection", |view| view.shell.loaded).await;
    send(&client, words);
    until(&mut client, "an answer", |view| has_answer(view, words)).await;
}

fn has_answer(view: &View, words: &str) -> bool {
    answered(view, &format!("You said: {words}"))
}

/// Puts the server's database into an empty folder, or back from there.
fn copy_database(from: &Path, to: &Path) {
    let of = |folder: &Path| -> Vec<PathBuf> {
        let files = std::fs::read_dir(folder).expect("a folder");
        let paths = files.map(|file| file.expect("a file").path());
        paths
            .filter(|path| {
                let name = path.file_name().and_then(|name| name.to_str());
                name.is_some_and(|name| name.starts_with("statev2.sqlite"))
            })
            .collect()
    };
    for old in of(to) {
        std::fs::remove_file(old).expect("it goes");
    }
    let files = of(from);
    assert!(!files.is_empty(), "no database in {}", from.display());
    for file in files {
        std::fs::copy(&file, to.join(file.file_name().expect("a name"))).expect("a copy");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn turns_that_a_restored_backup_never_had_are_not_shown() {
    const LOST: &str = "Where are the lost lamps?";
    let _one = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start_release(&home, 0, "0.1.0").await;
    let session = server.pair().await;
    server.create_project(&home, &session).await;
    server.create_thread(&session, THREAD, "First thread").await;
    let store = Store::in_home(&home.path().join("home"));
    store.save(&session).expect("it is kept");
    let session = store.load().expect("it is there");
    say(&session, "And the buoys?").await;
    let port = server.port();
    server.kill().await;

    let (data, backup) = (
        home.path().join("base/userdata"),
        home.path().join("backup"),
    );
    std::fs::create_dir_all(&backup).expect("a folder");
    copy_database(&data, &backup);
    let server = Server::start_release(&home, port, "0.1.0").await;
    say(&session, LOST).await;
    // One app keeps it on the disk and ends, the other stays open.
    let (shown, _) = opened(&server, &session, Some(&store)).await;
    assert!(shown.contains(LOST), "{shown}");
    let mut stays = Client::start(session.clone(), || {}).expect("a thread");
    stays.act(Action::Open(Some(THREAD.to_owned())));
    until(&mut stays, "the lost turn", |view| has_answer(view, LOST)).await;
    server.kill().await;

    copy_database(&backup, &data);
    let server = Server::start_release(&home, port, "0.1.0").await;
    // More than was lost, so that the numbers alone say nothing.
    for words in ["One", "Two", "Three"] {
        say(&session, words).await;
    }
    let (kept, _) = opened(&server, &session, Some(&store)).await;
    let (fresh, _) = opened(&server, &session, None).await;
    assert_eq!(kept, fresh);
    assert!(!kept.contains(LOST), "{kept}");
    stays.act(Action::Wake(Wake::Network));
    let view = until(&mut stays, "the turns after it", |view| {
        has_answer(view, "Three")
    })
    .await;
    let shown = format!("{:?}", thread(&view).expect("just seen").items);
    assert!(shown.contains("One") && !shown.contains(LOST), "{shown}");
    server.kill().await;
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
    say(&session, long.trim()).await;
    // The first time all of it comes.
    let (first, whole) = opened(&server, &session, Some(&store)).await;
    assert!(whole > long.len(), "{whole} bytes");

    // Nothing is new.
    let (again, came) = opened(&server, &session, Some(&store)).await;
    assert_eq!(again, first);
    assert!(came + long.len() < whole, "{came} bytes, {whole} at first");

    // Another device goes on with it.
    say(&session, "And the buoys?").await;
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
