use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use serde_json::json;
use talia_kernel::testing::{FakeSink, id};
use talia_kernel::*;
use talia_model::*;
use tokio::sync::Semaphore;

use crate::support::*;

fn reason(error: &DispatchError) -> String {
    let cause = std::error::Error::source(error).expect("a cause");
    cause.to_string()
}

/// Logs `decide <id>`, waits for a permit, logs `done <id>` and emits.
fn waits(log: &Log, permits: &Arc<Semaphore>) -> Arc<dyn CommandHandler> {
    let (log, permits) = (log.clone(), permits.clone());
    handler(move |cx, command| {
        let (log, permits) = (log.clone(), permits.clone());
        Box::pin(async move {
            log.add(format!("decide {}", command.command_id()));
            permits.acquire().await.expect("open").forget();
            log.add(format!("done {}", command.command_id()));
            emit(cx, command);
            Ok(())
        })
    })
}

#[tokio::test]
async fn a_repeated_command_id_gets_the_first_answer_without_a_decision() {
    let (log, sink) = (Log::default(), FakeSink::default());
    let handler = emits(&log);
    let server = Build::sink(sink.clone()).with(move |app| {
        app.command("thread.archive", handler.clone());
    });
    let first = server.dispatch(archive("c1", "t")).await.expect("accepted");
    server.dispatch(archive("c2", "t")).await.expect("accepted");
    let again = server.dispatch(archive("c1", "t")).await.expect("replayed");
    assert_eq!((first.sequence, first.replayed), (1, false));
    assert_eq!((again.sequence, again.replayed), (1, true));
    assert_eq!(first.events, again.events);
    assert_eq!(log.all(), ["decide c1", "decide c2"]);
    assert_eq!(sink.commits().len(), 2);

    let elsewhere = server.dispatch(archive("c1", "other")).await;
    let elsewhere = elsewhere.expect_err("another thread's result");
    assert!(
        matches!(&elsewhere, DispatchError::CommandIdConflict { receipt_thread_id, .. }
            if receipt_thread_id.as_str() == "t"),
        "{elsewhere}"
    );
}

#[tokio::test]
async fn a_refusal_is_stored_and_repeated() {
    let log = Log::default();
    let sink = FakeSink::default();
    let refuse = {
        let log = log.clone();
        handler(move |cx, command| {
            log.add("decide");
            let refusal = cx.reject(command, "Thread t is not active.");
            // What it planned before it refused is not committed.
            emit(cx, command);
            Box::pin(async { Err(refusal) })
        })
    };
    let server = Build::sink(sink.clone()).with(move |app| {
        app.command("thread.archive", refuse.clone());
    });
    let first = server.dispatch(archive("c", "t")).await.expect_err("no");
    assert!(matches!(first, DispatchError::Dispatch { .. }));
    assert_eq!(reason(&first), "Thread t is not active.");
    let again = server.dispatch(archive("c", "t")).await.expect_err("no");
    assert_eq!(
        again.to_string(),
        "Command c was previously rejected: Thread t is not active."
    );
    assert_eq!(log.all(), ["decide"]);
    assert!(sink.events().is_empty());
}

#[tokio::test]
async fn an_unbuilt_command_and_one_without_events_are_refused() {
    let silent = handler(|_, _| Box::pin(async { Ok(()) }));
    let sink = FakeSink::default();
    let server = Build::sink(sink.clone()).with(move |app| {
        app.command("thread.archive", silent.clone());
        app.command("thread.visit", silent.clone());
    });
    let unbuilt = server.dispatch(simple("thread.unpin", "a", "t")).await;
    assert_eq!(
        reason(&unbuilt.expect_err("unbuilt")),
        "thread.unpin is not available on this server yet"
    );
    let empty = server.dispatch(archive("b", "t")).await;
    assert_eq!(
        reason(&empty.expect_err("no events")),
        "Command produced no domain events."
    );
    // A visit that changes nothing is fine, and its receipt is kept.
    let visit = command(json!({
        "type": "thread.visit", "commandId": "c", "threadId": "t",
        "visitedAt": "1970-01-01T00:00:00.000Z",
    }));
    let first = server.dispatch(visit.clone()).await.expect("accepted");
    assert!(!first.replayed && first.events.is_empty());
    assert!(server.dispatch(visit).await.expect("replayed").replayed);
}

#[tokio::test]
async fn the_strict_forms_of_lenient_commands_must_change_something() {
    let silent = handler(|_, _| Box::pin(async { Ok(()) }));
    let server = Build::default().with(move |app| {
        for kind in [
            "thread.delete",
            "run.interrupt",
            "delegated_task.completion-delivery.acknowledge",
        ] {
            app.command(kind, silent.clone());
        }
    });
    let strict = [
        json!({ "type": "thread.delete" }),
        json!({ "type": "run.interrupt", "runId": "r" }),
        json!({
            "type": "delegated_task.completion-delivery.acknowledge", "parentThreadId": "t",
            "taskId": "n", "observedByRunId": "r",
        }),
    ];
    for (n, mut json) in strict.into_iter().enumerate() {
        json["commandId"] = json!(format!("c{n}"));
        json["threadId"] = json!("t");
        let error = server.dispatch(command(json)).await.expect_err("strict");
        assert_eq!(reason(&error), "Command produced no domain events.");
    }
}

