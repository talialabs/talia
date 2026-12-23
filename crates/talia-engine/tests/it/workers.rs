use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use talia_engine::workers::{Ending, ending};
use talia_kernel::testing::id;
use talia_kernel::*;
use talia_prims::Clock;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::outbox::Status;
use crate::support::*;

type Work = dyn Fn(PendingEffect, bool, CancellationToken) -> BoxFuture<'static, Result<(), EffectError>>
    + Send
    + Sync;

struct Does(Box<Work>);

#[async_trait]
impl EffectHandler for Does {
    async fn execute(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        (self.0)(effect.clone(), will_retry, cancelled).await
    }
}

fn does<F, R>(work: F) -> Arc<dyn EffectHandler>
where
    F: Fn(PendingEffect, bool, CancellationToken) -> R + Send + Sync + 'static,
    R: Future<Output = Result<(), EffectError>> + Send + 'static,
{
    Arc::new(Does(Box::new(move |effect, will_retry, cancelled| {
        Box::pin(work(effect, will_retry, cancelled))
    })))
}

/// Logs `run <id>` and then never ends.
fn hangs(log: &Log) -> Arc<dyn EffectHandler> {
    let log = log.clone();
    does(move |effect, _, _| {
        let log = log.clone();
        async move {
            log.add(format!("run {}", effect.id));
            let _dropped = Dropped(log, effect.id);
            std::future::pending().await
        }
    })
}

/// Logs `run <id>` and succeeds.
fn works(log: &Log) -> Arc<dyn EffectHandler> {
    let log = log.clone();
    does(move |effect, _, _| {
        log.add(format!("run {}", effect.id));
        async { Ok(()) }
    })
}

struct Dropped(Log, String);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.add(format!("drop {}", self.1));
    }
}

fn boom(message: &str) -> EffectError {
    EffectError {
        message: message.into(),
        retry: true,
        cause: None,
    }
}

fn turn() -> EffectRequest {
    EffectRequest::TurnStart { run_id: id("r") }
}
fn title() -> EffectRequest {
    EffectRequest::TitleGenerate {
        kind: TitleKind::Regenerate,
    }
}
fn control() -> EffectRequest {
    EffectRequest::ApplyThreadTitle { title: "T".into() }
}
fn tasks_stop() -> EffectRequest {
    EffectRequest::DelegatedTasksStop { reason: None }
}

const TURN: &str = "provider-turn.start";
const TITLE: &str = "thread-title.generate";
const CONTROL: &str = "provider-session.apply-thread-title";
const TASKS_STOP: &str = "delegated-tasks.stop";

async fn server(handlers: Vec<(&'static str, Arc<dyn EffectHandler>)>) -> Server {
    let server = Build::default().with(move |app| {
        for (kind, handler) in &handlers {
            app.effect(kind, handler.clone());
        }
    });
    server.start().await;
    settle().await;
    server
}

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

#[test]
fn an_attempt_ends_as_upstreams_does() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../worker.json")).expect("cases");
    assert!(cases.len() > 200);
    for case in cases {
        let request = serde_json::from_value(case["request"].clone()).expect("a request");
        let attempt = case["attempt"].as_u64().expect("a number") as u32;
        let outcome = &case["outcome"];
        let result = match outcome["type"].as_str() {
            Some("success") => Ok(()),
            // Upstream's error has a sentence of its own and this as its cause.
            Some("failure") => Err(EffectError {
                message: "Failed to execute the effect.".into(),
                retry: true,
                cause: Some(cause(outcome["message"].as_str().expect("a message"))),
            }),
            _ => continue,
        };
        let failed = match &result {
            Err(_) => format!(
                "Failed to execute the effect.: {}",
                outcome["message"].as_str().expect("a message")
            ),
            Ok(()) => String::new(),
        };
        let expected = match case["ending"].as_str() {
            Some("succeed") => Ending::Succeed,
            Some("fail") => Ending::Fail(failed),
            _ => Ending::Retry(failed, case["delayMs"].as_u64().expect("a delay")),
        };
        assert_eq!(ending(&request, attempt, result), expected, "{case}");
    }
    // An effect that cannot get better is not tried again.
    let hopeless = EffectError {
        retry: false,
        ..boom("gone")
    };
    assert_eq!(
        ending(&turn(), 1, Err(hopeless)),
        Ending::Fail("gone".into())
    );
}

