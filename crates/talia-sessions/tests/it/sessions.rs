use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_util::FutureExt;
use serde_json::json;
use talia_contracts::OrchestrationV2ProviderSessionStatus as Status;
use talia_kernel::testing::Call;
use talia_kernel::*;
use talia_prims::Clock;
use talia_provider::failure::ProcessExited;
use talia_provider::*;
use talia_sessions::SessionsFeature;
use tokio_util::sync::CancellationToken;

use crate::support::*;

const S: &str = "session:1";
const P1: &str = "provider-thread:1";
const P2: &str = "provider-thread:2";

const MANUAL: ReleaseReason = ReleaseReason::ManualShutdown;

fn status_written(status: &str) -> String {
    format!("provider-session.updated session:1 {status}")
}

const ATTACHED: &str = "provider-session.attached session:1 ready";

/// Releases the session unless another turn than run 1 of the first thread is
/// using it.
async fn release_after_first_run(world: &World) -> bool {
    let own = OwnTurns {
        provider_thread_ids: vec![id(P1)],
        through_run_ordinal: 1,
    };
    let (manager, session) = (&world.manager, id(S));
    let released = manager.release_unless_busy(&session, MANUAL, None, own, None);
    released.await.unwrap()
}

/// `None` while nothing is there; the stream is still open then.
fn next(events: &mut AdapterEvents) -> Option<Option<Result<AdapterEvent, AdapterError>>> {
    events.recv().now_or_never()
}

fn assert_silent(events: &mut AdapterEvents) {
    let got = next(events);
    assert!(got.is_none(), "expected an open, silent stream: {got:?}");
}

/// A question the agent asks outside of any turn.
fn question() -> AdapterEvent {
    let request = json!({
        "id": "request:1", "nodeId": "node:1", "providerTurnId": null, "nativeRequestRef": null,
        "kind": "command", "status": "pending",
        "responseCapability": { "type": "live", "providerSessionId": S },
        "createdAt": "1970-01-01T00:00:00.000Z", "resolvedAt": null,
    });
    AdapterEvent::RuntimeRequestUpdated {
        thread: Some(id("thread:1")),
        request: Box::new(serde_json::from_value(request).expect("a request")),
    }
}

#[tokio::test]
async fn two_threads_use_one_process() {
    let world = World::new();
    let first = world.open("thread:1", S).await;
    let second = world.open("thread:2", S).await;
    assert_eq!(world.agents(), 1);
    let (mut one, mut two) = (world.events(S).await, world.events(S).await);

    first.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    second.start_turn(turn("thread:2", P2, 1)).await.unwrap();
    world.agent(0).emit(terminal(P1, 1)).await;
    // Both see every event and pick their own.
    assert_eq!(one.recv().await.unwrap().unwrap(), terminal(P1, 1));
    assert_eq!(two.recv().await.unwrap().unwrap(), terminal(P1, 1));

    // The first thread is done; the other's turn keeps the process.
    let release = || release_after_first_run(&world);
    assert!(!release().await);
    assert!(world.is_live(S).await);
    world.agent(0).emit(terminal(P2, 1)).await;
    world.settle().await;
    assert!(release().await);
    assert_eq!(world.agent(0).closes(), 1);
}

/// A run asks the session it was given, so the answer has to come through what
/// the manager puts around the agent's.
#[tokio::test]
async fn a_run_learns_whether_the_agents_login_is_still_current() {
    let world = World::new();
    world.adapter.behaviour.lock().unwrap().login = Some(("a@example.com", "work"));
    let session = world.open("thread:1", S).await;

    assert_eq!(session.is_usage_login_current(None), Some(true));
    let same = Some(("a@example.com", "work"));
    assert_eq!(session.is_usage_login_current(same), Some(true));
    let other = Some(("b@example.com", "work"));
    assert_eq!(session.is_usage_login_current(other), Some(false));
}

/// A method with a default that the wrapper leaves out answers for the agent.
#[test]
fn the_managers_session_passes_every_method_on() {
    let left_out = talia_provider_methods()
        .into_iter()
        // A forced close releases the session as `close` does; the other is a
        // helper of the default bodies.
        .filter(|name| !["force_close", "unsupported"].contains(name))
        .filter(|name| !include_str!("../../src/exposed.rs").contains(&format!("fn {name}(")))
        .collect::<Vec<_>>();
    assert_eq!(left_out, [""; 0]);
}

fn talia_provider_methods() -> Vec<&'static str> {
    let source = include_str!("../../../talia-provider/src/session.rs");
    let (_, rest) = source
        .split_once("pub trait SessionRuntime")
        .expect("the trait");
    let (body, _) = rest.split_once("\n}\n").expect("its end");
    let methods: Vec<_> = body
        .lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter_map(|line| {
            line.strip_prefix("async ")
                .unwrap_or(line)
                .strip_prefix("fn ")
        })
        .filter_map(|line| line.split(['(', '<']).next())
        .collect();
    assert!(methods.len() > 40, "{methods:?}");
    methods
}

/// `backgroundCompactionEnabled` reaches the session, as upstream's session
/// manager hands it to the adapter: off unless the person switched it on.
#[tokio::test]
async fn codex_is_told_to_compact_in_the_background_when_the_setting_is_on() {
    for (settings, expected) in [
        (None, false),
        (Some(json!({})), false),
        (Some(json!({"backgroundCompactionEnabled": true})), true),
    ] {
        let world = match settings {
            Some(settings) => World::with_settings(settings),
            None => World::new(),
        };
        world.open("thread:1", S).await;
        let opened = world.adapter.opened.lock().unwrap();
        assert_eq!(opened[0].background_compaction, expected);
    }
}

#[tokio::test]
async fn a_copy_compacted_in_the_background_keeps_the_process() {
    let world = World::new();
    let thread = provider_thread(P1, "thread:1", S);
    world
        .store
        .seed(event("thread:1", "provider-thread.updated", &thread));
    let session = world.open("thread:1", S).await;
    let prepared = session.prepare_compaction(&thread, &selection()).await;
    let prepared = prepared.unwrap().unwrap();
    world.clock.advance(Duration::from_secs(60 * 60)).await;
    assert_eq!(world.agent(0).closes(), 0);
    session.discard_prepared_compaction(&prepared).await;
    world.clock.advance(Duration::from_secs(60 * 60)).await;
    assert_eq!(world.agent(0).closes(), 1);
}