#[tokio::test]
async fn a_refusal_the_user_can_lift_is_not_stored() {
    let (log, sink) = (Log::default(), FakeSink::default());
    let blocked = {
        let log = log.clone();
        handler(move |_, command| {
            log.add("decide");
            let error = DispatchError::SteerBlockedByQuestion {
                command_id: command.command_id().clone(),
                thread_id: command.thread_id().clone(),
                request_ids: Vec::new(),
                message: "waiting".into(),
            };
            Box::pin(async { Err(error) })
        })
    };
    let refuse = handler(|cx, command| {
        let error = cx.reject(command, "no");
        Box::pin(async { Err(error) })
    });
    let server = Build::sink(sink.clone())
        .threads([thread("t", json!({}))])
        .with(move |app| {
            app.command("thread.archive", blocked.clone());
            app.command("message.dispatch", refuse.clone());
        });
    for _ in 0..2 {
        let error = server.dispatch(archive("c", "t")).await.expect_err("no");
        assert_eq!(error.to_string(), "waiting");
    }
    assert_eq!(log.count("decide"), 2);
    // Neither is the refusal of a message that was accepted as a steer before.
    let follow_up = message("f", "t", json!({ "steerFollowUpOfRunId": "r" }));
    let error = server.dispatch(follow_up).await.expect_err("no");
    assert_eq!(reason(&error), "no");
    assert_eq!(sink.receipt(&"f".parse_id()).await.expect("reads"), None);
}

trait ParseId {
    fn parse_id<T: TryFrom<String, Error: std::fmt::Debug>>(&self) -> T;
}
impl ParseId for str {
    fn parse_id<T: TryFrom<String, Error: std::fmt::Debug>>(&self) -> T {
        talia_kernel::testing::id(self)
    }
}

struct Stops(Log);

impl StopListener for Stops {
    fn stopped(&self, thread_id: &ThreadId) {
        self.0.add(format!("stopped {thread_id}"));
    }
}

/// Whoever sends a Stop, what gives up on one hears of it where it is decided.
#[tokio::test]
async fn a_stop_listener_hears_every_accepted_stop_and_nothing_else() {
    let (log, told) = (Log::default(), Log::default());
    let stops = handler(|cx, command| {
        let refused =
            (command.command_id().as_str() == "refused").then(|| cx.reject(command, "no"));
        if refused.is_none() {
            emit(cx, command);
        }
        Box::pin(async { refused.map_or(Ok(()), Err) })
    });
    let server = Build::default().threads([thread("t", json!({}))]).with({
        let told = told.clone();
        move |app| {
            app.command("thread.stop", stops.clone());
            app.command("thread.archive", emits(&log));
            app.provides::<dyn StopListener>(Arc::new(Stops(told.clone())));
        }
    });
    let stop = |id: &str| simple("thread.stop", id, "t");
    server.dispatch(stop("a")).await.expect("accepted");
    assert_eq!(told.all(), ["stopped t"]);
    let again = server.dispatch(stop("a")).await.expect("replayed");
    assert!(again.replayed);
    server.dispatch(stop("refused")).await.expect_err("refused");
    let other = server.dispatch(archive("b", "t")).await;
    other.expect("accepted");
    assert_eq!(told.all().len(), 1);

    // A caller that holds the thread's lock already, as a delegation's cancel.
    let dispatcher = server.dispatcher();
    let lock = dispatcher.lock_thread(&"t".parse_id()).await;
    let held = dispatcher.dispatch_held(&lock, stop("c")).await;
    held.expect("accepted");
    assert_eq!(told.all().len(), 2);
}

/// `WorkspaceRetryStopped`: what was called off while it waited for the lock is
/// refused, and recorded as refused.
#[tokio::test]
async fn a_called_off_command_is_refused_and_recorded() {
    let (log, sink) = (Log::default(), FakeSink::default());
    let server = Build::sink(sink.clone()).with({
        let log = log.clone();
        move |app| app.command("thread.archive", emits(&log))
    });
    let dispatcher = server.dispatcher();
    let lock = dispatcher.lock_thread(&"t".parse_id()).await;
    let options = DispatchOptions {
        called_off: Some("called off"),
        ..DispatchOptions::default()
    };
    let refused = dispatcher.dispatch_held_with(&lock, archive("c", "t"), options);
    assert_eq!(reason(&refused.await.expect_err("refused")), "called off");
    assert!(log.all().is_empty());
    let receipt = sink.receipt(&"c".parse_id()).await.expect("reads");
    let receipt = receipt.expect("recorded");
    assert_eq!(receipt.status, ReceiptStatus::Rejected);
    assert_eq!(receipt.error.as_deref(), Some("called off"));
}

