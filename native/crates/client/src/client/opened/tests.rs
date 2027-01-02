//! A stream that the server ends, against a socket whose other end the test holds. The tests' time
//! runs ahead by itself when everything waits.

use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message as Frame;

use super::super::*;
use crate::client::calls::tests::{Server, held, link, worker};
use crate::pictures;

/// The next request for this method: its id and what it asks.
async fn asked(server: &mut Server, method: &str) -> (String, Value) {
    while let Some(Ok(frame)) = server.next().await {
        let said: Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
        if said["_tag"] == "Request" && said["tag"] == method {
            let id = said["id"].as_str().unwrap().to_owned();
            held(method, &said["payload"]);
            return (id, said["payload"].clone());
        }
    }
    panic!("no {method}");
}

async fn chunk(server: &mut Server, request: &str, values: Value) {
    let frame = json!({"_tag": "Chunk", "requestId": request, "values": values});
    server.send(Frame::text(frame.to_string())).await.unwrap();
}

async fn fail(server: &mut Server, request: &str, tag: &str, message: &str) {
    let error = json!({"_tag": tag, "message": message});
    let exit = json!({"_tag": "Failure", "cause": [{"_tag": "Fail", "error": error}]});
    let frame = json!({"_tag": "Exit", "requestId": request, "exit": exit});
    server.send(Frame::text(frame.to_string())).await.unwrap();
}

fn answer(id: &str, ordinal: i64, words: &str) -> Value {
    json!({"id": id, "type": "assistant_message", "runId": "run", "nodeId": "node",
        "ordinal": ordinal, "status": "completed", "text": words})
}

fn snapshot() -> Value {
    let first = answer("first", 1, "One");
    let row = json!({"position": 0, "visibility": "local", "sourceThreadId": "t",
        "sourceItemId": "first", "item": first});
    json!({"kind": "snapshot", "snapshotSequence": 10, "projection": {
        "runs": [{"id": "run", "status": "completed"}],
        "turnItems": [first], "visibleTurnItems": [row],
    }})
}

/// The thread `t` as the server has it, with these items.
fn with(items: &[Value]) -> crate::wire::ThreadItem {
    let row = |item: &Value| {
        json!({"position": 0, "visibility": "local", "sourceThreadId": "t",
            "sourceItemId": item["id"], "item": item})
    };
    serde_json::from_value(
        json!({"kind": "snapshot", "snapshotSequence": 10, "projection": {
            "runs": [{"id": "run", "status": "completed"}],
            "turnItems": items, "visibleTurnItems": items.iter().map(row).collect::<Vec<_>>(),
        }}),
    )
    .unwrap()
}

#[test]
fn a_thread_that_comes_on_the_screen_brings_pictures_once() {
    let (mut worker, _actions, _said) = worker();
    let holds = |worker: &mut Worker, thread: &str, words: &str| {
        let one = worker.opened(Some(thread)).unwrap();
        one.fold.apply(with(&[answer("one", 1, words)])).unwrap();
        worker.publish_thread(thread);
    };
    assert!(!worker.brings_pictures());
    // Only loaded ahead.
    worker.load_ahead(vec!["plain".to_owned(), "shots".to_owned()]);
    assert!(!worker.brings_pictures());
    // Nothing is known of it yet.
    worker.open(Some("new".to_owned()));
    assert!(worker.brings_pictures());
    assert!(!worker.brings_pictures());

    holds(&mut worker, "plain", "Done.");
    holds(&mut worker, "shots", "![A page](/tmp/page.png)");
    worker.open(Some("plain".to_owned()));
    assert!(!worker.brings_pictures());
    // In a second pane.
    worker.watch(vec!["shots".to_owned()]);
    assert!(worker.brings_pictures());
    assert!(!worker.brings_pictures());
    // It is gone from there, and is opened again.
    worker.watch(Vec::new());
    assert!(!worker.brings_pictures());
    worker.open(Some("shots".to_owned()));
    assert!(worker.brings_pictures());
}