/// A copy that is neither applied nor discarded holds it only for so long.
#[tokio::test]
async fn a_copy_nobody_takes_holds_its_process_for_four_hours() {
    let world = World::new();
    let thread = provider_thread(P1, "thread:1", S);
    world
        .store
        .seed(event("thread:1", "provider-thread.updated", &thread));
    let session = world.open("thread:1", S).await;
    let prepared = session.prepare_compaction(&thread, &selection()).await;
    assert!(prepared.unwrap().is_some());
    world.clock.advance(Duration::from_secs(3 * 60 * 60)).await;
    assert_eq!(world.agent(0).closes(), 0);
    world.clock.advance(Duration::from_secs(2 * 60 * 60)).await;
    assert_eq!(world.agent(0).closes(), 1);
}

#[tokio::test]
async fn a_held_turn_keeps_the_session() {
    let world = World::new();
    world.open("thread:1", S).await;
    let hold = world.manager.hold_for_turn(&id(S), &id(P1), 2).await;
    let release = || release_after_first_run(&world);
    assert!(!release().await);
    drop(hold);
    assert!(release().await);
}

#[tokio::test]
async fn a_refused_turn_does_not_keep_the_session() {
    let world = World::new();
    world.behave(|behaviour| behaviour.refuse_turns = true);
    let session = world.open("thread:1", S).await;
    assert!(session.start_turn(turn("thread:1", P1, 2)).await.is_err());
    assert!(release_after_first_run(&world).await);
}

#[tokio::test]
async fn a_thread_is_loaded_once() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    let resume = |mode: &str| {
        let mut policy = policy();
        policy.interaction_mode = serde_json::from_value(json!(mode)).unwrap();
        ResumeThread {
            provider_thread: provider_thread(P1, "thread:1", S),
            thread_id: None,
            model_selection: Some(selection()),
            runtime_policy: Some(policy),
            imported_native_session: false,
            restart_continuation_run: None,
        }
    };
    let loads = || world.agent(0).fake.calls().len();
    session.resume_thread(resume("default")).await.unwrap();
    session.resume_thread(resume("default")).await.unwrap();
    assert_eq!(loads(), 1);
    session.resume_thread(resume("plan")).await.unwrap();
    assert_eq!(loads(), 2);

    // The agent lost the thread.
    let mut lost = provider_thread(P1, "thread:1", S);
    lost.status = serde_json::from_value(json!("error")).unwrap();
    let lost = AdapterEvent::ThreadUpdated {
        thread: Box::new(lost),
        pending_background_work: None,
        session_scoped: false,
        retained_native_turn_ids: None,
    };
    world.agent(0).emit(lost).await;
    world.settle().await;
    session.resume_thread(resume("plan")).await.unwrap();
    assert_eq!(loads(), 3);

    let forget = async |native: &str| {
        let (session, thread) = (id(S), id("thread:1"));
        let native = provider_thread(native, "thread:1", S);
        let manager = &world.manager;
        manager
            .forget_loaded_thread(&session, &thread, &native)
            .await;
        world.open("thread:1", S).await
    };
    let session = forget(P2).await;
    session.resume_thread(resume("plan")).await.unwrap();
    assert_eq!(loads(), 3, "another native thread was meant");
    let session = forget(P1).await;
    session.resume_thread(resume("plan")).await.unwrap();
    assert_eq!(loads(), 4);
}

/// The run that starts next is stored by whoever loads the thread. An older
/// "idle" of the agent stored after that would stay in the thread.
#[tokio::test]
async fn a_thread_is_loaded_once_what_the_agent_found_there_is_stored() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    world.settle().await;
    let storing = CancellationToken::new();
    *locked(&world.session_events.1) = Some(storing.clone());
    for _ in 0..2 {
        let found = AdapterEvent::ThreadUpdated {
            thread: Box::new(provider_thread(P1, "thread:1", S)),
            pending_background_work: Some(true),
            session_scoped: true,
            retained_native_turn_ids: None,
        };
        world.agent(0).emit(found).await;
    }
    let resumed = tokio::spawn(async move {
        let resume = ResumeThread {
            provider_thread: provider_thread(P1, "thread:1", S),
            thread_id: None,
            model_selection: Some(selection()),
            runtime_policy: Some(policy()),
            imported_native_session: false,
            restart_continuation_run: None,
        };
        session.resume_thread(resume).await.unwrap();
    });
    world.settle().await;
    assert!(!resumed.is_finished());
    storing.cancel();
    resumed.await.unwrap();
    assert_eq!(locked(&world.session_events.0).len(), 2);
}

/// The same of a thread that is copied, and of what the session says of itself.
#[tokio::test]
async fn a_thread_is_copied_once_what_the_agent_reported_is_stored() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    world.settle().await;
    let agent = world.agent(0);
    let mut running = agent.provider_session().clone();
    running.status = Status::Running;
    let running = AdapterEvent::SessionUpdated(Box::new(running));
    agent.emit(running).await;
    let copy = ForkThread {
        source: provider_thread(P1, "thread:1", S),
        source_turns: Vec::new(),
        turn: None,
        message: None,
        target_thread: id("thread:1"),
        owner_node: None,
        model_selection: Some(selection()),
        runtime_policy: Some(policy()),
    };
    session.fork_thread(copy).await.unwrap();
    assert_eq!(
        world.store.written(),
        [ATTACHED, &status_written("running")]
    );
}

/// Codex takes the effort with each turn. Anything else about the model loads
/// the thread again.
#[tokio::test]
async fn another_effort_does_not_load_a_codex_thread_again() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    let resume = |chosen: serde_json::Value| ResumeThread {
        provider_thread: provider_thread(P1, "thread:1", S),
        thread_id: None,
        model_selection: Some(parsed(chosen)),
        runtime_policy: Some(policy()),
        imported_native_session: false,
        restart_continuation_run: None,
    };
    let with = |model: &str, options: serde_json::Value| {
        resume(json!({ "instanceId": "codex", "model": model, "options": options }))
    };
    let loads = || world.agent(0).fake.calls().len();
    let effort = |value: &str| json!([{ "id": "reasoningEffort", "value": value }]);
    let chosen = resume(json!({ "instanceId": "codex", "model": "gpt-5.4" }));
    session.resume_thread(chosen).await.unwrap();
    for value in ["medium", "high"] {
        let chosen = with("gpt-5.4", effort(value));
        session.resume_thread(chosen).await.unwrap();
    }
    assert_eq!(loads(), 1);
    let tier = json!([{ "id": "serviceTier", "value": "priority" }]);
    session.resume_thread(with("gpt-5.4", tier)).await.unwrap();
    assert_eq!(loads(), 2);
    let other = with("gpt-5.4-mini", effort("high"));
    session.resume_thread(other).await.unwrap();
    assert_eq!(loads(), 3);
}