#[tokio::test]
async fn a_failing_effect_is_tried_five_times_with_growing_delays() {
    let log = Log::default();
    let clock = Arc::new(std::sync::OnceLock::<talia_prims::ManualClock>::new());
    let handler = {
        let (log, clock) = (log.clone(), clock.clone());
        does(move |_, will_retry, _| {
            let now = clock.get().expect("set").now_millis();
            log.add(format!("{now} {will_retry}"));
            async { Err(boom("boom")) }
        })
    };
    let server = server(vec![(CONTROL, handler)]).await;
    let _ = clock.set(server.clock.clone());
    server.outbox.add("e", "t", control());
    server.clock.advance(seconds(60)).await;
    assert_eq!(
        log.all(),
        ["0 true", "100 true", "300 true", "700 true", "1500 false"]
    );
    assert_eq!(server.outbox.status("e"), Status::Failed);
    let error = server.outbox.with("e", |row| row.error.clone());
    assert_eq!(error.as_deref(), Some("boom"));
}

#[tokio::test]
async fn a_stuck_lane_does_not_hold_up_the_others() {
    let log = Log::default();
    let server = server(vec![(TURN, hangs(&log)), (CONTROL, works(&log))]).await;
    for n in 0..70 {
        server
            .outbox
            .add(&format!("turn{n}"), &format!("t{n}"), turn());
    }
    settle().await;
    let running = || {
        let started = |line: &String| line.starts_with("run turn");
        log.all().iter().filter(|line| started(line)).count()
    };
    assert_eq!(running(), 20);
    server.outbox.add("stop", "t0", control());
    log.wait_for("run stop").await;
    // Each batch gives its slots back after ten seconds, but keeps its room.
    server.clock.advance(seconds(9)).await;
    assert_eq!(running(), 20);
    server.clock.advance(seconds(1)).await;
    assert_eq!(running(), 40);
    server.clock.advance(seconds(120)).await;
    assert_eq!(running(), 64);
    server.outbox.add("stop2", "t1", control());
    log.wait_for("run stop2").await;
}

#[tokio::test]
async fn never_more_than_three_titles_at_once() {
    let (log, permits) = (Log::default(), Arc::new(Semaphore::new(0)));
    let handler = {
        let (log, permits) = (log.clone(), permits.clone());
        does(move |effect, _, _| {
            let (log, permits) = (log.clone(), permits.clone());
            async move {
                log.add(format!("run {}", effect.id));
                permits.acquire().await.expect("open").forget();
                Ok(())
            }
        })
    };
    let server = server(vec![(TITLE, handler)]).await;
    for n in 0..5 {
        server
            .outbox
            .add(&format!("e{n}"), &format!("t{n}"), title());
    }
    server.clock.advance(seconds(300)).await;
    assert_eq!(log.all(), ["run e0", "run e1", "run e2"]);
    permits.add_permits(1);
    settle().await;
    assert_eq!(log.all().len(), 4);
}

#[tokio::test]
async fn effects_of_one_thread_follow_each_other_at_once() {
    let log = Log::default();
    let server = server(vec![(CONTROL, works(&log))]).await;
    for name in ["e1", "e2", "e3"] {
        server.outbox.add_silently(name, "t", control());
    }
    // A lost notification costs at most thirty seconds.
    server.clock.advance(seconds(29)).await;
    assert!(log.all().is_empty());
    server.clock.advance(seconds(1)).await;
    assert_eq!(log.all(), ["run e1", "run e2", "run e3"]);
}

#[tokio::test]
async fn a_due_effect_that_is_blocked_is_looked_at_often() {
    let log = Log::default();
    let server = server(vec![(CONTROL, works(&log))]).await;
    server.outbox.block("t");
    server.outbox.add("e", "t", control());
    server.clock.advance(seconds(2)).await;
    server.outbox.unblock();
    assert!(log.all().is_empty());
    server.clock.advance(Duration::from_millis(25)).await;
    assert_eq!(log.all(), ["run e"]);
}