#[test]
fn a_thread_has_pictures_when_the_server_is_asked_for_one() {
    let item = |kind: &str, more: Value| {
        let mut item = json!({"id": "one", "type": kind, "runId": "run", "nodeId": "node",
            "ordinal": 1, "status": "completed"});
        for (key, value) in more.as_object().unwrap() {
            item[key] = value.clone();
        }
        item
    };
    let has = |item: Value| {
        let mut fold = ThreadFold::new("t".to_owned());
        fold.apply(with(&[item])).unwrap();
        let view = fold.view();
        assert_eq!(view.items.len(), 1);
        pictures::are_in(&view)
    };
    let sent = |kind: &str, mime: &str| {
        let file = json!({"type": kind, "id": "a", "name": "a", "mimeType": mime, "sizeBytes": 1});
        has(item(
            "user_message",
            json!({"text": "See", "attachments": [file]}),
        ))
    };
    let words = json!({"text": "See ![a page](/tmp/page.png)"});
    assert!(has(item("user_message", words)));
    assert!(sent("image", "image/png"));
    assert!(sent("file", "video/mp4"));
    assert!(!sent("file", "application/pdf"));
    for (words, yes) in [
        ("![A page](/tmp/page.png)", true),
        ("![A film](film.mp4)", true),
        ("![A song](song.mp3)", false),
        ("![A page](https://example.invalid/page.png)", false),
        ("`![A page](/tmp/page.png)`", false),
        ("[A page](/tmp/page.png)", false),
    ] {
        assert_eq!(has(answer("one", 1, words)), yes, "{words}");
    }
    let output = |output: Value| {
        let call = json!({"toolName": "look", "input": {}, "output": output});
        has(item("dynamic_tool", call))
    };
    assert!(output(
        json!([{"type": "image", "mimeType": "image/png", "data": "AA"}])
    ));
    assert!(!output(json!("Nothing to see.")));
}

const THREAD: &str = "orchestration.subscribeThread";
const FULL: &str = "The live event buffer is full. Resume from the last received sequence.";

/// What the view shows of the open thread: its items and its problem.
fn shown(view: &View) -> (usize, Option<&str>) {
    view.thread.as_ref().map_or((0, None), |thread| {
        (thread.items.len(), thread.problem.as_deref())
    })
}

#[tokio::test(start_paused = true)]
async fn a_thread_the_server_ends_is_read_on_from_where_it_stopped() {
    let (mut worker, actions, _said) = worker();
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let mut view = worker.publisher.subscribe();
    worker.open(Some("t".to_owned()));
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        let (request, _) = asked(&mut server, THREAD).await;
        chunk(&mut server, &request, json!([snapshot()])).await;
        // It waits longer each time that nothing comes, and not for good.
        let mut request = request;
        for wait in [250, 500, 1000] {
            fail(&mut server, &request, "OrchestrationV2Error", FULL).await;
            let began = Instant::now();
            let (again, payload) = asked(&mut server, THREAD).await;
            assert_eq!(began.elapsed(), Duration::from_millis(wait));
            assert_eq!(payload["afterSequence"], 10);
            request = again;
        }
        // The messages stay, with what went wrong.
        assert_eq!(shown(&view.borrow()), (1, Some(FULL)));
        // What was missed comes as events, without a snapshot.
        let event = json!({"kind": "event", "sequence": 11, "event": {
            "type": "turn-item.updated", "payload": answer("second", 2, "Two")}});
        chunk(
            &mut server,
            &request,
            json!([event, {"kind": "synchronized"}]),
        )
        .await;
        view.wait_for(|view| shown(view) == (2, None))
            .await
            .unwrap();
        // The waits start over.
        fail(&mut server, &request, "OrchestrationV2Error", FULL).await;
        let began = Instant::now();
        let (mut request, payload) = asked(&mut server, THREAD).await;
        assert_eq!(began.elapsed(), Duration::from_millis(250));
        assert_eq!(payload["afterSequence"], 11);
        assert!(payload.get("eventLogId").is_none(), "{payload}");
        // A marker alone says that it is back.
        let done = json!({"kind": "synchronized", "eventLogId": "a-run"});
        chunk(&mut server, &request, json!([done])).await;
        view.wait_for(|view| shown(view) == (2, None))
            .await
            .unwrap();
        // From now on the place has the name of the run of the server that it is of.
        for _ in 0..2 {
            fail(&mut server, &request, "OrchestrationV2Error", FULL).await;
            let (again, payload) = asked(&mut server, THREAD).await;
            assert_eq!(payload["afterSequence"], 11);
            assert_eq!(payload["eventLogId"], "a-run");
            request = again;
            chunk(&mut server, &request, json!([{"kind": "synchronized"}])).await;
            view.wait_for(|view| shown(view) == (2, None))
                .await
                .unwrap();
        }
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
}