#[tokio::test]
async fn an_id_opens_once_and_others_beside_it() {
    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.open_gate = Some(gate.clone()));
    let mut first = std::pin::pin!(world.manager.open(opening("thread:1", S)));
    let mut again = std::pin::pin!(world.manager.open(opening("thread:1", S)));
    let mut other = std::pin::pin!(world.manager.open(opening("thread:2", "session:other")));
    for opening in [&mut first, &mut again, &mut other] {
        assert!(opening.as_mut().now_or_never().is_none());
    }
    world.settle().await;
    gate.cancel();
    let (first, again, other) = tokio::join!(first, again, other);
    assert!(first.is_ok() && again.is_ok() && other.is_ok());
    assert_eq!(world.agents(), 2);
}

#[tokio::test]
async fn a_missing_folder_is_not_opened() {
    let world = World::new();
    let folder = tempfile::tempdir().unwrap();
    let mut input = opening("thread:1", S);
    let missing = folder.path().join("gone").display().to_string();
    input.runtime_policy.cwd = Some(missing.clone());
    let error = world.manager.open(input).await.err().unwrap();
    assert!(matches!(error, SessionError::WorkspaceMissing(_)));
    assert_eq!(
        error.to_string(),
        format!("This thread's workspace folder no longer exists or is not a directory: {missing}")
    );
    assert_eq!(world.agents(), 0);
}

#[tokio::test]
async fn a_thread_deleted_while_its_session_opens_gets_none() {
    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.open_gate = Some(gate.clone()));
    let opening = world.manager.open(opening("thread:1", S));
    let delete = async {
        world.settle().await;
        let mut deleted = thread("thread:1");
        deleted.deleted_at = Some(deleted.created_at);
        world
            .store
            .seed(event("thread:1", "thread.deleted", &deleted));
        gate.cancel();
    };
    let (opened, ()) = tokio::join!(opening, delete);
    assert!(opened.is_err());
    assert!(world.agent(0).closed.load(Ordering::Relaxed));
    assert!(!world.is_live(S).await);
}

#[tokio::test]
async fn an_open_nobody_waits_for_undoes_itself() {
    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.open_gate = Some(gate.clone()));
    let mut opening_it = Box::pin(world.manager.open(opening("thread:1", S)));
    assert!((&mut opening_it).now_or_never().is_none());
    world.settle().await;
    drop(opening_it);
    world.settle().await;
    gate.cancel();
    world.settle().await;
    assert_eq!(world.agents(), 0);

    // The id is free again.
    world.open("thread:1", S).await;
    assert_eq!(world.store.written(), [ATTACHED]);
}

#[tokio::test]
async fn an_open_given_up_while_it_is_stored_ends_the_process() {
    let world = World::new();
    // Attaching waits for the thread's lock.
    let lock = world.commands.lock_thread(&id("thread:1")).await;
    let mut opening_it = Box::pin(world.manager.open(opening("thread:1", S)));
    assert!((&mut opening_it).now_or_never().is_none());
    world.settle().await;
    assert_eq!(world.agents(), 1);
    drop(opening_it);
    world.settle().await;
    assert!(world.agent(0).closed.load(Ordering::Relaxed));
    assert!(!world.is_live(S).await);
    drop(lock);
    world.open("thread:1", S).await;
    assert_eq!(world.agents(), 2);
}

/// The words a person reads about a session that did not open.
fn told(error: SessionError) -> String {
    let SessionError::Adapter(AdapterError::OpenSession {
        cause: Some(cause), ..
    }) = error
    else {
        panic!("another error: {error:?}");
    };
    cause.to_string()
}

#[tokio::test]
async fn no_session_opens_while_its_sign_in_changes() {
    let world = World::new();
    world.sign_ins.changing.store(true, Ordering::Relaxed);
    let refused = world.manager.open(opening("thread:1", S)).await;
    assert_eq!(told(refused.err().unwrap()), "Signing in.");
    assert!(locked(&world.adapter.opened).is_empty());

    // The id is free again.
    world.sign_ins.changing.store(false, Ordering::Relaxed);
    world.open("thread:1", S).await;
}

#[tokio::test]
async fn a_sign_in_that_begins_ends_what_is_opening() {
    // While the agent starts.
    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.open_gate = Some(gate.clone()));
    let change = async {
        world.settle().await;
        world.sign_ins.access.cancel();
    };
    let opening_it = world.manager.open(opening("thread:1", S));
    let (opened, ()) = tokio::join!(opening_it, change);
    let detail = "Provider sign-in is changing. Try again after it finishes.";
    assert_eq!(told(opened.err().unwrap()), detail);
    gate.cancel();
    world.settle().await;
    assert_eq!(world.agents(), 0);

    // While it is stored, which waits for the thread's lock.
    let world = World::new();
    let lock = world.commands.lock_thread(&id("thread:1")).await;
    let change = async {
        world.settle().await;
        assert_eq!(world.agents(), 1);
        world.sign_ins.access.cancel();
    };
    let opening_it = world.manager.open(opening("thread:1", S));
    let (opened, ()) = tokio::join!(opening_it, change);
    assert!(opened.is_err());
    assert!(world.agent(0).closed.load(Ordering::Relaxed));
    drop(lock);
    assert!(!world.is_live(S).await);
}

#[tokio::test]
async fn a_process_that_dies_fails_the_run_that_waits() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    // The run waits for the next event while the process goes.
    let waiting = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(event) = events.recv().await {
            let failed = event.is_err();
            seen.push(event);
            if failed {
                break;
            }
        }
        seen
    });
    world.settle().await;
    world
        .agent(0)
        .emit(AdapterEvent::BackgroundWorkUpdated {
            turn: id("turn:1"),
            pending: true,
        })
        .await;
    world.agent(0).die();
    let mut seen = waiting.await.unwrap();
    let last = seen.pop().unwrap().unwrap_err();
    assert_eq!(seen.len(), 1, "what the agent still said comes first");
    let AdapterError::EventStream { cause, .. } = last else {
        panic!("another error: {last:?}");
    };
    assert_eq!(
        cause.unwrap().to_string(),
        "Provider event stream ended unexpectedly."
    );
    world.settle().await;
    assert!(!world.is_live(S).await);
    assert_eq!(world.agent(0).closes(), 1);
    assert_eq!(world.store.written(), [ATTACHED, &status_written("error")]);

    // Whoever still holds the dead session is told, and a new one opens.
    let late = session.start_turn(turn("thread:1", P1, 2)).await;
    assert!(matches!(late, Err(AdapterError::TurnStart { .. })));
    world.open("thread:1", S).await;
    assert_eq!(world.agents(), 2);
}

