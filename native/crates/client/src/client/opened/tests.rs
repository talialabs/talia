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
        let (request, payload) = asked(&mut server, THREAD).await;
        assert_eq!(began.elapsed(), Duration::from_millis(250));
        assert_eq!(payload["afterSequence"], 11);
        // A marker alone says that it is back.
        chunk(&mut server, &request, json!([{"kind": "synchronized"}])).await;
        view.wait_for(|view| shown(view) == (2, None))
            .await
            .unwrap();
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