#[tokio::test(start_paused = true)]
async fn a_stream_of_a_side_chat_is_asked_again_unless_it_is_refused_for_good() {
    let (mut worker, actions, mut said) = worker();
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let follow = Follow::retrying(THREAD, json!({"threadId": "side"}));
    actions.send(Action::Follow { number: 1, follow }).unwrap();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        let (request, _) = asked(&mut server, THREAD).await;
        fail(&mut server, &request, "OrchestrationV2Error", FULL).await;
        let began = Instant::now();
        let (request, payload) = asked(&mut server, THREAD).await;
        assert_eq!(began.elapsed(), Duration::from_millis(250));
        assert_eq!(payload["threadId"], "side");
        fail(
            &mut server,
            &request,
            "EnvironmentAuthorizationError",
            "No.",
        )
        .await;
        let again = tokio::time::timeout(Duration::from_secs(8), asked(&mut server, THREAD));
        assert!(again.await.is_err());
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
    let news: Vec<News> = std::iter::from_fn(|| said.try_recv().ok())
        .filter_map(|event| match event {
            Event::Streamed { number: 1, news } => Some(news),
            _ => None,
        })
        .collect();
    let ends: Vec<Option<&str>> = { news.iter() }
        .map(|news| match news {
            News::Ended(Some(why)) => Some(why.tag.as_str()),
            _ => None,
        })
        .collect();
    let denied = Some("EnvironmentAuthorizationError");
    assert_eq!(ends, [Some(STALLED), None, denied], "{news:?}");
    assert_eq!(news[1], News::Again);
}

#[tokio::test(start_paused = true)]
async fn a_thread_asked_for_is_behind_until_the_server_says_that_it_is_complete() {
    let (mut worker, actions, _said) = worker();
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let mut view = worker.publisher.subscribe();
    worker.open(Some("t".to_owned()));
    let behind =
        |view: &View| { view.thread.as_ref() }.is_some_and(|thread| thread.loaded && thread.behind);
    let complete = |view: &View| {
        { view.thread.as_ref() }.is_some_and(|thread| thread.loaded && !thread.behind)
    };
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        let (request, _) = asked(&mut server, THREAD).await;
        chunk(&mut server, &request, json!([snapshot()])).await;
        view.wait_for(behind).await.unwrap();
        chunk(&mut server, &request, json!([{"kind": "synchronized"}])).await;
        view.wait_for(complete).await.unwrap();
        // Asked for anew, what is here may lack the latest again.
        fail(&mut server, &request, "OrchestrationV2Error", FULL).await;
        let (request, _) = asked(&mut server, THREAD).await;
        view.wait_for(behind).await.unwrap();
        chunk(&mut server, &request, json!([{"kind": "synchronized"}])).await;
        view.wait_for(complete).await.unwrap();
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
}