#[tokio::test]
async fn the_banner_says_how_the_agents_process_ended_and_nothing_it_wrote() {
    let world = World::new();
    world.open("thread:1", S).await;
    let exited = ProcessExited {
        code: Some(1),
        signal: None,
        stderr: Some("Bearer abc123 of a private project".to_owned()),
    };
    let died = AdapterError::EventStream {
        driver: id("codex"),
        session: id(S),
        detached_thread: None,
        raised_by_server: false,
        cause: Some(cause(exited)),
    };
    world.agent(0).fail(died).await;
    world.settle().await;
    let events = world.store.log.events();
    let banner = events.iter().rev().find_map(|stored| {
        let payload = stored.event.body.payload_json().expect("a payload");
        payload["lastError"].as_str().map(str::to_owned)
    });
    assert_eq!(
        banner.as_deref(),
        Some(
            "The provider event stream closed unexpectedly: the provider process exited with \
             code 1. Check the server logs for the provider's output, then retry the turn."
        )
    );
}

#[tokio::test]
async fn a_stop_that_gets_no_answer_ends() {
    let world = World::new();
    world.behave(|behaviour| behaviour.interrupt_gate = Some(CancellationToken::new()));
    let session = world.open("thread:1", S).await;
    let stop = session.interrupt_turn(InterruptTurn {
        provider_thread: provider_thread(P1, "thread:1", S),
        provider_turn_id: id("turn:1"),
        request_runtime_restart: true,
    });
    let (stopped, ()) = tokio::join!(stop, world.clock.advance(Duration::from_secs(15)));
    assert_eq!(
        stopped.unwrap_err().to_string(),
        "The codex provider did not confirm stopping turn turn:1 within 15000 ms."
    );
}

#[tokio::test]
async fn an_agent_that_stops_ends_its_streams_without_an_error() {
    let world = World::new();
    world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    let agent = world.agent(0);
    let mut stopped = agent.provider_session().clone();
    stopped.status = Status::Stopped;
    agent.emit(terminal(P1, 1)).await;
    agent
        .emit(AdapterEvent::SessionUpdated(Box::new(stopped)))
        .await;
    agent.die();
    assert_eq!(events.recv().await.unwrap().unwrap(), terminal(P1, 1));
    assert!(events.recv().await.unwrap().is_ok());
    assert!(events.recv().await.is_none());
    world.settle().await;
    assert!(!world.is_live(S).await);
}

#[tokio::test]
async fn a_release_while_a_turn_runs_fails_its_stream() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    world.release(S, MANUAL).await;
    let Some(Err(AdapterError::EventStream {
        raised_by_server,
        cause,
        ..
    })) = events.recv().await
    else {
        panic!("the stream did not fail");
    };
    assert!(raised_by_server);
    assert_eq!(
        cause.unwrap().to_string(),
        "Provider session released: manual_shutdown."
    );
    let missing = world.manager.turn_events(&id(S), &[]).await;
    assert!(missing.is_err());
}

#[tokio::test]
async fn what_an_agent_says_after_a_release_changes_nothing() {
    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.close_gate = Some(gate.clone()));
    world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    let agent = world.agent(0);
    let release = world.release(S, MANUAL);
    let late = async {
        world.settle().await;
        let failed = next(&mut events).unwrap().unwrap();
        assert!(failed.is_err());
        agent.emit(terminal(P1, 1)).await;
        agent.emit(question()).await;
        let mut running = agent.provider_session().clone();
        running.status = Status::Running;
        let running = AdapterEvent::SessionUpdated(Box::new(running));
        agent.emit(running).await;
        // The first error ends the pump. What comes after it is read all the same and thrown away:
        // the queue has no limit and would grow until the agent has closed.
        let died = |cause: Cause| AdapterError::EventStream {
            driver: id("codex"),
            session: id(S),
            detached_thread: None,
            raised_by_server: false,
            cause: Some(cause),
        };
        agent.fail(died(cause("the first"))).await;
        world.settle().await;
        let second = cause("the second");
        let unread = Arc::downgrade(&second);
        agent.fail(died(second)).await;
        world.settle().await;
        assert!(unread.upgrade().is_none(), "nobody reads it");
        assert!(!agent.closed.load(Ordering::Relaxed));
        gate.cancel();
    };
    tokio::join!(release, late);
    assert!(events.recv().await.is_none());
    assert!(locked(&world.session_events.0).is_empty());
    assert_eq!(
        world.store.written(),
        [ATTACHED, &status_written("stopped")]
    );
}

#[tokio::test]
async fn work_lost_with_a_process_is_noted_after_a_release_too() {
    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.close_gate = Some(gate.clone()));
    world.store.seed(event(
        "thread:1",
        "run.created",
        &json!({
            "id": "run:1", "threadId": "thread:1", "ordinal": 1, "providerInstanceId": "codex",
            "modelSelection": selection(), "providerThreadId": P1, "userMessageId": "message:1",
            "rootNodeId": "node:1", "activeAttemptId": "attempt:1", "status": "running",
            "requestedAt": "1970-01-01T00:00:00.000Z", "startedAt": "1970-01-01T00:00:00.000Z",
            "completedAt": null, "checkpointId": null, "contextHandoffId": null,
        }),
    ));
    world.open("thread:1", S).await;
    let agent = world.agent(0);
    let release = world.release(S, MANUAL);
    let late = async {
        world.settle().await;
        let task =
            json!([{ "taskId": "task", "taskType": "local_bash", "description": "npm run dev" }]);
        let lost = AdapterEvent::BackgroundWorkLost {
            thread: id("thread:1"),
            provider_thread: id(P1),
            tasks: serde_json::from_value(task).unwrap(),
        };
        agent.emit(lost).await;
        world.settle().await;
        gate.cancel();
    };
    tokio::join!(release, late);
    world.settle().await;
    assert_eq!(
        world.store.effects().len(),
        1,
        "the run is woken: {:?}",
        world.store.written()
    );
}

#[tokio::test]
async fn questions_outside_a_turn_are_stored_by_the_session() {
    let world = World::new();
    world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    world.agent(0).emit(question()).await;
    world.settle().await;
    assert_eq!(locked(&world.session_events.0).len(), 1);
    assert_silent(&mut events);
}