#[tokio::test]
async fn a_cancelled_effect_ends_itself_and_is_not_settled() {
    let log = Log::default();
    let tidy = {
        let log = log.clone();
        does(move |_, _, cancelled| {
            let log = log.clone();
            async move {
                log.add("run");
                cancelled.cancelled().await;
                tokio::task::yield_now().await;
                log.add("cleaned up");
                Err(boom("cancelled"))
            }
        })
    };
    let server = server(vec![
        (TURN, tidy),
        (CONTROL, hangs(&log)),
        (TITLE, works(&log)),
    ])
    .await;
    server.outbox.add("tidy", "a", turn());
    log.wait_for("run").await;
    server.outbox.cancel("tidy");
    log.wait_for("cleaned up").await;

    // One that does not listen is dropped after five seconds.
    server.outbox.add("deaf", "b", control());
    log.wait_for("run deaf").await;
    server.outbox.cancel("deaf");
    server.clock.advance(Duration::from_millis(4_900)).await;
    assert_eq!(log.count("drop deaf"), 0);
    server.clock.advance(Duration::from_millis(100)).await;
    assert_eq!(log.count("drop deaf"), 1);

    // One that was cancelled during its claim does not begin.
    server.outbox.add_silently("late", "c", title());
    server.outbox.cancel_at_claim("late");
    server.clock.advance(seconds(60)).await;
    assert_eq!(log.count("run late"), 0);
    assert_eq!(server.outbox.with("late", |row| row.attempts), 1);
    for name in ["tidy", "deaf"] {
        assert_eq!(server.outbox.status(name), Status::Cancelled);
        assert_eq!(server.outbox.with(name, |row| row.error.clone()), None);
    }
}

#[tokio::test]
async fn no_cancellation_token_outlives_its_effect() {
    let log = Log::default();
    // Ends only when told to, whatever its token says.
    let gate = Arc::new(tokio::sync::Notify::new());
    let late = {
        let (log, gate) = (log.clone(), gate.clone());
        does(move |effect, _, _| {
            let (log, gate) = (log.clone(), gate.clone());
            async move {
                log.add(format!("run {}", effect.id));
                gate.notified().await;
                Ok(())
            }
        })
    };
    let server = server(vec![
        (TURN, hangs(&log)),
        (CONTROL, late),
        (TITLE, works(&log)),
    ])
    .await;

    // Cancelled while it runs.
    server.outbox.add("running", "a", turn());
    log.wait_for("run running").await;
    assert_eq!(server.outbox.armed(), ["running"]);
    server.outbox.cancel("running");
    server.clock.advance(seconds(10)).await;
    assert!(server.outbox.armed().is_empty());

    // Cancelled before it began.
    server.outbox.add_silently("unbegun", "c", title());
    server.outbox.cancel_at_claim("unbegun");
    server.clock.advance(seconds(60)).await;
    assert_eq!(server.outbox.with("unbegun", |row| row.attempts), 1);
    assert!(server.outbox.armed().is_empty());

    // Ended by a command between its work and its settling.
    server.outbox.add("late", "b", control());
    log.wait_for("run late").await;
    server.outbox.end_elsewhere("late");
    gate.notify_one();
    server.clock.advance(seconds(1)).await;
    assert_eq!(server.outbox.status("late"), Status::Cancelled);
    assert!(server.outbox.armed().is_empty());
}

#[tokio::test]
async fn stopping_drops_what_runs_and_leaves_its_rows() {
    let log = Log::default();
    let server = server(vec![(TURN, hangs(&log)), (CONTROL, works(&log))]).await;
    server.outbox.add("e", "t", turn());
    log.wait_for("run e").await;
    server.shut_down().await;
    // The stop waited for the attempt.
    assert_eq!(log.count("drop e"), 1);
    assert_eq!(server.outbox.status("e"), Status::Running);
    server.outbox.add("later", "t2", control());
    server.clock.advance(seconds(100)).await;
    assert_eq!(server.outbox.status("later"), Status::Pending);
    assert_eq!(server.clock.sleepers(), 0);
}

#[tokio::test]
async fn stopping_waits_for_a_command_that_began() {
    let (log, permits) = (Log::default(), Arc::new(Semaphore::new(0)));
    let slow = {
        let (log, permits) = (log.clone(), permits.clone());
        handler(move |cx, command| {
            let (log, permits) = (log.clone(), permits.clone());
            Box::pin(async move {
                log.add("decide");
                permits.acquire().await.expect("open").forget();
                emit(cx, command);
                Ok(())
            })
        })
    };
    let server = Arc::new(Build::default().with(move |app| {
        app.command("thread.archive", slow.clone());
    }));
    server.start().await;
    // Its caller is already gone.
    server.spawn(archive("c", "t")).await.abort();
    log.wait_for("decide").await;
    let stopping = tokio::spawn({
        let server = server.clone();
        async move { server.shut_down().await }
    });
    settle().await;
    assert!(!stopping.is_finished());
    permits.add_permits(1);
    stopping.await.expect("stops");
    let done = server.dispatch(archive("c", "t")).await.expect("stored");
    assert!(done.replayed);
}

