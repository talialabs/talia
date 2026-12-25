//! Stop and the message sent just before it, as a client's connection hands them
//! over: each call is polled to its first wait before the next one is read.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{ClientSession, Need, RpcError, RpcRequest};
use talia_kernel::*;
use talia_model::*;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use crate::support::*;

type Answer = JoinHandle<Result<Value, RpcError>>;

/// A client's command, up to where it first waits.
async fn call(server: &Arc<Server>, payload: Value) -> Answer {
    let server = Arc::clone(server);
    let task = tokio::spawn(async move {
        let request = RpcRequest::local("orchestration.dispatchCommand", payload);
        server.app.rpc.call(request).await
    });
    settle().await;
    task
}

async fn done(answer: Answer) {
    // Fails instead of hanging when two wait for each other.
    settle().await;
    assert!(answer.is_finished(), "still waits");
    answer.await.expect("runs").expect("accepted");
}

fn queued(id: &str, thread: &str) -> Value {
    let mode = json!({ "dispatchMode": { "type": "queue_after_active" } });
    message_json(id, thread, mode)
}

fn stop(id: &str, thread: &str) -> Value {
    json!({ "type": "thread.stop", "commandId": id, "threadId": thread })
}

/// How the server's clients before `thread.stop` say Stop.
fn interrupt(id: &str, thread: &str) -> Value {
    json!({
        "type": "run.interrupt", "commandId": id, "threadId": thread, "runId": "r",
        "holdQueue": true,
    })
}

const KINDS: [&str; 3] = ["message.dispatch", "thread.stop", "run.interrupt"];

fn family() -> [Thread; 3] {
    [
        delegated("child", "parent"),
        thread("parent", json!({})),
        thread("other", json!({})),
    ]
}

#[tokio::test]
async fn a_stop_stays_behind_a_message_whose_thread_is_still_read() {
    for stop in [stop, interrupt] {
        let (log, reading) = (Log::default(), Arc::new(Semaphore::new(0)));
        let handler = emits(&log);
        let mut build = Build::default().threads(family());
        build.reading = reading.clone();
        let server = Arc::new(build.with(move |app| {
            for kind in KINDS {
                app.command(kind, handler.clone());
            }
        }));
        server.start().await;
        let message = call(&server, queued("message", "other")).await;
        let stopped = call(&server, stop("stop", "other")).await;
        // Another thread's Stop has nothing to wait for.
        done(call(&server, stop("elsewhere", "parent")).await).await;
        reading.add_permits(1);
        done(message).await;
        done(stopped).await;
        assert_eq!(
            log.all(),
            ["decide elsewhere", "decide message", "decide stop"]
        );
    }
}

/// As `talia-web`'s: reads before it gives a message to the engine, and nothing
/// for a Stop. It dispatches from a task of its own, which it may.
struct SlowIntake {
    engine: Need<dyn Dispatcher>,
    reading: Arc<Semaphore>,
}

#[async_trait]
impl CommandIntake for SlowIntake {
    async fn dispatch(
        &self,
        command: ClientCommand,
        _session: &ClientSession,
    ) -> Result<Dispatched, DispatchError> {
        if let ClientCommand::MessageDispatch(message) = &command {
            drop(self.reading.acquire().await.expect("open"));
            if message.text == "refuse" {
                return Err(DispatchError::rejected(&command.into(), "why"));
            }
        }
        let engine = Arc::clone(self.engine.get());
        let sent = tokio::spawn(async move {
            engine
                .dispatch(command.into(), DispatchOptions::default())
                .await
        });
        sent.await.expect("runs")
    }
}

/// A server whose messages wait in the [`SlowIntake`] for the first permit.
async fn slow_intake() -> (Arc<Server>, Log, Arc<Semaphore>) {
    let (log, reading) = (Log::default(), Arc::new(Semaphore::new(0)));
    let (handler, gate) = (emits(&log), reading.clone());
    let server = Arc::new(Build::default().threads(family()).with(move |app| {
        let intake = SlowIntake {
            engine: app.needs(),
            reading: gate.clone(),
        };
        app.provides::<dyn CommandIntake>(Arc::new(intake));
        for kind in KINDS {
            app.command(kind, handler.clone());
        }
    }));
    server.start().await;
    (server, log, reading)
}