#[tokio::test(start_paused = true)]
async fn a_thread_loaded_ahead_is_there_when_it_is_opened_and_not_asked_for_again() {
    let (mut worker, actions, _said) = worker();
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let mut view = worker.publisher.subscribe();
    let ahead = |ids: &[&str]| Action::Ahead(ids.iter().map(ToString::to_string).collect());
    actions.send(ahead(&["t"])).unwrap();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        let (request, payload) = asked(&mut server, THREAD).await;
        assert_eq!(payload["threadId"], "t");
        // Without these a thread of 600 items is twice as many bytes, and more than in the web app.
        for form in [
            "acceptBoundedSnapshot",
            "acceptCompactTurnItems",
            "acceptCompactItemBodies",
        ] {
            assert_eq!(payload[form], true, "{form}");
        }
        chunk(&mut server, &request, json!([snapshot()])).await;
        let there = |view: &View| view.beside.get("t").is_some_and(|one| one.thread.loaded);
        view.wait_for(there).await.unwrap();
        actions.send(Action::Open(Some("t".to_owned()))).unwrap();
        // With its messages from the first.
        view.wait_for(|view| view.thread.is_some()).await.unwrap();
        assert_eq!(shown(&view.borrow()), (1, None));
        // It is followed for itself now. The next one that is asked for is another.
        actions.send(ahead(&[])).unwrap();
        actions.send(ahead(&["u"])).unwrap();
        let (request, payload) = asked(&mut server, THREAD).await;
        assert_eq!(payload["threadId"], "u");
        actions.send(ahead(&[])).unwrap();
        let ended = async {
            while let Some(Ok(frame)) = server.next().await {
                let said: Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
                if said["_tag"] == "Interrupt" {
                    return said["requestId"].as_str().map(str::to_owned);
                }
            }
            None
        };
        assert_eq!(ended.await, Some(request));
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
}

/// The next frames of the server's, until one ends this request.
async fn let_go(server: &mut Server, request: &str) {
    while let Some(Ok(frame)) = server.next().await {
        let said: Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
        if said["_tag"] == "Interrupt" && said["requestId"] == request {
            return;
        }
    }
    panic!("{request} goes on");
}

#[tokio::test(start_paused = true)]
async fn what_a_thread_loaded_ahead_brings_is_counted_until_somebody_opens_it() {
    let (mut worker, actions, _said) = worker();
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let mut view = worker.publisher.subscribe();
    let ahead = |ids: &[&str]| Action::Ahead(ids.iter().map(ToString::to_string).collect());
    let size = |request: &str, values: &Value| {
        let frame = json!({"_tag": "Chunk", "requestId": request, "values": values});
        frame.to_string().len() as u64
    };
    actions.send(ahead(&["t"])).unwrap();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        let (request, _) = asked(&mut server, THREAD).await;
        let values = json!([snapshot()]);
        chunk(&mut server, &request, values.clone()).await;
        let one = size(&request, &values);
        let brought = |all: u64, threads: &[(&str, u64)]| Brought {
            all,
            threads: { threads.iter() }
                .map(|(id, bytes)| ((*id).to_owned(), *bytes))
                .collect(),
        };
        let first = brought(one, &[("t", one)]);
        view.wait_for(|view| view.brought == first).await.unwrap();
        // It is let go, and what was on its way still arrives.
        actions.send(ahead(&[])).unwrap();
        let_go(&mut server, &request).await;
        chunk(&mut server, &request, values.clone()).await;
        let rest = brought(2 * one, &[]);
        view.wait_for(|view| view.brought == rest).await.unwrap();
        // The next one is opened while it comes: from then on it is no more than any open one.
        actions.send(ahead(&["u"])).unwrap();
        let (request, _) = asked(&mut server, THREAD).await;
        actions.send(Action::Open(Some("u".to_owned()))).unwrap();
        view.wait_for(|view| view.thread.is_some()).await.unwrap();
        chunk(&mut server, &request, values).await;
        let loaded = |view: &View| view.thread.as_ref().is_some_and(|thread| thread.loaded);
        view.wait_for(loaded).await.unwrap();
        assert_eq!(view.borrow().brought, rest);
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
}

