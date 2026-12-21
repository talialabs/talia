//! What the recordings cannot show: what happens to the handlers.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::FutureExt;
use futures_util::stream::{self, StreamExt};
use serde_json::{Value, json};
use talia_rpc::{
    Chunk, Closed, ConnectionContext, Failure, Frame, Options, RequestId, Router, Trace, close_code,
};
use tokio::sync::mpsc;

use crate::support::{Session, parsed};
use crate::toy;

/// Counts how many of the things it was given to are gone.
struct Dropped(Arc<AtomicUsize>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn request(id: u64, tag: &str, payload: &Value) -> Value {
    json!({ "_tag": "Request", "id": id, "tag": tag, "payload": payload, "headers": [] })
}

fn success(id: u64, value: &Value) -> Value {
    json!({ "_tag": "Exit", "requestId": id, "exit": { "_tag": "Success", "value": value } })
}

fn die(id: u64, message: &str) -> Value {
    json!({ "_tag": "Exit", "requestId": id, "exit": { "_tag": "Failure", "cause": [
        { "_tag": "Die", "defect": { "name": "Error", "message": message } }
    ] } })
}

fn session(router: Router) -> Session {
    Session::new(router, ConnectionContext::new(), Options::default())
}

/// A method that never answers and one that never ends, both counting when
/// what they hold is dropped.
fn holding(dropped: &Arc<AtomicUsize>) -> Router {
    let mut router = toy::router();
    let count = Arc::clone(dropped);
    router.unary("held.never", move |_, _| {
        let held = Dropped(Arc::clone(&count));
        async move {
            let _held = held;
            std::future::pending().await
        }
    });
    let count = Arc::clone(dropped);
    router.stream("held.stream", move |_, _| {
        let held = Dropped(Arc::clone(&count));
        async move {
            Ok(stream::iter(0_u32..).map(move |item| {
                let _held = &held;
                Ok::<_, Failure>(Chunk::from(json!(item)))
            }))
        }
    });
    router
}

#[tokio::test]
async fn a_panic_fails_its_request_and_nothing_else() {
    let mut router = toy::router();
    router.unary("panics.later", |_, _| async {
        tokio::task::yield_now().await;
        panic!("later")
    });
    router.stream("panics.midway", |_, _| async {
        Ok(stream::iter(0..2).map(|item| {
            assert!(item == 0, "midway");
            Ok::<_, Failure>(Chunk::from(json!(item)))
        }))
    });
    router.unary(
        "panics.at.once",
        |_, _| -> std::future::Ready<Result<Value, Failure>> { panic!("{} once", "at") },
    );
    let mut session = session(router);

    session.send(&request(0, "panics.later", &json!(null)));
    assert_eq!(session.messages().await, [die(0, "later")]);
    session.send(&request(1, "panics.at.once", &json!(null)));
    assert_eq!(session.messages().await, [die(1, "at once")]);
    session.send(&request(2, "panics.midway", &json!(null)));
    assert_eq!(session.messages().await.len(), 1);
    session.send(&json!({ "_tag": "Ack", "requestId": 2 }));
    assert_eq!(session.messages().await, [die(2, "midway")]);

    session.send(&request(3, "test.echo", &json!({ "value": "still here" })));
    let echo = json!({ "payload": "still here", "headers": {} });
    assert_eq!(session.messages().await, [success(3, &echo)]);
}

#[tokio::test]
async fn an_interrupt_drops_the_handler() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let mut session = session(holding(&dropped));
    session.send(&request(0, "held.never", &json!(null)));
    session.send(&request(1, "held.stream", &json!(null)));
    session.settle().await;
    assert_eq!(dropped.load(Ordering::SeqCst), 0);

    session.send(&json!({ "_tag": "Interrupt", "requestId": 0, "interruptors": [] }));
    session.settle().await;
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    session.send(&json!({ "_tag": "Interrupt", "requestId": 1, "interruptors": [] }));
    session.settle().await;
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn leaving_drops_every_handler() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let mut session = session(holding(&dropped));
    session.send(&request(0, "held.never", &json!(null)));
    session.send(&request(1, "held.stream", &json!(null)));
    session.settle().await;

    drop(session.connection);
    session.clock.advance(std::time::Duration::ZERO).await;
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn closing_drops_every_handler_and_answers_no_more() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let mut session = session(holding(&dropped));
    session.send(&request(0, "held.never", &json!(null)));
    session.settle().await;

    session.connection.handle().close(close_code::GOING_AWAY);
    assert!(session.connection.is_closed());
    session.send(&request(1, "test.echo", &json!(null)));
    let frames = session.settle().await;
    let close = Frame::Close {
        code: Some(1001),
        reason: String::new(),
    };
    assert_eq!(frames, [close]);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_stream_is_pulled_only_when_the_client_has_room() {
    let pulled = Arc::new(AtomicUsize::new(0));
    let mut router = Router::new();
    let count = Arc::clone(&pulled);
    for method in ["counted", "orchestration.subscribeThread"] {
        let count = Arc::clone(&count);
        router.stream(method, move |_, _| {
            let count = Arc::clone(&count);
            async move {
                Ok(stream::iter(0_u32..).map(move |item| {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, Failure>(Chunk::from(json!(item)))
                }))
            }
        });
    }
    let mut session = session(router);

    session.send(&request(0, "counted", &json!(null)));
    for _ in 0..3 {
        session.settle().await;
    }
    assert_eq!(pulled.swap(0, Ordering::SeqCst), 1);

    session.send(&request(1, "orchestration.subscribeThread", &json!(null)));
    assert_eq!(session.settle().await.len(), 8);
    assert_eq!(pulled.load(Ordering::SeqCst), 8);
}

#[tokio::test]
async fn a_pushing_handler_waits_for_the_client_and_hears_that_it_left() {
    let sent = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    let (moved, mut sinks) = mpsc::unbounded_channel();
    let mut router = Router::new();
    let (count, gone) = (Arc::clone(&sent), Arc::clone(&dropped));
    router.push("counted", move |_, _, mut sink| {
        let count = Arc::clone(&count);
        let held = Dropped(Arc::clone(&gone));
        async move {
            let _held = held;
            for item in 0_u32.. {
                sink.send(json!(item)).await?;
                count.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }
    });
    // A sink that outlives its handler's future.
    router.push("moved", move |_, _, sink| {
        let _ = moved.send(sink);
        std::future::pending()
    });
    router.push("stopped", |_, _, _| async { Err(Failure::Interrupt) });
    let mut session = session(router);

    session.send(&request(0, "counted", &json!(null)));
    assert_eq!(session.messages().await.len(), 1);
    assert_eq!(sent.load(Ordering::SeqCst), 0);
    session.send(&json!({ "_tag": "Ack", "requestId": 0 }));
    assert_eq!(session.messages().await.len(), 1);
    assert_eq!(sent.load(Ordering::SeqCst), 1);
    session.send(&json!({ "_tag": "Interrupt", "requestId": 0, "interruptors": [] }));
    session.settle().await;
    assert_eq!(dropped.load(Ordering::SeqCst), 1);

    session.send(&request(1, "moved", &json!(null)));
    let mut sink = sinks.recv().await.expect("a sink");
    let waiting = tokio::spawn(async move {
        let first = sink.send(json!("a")).await;
        (first, sink.send(Vec::<Value>::new()).await)
    });
    assert_eq!(session.messages().await.len(), 1);
    session.send(&json!({ "_tag": "Interrupt", "requestId": 1, "interruptors": [] }));
    // The waiting `send` is woken by nothing but the request ending.
    session.settle().await;
    let (first, second) = waiting.await.expect("the task ends");
    assert_eq!((first, second), (Err(Closed), Err(Closed)));

    session.send(&request(2, "stopped", &json!(null)));
    let interrupted = json!({ "_tag": "Exit", "requestId": 2, "exit": { "_tag": "Failure", "cause": [
        { "_tag": "Interrupt", "fiberId": 0 }
    ] } });
    assert_eq!(session.messages().await, [interrupted]);
}

#[tokio::test]
async fn a_send_given_up_on_does_not_let_the_next_one_overtake() {
    let (moved, mut sinks) = mpsc::unbounded_channel();
    let mut router = Router::new();
    router.push("moved", move |_, _, sink| {
        let _ = moved.send(sink);
        std::future::pending()
    });
    let mut session = session(router);
    session.send(&request(0, "moved", &json!(null)));
    let mut sink = sinks.recv().await.expect("a sink");

    // Written at once, then dropped while waiting for the client.
    assert_eq!(sink.send(json!("a")).now_or_never(), None);
    assert_eq!(session.messages().await.len(), 1);
    assert_eq!(sink.send(json!("b")).now_or_never(), None);
    assert_eq!(session.messages().await, [] as [Value; 0]);

    let second = tokio::spawn(async move { sink.send(json!("b")).await });
    session.send(&json!({ "_tag": "Ack", "requestId": 0 }));
    let chunk = json!({ "_tag": "Chunk", "requestId": 0, "values": ["b"] });
    assert_eq!(session.messages().await, [chunk]);
    session.send(&json!({ "_tag": "Ack", "requestId": 0 }));
    assert_eq!(second.await.expect("the task ends"), Ok(()));
}

#[tokio::test]
async fn a_guard_runs_before_every_handler() {
    let mut router = toy::router();
    router.guard(|request, payload| {
        if request.method() == "test.echo" && payload["value"] == json!("allowed") {
            return Ok(());
        }
        Err(Failure::Fail(
            json!({ "_tag": "Denied", "method": request.method() }),
        ))
    });
    let mut session = session(router);
    let denied = |id, method| {
        json!({ "_tag": "Exit", "requestId": id, "exit": { "_tag": "Failure", "cause": [
            { "_tag": "Fail", "error": { "_tag": "Denied", "method": method } }
        ] } })
    };

    session.send(&request(0, "test.echo", &json!({ "value": "allowed" })));
    let echo = json!({ "payload": "allowed", "headers": {} });
    assert_eq!(session.messages().await, [success(0, &echo)]);
    session.send(&request(1, "test.count", &json!({ "count": 3 })));
    assert_eq!(session.messages().await, [denied(1, "test.count")]);
    // A `discard` request is told of the refusal, not that it started.
    let mut discard = request(2, "test.void", &json!(null));
    discard["discard"] = json!(true);
    session.send(&discard);
    assert_eq!(session.messages().await, [denied(2, "test.void")]);
}

#[derive(Debug)]
struct Session1(&'static str);

#[tokio::test]
async fn a_handler_sees_its_request_and_its_connection() {
    let mut router = Router::new();
    router.unary("look", |_, request| async move {
        let trace = request
            .trace()
            .map(|trace: &Trace| json!([trace.trace_id, trace.span_id, trace.sampled]));
        Ok(json!({
            "method": request.method(),
            "numeric": matches!(request.id(), RequestId::Number(_)),
            "session": request.get::<Session1>().map(|session| session.0),
            "upgrade": request.header("Cookie"),
            "trace": trace,
        }))
    });
    let mut context = ConnectionContext::new().with(Session1("s-1"));
    context.set_headers(vec![("cookie".into(), "a=1".into())]);
    let mut session = Session::new(router, context, Options::default());

    session.connection.receive(
        r#"{"_tag":"Request","id":"7","tag":"look","payload":null,"headers":[["cookie","b=2"]],"traceId":"t","spanId":"s","sampled":false}"#,
    );
    let frames = session.settle().await;
    assert_eq!(
        parsed(&frames[0])["exit"]["value"],
        json!({
            "method": "look",
            "numeric": false,
            "session": "s-1",
            "upgrade": "a=1, b=2",
            "trace": ["t", "s", false],
        })
    );
}

#[test]
#[should_panic(expected = "two handlers for test.echo")]
fn a_method_has_one_handler() {
    let mut router = toy::router();
    toy::register(&mut router);
}