#[tokio::test]
async fn a_stop_waits_two_seconds_at_most_and_the_messages_keep_their_order() {
    for stop in [stop, interrupt] {
        let (server, log, reading) = slow_intake().await;
        let first = call(&server, queued("first", "other")).await;
        let stopped = call(&server, stop("stop", "other")).await;
        let second = call(&server, queued("second", "other")).await;
        server.clock.advance(Duration::from_millis(1_999)).await;
        settle().await;
        assert!(!stopped.is_finished());
        server.clock.advance(Duration::from_millis(1)).await;
        done(stopped).await;
        assert_eq!(log.all(), ["decide stop"]);
        // The messages wait for as long as it takes.
        server.clock.advance(Duration::from_secs(60)).await;
        let third = call(&server, queued("third", "other")).await;
        assert_eq!(log.all(), ["decide stop"]);
        reading.add_permits(1);
        for message in [first, second, third] {
            done(message).await;
        }
        let order = ["stop", "first", "second", "third"].map(|id| format!("decide {id}"));
        assert_eq!(log.all(), order);
        // Nothing of it is left in the line.
        done(call(&server, stop("again", "other")).await).await;
    }
}

#[tokio::test]
async fn a_stop_comes_after_a_message_that_is_read_within_two_seconds() {
    let (server, log, reading) = slow_intake().await;
    let message = call(&server, queued("message", "other")).await;
    let stopped = call(&server, stop("stop", "other")).await;
    server.clock.advance(Duration::from_millis(1_999)).await;
    settle().await;
    reading.add_permits(1);
    done(message).await;
    done(stopped).await;
    server.clock.advance(Duration::from_secs(60)).await;
    settle().await;
    assert_eq!(log.all(), ["decide message", "decide stop"]);
}

#[tokio::test]
async fn a_stop_stays_behind_a_message_that_has_not_reached_the_engine() {
    let (server, log, reading) = slow_intake().await;
    let first = call(&server, queued("first", "other")).await;
    let second = call(&server, queued("second", "other")).await;
    let mut refused = queued("refused", "other");
    refused["text"] = "refuse".into();
    let refused = call(&server, refused).await;
    let gone = call(&server, queued("gone", "other")).await;
    let stopped = call(&server, stop("stop", "other")).await;
    let later = call(&server, queued("later", "other")).await;
    assert_eq!(log.all(), [""; 0]);
    // Its client has gone: nobody waits for it.
    gone.abort();
    reading.add_permits(1);
    done(first).await;
    done(second).await;
    refused.await.expect("runs").expect_err("refused");
    done(stopped).await;
    done(later).await;
    let order = ["first", "second", "stop", "later"].map(|id| format!("decide {id}"));
    assert_eq!(log.all(), order);
}

#[tokio::test]
async fn a_message_that_waits_for_its_parent_blocks_no_stop_of_the_servers_own() {
    let log = Log::default();
    let handler = emits(&log);
    let server = Arc::new(Build::default().threads(family()).with(move |app| {
        for kind in KINDS {
            app.command(kind, handler.clone());
        }
    }));
    server.start().await;
    // As the end of a delegated task does: it holds the parent, and what it
    // stops below must not wait for a message that waits for the parent.
    let parent = server
        .dispatcher()
        .lock_thread(&"parent".to_owned().try_into().expect("an id"))
        .await;
    // Without a message before it a Stop does not wait for the parent.
    done(call(&server, stop("before", "child")).await).await;
    let message = call(&server, queued("message", "child")).await;
    let pressed = call(&server, stop("pressed", "child")).await;
    let own = server.spawn(command(stop("own", "child"))).await;
    assert!(own.is_finished(), "waits for the message");
    own.await.expect("runs").expect("accepted");
    drop(parent);
    done(message).await;
    done(pressed).await;
    let order = ["before", "own", "message", "pressed"].map(|id| format!("decide {id}"));
    assert_eq!(log.all(), order);
}

/// Waits for a worktree before the locks, as `talia-cmd-message` does.
struct Worktree(Log, Arc<Semaphore>);

#[async_trait]
impl CommandHandler for Worktree {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        self.0.add(format!("decide {}", command.command_id()));
        emit(cx, command);
        Ok(())
    }
    async fn before_locks(
        &self,
        _reads: &dyn Reads,
        _command: &Command,
        place: &mut Place,
    ) -> Result<(), DispatchError> {
        place.leave();
        drop(self.1.acquire().await.expect("open"));
        Ok(())
    }
}

#[tokio::test]
async fn a_stop_does_not_wait_for_a_message_that_waits_for_a_worktree() {
    let (log, made) = (Log::default(), Arc::new(Semaphore::new(0)));
    let (stops, messages) = (emits(&log), Arc::new(Worktree(log.clone(), made.clone())));
    let server = Arc::new(Build::default().threads(family()).with(move |app| {
        app.command("message.dispatch", messages.clone());
        app.command("thread.stop", stops.clone());
    }));
    server.start().await;
    let message = call(&server, queued("message", "other")).await;
    done(call(&server, stop("stop", "other")).await).await;
    made.add_permits(1);
    done(message).await;
    assert_eq!(log.all(), ["decide stop", "decide message"]);
}