/// A client with a copy of the thread, which had 12 as its last number, by the release "one".
async fn kept(folder: &std::path::Path) -> Session {
    let store = Store::new(folder);
    let session = Session {
        origin: "http://127.0.0.1:1".into(),
        environment_id: "environment".into(),
        label: "A machine".into(),
        token: "made-up token".into(),
    };
    store.save(&session).unwrap();
    let (mut worker, actions, _said) = worker();
    let mut keeper = Keeper::new(store, &session);
    keeper.reached(Some("one".to_owned()));
    worker.kept = Some(keeper);
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let mut view = worker.publisher.subscribe();
    actions.send(Action::Open(Some("t".to_owned()))).unwrap();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        let (request, payload) = asked(&mut server, THREAD).await;
        assert!(payload.get("afterSequence").is_none(), "{payload}");
        // The last is one that this version passes over. A later one may read it.
        let unread = json!({"kind": "event", "sequence": 12, "event": {
            "type": "something.new", "payload": {"id": "x"}}});
        chunk(&mut server, &request, json!([snapshot(), second(), unread])).await;
        view.wait_for(|view| shown(view).0 == 2).await.unwrap();
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
    let (done, written) = std::sync::mpsc::channel();
    worker.keep_now(done);
    written.recv().unwrap();
    session
}

fn second() -> Value {
    json!({"kind": "event", "sequence": 11, "event": {
        "type": "turn-item.updated", "payload": answer("second", 2, "Two")}})
}

/// The app starts again and opens the thread, on a server of this release. Gives what it asks.
async fn opened_again(
    release: Option<&str>,
    then: impl AsyncFnOnce(&mut Server, String, Value, watch::Receiver<View>),
) {
    let folder = tempfile::tempdir().unwrap();
    let session = kept(folder.path()).await;
    let (mut worker, actions, _said) = worker();
    let mut keeper = Keeper::new(Store::new(folder.path()), &session);
    keeper.reached(release.map(str::to_owned));
    worker.kept = Some(keeper);
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let mut view = worker.publisher.subscribe();
    actions.send(Action::Open(Some("t".to_owned()))).unwrap();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        let (request, payload) = asked(&mut server, THREAD).await;
        // The copy is there before the server says anything, and is said to be behind.
        let behind = |view: &View| view.thread.as_ref().is_some_and(|thread| thread.behind);
        view.wait_for(|view| shown(view) == (2, None) && behind(view))
            .await
            .unwrap();
        then(&mut server, request, payload, view).await;
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
}

#[tokio::test]
async fn a_thread_on_the_disk_is_asked_only_for_what_is_new() {
    opened_again(Some("one"), async |server, request, payload, mut view| {
        assert_eq!(payload["afterSequence"], 12);
        let third = json!({"kind": "event", "sequence": 14, "event": {
            "type": "turn-item.updated", "payload": answer("third", 3, "Three")}});
        chunk(server, &request, json!([third, {"kind": "synchronized"}])).await;
        view.wait_for(|view| shown(view) == (3, None))
            .await
            .unwrap();
        let view = view.borrow();
        assert!(!view.thread.as_ref().unwrap().behind);
    })
    .await;
}

/// The machine got an older backup back: the turns that are not in it go.
#[tokio::test]
async fn after_a_restored_backup_the_turns_that_are_gone_go_and_the_place_is_of_the_new_log() {
    opened_again(Some("one"), async |server, request, _, mut view| {
        let done = json!({"kind": "synchronized", "eventLogId": "restored"});
        chunk(server, &request, json!([snapshot(), done])).await;
        view.wait_for(|view| shown(view) == (1, None))
            .await
            .unwrap();
        fail(server, &request, "OrchestrationV2Error", FULL).await;
        let (_, payload) = asked(server, THREAD).await;
        assert_eq!(payload["afterSequence"], 10);
        assert_eq!(payload["eventLogId"], "restored");
    })
    .await;
}