#[tokio::test]
async fn a_process_that_does_not_close_holds_nobody_up() {
    let world = World::new();
    world.behave(|behaviour| behaviour.close_gate = Some(CancellationToken::new()));
    world.open("thread:1", S).await;
    let release = world.release(S, MANUAL);
    let time = async {
        world.clock.advance(Duration::from_secs(29)).await;
        assert_eq!(world.store.written(), [ATTACHED]);
        // The id is free as soon as the release began.
        world.open("thread:1", S).await;
        world.clock.advance(Duration::from_secs(1)).await;
    };
    tokio::join!(release, time);
    // The old process does not report its end over the new one.
    assert_eq!(world.store.written(), [ATTACHED, ATTACHED]);
    assert!(world.is_live(S).await);
}

#[tokio::test]
async fn the_end_of_a_session_is_written_again_until_it_is_stored() {
    let world = World::new();
    world.open("thread:1", S).await;
    world.store.fail_when(Some(|_| true));
    let failed = world.manager.release(&id(S), MANUAL, None).await;
    assert_eq!(
        failed.unwrap_err().to_string(),
        "Failed to release provider session session:1."
    );
    let failures = || world.store.failures.load(Ordering::Relaxed);
    for (seconds, expected) in [(1, 2), (1, 3), (2, 4), (4, 5)] {
        world.clock.advance(Duration::from_secs(seconds)).await;
        assert_eq!(failures(), expected, "after {seconds} s");
    }
    world.store.fail_when(None);
    world.clock.advance(Duration::from_secs(8)).await;
    assert_eq!(
        world.store.written(),
        [ATTACHED, &status_written("stopped")]
    );
    world.clock.advance(Duration::from_secs(600)).await;
    assert_eq!(world.store.written().len(), 2);
}

#[tokio::test]
async fn a_late_end_does_not_cover_a_session_opened_since() {
    let world = World::new();
    world.open("thread:1", S).await;
    world.store.fail_when(Some(|_| true));
    assert!(world.manager.release(&id(S), MANUAL, None).await.is_err());
    world.store.fail_when(None);
    world.open("thread:1", S).await;
    world.clock.advance(Duration::from_secs(60)).await;
    assert_eq!(world.store.written(), [ATTACHED, ATTACHED]);
}

#[tokio::test]
async fn a_shutdown_leaves_the_runs_as_they_are() {
    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.close_gate = Some(gate.clone()));
    let session = world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    let agent = world.agent(0);
    let dying = async {
        world.settle().await;
        // What an agent reports because it was told to stop is not the turn's end.
        agent.emit(terminal(P1, 1)).await;
        agent.emit(question()).await;
        agent.die();
        world.settle().await;
        gate.cancel();
    };
    tokio::join!(world.manager.shutdown(), dying);
    assert!(agent.closed.load(Ordering::Relaxed));
    world.settle().await;
    assert_silent(&mut events);
    assert!(locked(&world.session_events.0).is_empty());
    assert_eq!(
        world.store.written(),
        [ATTACHED, &status_written("stopped")]
    );
    let late = world.manager.open(opening("thread:1", S)).await;
    assert!(late.is_err());
    assert_eq!(world.agents(), 1);
}

#[tokio::test]
async fn a_shutdown_drops_what_a_slow_run_has_not_read() {
    let world = World::new();
    world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    for ordinal in 1..=5 {
        world.agent(0).emit(terminal(P1, ordinal)).await;
    }
    world.settle().await;
    world.manager.shutdown().await;
    // One event was already on its way to the reader.
    assert_eq!(events.recv().await.unwrap().unwrap(), terminal(P1, 1));
    world.settle().await;
    assert_silent(&mut events);
}

#[tokio::test]
async fn a_shutdown_stops_an_open_and_waits_for_it() {
    let world = World::new();
    let lock = world.commands.lock_thread(&id("thread:1")).await;
    let opening = world.manager.open(opening("thread:1", S));
    let shutdown = async {
        world.settle().await;
        assert_eq!(world.agents(), 1);
        world.manager.shutdown().await;
        assert!(world.agent(0).closed.load(Ordering::Relaxed));
    };
    let (opened, ()) = tokio::join!(opening, shutdown);
    assert!(opened.is_err());
    drop(lock);

    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.open_gate = Some(gate));
    let opening = world.manager.open(crate::support::opening("thread:1", S));
    let shutdown = async {
        world.settle().await;
        world.manager.shutdown().await;
    };
    let (opened, ()) = tokio::join!(opening, shutdown);
    assert!(opened.is_err());
    assert_eq!(world.agents(), 0);
}

#[tokio::test]
async fn after_the_stop_signal_nothing_an_agent_says_counts() {
    let world = World::new();
    world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    world.manager.ignore_events();
    // The agents get the signal too, and die before the shutdown begins.
    world.agent(0).emit(terminal(P1, 1)).await;
    world.agent(0).die();
    world.settle().await;
    assert_silent(&mut events);
    assert!(world.is_live(S).await);
    world.manager.shutdown().await;
    assert_silent(&mut events);
    assert_eq!(
        world.store.written(),
        [ATTACHED, &status_written("stopped")]
    );
}

#[tokio::test]
async fn detaching_a_thread_stops_its_turn_and_keeps_the_others() {
    let world = World::new();
    world.open("thread:1", S).await;
    world.open("thread:2", S).await;
    let mut working = provider_thread(P1, "thread:1", S);
    working.status = serde_json::from_value(json!("active")).unwrap();
    world
        .store
        .seed(event("thread:1", "provider-thread.updated", &working));
    let running = json!({
        "id": "turn:1", "providerThreadId": P1, "nodeId": "node:1", "runAttemptId": "attempt:1",
        "nativeTurnRef": null, "ordinal": 1, "status": "running",
        "startedAt": "1970-01-01T00:00:00.000Z", "completedAt": null,
    });
    world
        .store
        .seed(event("thread:1", "provider-turn.updated", &running));
    let (session, thread) = (id(S), id("thread:1"));
    let detached = world.manager.detach(&session, &thread, None).await;
    detached.unwrap();
    let calls = world.agent(0).fake.calls();
    assert!(
        matches!(&calls[..], [Call::InterruptTurn(stop)] if stop.provider_turn_id.as_str() == "turn:1"),
        "{calls:?}"
    );
    assert!(world.is_live(S).await);

    // Nobody is left to use the process, but the next thread may come soon.
    let last = crate::support::id("thread:2");
    world.manager.detach(&session, &last, None).await.unwrap();
    assert!(world.is_live(S).await);
    world.clock.advance(Duration::from_secs(2 * 60)).await;
    assert!(!world.is_live(S).await);
    assert_eq!(world.agent(0).closes(), 1);
}