#[tokio::test]
async fn a_stop_has_a_limit() {
    let log = Log::default();
    let stuck = {
        let log = log.clone();
        handler(move |_, _| {
            log.add("decide");
            Box::pin(std::future::pending())
        })
    };
    let server = Arc::new(Build::default().with(move |app| {
        app.command("thread.archive", stuck.clone());
    }));
    server.start().await;
    let _stuck = server.spawn(archive("c", "t")).await;
    let stopping = tokio::spawn({
        let server = server.clone();
        async move { server.shut_down().await }
    });
    server.clock.advance(seconds(9)).await;
    assert!(!stopping.is_finished());
    server.clock.advance(seconds(1)).await;
    stopping.await.expect("stops");
}

#[tokio::test]
async fn an_effect_that_panics_is_tried_again() {
    let runs = Arc::new(AtomicUsize::new(0));
    let handler = {
        let runs = runs.clone();
        does(move |_, _, _| {
            let run = runs.fetch_add(1, Ordering::SeqCst);
            // Once before the future exists and once inside it.
            assert!(run != 0, "early");
            async move {
                assert!(run != 1, "a bug");
                Ok(())
            }
        })
    };
    let server = server(vec![(CONTROL, handler)]).await;
    server.outbox.add("e", "t", control());
    settle().await;
    let error = || server.outbox.with("e", |row| row.error.clone());
    assert_eq!(error().as_deref(), Some("The effect broke: early"));
    server.clock.advance(Duration::from_millis(100)).await;
    assert_eq!(error().as_deref(), Some("The effect broke: a bug"));
    server.clock.advance(Duration::from_millis(200)).await;
    assert_eq!(server.outbox.status("e"), Status::Succeeded);
}

#[tokio::test]
async fn an_effect_is_settled_when_the_outbox_works_again() {
    let log = Log::default();
    let server = server(vec![(CONTROL, works(&log))]).await;
    server.outbox.fail_settlements(4);
    server.outbox.add("e", "t", control());
    server.clock.advance(Duration::from_millis(1_499)).await;
    assert_eq!(server.outbox.status("e"), Status::Running);
    server.clock.advance(Duration::from_millis(1)).await;
    assert_eq!(server.outbox.status("e"), Status::Succeeded);
    // The work itself was not repeated.
    assert_eq!(log.all(), ["run e"]);
}

#[tokio::test]
async fn a_lane_survives_an_outbox_that_fails_or_panics() {
    let log = Log::default();
    let server = server(vec![(CONTROL, works(&log))]).await;
    server.outbox.fail_claims(1);
    server.outbox.add("e1", "t", control());
    settle().await;
    // Every lane was woken; the first of them hit the fault.
    server.clock.advance(seconds(1)).await;
    assert_eq!(log.all(), ["run e1"]);
    server.outbox.panic_claims(4);
    server.outbox.add("e2", "t", control());
    settle().await;
    assert_eq!(log.all(), ["run e1"]);
    server.clock.advance(seconds(1)).await;
    assert_eq!(log.all(), ["run e1", "run e2"]);
}

#[tokio::test]
async fn stopping_delegated_tasks_is_given_up_after_thirty_seconds() {
    let log = Log::default();
    let server = server(vec![(TASKS_STOP, hangs(&log))]).await;
    server.outbox.add("e", "t", tasks_stop());
    log.wait_for("run e").await;
    server.clock.advance(Duration::from_millis(29_999)).await;
    assert_eq!(server.outbox.status("e"), Status::Running);
    server.clock.advance(Duration::from_millis(1)).await;
    let cases: Vec<Value> = serde_json::from_str(include_str!("../worker.json")).expect("cases");
    let expected = cases.last().expect("the case that hangs");
    assert_eq!(expected["outcome"], json!({ "type": "hang" }));
    let error = server.outbox.with("e", |row| row.error.clone());
    assert_eq!(error.as_deref(), expected["timedOut"].as_str());
    assert_eq!(log.count("drop e"), 1);
}

#[tokio::test]
async fn an_effect_nobody_runs_fails_and_frees_its_thread() {
    let server = server(vec![]).await;
    server.outbox.add("e", "t", title());
    settle().await;
    assert_eq!(server.outbox.status("e"), Status::Failed);
    let error = server.outbox.with("e", |row| row.error.clone());
    assert_eq!(
        error.as_deref(),
        Some("thread-title.generate is not available on this server yet")
    );
}