/// T3 Code's own server of the pin, and a talia from before the names.
#[tokio::test]
async fn a_server_that_told_no_name_is_sent_none() {
    opened_again(Some("one"), async |server, request, payload, mut view| {
        assert_eq!(payload["afterSequence"], 12);
        assert!(payload.get("eventLogId").is_none(), "{payload}");
        chunk(server, &request, json!([{"kind": "synchronized"}])).await;
        let behind = |view: &View| view.thread.as_ref().is_some_and(|thread| thread.behind);
        view.wait_for(|view| !behind(view)).await.unwrap();
        fail(server, &request, "OrchestrationV2Error", FULL).await;
        let (_, payload) = asked(server, THREAD).await;
        assert_eq!(payload["afterSequence"], 12);
        assert!(payload.get("eventLogId").is_none(), "{payload}");
    })
    .await;
    let payload = list_asked_after(None, &[]).await;
    assert_eq!(payload["afterSequence"], 9);
    assert!(payload.get("eventLogId").is_none(), "{payload}");
}

/// What the app asks of the list at a start after one in which the server, in this run, said this.
async fn list_asked_after(run: Option<&str>, news: &[Value]) -> Value {
    const LIST: &str = "orchestration.subscribeShell";
    let row = |id: &str| {
        json!({"id": id, "projectId": "p", "title": "A thread", "status": "idle",
            "createdAt": "2026-12-21T09:00:00.000Z"})
    };
    let folder = tempfile::tempdir().unwrap();
    let session = Session {
        origin: "http://127.0.0.1:1".into(),
        environment_id: "environment".into(),
        label: "A machine".into(),
        token: "made-up token".into(),
    };
    Store::new(folder.path()).save(&session).unwrap();
    let start = async |says: &[Value]| {
        let (mut worker, actions, _said) = worker();
        let mut keeper = Keeper::new(Store::new(folder.path()), &session);
        keeper.reached(Some("one".to_owned()));
        worker.kept = Some(keeper);
        worker.show_kept_list().await;
        let (mut link, mut server) = link().await;
        let (_pages, mut incoming) = mpsc::unbounded_channel();
        let mut view = worker.publisher.subscribe();
        let (ended, payload) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
            let (request, payload) = asked(&mut server, LIST).await;
            if !says.is_empty() {
                chunk(&mut server, &request, says.into()).await;
                view.wait_for(|view| view.shell.sequence == Some(9))
                    .await
                    .unwrap();
            }
            actions.send(Action::Close).unwrap();
            payload
        });
        assert!(matches!(ended, Ended::Closed));
        let (done, written) = std::sync::mpsc::channel();
        worker.keep_now(done);
        written.recv().unwrap();
        payload
    };
    let mut whole = json!({"kind": "snapshot", "snapshot":
        {"snapshotSequence": 7, "projects": [], "threads": [row("one")]}});
    if let Some(run) = run {
        whole["snapshot"]["eventLogId"] = run.into();
    }
    let mut says = vec![whole];
    says.extend_from_slice(news);
    says.push(
        json!({"kind": "thread.updated", "sequence": 9, "location": "active",
        "thread": row("two")}),
    );
    start(&says).await;
    start(&[]).await
}

#[tokio::test]
async fn a_start_asks_for_the_whole_list_after_a_row_that_could_not_be_read() {
    let payload = list_asked_after(Some("a-run"), &[]).await;
    assert_eq!(payload["afterSequence"], 9);
    assert_eq!(payload["eventLogId"], "a-run");
    let unread = json!({"kind": "thread.updated", "sequence": 8, "location": "active",
        "thread": {"id": "one", "title": 7}});
    let payload = list_asked_after(Some("a-run"), &[unread]).await;
    assert!(payload.get("afterSequence").is_none(), "{payload}");
    assert!(payload.get("eventLogId").is_none(), "{payload}");
}

/// Beside the open one, and before anybody opens it.
#[tokio::test]
async fn a_thread_beside_or_ahead_goes_on_from_its_copy_too() {
    let threads = || vec!["t".to_owned()];
    for action in [Action::OnScreen(threads()), Action::Ahead(threads())] {
        let folder = tempfile::tempdir().unwrap();
        let session = kept(folder.path()).await;
        let (mut worker, actions, _said) = worker();
        let mut keeper = Keeper::new(Store::new(folder.path()), &session);
        keeper.reached(Some("one".to_owned()));
        worker.kept = Some(keeper);
        let (mut link, mut server) = link().await;
        let (_pages, mut incoming) = mpsc::unbounded_channel();
        actions.send(action).unwrap();
        let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
            let (_, payload) = asked(&mut server, THREAD).await;
            assert_eq!(payload["afterSequence"], 12);
            actions.send(Action::Close).unwrap();
        });
        assert!(matches!(ended, Ended::Closed));
    }
}