#[tokio::test]
async fn a_retry_that_goes_silent_is_stopped_and_fails_the_turn() {
    let world = World::new();
    world.store.seed(event(
        "thread:1",
        "provider-thread.updated",
        &provider_thread(P1, "thread:1", S),
    ));
    let session = world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    let started = session.start_turn(turn("thread:1", P1, 1)).await;
    started.unwrap();
    let retry = json!({
        "id": "item:retry", "threadId": "thread:1", "runId": "run:1", "nodeId": "node:1",
        "providerThreadId": P1, "providerTurnId": "turn:1", "nativeItemRef": null,
        "parentItemId": null, "ordinal": 3, "status": "running", "title": null,
        "startedAt": "1970-01-01T00:00:00.000Z", "completedAt": null,
        "updatedAt": "1970-01-01T00:00:00.000Z", "type": "error",
        "failure": { "class": "transport_error", "message": "Overloaded", "code": null, "retryable": true },
        "retry": { "attempt": 1, "maxRetries": 5, "retryDelayMs": 60000 },
    });
    let retry = AdapterEvent::TurnItemUpdated {
        item: Box::new(serde_json::from_value(retry).unwrap()),
        rate_limited: None,
        retry_model: None,
        session_scoped: false,
    };
    world.agent(0).emit(retry).await;
    assert!(events.recv().await.unwrap().is_ok());
    world.clock.advance(Duration::from_secs(16 * 60 - 1)).await;
    assert_eq!(world.agent(0).fake.calls().len(), 1);
    world.clock.advance(Duration::from_secs(1)).await;
    let calls = world.agent(0).fake.calls();
    assert!(matches!(&calls[1..], [Call::InterruptTurn(_)]), "{calls:?}");

    let AdapterEvent::TurnTerminal {
        provider_thread,
        turn,
        run_ordinal,
        disposition,
        ..
    } = terminal(P1, 1)
    else {
        unreachable!()
    };
    let interrupted = AdapterEvent::TurnTerminal {
        provider_thread,
        turn,
        run_ordinal,
        status: TerminalStatus::Interrupted { reason: None },
        disposition,
        prompt_dropped: true,
        retained_requests: None,
    };
    world.agent(0).emit(interrupted).await;
    let Some(Ok(AdapterEvent::TurnTerminal {
        status: TerminalStatus::Failed(failure),
        prompt_dropped: false,
        ..
    })) = events.recv().await
    else {
        panic!("the turn did not fail");
    };
    assert_eq!(failure.failure.message.to_string(), "Overloaded");
    assert_eq!(failure.failure.retryable, Some(false));
}

#[tokio::test]
async fn live_output_goes_past_the_run_and_ends_with_its_row() {
    let world = World::new();
    world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    let output = AdapterEvent::CommandOutput {
        thread: id("thread:1"),
        item: id("item:1"),
        chunk: "building".to_owned(),
        replace: false,
    };
    world.agent(0).emit(output).await;
    world.settle().await;
    assert_silent(&mut events);

    let row = |status: &str| {
        let item = json!({
            "id": "item:1", "threadId": "thread:1", "runId": null, "nodeId": null,
            "providerThreadId": P1, "providerTurnId": null, "nativeItemRef": null,
            "parentItemId": null, "ordinal": 3, "status": status, "title": null,
            "startedAt": "1970-01-01T00:00:00.000Z", "completedAt": null,
            "updatedAt": "1970-01-01T00:00:00.000Z", "type": "command_execution",
            "input": "make",
        });
        AdapterEvent::TurnItemUpdated {
            item: Box::new(serde_json::from_value(item).unwrap()),
            rate_limited: None,
            retry_model: None,
            session_scoped: false,
        }
    };
    world.agent(0).emit(row("running")).await;
    world.agent(0).emit(row("completed")).await;
    world.settle().await;
    assert_eq!(
        *locked(&world.command_output.0),
        ["append thread:1 item:1 building", "finish thread:1 item:1"]
    );
}

#[tokio::test]
async fn closing_the_exposed_session_releases_it() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    Arc::clone(&session).close().await;
    assert!(!world.is_live(S).await);
    assert_eq!(world.clock.now_millis(), 0);
    assert_eq!(
        world.store.written(),
        [ATTACHED, &status_written("stopped")]
    );
}

/// Upstream sends the interrupt on with these fields; the turn's end comes as
/// an event and the session goes on.
#[tokio::test]
async fn a_stop_reaches_the_agent_and_the_session_goes_on() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    let live = world.manager.get(&id(S)).await.unwrap();
    let stop = live.interrupt_turn(InterruptTurn {
        provider_thread: provider_thread(P1, "thread:1", S),
        provider_turn_id: id("turn:1"),
        request_runtime_restart: true,
    });
    stop.await.unwrap();
    let calls = world.agent(0).fake.calls();
    let Some(Call::InterruptTurn(sent)) = calls.last() else {
        panic!("{calls:?}");
    };
    assert!(sent.request_runtime_restart);
    assert_eq!(sent.provider_turn_id.as_str(), "turn:1");
    world.agent(0).emit(terminal(P1, 1)).await;
    assert_eq!(events.recv().await.unwrap().unwrap(), terminal(P1, 1));
    session.start_turn(turn("thread:1", P1, 2)).await.unwrap();
}

/// The settings of the new process come from what was stored of the old one.
#[tokio::test]
async fn a_conversation_goes_on_after_a_restart() {
    let world = World::new();
    world.open("thread:1", S).await;
    let old = world.agent(0).provider_session().clone();
    world.manager.shutdown().await;

    let world = World::on(Arc::clone(&world.store));
    let mut input = opening("thread:1", S);
    input.resume_from = Some(old.clone());
    input.initial_native_thread_id = Some("native".into());
    let session = world.manager.open(input).await.unwrap();
    let opened = locked(&world.adapter.opened).pop().unwrap();
    assert_eq!(opened.resume_from, Some(old));
    assert_eq!(opened.initial_native_thread_id.as_deref(), Some("native"));

    // The new process has loaded nothing yet.
    let resume = ResumeThread {
        provider_thread: provider_thread(P1, "thread:1", S),
        thread_id: None,
        model_selection: Some(selection()),
        runtime_policy: Some(policy()),
        imported_native_session: false,
        restart_continuation_run: None,
    };
    session.resume_thread(resume).await.unwrap();
    assert!(matches!(
        &world.agent(0).fake.calls()[..],
        [Call::ResumeThread(_)]
    ));
    let mut events = world.events(S).await;
    session.start_turn(turn("thread:1", P1, 2)).await.unwrap();
    world.agent(0).emit(terminal(P1, 2)).await;
    assert_eq!(events.recv().await.unwrap().unwrap(), terminal(P1, 2));
}