#[tokio::test]
async fn one_thread_decides_in_order_and_threads_do_not_wait_for_each_other() {
    let (log, permits) = (Log::default(), Arc::new(Semaphore::new(0)));
    let handler = waits(&log, &permits);
    let server = Build::default().with(move |app| {
        app.command("thread.archive", handler.clone());
    });
    let mut tasks = Vec::new();
    for (id, thread) in [("a1", "a"), ("a2", "a"), ("b1", "b"), ("a3", "a")] {
        tasks.push(server.spawn(archive(id, thread)).await);
    }
    // `b` runs beside `a`; the other two of `a` have not begun.
    assert_eq!(log.all(), ["decide a1", "decide b1"]);
    permits.add_permits(4);
    let mut sequences = Vec::new();
    for task in tasks {
        let done = task.await.expect("runs").expect("accepted");
        sequences.push(done.sequence);
    }
    let of_a: Vec<_> = log
        .all()
        .into_iter()
        .filter(|line| line.contains(" a"))
        .collect();
    assert_eq!(
        of_a,
        [
            "decide a1",
            "done a1",
            "decide a2",
            "done a2",
            "decide a3",
            "done a3"
        ]
    );
    assert!(sequences[0] < sequences[1] && sequences[1] < sequences[3]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_commands_on_real_threads_never_overlap_on_one_thread() {
    let overlapped = Arc::new(AtomicBool::new(false));
    let busy: Arc<[AtomicBool; 3]> = Arc::default();
    let handler = {
        let (overlapped, busy) = (overlapped.clone(), busy.clone());
        handler(move |cx, command| {
            let at: usize = command.thread_id().as_str().parse().expect("a number");
            let (overlapped, busy) = (overlapped.clone(), busy.clone());
            Box::pin(async move {
                if busy[at].swap(true, Ordering::SeqCst) {
                    overlapped.store(true, Ordering::SeqCst);
                }
                tokio::task::yield_now().await;
                emit(cx, command);
                busy[at].store(false, Ordering::SeqCst);
                Ok(())
            })
        })
    };
    let sink = FakeSink::default();
    let server = Build::sink(sink.clone()).with(move |app| {
        app.command("thread.archive", handler.clone());
    });
    let mut tasks = tokio::task::JoinSet::new();
    for n in 0..300 {
        let dispatcher = server.dispatcher();
        // Every id is sent twice, at the same time.
        let command = archive(&format!("c{}", n / 2), &(n / 2 % 3).to_string());
        tasks.spawn(async move {
            let done = dispatcher.dispatch(command, DispatchOptions::default());
            done.await.expect("accepted").replayed
        });
    }
    let replayed = tasks.join_all().await.into_iter().filter(|r| *r).count();
    assert_eq!((replayed, sink.events().len()), (150, 150));
    assert!(!overlapped.load(Ordering::SeqCst));
}

#[tokio::test]
async fn one_id_on_two_threads_at_once_commits_once() {
    let (log, permits) = (Log::default(), Arc::new(Semaphore::new(0)));
    let handler = waits(&log, &permits);
    let sink = FakeSink::default();
    let server = Build::sink(sink.clone()).with(move |app| {
        app.command("thread.archive", handler.clone());
    });
    // Both have found no receipt and are deciding.
    let a = server.spawn(archive("c", "a")).await;
    let b = server.spawn(archive("c", "b")).await;
    assert_eq!(log.count("decide c"), 2);
    permits.add_permits(2);
    a.await.expect("runs").expect("accepted");
    let b = b.await.expect("runs").expect_err("not its result");
    assert!(matches!(b, DispatchError::CommandIdConflict { .. }), "{b}");
    assert_eq!(sink.events().len(), 1);
}

/// Commits when the test lets it, and logs both ends.
struct SlowSink {
    inner: FakeSink,
    log: Log,
    permits: Arc<Semaphore>,
    fail: Arc<AtomicBool>,
}

#[async_trait]
impl EventSink for SlowSink {
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError> {
        self.log.add(format!("commit {}", commit.command_id));
        self.permits.acquire().await.expect("open").forget();
        if self.fail.load(Ordering::SeqCst) {
            let event_count = commit.events.len();
            let cause = Some(talia_kernel::cause("disk full"));
            return Err(SinkError::Write { event_count, cause });
        }
        let done = self.inner.commit_command(commit).await;
        self.log.add("committed");
        done
    }
    async fn commit_rejected(&self, r: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        self.inner.commit_rejected(r).await
    }
    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        self.inner.write(write).await
    }
    async fn receipt(&self, id: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        self.inner.receipt(id).await
    }
    async fn latest_sequence(&self, thread_id: Option<&ThreadId>) -> Result<i64, SinkError> {
        self.inner.latest_sequence(thread_id).await
    }
    fn subscribe(&self, subscription: Subscription) -> EventStream {
        self.inner.subscribe(subscription)
    }
}

fn slow_server() -> (Server, Log, FakeSink, Arc<Semaphore>, Arc<AtomicBool>) {
    let (log, inner) = (Log::default(), FakeSink::default());
    let (permits, fail) = (Arc::new(Semaphore::new(0)), Arc::<AtomicBool>::default());
    let sink = SlowSink {
        inner: inner.clone(),
        log: log.clone(),
        permits: permits.clone(),
        fail: fail.clone(),
    };
    let handler = emits(&log);
    let server = Build::sink(sink).with(move |app| {
        app.command("thread.archive", handler.clone());
    });
    (server, log, inner, permits, fail)
}

#[tokio::test]
async fn the_thread_stays_locked_until_the_commit_returned() {
    let (server, log, _, permits, _) = slow_server();
    let first = server.spawn(archive("c1", "t")).await;
    let second = server.spawn(archive("c2", "t")).await;
    assert_eq!(log.all(), ["decide c1", "commit c1"]);
    permits.add_permits(1);
    first.await.expect("runs").expect("accepted");
    settle().await;
    assert_eq!(
        log.all()[2..],
        ["committed", "decide c2", "commit c2"].map(String::from)
    );
    permits.add_permits(1);
    second.await.expect("runs").expect("accepted");
}

#[tokio::test]
async fn a_command_finishes_when_its_caller_has_gone() {
    let (server, log, sink, permits, _) = slow_server();
    let running = server.spawn(archive("c1", "t")).await;
    let waiting = server.spawn(archive("c2", "t")).await;
    running.abort();
    waiting.abort();
    settle().await;
    permits.add_permits(2);
    log.wait_for("committed").await;
    settle().await;
    // The one that still waited for its lock never ran.
    assert_eq!(sink.commits().len(), 1);
    assert_eq!(log.count("decide c2"), 0);
    let again = server.dispatch(archive("c1", "t")).await.expect("replayed");
    assert!(again.replayed);
}

#[tokio::test]
async fn a_failed_commit_can_be_sent_again() {
    let (server, _, _, permits, fail) = slow_server();
    permits.add_permits(2);
    fail.store(true, Ordering::SeqCst);
    let error = server.dispatch(archive("c", "t")).await.expect_err("full");
    assert!(matches!(error, DispatchError::Dispatch { .. }));
    fail.store(false, Ordering::SeqCst);
    let done = server.dispatch(archive("c", "t")).await.expect("accepted");
    assert!(!done.replayed);
}

#[tokio::test]
async fn a_handler_that_panics_fails_its_command_only() {
    let first = AtomicBool::new(true);
    let handler = handler(move |cx, command| {
        let panics = first.swap(false, Ordering::SeqCst);
        Box::pin(async move {
            tokio::task::yield_now().await;
            assert!(!panics, "a bug");
            emit(cx, command);
            Ok(())
        })
    });
    let server = Build::default().with(move |app| {
        app.command("thread.archive", handler.clone());
    });
    let error = server.dispatch(archive("c", "t")).await.expect_err("bug");
    assert!(!reason(&error).contains("a bug"), "{error:?}");
    // The lock is free and the id is not used up.
    let done = server.dispatch(archive("c", "t")).await.expect("accepted");
    assert!(!done.replayed);
}

#[tokio::test]
async fn dispatching_from_a_decision_is_an_error_and_not_a_deadlock() {
    let dispatcher: Arc<std::sync::OnceLock<Arc<dyn Dispatcher>>> = Arc::default();
    let inside = dispatcher.clone();
    let handler = handler(move |_, _| {
        let dispatcher = inside.get().expect("set").clone();
        Box::pin(async move {
            let command = archive("c2", "t");
            let done = dispatcher.dispatch(command, DispatchOptions::default());
            done.await.map(|_| ())
        })
    });
    let server = Build::default().with(move |app| {
        app.command("thread.archive", handler.clone());
    });
    let _ = dispatcher.set(server.dispatcher());
    let error = server.dispatch(archive("c1", "t")).await.expect_err("no");
    assert_eq!(
        reason(&error),
        "dispatch was called while deciding another command"
    );
}

#[tokio::test]
async fn a_message_to_a_delegated_task_takes_its_parents_lock_first() {
    let log = Log::default();
    let handler = emits(&log);
    let server = Build::default()
        .threads([delegated("child", "parent"), thread("parent", json!({}))])
        .with(move |app| {
            app.command("message.dispatch", handler.clone());
            app.command("thread.metadata.update", handler.clone());
            app.command("runtime-request.respond", handler.clone());
        });
    let parent = server.dispatcher().lock_thread(&"parent".parse_id()).await;
    // Neither can become the task's next turn.
    let agent = json!({ "createdBy": "agent" });
    server
        .dispatch(message("agent", "child", agent))
        .await
        .expect("does not wait");
    let compact = json!({ "text": " /Compact\n" });
    server
        .dispatch(message("compact", "child", compact))
        .await
        .expect("does not wait");
    let first = server.spawn(message("first", "child", json!({}))).await;
    // Behind the first message, though it needs no parent lock itself.
    let agent = json!({ "createdBy": "agent" });
    let second = server.spawn(message("second", "child", agent)).await;
    let update = command(json!({
        "type": "thread.metadata.update", "commandId": "update", "threadId": "child",
        "continuation": { "messageId": "m2", "text": "go on" },
    }));
    let third = server.spawn(update).await;
    let answer = command(json!({
        "type": "runtime-request.respond", "commandId": "answer", "threadId": "child",
        "requestId": "q",
    }));
    let fourth = server.spawn(answer).await;
    assert_eq!(log.all(), ["decide agent", "decide compact"]);
    // While they wait for the parent, the child itself is free.
    drop(server.dispatcher().lock_thread(&"child".parse_id()).await);
    drop(parent);
    for task in [first, second, third, fourth] {
        task.await.expect("runs").expect("accepted");
    }
    let order = log.all();
    let at = |id: &str| {
        order
            .iter()
            .position(|line| line == &format!("decide {id}"))
    };
    assert!(
        at("first") < at("second") && at("second") < at("update"),
        "{order:?}"
    );
}

#[tokio::test]
async fn a_message_to_no_thread_fails_without_a_receipt() {
    let sink = FakeSink::default();
    let server = Build::sink(sink.clone()).with(|_| {});
    let error = server.dispatch(message("c", "gone", json!({}))).await;
    let error = error.expect_err("no thread");
    assert!(matches!(error, DispatchError::Projection { .. }), "{error}");
    assert_eq!(sink.receipt(&"c".parse_id()).await.expect("reads"), None);
}

#[tokio::test]
async fn a_fork_waits_for_its_source_and_for_deletions() {
    let (log, permits) = (Log::default(), Arc::new(Semaphore::new(0)));
    let (fork, delete) = (emits(&log), waits(&log, &permits));
    let side = json!({ "lineage": {
        "parentThreadId": "source", "relationshipToParent": "fork", "rootThreadId": "source",
        "sideChat": true,
    }});
    let server = Build::default()
        .threads([
            thread("source", json!({})),
            thread("old", json!({})),
            thread("side", side),
        ])
        .with(move |app| {
            app.command("thread.fork", fork.clone());
            app.command("thread.delete", delete.clone());
        });
    let fork = |id: &str, source: &str, target: &str, side_chat: bool| {
        command(json!({
            "type": "thread.fork", "commandId": id, "createdBy": "user", "creationSource": "web",
            "sourceThreadId": source, "targetThreadId": target, "sideChat": side_chat,
            "sourcePoint": { "type": "latest_stable" },
        }))
    };
    let source = server.dispatcher().lock_thread(&"source".parse_id()).await;
    let waiting = server.spawn(fork("f1", "source", "new", true)).await;
    // The decision refuses these two, so they take only their own lock.
    server
        .dispatch(fork("f2", "source", "old", false))
        .await
        .expect("does not wait");
    server
        .dispatch(fork("f3", "side", "new2", true))
        .await
        .expect("does not wait");
    assert_eq!(log.all(), ["decide f2", "decide f3"]);
    drop(source);
    waiting.await.expect("runs").expect("accepted");

    let deleting = server.spawn(simple("thread.delete", "d", "gone")).await;
    server
        .dispatch(fork("f4", "source", "new4", true))
        .await
        .expect("a side chat keeps no files");
    let waiting = server.spawn(fork("f5", "source", "new5", false)).await;
    assert_eq!(log.count("decide f5"), 0);
    permits.add_permits(1);
    deleting.await.expect("runs").expect("accepted");
    waiting.await.expect("runs").expect("accepted");
}

#[tokio::test]
async fn a_limited_caller_is_refused_with_the_modes_of_now() {
    let log = Log::default();
    let handler = {
        let log = log.clone();
        handler(move |cx, command| {
            log.add(format!("limit {:?}", cx.mode_limit));
            emit(cx, command);
            Box::pin(async { Ok(()) })
        })
    };
    let server = Build::default()
        .threads([thread("t", json!({ "runtimeMode": "auto" }))])
        .with(move |app| {
            app.command("thread.archive", handler.clone());
        });
    let dispatch = |id: &str, runtime, interaction| {
        let options = DispatchOptions {
            mode_limit: Some((runtime, interaction)),
            ..DispatchOptions::default()
        };
        let (dispatcher, command) = (server.dispatcher(), archive(id, "t"));
        async move { dispatcher.dispatch(command, options).await }
    };
    use {ProviderInteractionMode as Interaction, RuntimeMode as Runtime};
    let low = dispatch("c", Runtime::AutoAcceptEdits, Interaction::Default).await;
    let low = low.expect_err("above");
    assert_eq!(
        low.to_string(),
        "Thread t now runs in auto/default mode, above what this caller may change."
    );
    let plan = dispatch("c", Runtime::FullAccess, Interaction::Plan).await;
    assert!(matches!(
        plan,
        Err(DispatchError::AboveModeLimit {
            mode: "interaction",
            ..
        })
    ));
    // Not stored: the same command goes through once the limit allows it.
    let done = dispatch("c", Runtime::Auto, Interaction::Default).await;
    assert!(!done.expect("allowed").replayed);
    // The decision knows the limit, for modes it reads itself.
    assert_eq!(log.all(), ["limit Some((Auto, Default))"]);
}

struct Ceiling(RuntimeMode);

impl ManagedCeiling for Ceiling {
    fn runtime_mode(&self) -> Option<RuntimeModeCeiling> {
        Some(RuntimeModeCeiling {
            organization: "Acme".to_owned(),
            max: self.0,
        })
    }
}

#[tokio::test]
async fn a_limit_above_the_managed_ceiling_is_lowered_to_it() {
    use {ProviderInteractionMode as Interaction, RuntimeMode as Runtime};
    let log = Log::default();
    let handler = {
        let log = log.clone();
        handler(move |cx, command| {
            log.add(format!("limit {:?}", cx.mode_limit));
            emit(cx, command);
            Box::pin(async { Ok(()) })
        })
    };
    let server = Build::default()
        .threads([
            thread("above", json!({ "runtimeMode": "full-access" })),
            thread("t", json!({ "runtimeMode": "approval-required" })),
        ])
        .with(move |app| {
            app.command("thread.archive", handler.clone());
            app.provides::<dyn ManagedCeiling>(Arc::new(Ceiling(Runtime::Auto)));
        });
    let dispatch = |id: &str, thread: &str, mode_limit| {
        let (dispatcher, command) = (server.dispatcher(), archive(id, thread));
        async move {
            let options = DispatchOptions {
                mode_limit,
                ..DispatchOptions::default()
            };
            dispatcher.dispatch(command, options).await
        }
    };
    let full = Some((Runtime::FullAccess, Interaction::Default));
    let above = dispatch("a", "above", full).await;
    assert!(matches!(
        above,
        Err(DispatchError::AboveModeLimit {
            mode: "runtime",
            ..
        })
    ));
    dispatch("b", "t", full).await.expect("below the ceiling");
    let low = Some((Runtime::AutoAcceptEdits, Interaction::Plan));
    dispatch("c", "above", low).await.expect_err("above");
    let low = Some((Runtime::ApprovalRequired, Interaction::Default));
    dispatch("d", "t", low).await.expect("allowed");
    // A caller without a limit gets none from here.
    dispatch("e", "above", None).await.expect("no limit");
    assert_eq!(
        log.all(),
        [
            "limit Some((Auto, Default))",
            "limit Some((ApprovalRequired, Default))",
            "limit None"
        ]
    );
}

fn transfer(from: &str, to: &str) -> ContextTransfer {
    serde_json::from_value(json!({
        "id": format!("{from}-{to}"), "type": "fork",
        "sourceThreadId": from, "targetThreadId": to,
        "sourcePoint": { "threadId": from }, "basePoint": null,
        "sourceProviderInstanceId": null, "targetProviderInstanceId": null,
        "targetRunId": null, "resolution": null, "status": "pending", "error": null,
        "createdBy": "user", "createdAt": "1970-01-01T00:00:00.000Z",
        "updatedAt": "1970-01-01T00:00:00.000Z", "consumedAt": null,
    }))
    .expect("a transfer")
}

/// `root` with a side chat, a task that delegated another, a plain fork and a
/// deleted side chat.
fn family() -> Build {
    let side = |id: &str, more: serde_json::Value| {
        let mut side = json!({ "lineage": {
            "parentThreadId": "root", "relationshipToParent": "fork", "rootThreadId": "root",
            "sideChat": true,
        }});
        side["deletedAt"] = more;
        thread(id, side)
    };
    let fork = json!({ "lineage": {
        "parentThreadId": "root", "relationshipToParent": "fork", "rootThreadId": "root",
    }});
    let mut build = Build::default().threads([
        thread("root", json!({})),
        side("side", json!(null)),
        side("gone", json!("1970-01-01T00:00:00.000Z")),
        thread("fork", fork),
        // Named so that neither the names nor the records have the order.
        delegated("z-task", "root"),
        delegated("a-task", "z-task"),
        delegated("of-side", "side"),
    ]);
    let root = build
        .reads
        .threads
        .get_mut(&id::<ThreadId>("root"))
        .expect("root");
    root.context_transfers = ["side", "gone", "fork", "side", "missing"]
        .map(|to| transfer("root", to))
        .into();
    build
}

#[tokio::test]
async fn archive_and_delete_hold_the_threads_they_take_along() {
    let (log, permits) = (Log::default(), Arc::new(Semaphore::new(0)));
    let slow = {
        let (log, permits) = (log.clone(), permits.clone());
        handler(move |cx, command| {
            let ids: Vec<_> = cx.cascade.iter().map(ToString::to_string).collect();
            log.add(format!("{} {}", command.command_id(), ids.join(" ")));
            emit(cx, command);
            let permits = permits.clone();
            Box::pin(async move {
                permits.acquire().await.expect("open").forget();
                Ok(())
            })
        })
    };
    let pin = emits(&log);
    let server = family().with(move |app| {
        for kind in ["thread.archive", "thread.unarchive", "thread.delete"] {
            app.command(kind, slow.clone());
        }
        app.command("thread.unpin", pin.clone());
    });
    let whole = ["side", "z-task", "of-side", "a-task"];
    let cases = [
        ("thread.archive", &whole[..1]),
        ("thread.unarchive", &whole[..1]),
        ("thread.delete", &whole[..]),
    ];
    for (kind, taken) in cases {
        // A command that runs on the last of them is waited for.
        let last = taken.last().expect("one");
        let busy = server.dispatcher().lock_thread(&id(last)).await;
        let cascade = server.spawn(simple(kind, kind, "root")).await;
        let decided = format!("{kind} {}", taken.join(" "));
        assert_eq!(log.count(&decided), 0);
        drop(busy);
        log.wait_for(&decided).await;

        let mut waiting = Vec::new();
        for thread in ["root", "side", "z-task", "of-side", "a-task", "fork"] {
            let name = format!("{kind}-{thread}");
            let task = server.spawn(simple("thread.unpin", &name, thread)).await;
            let held = thread == "root" || taken.contains(&thread);
            assert_eq!(log.count(&format!("decide {name}")), usize::from(!held));
            waiting.push(task);
        }
        permits.add_permits(1);
        cascade.await.expect("runs").expect("accepted");
        for task in waiting {
            task.await.expect("runs").expect("accepted");
        }
    }
}

#[tokio::test]
async fn cascades_and_messages_in_one_family_do_not_block_each_other() {
    let step = handler(|cx, command| {
        Box::pin(async move {
            tokio::task::yield_now().await;
            emit(cx, command);
            Ok(())
        })
    });
    let server = family().with(move |app| {
        for kind in ["thread.archive", "thread.delete", "message.dispatch"] {
            app.command(kind, step.clone());
        }
    });
    let mut tasks = Vec::new();
    for round in 0..5 {
        for thread in ["a-task", "of-side", "root", "z-task", "side"] {
            let name = |what: &str| format!("{what}-{thread}-{round}");
            for command in [
                message(&name("message"), thread, json!({})),
                simple("thread.delete", &name("delete"), thread),
                archive(&name("archive"), thread),
            ] {
                let dispatcher = server.dispatcher();
                tasks.push(tokio::spawn(async move {
                    let options = DispatchOptions::default();
                    dispatcher.dispatch(command, options).await
                }));
            }
        }
    }
    for _ in 0..1_000 {
        settle().await;
        if tasks.iter().all(|task| task.is_finished()) {
            break;
        }
    }
    for task in tasks {
        assert!(task.is_finished(), "a command waits for ever");
        task.await.expect("runs").expect("accepted");
    }
}

struct Queue(Log);

#[async_trait]
impl QueueControl for Queue {
    async fn start_next(&self, _lock: &ThreadGuard) -> Result<bool, DispatchError> {
        unreachable!("the engine gives options")
    }
    async fn start_next_with(
        &self,
        lock: &ThreadGuard,
        options: StartNext,
    ) -> Result<bool, DispatchError> {
        let how = match options {
            StartNext {
                user_started: true,
                queued_run_id: Some(run),
                ..
            } => format!("user {run}"),
            StartNext {
                user_started: true, ..
            } => "user".into(),
            StartNext {
                latest_run_ended: true,
                ..
            } => "ended".into(),
            _ => "plain".into(),
        };
        self.0.add(format!("start {} {how}", lock.thread_id()));
        Ok(true)
    }
    async fn requeue_all_unread_steers(&self, _lock: &ThreadGuard) -> Result<(), DispatchError> {
        self.0.add("requeue");
        Ok(())
    }
}

#[tokio::test]
async fn the_queue_moves_before_a_message_and_after_a_resume() {
    let log = Log::default();
    let (handler, queue) = (emits(&log), Arc::new(Queue(log.clone())));
    let server = Build::default()
        .threads([thread("t", json!({}))])
        .with(move |app| {
            app.provides::<dyn QueueControl>(queue.clone());
            for kind in [
                "message.dispatch",
                "queue.resume",
                "queued-run.start",
                "thread.pull-request.watch",
            ] {
                app.command(kind, handler.clone());
            }
        });
    let mut from = 0;
    let mut after = |log: &Log| {
        let new = log.all().split_off(from);
        from += new.len();
        new
    };
    let send = async |command| {
        server.dispatch(command).await.expect("accepted");
    };
    send(message("m1", "t", json!({}))).await;
    assert_eq!(after(&log), ["requeue", "start t ended", "decide m1"]);
    let steer = json!({ "dispatchMode": { "type": "steer_active", "targetRunId": "r" } });
    send(message("m2", "t", steer)).await;
    assert_eq!(after(&log), ["decide m2"]);
    send(message(
        "m3",
        "t",
        json!({ "restartContinuationOfRunId": "r" }),
    ))
    .await;
    assert_eq!(after(&log), ["decide m3"]);
    send(message("m4", "t", json!({ "steerFollowUpOfRunId": "r" }))).await;
    assert_eq!(after(&log), ["decide m4", "start t ended"]);
    send(simple("queue.resume", "q", "t")).await;
    assert_eq!(after(&log), ["decide q", "start t user"]);
    // A repeated resume starts the queue again: the first try may have failed.
    send(simple("queue.resume", "q", "t")).await;
    assert_eq!(after(&log), ["start t user"]);
    let start =
        json!({ "type": "queued-run.start", "commandId": "s", "threadId": "t", "runId": "r" });
    send(command(start)).await;
    assert_eq!(after(&log), ["decide s", "start t user r"]);
}

/// Sending an unread message again happens while its thread is locked, also
/// before the message whose dispatch holds the lock.
#[tokio::test]
async fn a_command_runs_under_a_lock_its_caller_holds() {
    let log = Log::default();
    let (handler, queue) = (emits(&log), Arc::new(Queue(log.clone())));
    let server = Build::default()
        .threads([thread("t", json!({})), thread("other", json!({}))])
        .with(move |app| {
            app.provides::<dyn QueueControl>(queue.clone());
            app.command("message.dispatch", handler.clone());
        });
    let dispatcher = server.dispatcher();
    let lock = dispatcher.lock_thread(&"t".parse_id()).await;
    let waiting = server.spawn(message("later", "t", json!({}))).await;
    let again = json!({
        "steerFollowUpOfRunId": "r", "steerFollowUpAfterRunOrdinal": 1,
        "dispatchMode": { "type": "queue_after_active" },
    });
    let sent = dispatcher.dispatch_held(&lock, message("again", "t", again.clone()));
    assert_eq!(sent.await.expect("accepted").events.len(), 1);
    // The place of the message is known, so the queue may go on.
    let own = log.all();
    assert_eq!(own.last().expect("ran"), "start t ended");
    assert_eq!(log.count("decide again"), 1);
    assert_eq!(log.count("decide later"), 0);

    let sent = dispatcher.dispatch_held(&lock, message("wrong", "other", again));
    let error = sent.await.expect_err("another thread's lock");
    assert_eq!(reason(&error), "the lock of thread t is held");
    drop(lock);
    waiting.await.expect("runs").expect("accepted");
    assert_eq!(log.count("decide later"), 1);
}

/// Waits before the locks for a command of the same thread.
struct Early(Log, Arc<Semaphore>);

#[async_trait]
impl CommandHandler for Early {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        self.0.add(format!("decide {}", command.command_id()));
        emit(cx, command);
        Ok(())
    }
    async fn before_locks(
        &self,
        _reads: &dyn Reads,
        command: &Command,
        _place: &mut Place,
    ) -> Result<(), DispatchError> {
        self.0.add(format!("before {}", command.command_id()));
        match command.command_id().as_str() {
            "slow" => self.1.acquire().await.expect("open").forget(),
            "refused" => return Err(DispatchError::rejected(command, "not now")),
            _ => {}
        }
        Ok(())
    }
}

#[tokio::test]
async fn what_waits_before_the_locks_does_not_hold_the_thread() {
    let (log, sink) = (Log::default(), FakeSink::default());
    let permits = Arc::new(Semaphore::new(0));
    let handler = Arc::new(Early(log.clone(), permits.clone()));
    let server = Build::sink(sink.clone()).with(move |app| {
        app.command("thread.archive", handler.clone());
    });
    let slow = server.spawn(archive("slow", "t")).await;
    server
        .dispatch(archive("other", "t"))
        .await
        .expect("accepted");
    permits.add_permits(1);
    slow.await.expect("runs").expect("accepted");
    let refused = server.dispatch(archive("refused", "t")).await;
    assert_eq!(reason(&refused.expect_err("refused")), "not now");
    assert_eq!(
        log.all(),
        [
            "before slow",
            "before other",
            "decide other",
            "decide slow",
            "before refused",
        ]
    );
    let stored = sink.receipt(&"refused".parse_id()).await.expect("reads");
    assert!(stored.is_none(), "{stored:?}");
}