#[tokio::test]
async fn a_copy_of_another_release_is_asked_for_whole_and_nothing_of_it_stays() {
    for release in [Some("two"), None] {
        opened_again(release, async |server, request, payload, mut view| {
            assert!(payload.get("afterSequence").is_none(), "{payload}");
            // It is shorter by now.
            let whole = json!([snapshot(), {"kind": "synchronized"}]);
            chunk(server, &request, whole).await;
            view.wait_for(|view| shown(view) == (1, None))
                .await
                .unwrap();
        })
        .await;
    }
}

#[tokio::test]
async fn a_server_that_cannot_go_on_from_the_copy_sends_all_of_it() {
    // By itself: it knows no such number, or too much is new.
    opened_again(Some("one"), async |server, request, _, mut view| {
        let whole = json!([snapshot(), {"kind": "synchronized"}]);
        chunk(server, &request, whole).await;
        view.wait_for(|view| shown(view) == (1, None))
            .await
            .unwrap();
    })
    .await;
    // Or asked once more, as what comes does not fit.
    opened_again(Some("one"), async |server, request, _, mut view| {
        let text = json!({"kind": "text-delta", "sequence": 13, "target": "turn-item",
            "id": "unknown", "offset": 0, "chunk": "Lost"});
        chunk(server, &request, json!([text])).await;
        let (request, payload) = asked(server, THREAD).await;
        assert!(payload.get("afterSequence").is_none(), "{payload}");
        let whole = json!([snapshot(), {"kind": "synchronized"}]);
        chunk(server, &request, whole).await;
        view.wait_for(|view| shown(view) == (1, None))
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn a_thread_that_is_gone_from_the_server_does_not_stay_as_it_was() {
    const GONE: &str = "There is no such thread.";
    opened_again(Some("one"), async |server, request, _, mut view| {
        fail(server, &request, "OrchestrationV2Error", GONE).await;
        view.wait_for(|view| shown(view) == (0, Some(GONE)))
            .await
            .unwrap();
    })
    .await;
    opened_again(Some("one"), async |server, request, _, mut view| {
        let gone = json!({"kind": "event", "sequence": 13, "event": {
            "type": "thread.deleted", "payload": {"id": "t"}}});
        chunk(server, &request, json!([gone, {"kind": "synchronized"}])).await;
        view.wait_for(|view| view.thread.as_ref().is_some_and(|thread| thread.put_away))
            .await
            .unwrap();
    })
    .await;
}

/// The next thing said about a folder's status: asked for, or given up.
async fn said_of_status(server: &mut Server, asked: &mut Vec<(String, String)>) -> String {
    while let Some(Ok(frame)) = server.next().await {
        let said: Value = serde_json::from_str(&frame.into_text().unwrap()).unwrap();
        if said["_tag"] == "Request" && said["tag"] == "subscribeVcsStatus" {
            held("subscribeVcsStatus", &said["payload"]);
            let id = said["id"].as_str().unwrap().to_owned();
            let cwd = said["payload"]["cwd"].as_str().unwrap().to_owned();
            asked.push((id, cwd.clone()));
            return format!("asked {cwd}");
        }
        if said["_tag"] == "Interrupt"
            && let Some((_, cwd)) = asked.iter().find(|(id, _)| said["requestId"] == **id)
        {
            return format!("gave up {cwd}");
        }
    }
    panic!("nothing more is said");
}

/// The folder of a new thread's page is of no thread that is followed.
#[tokio::test]
async fn a_folder_without_a_thread_is_followed_once_and_handed_over() {
    const LIST: &str = "orchestration.subscribeShell";
    let folders =
        |all: &[&str]| Action::Folders(all.iter().map(ToString::to_string).collect::<Vec<_>>());
    let status = |branch: &str, insertions: u64| {
        json!({"_tag": "localUpdated", "local": {"isRepo": true, "refName": branch,
            "workingTree": {"insertions": insertions, "deletions": 0}}})
    };
    let (mut worker, actions, _said) = worker();
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let mut view = worker.publisher.subscribe();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        let (list, _) = asked(&mut server, LIST).await;
        let mut all = Vec::new();
        actions.send(folders(&["/made/up"])).unwrap();
        assert_eq!(
            said_of_status(&mut server, &mut all).await,
            "asked /made/up"
        );
        let request = all[0].0.clone();
        chunk(&mut server, &request, json!([status("main", 7)])).await;
        let lines = |view: &View, cwd: &str| view.folders.get(cwd).map(|one| one.insertions);
        view.wait_for(|view| lines(view, "/made/up") == Some(7))
            .await
            .unwrap();
        // It stays true, and another folder beside it does not ask for it again.
        chunk(&mut server, &request, json!([status("side", 9)])).await;
        view.wait_for(|view| lines(view, "/made/up") == Some(9))
            .await
            .unwrap();
        actions.send(folders(&["/made/up", "/other"])).unwrap();
        assert_eq!(said_of_status(&mut server, &mut all).await, "asked /other");

        // The first message makes a thread there: its folder is followed already.
        let row = json!({"id": "t", "projectId": "p", "title": "A thread", "status": "idle",
            "createdAt": "2026-12-21T09:00:00.000Z", "worktreePath": "/made/up"});
        let list_of_one = json!({"kind": "snapshot", "snapshot":
            {"snapshotSequence": 7, "projects": [], "threads": [row]}});
        chunk(&mut server, &list, json!([list_of_one])).await;
        view.wait_for(|view| view.shell.thread("t").is_some())
            .await
            .unwrap();
        actions.send(Action::Open(Some("t".to_owned()))).unwrap();
        actions.send(folders(&[])).unwrap();
        assert_eq!(
            said_of_status(&mut server, &mut all).await,
            "gave up /other"
        );
        view.wait_for(|view| view.folders.is_empty() && view.changes.is_some())
            .await
            .unwrap();
        // Only when the thread is left is it given up.
        actions.send(Action::Open(None)).unwrap();
        assert_eq!(
            said_of_status(&mut server, &mut all).await,
            "gave up /made/up"
        );
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
}

/// While a folder's status is asked for on the next connection the last one stands: an open diff
/// would go and come again. Where the server does not give it any more, it is not kept.
#[tokio::test]
async fn what_is_known_of_a_folder_stays_until_the_next_connection_tells() {
    let (mut worker, actions, _said) = worker();
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let mut view = worker.publisher.subscribe();
    let lines = |view: &View| view.folders.get("/made/up").map(|one| one.insertions);
    let status = |insertions: u64| {
        json!({"_tag": "localUpdated", "local": {"isRepo": true, "refName": "main",
            "workingTree": {"insertions": insertions, "deletions": 0}}})
    };
    let folders = Action::Folders(vec!["/made/up".to_owned()]);
    actions.send(folders).unwrap();
    for (before, told) in [(None, Some(7)), (Some(7), Some(9)), (Some(9), None)] {
        let (mut link, mut server) = link().await;
        let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
            let mut all = Vec::new();
            let said = said_of_status(&mut server, &mut all).await;
            assert_eq!(said, "asked /made/up");
            assert_eq!(lines(&view.borrow()), before);
            match told {
                Some(told) => chunk(&mut server, &all[0].0, json!([status(told)])).await,
                None => fail(&mut server, &all[0].0, "GitCommandError", "No such folder.").await,
            }
            view.wait_for(|view| lines(view) == told).await.unwrap();
            actions.send(Action::Close).unwrap();
        });
        assert!(matches!(ended, Ended::Closed));
        worker.lose_threads();
        worker.publish_threads();
        assert_eq!(lines(&view.borrow()), told);
    }
}