#[test]
fn the_feature_names_what_it_needs() {
    let problems = talia_app::assemble(&[&SessionsFeature]).err().unwrap();
    let mut missing: Vec<_> = problems.0.iter().map(ToString::to_string).collect();
    missing.sort();
    assert_eq!(missing.len(), 5, "{missing:#?}");
}

/// The agent may have dropped the thread although it did not say so in time.
#[tokio::test]
async fn a_thread_that_did_not_leave_in_time_is_loaded_again() {
    let world = World::new();
    world.behave(|behaviour| {
        behaviour.features.unload_thread = true;
        behaviour.unload_hangs = true;
    });
    let session = world.open("thread:1", S).await;
    let native = provider_thread(P1, "thread:1", S);
    let resume = || ResumeThread {
        provider_thread: native.clone(),
        thread_id: None,
        model_selection: Some(selection()),
        runtime_policy: Some(policy()),
        imported_native_session: false,
        restart_continuation_run: None,
    };
    session.resume_thread(resume()).await.unwrap();
    session.resume_thread(resume()).await.unwrap();
    assert_eq!(world.agent(0).fake.calls().len(), 1);

    let (session_id, thread) = (id(S), id("thread:1"));
    let leaving = world
        .manager
        .detach_for_handoff(&session_id, &thread, None, &native);
    let (left, ()) = tokio::join!(leaving, async {
        world.settle().await;
        world.clock.advance(Duration::from_secs(10)).await;
    });
    assert!(left.is_err());
    session.resume_thread(resume()).await.unwrap();
    assert_eq!(world.agent(0).fake.calls().len(), 2);
}

/// A turn that starts while its thread is being unloaded waits for that, or it
/// would run on a thread the agent has just dropped.
#[tokio::test]
async fn a_turn_waits_for_an_unload_that_has_begun() {
    let world = World::new();
    world.behave(|behaviour| {
        behaviour.features.unload_thread = true;
        behaviour.unload_hangs = true;
    });
    let session = world.open("thread:1", S).await;
    world.open("thread:2", S).await;
    session.start_turn(turn("thread:2", P2, 1)).await.unwrap();
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    world.agent(0).emit(terminal(P1, 1)).await;
    world.clock.advance(Duration::from_secs(2 * 60)).await;

    let next = tokio::spawn(async move { session.start_turn(turn("thread:1", P1, 2)).await });
    world.settle().await;
    assert_eq!(world.agent(0).fake.calls().len(), 2);
    // The agent has ten seconds.
    world.clock.advance(Duration::from_secs(10)).await;
    next.await.unwrap().unwrap();
    world.behave(|behaviour| behaviour.unload_hangs = false);
    world.clock.advance(Duration::from_secs(10 * 60)).await;
    let mut calls = Vec::new();
    world.behave(|behaviour| calls.append(&mut behaviour.calls));
    assert_eq!(calls, Vec::<String>::new());
}

#[tokio::test]
async fn no_timer_outlives_its_session() {
    let world = World::new();
    world.behave(|behaviour| behaviour.features.unload_thread = true);
    for _ in 0..2 {
        let session = world.open("thread:1", S).await;
        session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
        world.agent(world.agents() - 1).emit(terminal(P1, 1)).await;
        world.settle().await;
        assert_eq!(
            world.clock.sleepers(),
            2,
            "one for the process and one for the thread"
        );
        world.release(S, MANUAL).await;
        world.settle().await;
        assert_eq!(world.clock.sleepers(), 0);
    }
    let session = world.open("thread:1", S).await;
    let hold = world.manager.hold_for_turn(&id(S), &id(P1), 2).await;
    drop(session);
    // Without a runtime, as when the server's own is going away.
    std::thread::spawn(move || drop(hold)).join().unwrap();
    world.settle().await;
    assert_eq!(world.clock.sleepers(), 1);
    world.manager.shutdown().await;
    world.settle().await;
    assert_eq!(world.clock.sleepers(), 0);
}

/// The process was idle when its timer looked, but the release first waits for
/// a question that is being stored.
#[tokio::test]
async fn a_turn_that_starts_during_an_idle_release_keeps_the_session() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    world.clock.advance(Duration::from_secs(60)).await;
    let gate = CancellationToken::new();
    *locked(&world.session_events.1) = Some(gate.clone());
    world.agent(0).emit(question()).await;
    world.clock.advance(Duration::from_secs(60)).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    gate.cancel();
    world.settle().await;
    assert!(world.is_live(S).await);
    assert_eq!(world.agent(0).closes(), 0);
}

/// While a provider's program is replaced, its idle process ends and nothing
/// opens it again.
#[tokio::test]
async fn a_held_instance_loses_its_idle_process_and_opens_none() {
    let world = World::new();
    world.open("thread:1", S).await;
    let instances = [id("codex")];
    let held = world.manager.hold_instances(&instances);
    world.manager.release_idle(&instances).await;
    assert!(world.agent(0).closed.load(Ordering::Relaxed));
    assert!(!world.is_live(S).await);

    let mut opening_it = std::pin::pin!(world.manager.open(opening("thread:1", S)));
    assert!(opening_it.as_mut().now_or_never().is_none());
    world.settle().await;
    assert!(opening_it.as_mut().now_or_never().is_none());
    assert_eq!(world.agents(), 1);
    drop(held);
    assert!(opening_it.await.is_ok());
    assert_eq!(world.agents(), 2);
}

#[tokio::test]
async fn an_instance_whose_turn_runs_keeps_its_process() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    assert!(world.manager.at_work(&[id("codex")]).await);
    world.manager.release_idle(&[id("codex")]).await;
    assert!(world.is_live(S).await);
    assert_eq!(world.agent(0).closes(), 0);
}

/// A dev server or a command left running would end with the process.
#[tokio::test]
async fn an_idle_session_with_a_background_command_survives_an_update() {
    let world = World::new();
    world.behave(|behaviour| behaviour.process_works = true);
    world.open("thread:1", S).await;
    let instances = [id("codex")];
    let _held = world.manager.hold_instances(&instances);
    assert!(world.manager.at_work(&instances).await);
    world.manager.release_idle(&instances).await;
    assert!(world.is_live(S).await);
    assert_eq!(world.agent(0).closes(), 0);

    world.behave(|behaviour| behaviour.process_works = false);
    assert!(!world.manager.at_work(&instances).await);
    world.manager.release_idle(&instances).await;
    assert!(!world.is_live(S).await);
}

#[tokio::test]
async fn an_idle_session_whose_agent_has_a_server_survives_an_update() {
    let world = World::new();
    world.behave(|behaviour| behaviour.servers = vec![id("thread:1")]);
    world.open("thread:1", S).await;
    let instances = [id("codex")];
    assert!(world.manager.at_work(&instances).await);
    world.manager.release_idle(&instances).await;
    assert!(world.is_live(S).await);
}

#[tokio::test]
async fn an_update_archives_a_delivered_child_before_it_ends_the_process() {
    let world = World::new();
    world.behave(|behaviour| behaviour.features.unload_thread = true);
    delegated_child(&world, "delivered");
    let session = world.open("thread:1", S).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    world.agent(0).emit(terminal(P1, 1)).await;
    world.settle().await;
    world.manager.release_idle(&[id("codex")]).await;
    assert!(!world.is_live(S).await);
    let calls = locked(&world.adapter.behaviour).calls.clone();
    assert_eq!(calls, [format!("archive:{P1}"), "close".to_owned()]);
}

/// Codex may be updated in the middle of the delivery, which needs the child's
/// process until it is done.
#[tokio::test]
async fn a_result_that_awaits_delivery_keeps_the_process_from_an_update() {
    let world = World::new();
    world.behave(|behaviour| behaviour.features.unload_thread = true);
    delegated_child(&world, "pending");
    let session = world.open("thread:1", S).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    world.agent(0).emit(terminal(P1, 1)).await;
    world.settle().await;
    let instances = [id("codex")];
    assert!(world.manager.at_work(&instances).await);
    world.manager.release_idle(&instances).await;
    assert!(world.is_live(S).await);
}

#[tokio::test]
async fn work_that_begins_after_the_update_looked_keeps_the_process() {
    let world = World::new();
    world.open("thread:1", S).await;
    let instances = [id("codex")];
    assert!(!world.manager.at_work(&instances).await);
    world.behave(|behaviour| behaviour.process_works = true);
    world.manager.release_idle(&instances).await;
    assert!(world.is_live(S).await);
}

/// As a title or a commit message is written.
#[tokio::test]
async fn a_call_that_opens_no_session_waits_for_an_update_and_counts_as_work() {
    let world = World::new();
    let instances = [id("codex")];
    let entered = world.manager.enter_instance(&instances[0]).await;
    assert!(world.manager.at_work(&instances).await);
    drop(entered);
    assert!(!world.manager.at_work(&instances).await);
    let held = world.manager.hold_instances(&instances);
    let mut waits = std::pin::pin!(world.manager.enter_instance(&instances[0]));
    assert!(waits.as_mut().now_or_never().is_none());
    drop(held);
    waits.await;
}

/// Makes `thread:1` the finished task of `thread:2`, whose result is in this
/// state of delivery.
fn delegated_child(world: &World, delivery: &str) {
    let mut child = serde_json::to_value(thread("thread:1")).unwrap();
    child["lineage"]["parentThreadId"] = json!("thread:2");
    child["lineage"]["relationshipToParent"] = json!("subagent");
    child["forkedFrom"] = json!({ "type": "node", "nodeId": "node:task" });
    world
        .store
        .seed(event("thread:1", "thread.created", &child));
    let task = json!({
        "id": "node:task", "threadId": "thread:2", "runId": "run:1", "parentNodeId": "node:1",
        "origin": "app_owned", "createdBy": "agent", "driver": "codex",
        "providerInstanceId": "codex", "providerThreadId": null, "childThreadId": "thread:1",
        "nativeTaskRef": null, "prompt": "Do a", "title": null, "model": "gpt-5.4",
        "modelSelection": selection(), "status": "completed", "result": "Done.",
        "startedAt": "1970-01-01T00:00:00.000Z", "completedAt": "1970-01-01T00:00:00.000Z",
        "updatedAt": "1970-01-01T00:00:00.000Z",
        "completionDelivery": { "state": delivery, "observedByRunId": null },
    });
    world
        .store
        .seed(event("thread:2", "subagent.updated", &task));
}

/// Claude, like the others but Codex, keeps the program it loaded, so that an
/// update need not end it, nor wait for its turn or what it left running.
#[tokio::test]
async fn an_update_leaves_the_sessions_of_other_drivers_alone() {
    let world = World::new();
    world.behave(|behaviour| {
        behaviour.driver = Some("claudeAgent");
        behaviour.process_works = true;
    });
    let session = world.open("thread:1", S).await;
    let instances = [id("codex")];
    assert!(!world.manager.at_work(&instances).await);
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    assert!(!world.manager.at_work(&instances).await);
    world.behave(|behaviour| behaviour.process_works = false);
    world.manager.release_idle(&instances).await;
    assert!(world.is_live(S).await);
    assert_eq!(world.agent(0).closes(), 0);

    // Its next turn goes on with it while the program is replaced; a session
    // that has no process yet waits.
    let held = world.manager.hold_instances(&instances);
    assert!(world.manager.open(opening("thread:1", S)).await.is_ok());
    assert!(!world.manager.at_work(&instances).await);
    assert_eq!(world.agents(), 1);
    let other = "session:2";
    let mut waits = std::pin::pin!(world.manager.open(opening("thread:2", other)));
    assert!(waits.as_mut().now_or_never().is_none());
    world.settle().await;
    assert!(waits.as_mut().now_or_never().is_none());
    assert_eq!(world.agents(), 1);
    drop(held);
    assert!(waits.await.is_ok());
    assert_eq!(world.agents(), 2);
}

/// One that was opening when the hold came would outlive the update unseen.
#[tokio::test]
async fn a_session_that_is_opening_counts_as_work() {
    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.open_gate = Some(gate.clone()));
    let instances = [id("codex")];
    let mut opening_it = std::pin::pin!(world.manager.open(opening("thread:1", S)));
    assert!(opening_it.as_mut().now_or_never().is_none());
    world.settle().await;
    let _held = world.manager.hold_instances(&instances);
    assert!(world.manager.at_work(&instances).await);
    gate.cancel();
    assert!(opening_it.await.is_ok());
    assert!(!world.manager.at_work(&instances).await);
}
