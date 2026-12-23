//! The session against a scripted agent.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::error::AcpError;
use talia_acp::flavor::Outliving;
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime};
use talia_acp::testing::{
    Agent, Plain, Reply, Session, open_input, settle, soon, stored_thread, usual,
};
use talia_acp::wire::Later;
use talia_claude_cli::Command;
use talia_model::*;
use talia_prims::ManualClock;
use talia_provider::{
    AdapterError, AdapterEvent, EnsureThread, McpServer, McpSession, McpSessions, McpTools,
    ResumeThread, Secret, SelectionChange, SessionRuntime, SteerTurn, TerminalStatus,
};

/// `session/request_permission` for a shell command.
fn permission(session: &str) -> Value {
    json!({
        "sessionId": session,
        "toolCall": {"toolCallId": "c1", "title": "ls", "kind": "execute"},
        "options": [
            {"optionId": "yes", "kind": "allow_once", "name": "Allow"},
            {"optionId": "no", "kind": "reject_once", "name": "Reject"},
        ],
    })
}

fn cancelled() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

/// A form of one field.
fn elicitation(session: &str) -> Value {
    json!({
        "sessionId": session,
        "mode": "form",
        "message": "Which branch?",
        "requestedSchema": {"type": "object", "properties": {"branch": {"type": "string"}}},
    })
}

async fn running(agent: &Agent, flavor: Plain, mode: &str) -> (Session, talia_acp::testing::Heard) {
    let mut session = Session::open(agent, flavor, open_input(mode, None))
        .await
        .unwrap();
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    (session, prompt)
}

fn is_phase(event: &AdapterEvent, phase: &str) -> bool {
    let AdapterEvent::SessionUpdated(session) = event else {
        return false;
    };
    let shown = session.startup_phase.as_ref().map(|phase| phase.as_str());
    shown == Some(phase)
}

#[tokio::test]
async fn a_permission_request_during_a_turn_is_allowed_by_full_access() {
    let agent = Agent::new(usual());
    let (session, _prompt) = running(&agent, Plain::default(), "full-access").await;
    let answer = session
        .agent
        .ask(0, "session/request_permission", permission("native-1"))
        .await;
    assert_eq!(
        answer["result"],
        json!({"outcome": {"outcome": "selected", "optionId": "yes"}})
    );
}

#[tokio::test]
async fn nothing_is_allowed_after_stop() {
    let agent = Agent::new(usual());
    let (session, prompt) = running(&agent, Plain::default(), "full-access").await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    let answer = agent
        .ask(0, "session/request_permission", permission("native-1"))
        .await;
    assert_eq!(answer["result"], cancelled());
    let answer = agent
        .ask(0, "elicitation/create", elicitation("native-1"))
        .await;
    assert_eq!(answer["result"], json!({"action": "cancel"}));
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
}

#[tokio::test]
async fn nothing_is_allowed_after_the_end_of_a_turn() {
    let agent = Agent::new(usual());
    let (mut session, prompt) = running(&agent, Plain::default(), "full-access").await;
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    let answer = agent
        .ask(0, "session/request_permission", permission("native-1"))
        .await;
    assert_eq!(answer["result"], cancelled());
}

#[tokio::test]
async fn a_request_of_another_session_is_cancelled() {
    let agent = Agent::new(usual());
    let (_session, _prompt) = running(&agent, Plain::default(), "full-access").await;
    let answer = agent
        .ask(0, "session/request_permission", permission("someone-else"))
        .await;
    assert_eq!(answer["result"], cancelled());
    let answer = agent
        .ask(0, "elicitation/create", elicitation("someone-else"))
        .await;
    assert_eq!(answer["result"], json!({"action": "cancel"}));
}

/// `session/resume` fails, as when the agent's record of it is gone.
fn lost_session() -> Agent {
    let usual = usual();
    Agent::new(move |method, params| match method {
        "session/resume" => Reply::Error(-32603, "no such session".to_owned()),
        _ => usual(method, params),
    })
}

/// A stored session that cannot be reopened: the session opens with a new one,
/// the thread's resume fails once, and what follows works.
async fn starts_over(agent: Agent, flavor: Plain) {
    let mut session = Session::open(&agent, flavor, open_input("full-access", Some("old")))
        .await
        .expect("the session opens with a new native session");
    let resume = |thread: &ProviderThread| ResumeThread {
        provider_thread: thread.clone(),
        thread_id: thread.app_thread_id.clone(),
        model_selection: None,
        runtime_policy: None,
        imported_native_session: false,
        restart_continuation_run: None,
    };
    let lost = session.runtime.resume_thread(resume(&session.thread)).await;
    assert!(lost.is_err(), "the history is handed over once");
    // What the server does then.
    let input = open_input("full-access", None);
    let fresh = session
        .runtime
        .ensure_thread(EnsureThread {
            thread_id: input.thread_id,
            title: None,
            model_selection: input.model_selection,
            runtime_policy: input.runtime_policy,
            provider_session_id: Some(input.provider_session_id),
            existing: Some(session.thread.clone()),
            force_new: true,
        })
        .await
        .unwrap();
    let native = fresh.native_thread_ref.as_ref().unwrap().native_id.clone();
    assert_ne!(native.unwrap().as_str(), "old");
    session.thread = fresh;
    let turn = session.next_turn("go on");
    let prompt = session.start(turn).await;
    assert_ne!(prompt.params()["sessionId"], "old");
    session
        .agent
        .reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
}

#[tokio::test]
async fn a_session_that_cannot_be_resumed_is_not_tried_for_good() {
    let agent = lost_session();
    starts_over(agent.clone(), Plain::default()).await;
    assert_eq!(agent.count("session/resume"), 1);
    // As upstream, in a process of its own.
    assert!(agent.is_killed(0));
}

#[tokio::test]
async fn a_session_of_another_folder_is_not_resumed() {
    let agent = Agent::new(usual());
    let flavor = Plain {
        refused: vec!["old".to_owned()],
        ..Plain::default()
    };
    starts_over(agent.clone(), flavor).await;
    assert_eq!(agent.count("session/resume"), 0);
}

/// The methods the agent heard before the prompt of a turn that carries on.
async fn methods_of_a_continuation(flavor: Plain) -> Vec<String> {
    methods_before(Some("run-0"), flavor).await
}

/// The methods the agent heard from the handshake of the turn's prompt on.
async fn before_the_prompt(continues: Option<&str>, cancels: bool) -> Vec<String> {
    let flavor = Plain {
        cancels_resumed_work: cancels,
        ..Plain::default()
    };
    methods_before(continues, flavor).await
}

async fn methods_before(continues: Option<&str>, flavor: Plain) -> Vec<String> {
    let agent = Agent::new(usual());
    let input = open_input("full-access", Some("old"));
    let mut session = Session::open(&agent, flavor, input).await.unwrap();
    let mut turn = session.next_turn("carry on");
    turn.restart_continuation_of = continues.map(|run| run.to_owned().try_into().unwrap());
    let prompt = session.start(turn).await;
    let mut methods = agent.methods();
    assert_eq!(methods.pop().as_deref(), Some("session/prompt"));
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    methods
}

#[tokio::test]
async fn resumed_work_is_cancelled_before_it_is_continued() {
    let methods = before_the_prompt(Some("run-0"), true).await;
    assert_eq!(methods.last().map(String::as_str), Some("session/cancel"));
    // A turn of the user's own leaves it, and so does an agent that does not
    // resume by itself.
    for (continues, cancels) in [(None, true), (Some("run-0"), false)] {
        let methods = before_the_prompt(continues, cancels).await;
        assert!(!methods.iter().any(|it| it == "session/cancel"));
    }
}

/// A cancel would end a subagent that still works; one that only waits to be
/// woken is not at work.
#[tokio::test]
async fn resumed_work_is_left_to_a_subagent_that_still_works() {
    let child = |parked| Outliving {
        task: "call".to_owned(),
        session: "child".to_owned(),
        title: "Reader".to_owned(),
        prompt: "Read".to_owned(),
        parked,
    };
    for (outliving, cancels) in [
        (vec![child(false)], false),
        (vec![child(true), child(false)], false),
        (vec![child(true), child(true)], true),
        (Vec::new(), true),
    ] {
        let flavor = Plain {
            cancels_resumed_work: true,
            outliving: outliving.clone(),
            ..Plain::default()
        };
        let methods = methods_of_a_continuation(flavor).await;
        let cancelled = methods.iter().any(|it| it == "session/cancel");
        assert_eq!(cancelled, cancels, "{outliving:?}");
    }
}

#[tokio::test]
async fn only_the_first_prompt_after_a_resume_cancels() {
    let agent = Agent::new(usual());
    let flavor = Plain {
        cancels_resumed_work: true,
        ..Plain::default()
    };
    let input = open_input("full-access", Some("old"));
    let mut session = Session::open(&agent, flavor, input).await.unwrap();
    for continues in [None, Some("run-1")] {
        let mut turn = session.next_turn("go");
        turn.restart_continuation_of = continues.map(|run| run.to_owned().try_into().unwrap());
        let prompt = session.start(turn).await;
        agent.reply(&prompt, json!({"stopReason": "end_turn"}));
        session.terminal().await;
    }
    assert_eq!(agent.count("session/cancel"), 0);
}

/// A Stop and a message that takes the turn's place wait for no steer, also
/// where the message is a prompt of its own that the agent never answers.
#[tokio::test]
async fn a_stop_does_not_wait_for_a_steer_prompt_the_agent_never_answers() {
    for restart in [true, false] {
        let agent = Agent::new(|method, _| match method {
            "session/prompt" => Reply::Later,
            _ => usual()(method, &Value::Null),
        });
        let flavor = Plain {
            steers_with_prompt: true,
            ..Plain::default()
        };
        let (mut session, _prompt) = running(&agent, flavor, "full-access").await;
        let like = session.next_turn("one more thing");
        let steer = SteerTurn {
            thread_id: like.thread_id,
            run_id: like.run_id,
            provider_thread: session.thread.clone(),
            provider_turn_id: session.turn.clone().unwrap(),
            message: session.message("one more thing", "steer-1"),
            model_selection: None,
            app_context: Vec::new(),
            requeued_if_unread: false,
        };
        soon("the steer", session.runtime.steer_turn(steer))
            .await
            .expect("the message is sent");
        let _unanswered = agent.heard("session/prompt").await;
        let stop = match restart {
            true => session.stop(),
            false => session.replace(),
        };
        agent.heard("session/cancel").await;
        stop.abort();
    }
}

/// The turn ends while a message sent into it is on its way. It must not be
/// taken as sent and lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_into_a_turn_that_ends_is_not_lost() {
    let agent = Agent::new(usual());
    let armed = Arc::new(AtomicBool::new(false));
    let (ready, reached) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let gate = {
        let armed = Arc::clone(&armed);
        let channels = std::sync::Mutex::new((ready, released));
        Arc::new(move || {
            if armed.swap(false, Ordering::SeqCst) {
                let channels = channels.lock().unwrap();
                channels.0.send(()).unwrap();
                channels.1.recv().unwrap();
            }
        })
    };
    let flavor = Plain {
        steers_with_prompt: true,
        before_prompt: Some(gate),
        ..Plain::default()
    };
    let (mut session, prompt) = running(&agent, flavor, "full-access").await;
    let like = session.next_turn("one more thing");
    let steer = SteerTurn {
        thread_id: like.thread_id,
        run_id: like.run_id,
        provider_thread: session.thread.clone(),
        provider_turn_id: session.turn.clone().unwrap(),
        message: session.message("one more thing", "steer-1"),
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    };
    armed.store(true, Ordering::SeqCst);
    let runtime = Arc::clone(&session.runtime);
    let steered = tokio::spawn(async move { runtime.steer_turn(steer).await });
    // The message is just before its way out.
    tokio::task::spawn_blocking(move || reached.recv().unwrap())
        .await
        .unwrap();
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;
    release.send(()).unwrap();
    let steered = soon("the steer", steered).await.unwrap();
    assert!(
        steered.is_err() || agent.count("session/prompt") == 2,
        "the message was taken as sent but never reached the agent"
    );
}

#[tokio::test]
async fn a_line_that_is_too_long_ends_the_agent() {
    let agent = Agent::new(usual());
    let (mut session, _prompt) = running(&agent, Plain::default(), "full-access").await;
    agent.send_raw(0, vec![b'x'; 16 * 1024 * 1024 + 1]);
    agent.killed(0).await;
    let status = session.terminal().await;
    assert!(matches!(status, TerminalStatus::Failed(_)), "{status:?}");
}

#[tokio::test]
async fn a_line_of_the_longest_length_is_read() {
    let agent = Agent::new(usual());
    let (mut session, prompt) = running(&agent, Plain::default(), "full-access").await;
    let mut line = vec![b'x'; 16 * 1024 * 1024 - 1];
    line.push(b'\n');
    agent.send_raw(0, line);
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
    assert!(!agent.is_killed(0));
}

#[tokio::test]
async fn a_start_that_is_given_up_leaves_no_agent_behind() {
    let usual = usual();
    let agent = Agent::new(move |method, params| match method {
        "initialize" => Reply::Later,
        _ => usual(method, params),
    });
    let input = open_input("full-access", None);
    let opening = {
        let agent = agent.clone();
        tokio::spawn(async move { Session::open(&agent, Plain::default(), input).await.is_ok() })
    };
    agent.heard("initialize").await;
    opening.abort();
    agent.killed(0).await;
}

#[tokio::test]
async fn a_session_given_up_while_it_is_set_up_leaves_no_agent_behind() {
    let usual = usual();
    let agent = Agent::new(move |method, params| match method {
        "session/new" => Reply::Later,
        _ => usual(method, params),
    });
    let input = open_input("full-access", None);
    let opening = {
        let agent = agent.clone();
        tokio::spawn(async move { Session::open(&agent, Plain::default(), input).await.is_ok() })
    };
    agent.heard("session/new").await;
    opening.abort();
    agent.killed(0).await;
}

/// That the next turn starts the agent anew is told once the cancel has
/// returned, not when the turn ends before it.
#[tokio::test]
async fn the_restart_after_stop_is_told_after_the_turn() {
    let agent = Agent::new(usual());
    let flavor = Plain {
        restarts_after_interrupt: true,
        steers_with_prompt: true,
        ..Plain::default()
    };
    let (mut session, first) = running(&agent, flavor, "full-access").await;
    let like = session.next_turn("one more thing");
    let steer = SteerTurn {
        thread_id: like.thread_id,
        run_id: like.run_id,
        provider_thread: session.thread.clone(),
        provider_turn_id: session.turn.clone().unwrap(),
        message: session.message("one more thing", "steer-1"),
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    };
    session.runtime.steer_turn(steer).await.unwrap();
    let second = agent.heard("session/prompt").await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    // The newer prompt ends the turn while the older one is still open.
    agent.reply(&second, json!({"stopReason": "cancelled"}));
    session.terminal().await;
    let early = session.rest().await;
    assert!(!early.iter().any(|event| is_phase(event, "launch")));
    agent.reply(&first, json!({"stopReason": "cancelled"}));
    soon("the Stop", stop).await.unwrap().unwrap();
    session.until(|event| is_phase(event, "launch")).await;
}

/// The agent gave a prompt up by itself, and the message sent then was
/// answered: that answer ends the turn, as upstream, and not the time the
/// agent was given to exit after the first.
#[tokio::test]
async fn an_answered_message_does_not_wait_for_the_prompt_given_up_before_it() {
    let agent = Agent::new(usual());
    let flavor = Plain {
        steers_with_prompt: true,
        ..Plain::default()
    };
    let (mut session, first) = running(&agent, flavor, "full-access").await;
    agent.reply(&first, json!({"stopReason": "cancelled"}));
    session.rest().await;
    let like = session.next_turn("go on");
    let steer = SteerTurn {
        thread_id: like.thread_id,
        run_id: like.run_id,
        provider_thread: session.thread.clone(),
        provider_turn_id: session.turn.clone().unwrap(),
        message: session.message("go on", "steer-1"),
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    };
    session.runtime.steer_turn(steer).await.unwrap();
    let second = agent.heard("session/prompt").await;
    agent.reply(&second, json!({"stopReason": "end_turn"}));
    let events = session.rest().await;
    assert!(
        { events.iter() }.any(|event| matches!(event, AdapterEvent::TurnTerminal { .. })),
        "the turn goes on after its answer"
    );
}

/// Nobody stopped the turn before, but its run is over: the next run of the
/// thread ends it and sends its own prompt.
#[tokio::test]
async fn a_turn_nobody_ended_does_not_refuse_the_next() {
    let agent = Agent::new(usual());
    let (mut session, first) = running(&agent, Plain::default(), "full-access").await;
    let next = session.next_turn("again");
    let runtime = Arc::clone(&session.runtime);
    let start = tokio::spawn(async move { runtime.start_turn(next).await });
    agent.heard("session/cancel").await;
    agent.reply(&first, json!({"stopReason": "cancelled"}));
    soon("the next turn", start).await.unwrap().unwrap();
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Interrupted { .. }),
        "{status:?}"
    );
    let second = agent.heard("session/prompt").await;
    agent.reply(&second, json!({"stopReason": "end_turn"}));
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
    assert_eq!(agent.count("session/cancel"), 1);
}

/// What is not a later run of the thread leaves the running turn alone: the
/// same run again, and a turn the agent is said to go on with by itself.
#[tokio::test]
async fn a_running_turn_is_not_taken_for_an_earlier_runs() {
    let agent = Agent::new(usual());
    let (mut session, _first) = running(&agent, Plain::default(), "full-access").await;
    let mut same_run = session.next_turn("again");
    same_run.run_id = "run-1".to_owned().try_into().unwrap();
    let mut continuation = session.next_turn("go on");
    "agent".clone_into(&mut continuation.message.created_by);
    "provider".clone_into(&mut continuation.message.creation_source);
    for input in [same_run, continuation] {
        let refused = soon("the refusal", session.runtime.start_turn(input)).await;
        assert!(matches!(
            refused,
            Err(AdapterError::Protocol {
                reason: Some("previous_turn_active"),
                ..
            })
        ));
    }
    assert_eq!(agent.count("session/cancel"), 0);
}

#[tokio::test]
async fn stop_ends_an_agent_that_does_not_stop() {
    let agent = Agent::new(usual());
    let (mut session, _prompt) = running(&agent, Plain::default(), "full-access").await;
    let stop = session.stop();
    agent.heard("session/cancel").await;
    session.clock.advance(Duration::from_secs(10)).await;
    settle().await;
    assert!(!stop.is_finished(), "the agent has 15 s to stop");
    session.clock.advance(Duration::from_secs(5)).await;
    agent.killed(0).await;
    soon("the Stop", stop).await.unwrap().unwrap();
    let status = session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Interrupted { .. }),
        "{status:?}"
    );
}

#[tokio::test]
async fn a_request_without_an_object_is_answered() {
    let agent = Agent::new(usual());
    let (_session, _prompt) = running(&agent, Plain::default(), "full-access").await;
    for params in [json!([1]), json!(null), json!("x")] {
        let answer = agent.ask(0, "session/request_permission", params).await;
        assert_eq!(answer["error"]["code"], -32602);
    }
}

/// `close` while a new process is still shaking hands. What it was started for
/// must not reach it.
#[tokio::test]
async fn a_session_closed_during_a_relaunch_ends_the_new_agent() {
    let usual = usual();
    let launches = AtomicUsize::new(0);
    let agent = Agent::new(move |method, params| match method {
        "initialize" if launches.fetch_add(1, Ordering::SeqCst) == 1 => Reply::Later,
        _ => usual(method, params),
    });
    let mut session = Session::open(&agent, Plain::default(), open_input("full-access", None))
        .await
        .unwrap();
    agent.die(0);
    session.until(|event| is_phase(event, "launch")).await;
    let turn = session.next_turn("go");
    let runtime = Arc::clone(&session.runtime);
    let started = tokio::spawn(async move { runtime.start_turn(turn).await });
    agent.heard("initialize").await;
    let initialize = agent.heard("initialize").await;
    soon("the close", session.runtime.close()).await;
    let greeting = json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true}});
    agent.reply(&initialize, greeting);
    assert!(soon("the start", started).await.unwrap().is_err());
    agent.killed(1).await;
    assert_eq!(agent.count("session/prompt"), 0);
}

/// `close` when the message is all but sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_prompt_is_sent_to_a_closed_session() {
    let agent = Agent::new(usual());
    let slot: Arc<Mutex<Option<Arc<dyn SessionRuntime>>>> = Arc::default();
    let close = {
        let slot = Arc::clone(&slot);
        let handle = tokio::runtime::Handle::current();
        Arc::new(move || {
            let Some(runtime) = slot.lock().unwrap().take() else {
                return;
            };
            let handle = handle.clone();
            let closing = std::thread::spawn(move || handle.block_on(runtime.close()));
            closing.join().unwrap();
        })
    };
    let flavor = Plain {
        before_prompt: Some(close),
        ..Plain::default()
    };
    let mut session = Session::open(&agent, flavor, open_input("full-access", None))
        .await
        .unwrap();
    *slot.lock().unwrap() = Some(Arc::clone(&session.runtime));
    let turn = session.next_turn("go");
    let started = soon("the start", session.runtime.start_turn(turn)).await;
    assert!(started.is_err(), "the turn started on a closed session");
    settle().await;
    assert_eq!(agent.count("session/prompt"), 0);
}

/// The process dies between the reopening and the turn that continues the work:
/// the next reopening has to be cancelled too.
#[tokio::test]
async fn every_reopening_is_cancelled_before_the_work_is_continued() {
    let agent = Agent::new(usual());
    let flavor = Plain {
        cancels_resumed_work: true,
        ..Plain::default()
    };
    let input = open_input("full-access", Some("old"));
    let mut session = Session::open(&agent, flavor, input).await.unwrap();
    agent.die(0);
    session.until(|event| is_phase(event, "launch")).await;
    let mut turn = session.next_turn("carry on");
    turn.restart_continuation_of = Some("run-0".to_owned().try_into().unwrap());
    session.start(turn).await;
    assert_eq!(agent.count("session/resume"), 2);
    let mut methods = agent.methods();
    assert_eq!(methods.pop().as_deref(), Some("session/prompt"));
    assert_eq!(methods.pop().as_deref(), Some("session/cancel"));
}

/// Something the agent started holds its output after it is gone.
#[tokio::test]
async fn an_exited_agent_whose_output_stays_open_fails_the_prompt() {
    let agent = Agent::new(usual());
    let (mut session, _prompt) = running(&agent, Plain::default(), "full-access").await;
    agent.exit_leaving_output_open(0);
    settle().await;
    session.clock.advance(Duration::from_secs(2)).await;
    let status = session.terminal().await;
    assert!(matches!(status, TerminalStatus::Failed(_)), "{status:?}");
}

/// Reading a thread reopens its session without setting it up. Given up half
/// way, the session is not the open one.
#[tokio::test]
async fn a_reading_that_is_given_up_leaves_no_session_behind() {
    let usual = usual();
    let others = AtomicUsize::new(0);
    let agent = Agent::new(move |method, params| match method {
        "session/resume"
            if params["sessionId"] == "other" && others.fetch_add(1, Ordering::SeqCst) == 0 =>
        {
            Reply::Later
        }
        _ => usual(method, params),
    });
    let input = open_input("full-access", Some("old"));
    let mut session = Session::open(&agent, Plain::default(), input)
        .await
        .unwrap();
    session.thread = stored_thread("other");
    let runtime = Arc::clone(&session.runtime);
    let thread = session.thread.clone();
    let reading = tokio::spawn(async move { runtime.read_thread_snapshot(&thread).await.is_ok() });
    agent.heard("session/resume").await;
    agent.heard("session/resume").await;
    reading.abort();
    assert!(reading.await.is_err());

    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    assert_eq!(prompt.params()["sessionId"], "other");
    // Once when the session was opened, then both times "other" was asked for.
    assert_eq!(agent.count("session/resume"), 3);
}

#[tokio::test]
async fn a_mode_the_agent_changed_is_taken_over_by_the_thread() {
    let options = |current: &str| {
        json!([{
            "id": "mode", "category": "mode", "name": "Mode", "type": "select",
            "currentValue": current,
            "options": [{"value": "code", "name": "Code"}, {"value": "ask", "name": "Ask"}],
        }])
    };
    let script = usual();
    let agent = Agent::new(move |method, params| match method {
        "session/new" => Reply::Result(json!({
            "sessionId": "native-1", "configOptions": options("ask"),
        })),
        _ => script(method, params),
    });
    let mut session = Session::open(&agent, Plain::default(), open_input("full-access", None))
        .await
        .unwrap();
    let mut turn = session.next_turn("go");
    let chosen = json!([{"id": "mode", "value": "ask"}]);
    turn.model_selection.options = Some(serde_json::from_value(chosen).unwrap());
    let prompt = session.start(turn).await;
    let update = json!({"sessionUpdate": "config_option_update", "configOptions": options("code")});
    agent.update(0, "native-1", update);
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let ended = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    let changed = session
        .until(ended)
        .await
        .into_iter()
        .find_map(|event| match event {
            AdapterEvent::ModelSelectionUpdated { changes, .. } => Some(changes),
            _ => None,
        });
    let change = SelectionChange {
        id: "mode".to_owned(),
        from: "ask".to_owned(),
        to: "code".to_owned(),
    };
    assert_eq!(changed, Some(vec![change]));
}

/// An agent of version 2 of the protocol.
fn second_version() -> Agent {
    let script = usual();
    Agent::new(move |method, params| match method {
        "initialize" => Reply::Result(json!({
            "protocolVersion": 2,
            "info": {"name": "v2", "version": "1"},
            "capabilities": {"session": {}},
        })),
        "session/new" => Reply::Result(json!({
            "sessionId": "native-1",
            "configOptions": [{
                "configId": "mode", "category": "mode", "name": "Mode", "type": "select",
                "currentValue": "code", "options": [{"value": "code", "name": "Code"}],
            }],
        })),
        _ => script(method, params),
    })
}

async fn ended_by(agent: Agent, state: Value) -> TerminalStatus {
    let (mut session, prompt) = running(&agent, Plain::default(), "full-access").await;
    // The prompt is only acknowledged; the turn goes on.
    agent.reply(&prompt, json!({}));
    settle().await;
    let before = session.rest().await;
    let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    assert!(!before.iter().any(over));
    agent.update(0, "native-1", state);
    session.terminal().await
}

#[tokio::test]
async fn a_turn_of_version_2_ends_when_the_agent_goes_idle() {
    let idle = json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"});
    let status = ended_by(second_version(), idle).await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
}

#[tokio::test]
async fn a_turn_of_version_2_that_goes_idle_with_an_error_fails_with_it() {
    let idle = json!({
        "sessionUpdate": "state_update", "state": "idle", "stopReason": "error",
        "error": {"code": -32603, "message": "The model is gone."},
    });
    let status = ended_by(second_version(), idle).await;
    let TerminalStatus::Failed(failed) = status else {
        panic!("{status:?}");
    };
    assert_eq!(failed.failure.message.as_str(), "The model is gone.");
}

/// The items of a turn are those upstream's adapter shows for the same updates
/// (`tests/oracle/messages.mjs`).
#[tokio::test]
async fn whole_messages_of_version_2_are_shown_as_upstream_shows_them() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/messages.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let agent = second_version();
        let flavor = Plain {
            follows_work_state: case["follows"] == true,
            ..Plain::default()
        };
        let (mut session, prompt) = running(&agent, flavor, "full-access").await;
        for update in case["updates"].as_array().unwrap() {
            let mut update = update.clone();
            if update["content"] == "$PROMPT" {
                update["content"] = prompt.params()["prompt"].clone();
            }
            if update["content"] == "$ANNOTATED" {
                let mut blocks = prompt.params()["prompt"].clone();
                for block in blocks.as_array_mut().unwrap() {
                    block["annotations"] = json!({"audience": ["user"]});
                }
                update["content"] = blocks;
            }
            agent.update(0, "native-1", update);
        }
        agent.reply(&prompt, json!({}));
        settle().await;
        let idle = json!({
            "sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn",
        });
        agent.update(0, "native-1", idle);
        let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
        // The last state of each item, in the order they appeared.
        let mut items: Vec<Value> = Vec::new();
        for event in session.until(over).await {
            let AdapterEvent::TurnItemUpdated { item, .. } = event else {
                continue;
            };
            let item = serde_json::to_value(item).unwrap();
            match items.iter_mut().find(|known| known["id"] == item["id"]) {
                Some(known) => *known = item,
                None => items.push(item),
            }
        }
        let shown: Value = items
            .iter()
            .filter(|item| item.get("text").is_some())
            .map(|item| json!([item["type"], item["text"], item["status"]]))
            .collect();
        assert_eq!(shown, case["items"], "{}", case["name"]);
    }
}

/// A `plan` of version 1 has no name, so each turn's is a list of its own, as
/// upstream's `emitPlan` has it (`context.plans`, `adapter.ts:9040`).
#[tokio::test]
async fn each_turn_shows_its_own_to_do_list() {
    let agent = Agent::new(usual());
    let input = open_input("full-access", None);
    let mut session = Session::open(&agent, Plain::default(), input)
        .await
        .unwrap();
    let mut lists = Vec::new();
    for step in ["First", "Second"] {
        let turn = session.next_turn("go");
        let run = turn.run_id.clone();
        let prompt = session.start(turn).await;
        let entry = json!({"content": step, "priority": "medium", "status": "in_progress"});
        agent.update(
            0,
            "native-1",
            json!({"sessionUpdate": "plan", "entries": [entry]}),
        );
        agent.reply(&prompt, json!({"stopReason": "end_turn"}));
        let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
        for event in session.until(over).await {
            let AdapterEvent::TurnItemUpdated { item, .. } = event else {
                continue;
            };
            let item = serde_json::to_value(item).unwrap();
            if item["type"] == "todo_list" {
                lists.push((item["id"].clone(), item["runId"].clone(), json!(run)));
            }
        }
    }
    let of_its_turn = lists.iter().all(|(_, shown, run)| shown == run);
    assert!(
        of_its_turn && lists.first().map(|it| &it.0) != lists.last().map(|it| &it.0),
        "(row, the run it is shown in, the run it was sent in): {lists:#?}"
    );
}

/// A list with a `planId` is the session's: a later turn goes on writing the
/// row of the turn that began it, also where the name is the one talia gives
/// the list that has none.
#[tokio::test]
async fn a_named_to_do_list_stays_its_sessions() {
    let agent = Agent::new(usual());
    let input = open_input("full-access", None);
    let mut session = Session::open(&agent, Plain::default(), input)
        .await
        .unwrap();
    let mut rows = Vec::new();
    for step in ["First", "Second"] {
        let prompt = session.next_turn("go");
        let prompt = session.start(prompt).await;
        let entry = json!({"content": step, "priority": "medium", "status": "in_progress"});
        let plan = json!({"type": "items", "planId": "legacy", "entries": [entry]});
        let update = json!({"sessionUpdate": "plan_update", "plan": plan});
        agent.update(0, "native-1", update);
        agent.reply(&prompt, json!({"stopReason": "end_turn"}));
        let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
        for event in session.until(over).await {
            if let AdapterEvent::TurnItemUpdated { item, .. } = event {
                let item = serde_json::to_value(item).unwrap();
                if item["type"] == "todo_list" {
                    rows.push((item["id"].clone(), item["runId"].clone()));
                }
            }
        }
    }
    assert!(rows.len() > 1, "{rows:?}");
    assert!(rows.iter().all(|row| *row == rows[0]), "{rows:?}");
}

#[tokio::test]
async fn a_permission_request_of_version_2_names_its_command() {
    let agent = second_version();
    let (_session, _prompt) = running(&agent, Plain::default(), "full-access").await;
    let asked = json!({
        "sessionId": "native-1", "title": "Run ls",
        "subject": {"type": "command", "toolCallId": "c1", "command": "ls"},
        "options": [{"optionId": "yes", "kind": "allow_once", "name": "Allow"}],
    });
    let answer = agent.ask(0, "session/request_permission", asked).await;
    assert_eq!(answer["result"]["outcome"]["optionId"], "yes");
}

#[tokio::test]
async fn compact_needs_the_command_and_says_that_it_compacted() {
    let agent = Agent::new(usual());
    let flavor = Plain {
        compacts_by_command: true,
        ..Plain::default()
    };
    let input = open_input("full-access", None);
    let mut session = Session::open(&agent, flavor, input).await.unwrap();

    // A session that lists no such command is not asked.
    let turn = session.next_turn("/compact");
    let runtime = Arc::clone(&session.runtime);
    let refused = tokio::spawn(async move { runtime.start_turn(turn).await });
    settle().await;
    session.clock.advance(Duration::from_secs(2)).await;
    let refused = soon("the refusal", refused).await.unwrap();
    assert!(
        matches!(refused, Err(AdapterError::CompactionUnsupported { .. })),
        "{refused:?}"
    );
    assert_eq!(agent.count("session/prompt"), 0);

    let command = json!({"name": "Compact", "description": "Shorten"});
    let listed =
        json!({"sessionUpdate": "available_commands_update", "availableCommands": [command]});
    agent.update(0, "native-1", listed);
    settle().await;
    let turn = session.next_turn("/compact");
    let prompt = session.start(turn).await;
    assert_eq!(prompt.params()["prompt"][0]["text"], "/compact");
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let mut titles = Vec::new();
    loop {
        match session.event().await {
            AdapterEvent::TurnItemUpdated { item, .. } => {
                titles.push(serde_json::to_value(&item).unwrap()["title"].clone());
            }
            AdapterEvent::TurnTerminal { .. } => break,
            _ => {}
        }
    }
    assert!(titles.contains(&json!("Context compacted")), "{titles:?}");

    // What was said at the start is said again.
    let turn = session.next_turn("go on");
    let prompt = session.start(turn).await;
    let said = prompt.params()["prompt"].to_string();
    assert!(said.contains("t3_code_instructions"), "{said}");
}

/// An agent that may say it takes HTTP servers.
fn greeting(http: bool) -> Agent {
    let usual = usual();
    Agent::new(move |method, params| match method {
        "initialize" => Reply::Result(json!({
            "protocolVersion": 1,
            "agentCapabilities": {"mcpCapabilities": {"http": http}},
        })),
        method => usual(method, params),
    })
}

/// The `mcpServers` of a new session of a thread that has the server's tools
/// and one of the user's that the server is signed in to.
async fn servers_given(http: bool, mcp_over_http: bool) -> Vec<Value> {
    let flavor = Plain {
        mcp_over_http,
        ..Plain::default()
    };
    servers_of(http, flavor).await
}

async fn servers_of(http: bool, flavor: Plain) -> Vec<Value> {
    let endpoint = "http://127.0.0.1:4321/mcp";
    let mcp = McpSessions::default();
    let routed = json!({"type": "http", "url": format!("{endpoint}/up/notes")});
    mcp.set(McpSession {
        thread_id: serde_json::from_value(json!("thread-1")).unwrap(),
        instance_id: serde_json::from_value(json!("plain")).unwrap(),
        credential_id: "credential-1".to_owned(),
        endpoint: endpoint.to_owned(),
        authorization: Secret::new("Bearer for-this-test"),
        capabilities: Default::default(),
        subagent: false,
        tools: McpTools {
            servers: vec![McpServer {
                name: "notes".to_owned(),
                transport: serde_json::from_value(routed).unwrap(),
            }],
            ..McpTools::default()
        },
        project: None,
        missing_tools: Default::default(),
    });
    let agent = greeting(http);
    let input = open_input("full-access", None);
    let _session = Session::open_with(&agent, flavor, input, Arc::new(mcp))
        .await
        .unwrap();
    let opened = agent.heard("session/new").await;
    // A command in the agent's shell finds them too.
    let program = std::env::current_exe().unwrap().display().to_string();
    for (name, value) in [
        ("T3CODE_THREAD_ID", "thread-1"),
        ("T3_ACP_MCP_ENDPOINT", endpoint),
        ("T3_ACP_MCP_AUTHORIZATION", "Bearer for-this-test"),
        ("T3_ACP_MCP_NODE", &program),
    ] {
        assert_eq!(agent.environment(0, name).as_deref(), Some(value), "{name}");
    }
    opened.params()["mcpServers"].as_array().unwrap().clone()
}

#[tokio::test]
async fn the_server_is_reached_through_the_bridge_unless_http_is_offered_and_taken() {
    let program = std::env::current_exe().unwrap().display().to_string();
    let bridged = |name: &str, url: &str| {
        json!({
            "name": name,
            "command": program,
            "args": ["acp-mcp-bridge"],
            "env": [
                {"name": "ELECTRON_RUN_AS_NODE", "value": "1"},
                {"name": "T3_ACP_MCP_ENDPOINT", "value": url},
                {"name": "T3_ACP_MCP_AUTHORIZATION", "value": "Bearer for-this-test"},
            ],
        })
    };
    let bridges = [
        bridged("t3-code", "http://127.0.0.1:4321/mcp"),
        bridged("notes", "http://127.0.0.1:4321/mcp/up/notes"),
    ];
    // Without HTTP, and with an agent that says it has it but is not trusted to.
    assert_eq!(servers_given(false, false).await, bridges);
    assert_eq!(servers_given(true, false).await, bridges);
    // The flavor alone does not decide: the agent must say it too.
    assert_eq!(servers_given(false, true).await, bridges);
    let direct = servers_given(true, true).await;
    let urls: Vec<&Value> = direct.iter().map(|server| &server["url"]).collect();
    assert_eq!(
        urls,
        [
            "http://127.0.0.1:4321/mcp",
            "http://127.0.0.1:4321/mcp/up/notes"
        ]
    );
}

struct Unheard;

impl Listener for Unheard {
    fn update(&self, _runtime: &Arc<Runtime>, _params: Object) -> Option<Later> {
        None
    }
    fn request(&self, _runtime: &Arc<Runtime>, _id: Value, _method: &str, _params: Object) {}
    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

async fn greeted(agent: &Agent, clock: &ManualClock) -> Arc<Runtime> {
    let launch = Launch {
        command: Command {
            program: "plain".to_owned(),
            args: Vec::new(),
            env: Default::default(),
            cwd: None,
        },
        client_info: json!({}),
        client_capabilities: json!({}),
        auth_method: None,
        authenticate_eagerly: false,
        prefer_resume: false,
        cwd: "/work".to_owned(),
        mcp_servers: Vec::new(),
        additional_directories: Vec::new(),
    };
    let clock = Arc::new(clock.clone());
    Runtime::start(agent, launch, clock, Arc::new(Unheard))
        .await
        .unwrap()
}

#[tokio::test]
async fn an_agent_asked_to_end_is_killed_only_when_it_stays() {
    let grace = Duration::from_secs(5);
    let clock = ManualClock::default();
    let agent = Agent::new(usual());
    let runtime = greeted(&agent, &clock).await;
    soon("an agent that ends", runtime.terminate(grace)).await;
    assert!(agent.is_terminated(0));

    let agent = Agent::new(usual()).ignoring_terminate();
    let runtime = greeted(&agent, &clock).await;
    let ending = tokio::spawn(async move { runtime.terminate(grace).await });
    settle().await;
    clock.advance(Duration::from_secs(4)).await;
    assert!(agent.is_terminated(0));
    assert!(!agent.is_killed(0) && !ending.is_finished());
    clock.advance(Duration::from_secs(1)).await;
    soon("the kill", ending).await.unwrap();
    assert!(agent.is_killed(0));
}

#[tokio::test]
async fn the_bridge_to_the_servers_own_tools_is_told_to_list_them_behind_tool_call() {
    let told = |mode: &'static str| async move {
        let flavor = Plain {
            tool_exposure: Some(mode),
            ..Plain::default()
        };
        let servers = servers_of(false, flavor).await;
        let of = |server: &Value| {
            let env = server["env"].as_array().unwrap().iter();
            let mut told = env.filter(|pair| pair["name"] == "T3_ACP_MCP_TOOL_EXPOSURE");
            told.next().map(|pair| pair["value"].clone())
        };
        servers.iter().map(of).collect::<Vec<_>>()
    };
    // Not the bridge to the user's server, which is listed in full.
    let proxy = [Some(json!("deferred-proxy")), None];
    assert_eq!(told("deferred-proxy").await, proxy);
    // Copilot's way: the server hears it over HTTP, the bridge says nothing.
    assert_eq!(told("deferred").await, [None, None]);
}

#[tokio::test]
async fn a_request_the_agent_makes_again_is_shown_until_its_output_comes() {
    let agent = Agent::new(usual());
    let (mut session, prompt) = running(&agent, Plain::default(), "full-access").await;
    let retrying = |session: &str, detail: &str| {
        let params = json!({"sessionId": session, "detail": detail});
        let notice = json!({"jsonrpc": "2.0", "method": "_plain/retrying", "params": params});
        agent.send(0, &notice);
    };
    let says = |kind: &str| {
        let content = json!({"type": "text", "text": "Here."});
        let update = json!({"sessionUpdate": kind, "content": content});
        agent.update(0, "native-1", update);
    };
    retrying("native-1", "Too many requests.");
    retrying("native-1", "Too many requests.");
    retrying("someone-else", "Not this turn's.");
    // The user's words back are not the model's output.
    says("user_message_chunk");
    says("agent_message_chunk");
    retrying("native-1", "The connection dropped.");
    let refusal = json!({"code": -32603, "message": "Still no connection."});
    let refused = json!({"jsonrpc": "2.0", "id": prompt.message["id"], "error": refusal});
    agent.send(0, &refused);

    let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    let events = session.until(over).await;
    let rows: Vec<Value> = events
        .iter()
        .filter_map(|event| {
            let AdapterEvent::TurnItemUpdated { item, .. } = event else {
                return None;
            };
            let item = serde_json::to_value(item).unwrap();
            (item["type"] == "error")
                .then(|| json!([item["title"], item["status"], item["retry"]["attempt"]]))
        })
        .collect();
    assert_eq!(
        rows,
        [
            json!(["Provider retry", "running", 1]),
            json!(["Provider retry", "running", 2]),
            json!(["Provider recovered", "completed", 2]),
            json!(["Provider retry", "running", 1]),
        ]
    );
    // The row of the failed turn says what was tried.
    let Some(AdapterEvent::TurnTerminal {
        status: TerminalStatus::Failed(failed),
        ..
    }) = events.last()
    else {
        panic!("{events:?}");
    };
    assert_eq!(failed.retry.as_ref().map(|it| it.attempt), Some(1));
    assert!(failed.retry_started_at.is_some());
}

/// What a subagent says and calls in its own session is read in its thread, and
/// not in the one that started it.
fn task(update: &str, more: &Value) -> Value {
    let mut told = json!({"sessionUpdate": update, "toolCallId": "task-1"});
    for (key, value) in more.as_object().unwrap() {
        told[key] = value.clone();
    }
    told
}

/// The last status and the last words of the subagent that `events` tell of.
fn subagent_shown(events: &[AdapterEvent]) -> (Value, Value) {
    let mut shown = (Value::Null, Value::Null);
    for event in events {
        match event {
            AdapterEvent::SubagentUpdated { subagent, .. } => {
                shown.0 = serde_json::to_value(subagent).unwrap()["status"].clone();
            }
            AdapterEvent::TurnItemUpdated { item, .. } => {
                let item = serde_json::to_value(item).unwrap();
                if item["type"] == "assistant_message" {
                    shown.1 = item["text"].clone();
                }
            }
            _ => {}
        }
    }
    shown
}

/// A subagent that works on after its turn is told of again in the next one,
/// and then said to be over by its status alone, as updates may.
#[tokio::test]
async fn a_subagent_of_an_earlier_turn_ends_with_a_bare_status() {
    let agent = Agent::new(usual());
    let flavor = Plain {
        subagents_outlive_turns: true,
        ..Plain::default()
    };
    let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    let (mut session, prompt) = running(&agent, flavor, "full-access").await;
    let works = json!({"title": "Task", "status": "in_progress",
        "rawInput": {"subagentSession": "child-1"}});
    agent.update(0, "native-1", task("tool_call", &works));
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let mut events = session.until(over).await;
    let next = session.next_turn("again");
    let prompt = session.start(next).await;
    agent.update(0, "native-1", task("tool_call_update", &works));
    let ends = json!({"status": "completed"});
    agent.update(0, "native-1", task("tool_call_update", &ends));
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    events.extend(session.until(over).await);
    assert_eq!(subagent_shown(&events).0, "completed");
}

/// A message that takes the turn's place is no Stop: the subagent works on, and
/// what it says is read in its thread.
#[tokio::test]
async fn a_subagent_works_on_when_a_message_takes_the_place_of_its_turn() {
    let agent = Agent::new(usual());
    let flavor = Plain {
        subagents_outlive_turns: true,
        ..Plain::default()
    };
    let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    let (mut session, prompt) = running(&agent, flavor, "full-access").await;
    let input = json!({"subagentSession": "child-1"});
    let works = json!({"title": "Task", "status": "in_progress", "rawInput": input});
    agent.update(0, "native-1", task("tool_call", &works));
    let mut events = session.rest().await;
    let replaced = session.replace();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    events.extend(session.until(over).await);
    replaced.await.unwrap().unwrap();
    let next = session.next_turn("again");
    let prompt = session.start(next).await;
    let content = json!({"type": "text", "text": "Found it."});
    let said = json!({"sessionUpdate": "agent_message_chunk", "content": content});
    agent.update(0, "child-1", said);
    let ends = json!({"status": "completed", "rawInput": input});
    agent.update(0, "native-1", task("tool_call_update", &ends));
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let first = subagent_shown(&events).0;
    events.extend(session.until(over).await);
    let shown = subagent_shown(&events);
    assert_eq!(
        (first, shown),
        (json!("running"), (json!("completed"), json!("Found it.")))
    );
}

/// A turn in which a subagent of version 1 is at work, and what was shown of it.
async fn with_a_subagent(agent: &Agent) -> (Session, talia_acp::testing::Heard, Vec<AdapterEvent>) {
    let flavor = Plain {
        subagents_outlive_turns: true,
        ..Plain::default()
    };
    let (mut session, prompt) = running(agent, flavor, "full-access").await;
    let works = json!({"title": "Task", "status": "in_progress",
        "rawInput": {"subagentSession": "child-1"}});
    agent.update(0, "native-1", task("tool_call", &works));
    let events = session.rest().await;
    (session, prompt, events)
}

/// The subagent says its answer, and is said to be over.
fn finishes(agent: &Agent) {
    let content = json!({"type": "text", "text": "Found it."});
    let said = json!({"sessionUpdate": "agent_message_chunk", "content": content});
    agent.update(0, "child-1", said);
    let ends = json!({"status": "completed", "rawInput": {"subagentSession": "child-1"}});
    agent.update(0, "native-1", task("tool_call_update", &ends));
}

fn is_over(event: &AdapterEvent) -> bool {
    matches!(event, AdapterEvent::TurnTerminal { .. })
}

/// The next turn takes on what the one before carried, over or not: a launch of
/// a child whose subagent is over is of that one and changes nothing. The turn
/// after has a card of its own for it (`carryoverSubagents`).
#[tokio::test]
async fn a_child_launched_again_has_a_card_once_the_old_one_is_dropped() {
    let agent = Agent::new(usual());
    let (mut session, prompt, mut events) = with_a_subagent(&agent).await;
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    events.extend(session.until(is_over).await);
    finishes(&agent);
    events.extend(session.rest().await);
    assert_eq!(subagent_shown(&events).0, "completed");

    let launch = |id: &str| {
        let call = json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": "Task",
            "status": "in_progress", "rawInput": {"subagentSession": "child-1"}});
        agent.update(0, "native-1", call);
    };
    for (id, shown) in [("task-2", Value::Null), ("task-3", json!("running"))] {
        let next = session.next_turn("again");
        let prompt = session.start(next).await;
        launch(id);
        agent.reply(&prompt, json!({"stopReason": "end_turn"}));
        let events = session.until(is_over).await;
        assert_eq!(subagent_shown(&events).0, shown, "{id}");
    }
}

/// The next turn, run to its end.
async fn another_turn(agent: &Agent, session: &mut Session) -> Vec<AdapterEvent> {
    let next = session.next_turn("again");
    let prompt = session.start(next).await;
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.until(is_over).await
}

#[tokio::test]
async fn stop_ends_a_subagent_of_version_1() {
    let agent = Agent::new(usual());
    let (mut session, prompt, mut events) = with_a_subagent(&agent).await;
    let stopped = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    events.extend(session.until(is_over).await);
    stopped.await.unwrap().unwrap();
    assert_eq!(subagent_shown(&events).0, "interrupted");
}

#[tokio::test]
async fn a_subagent_of_version_1_fails_with_the_process_that_ran_it() {
    let agent = Agent::new(usual());
    let (mut session, _prompt, mut events) = with_a_subagent(&agent).await;
    agent.die(0);
    events.extend(session.until(is_over).await);
    assert_eq!(subagent_shown(&events).0, "failed");
}

/// The agent answered, so it lives, and so does what it runs.
#[tokio::test]
async fn a_subagent_of_version_1_works_on_after_a_prompt_the_agent_refused() {
    let agent = Agent::new(usual());
    let (mut session, prompt, mut events) = with_a_subagent(&agent).await;
    let error = json!({"code": -32603, "message": "Not now."});
    let id = &prompt.message["id"];
    agent.send(0, &json!({"jsonrpc": "2.0", "id": id, "error": error}));
    events.extend(session.until(is_over).await);
    assert_eq!(subagent_shown(&events).0, "running");
}

/// What the agent says is over in the answer to its prompt is its failure, not
/// its subagent's: what that says is read, between the turns too.
#[tokio::test]
async fn a_subagent_of_version_1_is_read_after_a_turn_that_ran_out() {
    let agent = Agent::new(usual());
    let (mut session, prompt, mut events) = with_a_subagent(&agent).await;
    agent.reply(&prompt, json!({"stopReason": "max_tokens"}));
    events.extend(session.until(is_over).await);
    assert_eq!(subagent_shown(&events).0, "running");
    finishes(&agent);
    assert_eq!(
        subagent_shown(&session.rest().await),
        (json!("completed"), json!("Found it."))
    );
}

/// After a cancel nobody asked for, nothing reads the subagent until the next
/// turn, which shows how it ended.
#[tokio::test]
async fn an_end_that_nobody_reads_is_shown_by_the_next_turn() {
    let agent = Agent::new(usual());
    let (mut session, prompt, mut events) = with_a_subagent(&agent).await;
    agent.reply(&prompt, json!({"stopReason": "cancelled"}));
    session.rest().await;
    session.clock.advance(Duration::from_secs(3)).await;
    events.extend(session.until(is_over).await);
    finishes(&agent);
    let between = subagent_shown(&session.rest().await);
    let next = subagent_shown(&another_turn(&agent, &mut session).await);
    assert_eq!(
        (between, next),
        (
            (Value::Null, Value::Null),
            (json!("completed"), Value::Null)
        )
    );
}

/// Its call has returned, it speaks on, and the turn ends before the words
/// that were held back are written.
#[tokio::test]
async fn the_last_words_of_a_subagent_that_is_over_are_written() {
    let agent = Agent::new(usual());
    let (mut session, prompt) = running(&agent, Plain::default(), "full-access").await;
    let task = json!({"sessionUpdate": "tool_call", "toolCallId": "task-1", "title": "Task",
        "status": "completed", "rawInput": {"subagentSession": "child-1"}});
    agent.update(0, "native-1", task);
    for text in ["The answer ", "is 42."] {
        let content = json!({"type": "text", "text": text});
        let said = json!({"sessionUpdate": "agent_message_chunk", "content": content});
        agent.update(0, "child-1", said);
    }
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    let mut events = session.until(over).await;
    session.clock.advance(Duration::from_secs(10)).await;
    events.extend(session.rest().await);
    let said = events.iter().rev().find_map(|event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => {
            let item = serde_json::to_value(item).unwrap();
            (item["type"] == "assistant_message").then(|| item["text"].clone())
        }
        _ => None,
    });
    assert_eq!(said, Some(json!("The answer is 42.")));
}

#[tokio::test]
async fn a_subagent_is_heard_in_its_own_thread() {
    let agent = Agent::new(usual());
    let input = open_input("full-access", None);
    let mut session = Session::open(&agent, Plain::default(), input)
        .await
        .unwrap();
    let turn = session.next_turn("go");
    let parent = turn.thread_id.clone();
    let prompt = session.start(turn).await;

    let task = |status: &str| {
        let input = json!({"subagentSession": "child-1"});
        json!({"sessionUpdate": "tool_call", "toolCallId": "task-1", "title": "Task",
               "status": status, "rawInput": input})
    };
    agent.update(0, "native-1", task("in_progress"));
    let said = |text: &str| {
        let content = json!({"type": "text", "text": text});
        json!({"sessionUpdate": "agent_message_chunk", "content": content})
    };
    agent.update(0, "child-1", said("Hel"));
    agent.update(0, "child-1", said("lo"));
    let call = json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Read file",
                      "status": "in_progress", "rawInput": {"path": "a"}});
    agent.update(0, "child-1", call);
    agent.update(0, "native-1", task("completed"));
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));

    // The last word of each item counts.
    let mut items = std::collections::BTreeMap::new();
    loop {
        match session.event().await {
            AdapterEvent::TurnItemUpdated { item, .. } => {
                let item = serde_json::to_value(&item).unwrap();
                items.insert(item["id"].to_string(), item);
            }
            AdapterEvent::TurnTerminal { .. } => break,
            _ => {}
        }
    }
    let parent = json!(parent);
    let child: Vec<&Value> = items
        .values()
        .filter(|item| item["threadId"] != parent)
        .collect();
    let message = child
        .iter()
        .find(|item| item["type"] == "assistant_message")
        .expect("the subagent's words");
    assert_eq!(message["text"], "Hello", "{child:?}");
    let call = child
        .iter()
        .find(|item| item["type"] == "dynamic_tool")
        .expect("the subagent's call");
    // Left running when the subagent ended.
    assert_eq!(
        (&call["title"], &call["status"]),
        (&json!("Read file"), &json!("interrupted")),
        "{child:?}"
    );
    assert!(
        items
            .values()
            .filter(|item| item["threadId"] == parent)
            .all(|item| item["text"] != "Hello" && item["title"] != "Read file"),
        "{items:?}"
    );
}

#[tokio::test]
async fn a_server_the_agent_cannot_reach_is_said_to_be_left_out_once() {
    let mcp = McpSessions::default();
    let remote = json!({"type": "http", "url": "https://mcp.example.com/mcp"});
    mcp.set(McpSession {
        thread_id: serde_json::from_value(json!("thread-1")).unwrap(),
        instance_id: serde_json::from_value(json!("plain")).unwrap(),
        credential_id: "credential-1".to_owned(),
        endpoint: "http://127.0.0.1:4321/mcp".to_owned(),
        authorization: Secret::new("Bearer for-this-test"),
        capabilities: Default::default(),
        subagent: false,
        tools: McpTools {
            servers: vec![McpServer {
                name: "remote".to_owned(),
                transport: serde_json::from_value(remote).unwrap(),
            }],
            ..McpTools::default()
        },
        project: None,
        missing_tools: Default::default(),
    });
    let agent = greeting(false);
    let input = open_input("full-access", None);
    let mut session = Session::open_with(&agent, Plain::default(), input, Arc::new(mcp))
        .await
        .unwrap();
    let mut said = Vec::new();
    for text in ["go", "go on"] {
        let turn = session.next_turn(text);
        let prompt = session.start(turn).await;
        agent.reply(&prompt, json!({"stopReason": "end_turn"}));
        loop {
            match session.event().await {
                AdapterEvent::TurnItemUpdated { item, .. } => {
                    let item = serde_json::to_value(&item).unwrap();
                    if item["type"] == "system_notice" {
                        said.push((item["level"].clone(), item["title"].clone()));
                    }
                }
                AdapterEvent::TurnTerminal { .. } => break,
                _ => {}
            }
        }
    }
    let title = json!("MCP servers skipped: remote");
    assert_eq!(said, [(json!("warning"), title)]);
}

/// What the session's log was given: the protocol of each frame, and whether
/// the server sent it.
#[derive(Default)]
struct Heard(std::sync::Mutex<Vec<(String, bool)>>);

impl talia_provider::SessionLog for Heard {
    fn frame(&self, protocol: &str, outgoing: bool, _decoded: bool, _payload: serde_json::Value) {
        self.0.lock().unwrap().push((protocol.to_owned(), outgoing));
    }

    fn hide(&self, _value: &serde_json::Value) {}
}

impl Heard {
    fn both_ways(&self, protocol: &str) -> bool {
        let frames = self.0.lock().unwrap();
        [true, false]
            .iter()
            .all(|outgoing| frames.contains(&(protocol.to_owned(), *outgoing)))
    }
}

#[tokio::test]
async fn what_passes_is_recorded() {
    let heard = Arc::new(Heard::default());
    let log = talia_provider::NativeLog::new(heard.clone());
    let agent = Agent::new(usual());
    let opening = Session::open(&agent, Plain::default(), open_input("full-access", None));
    log.during(opening).await.unwrap();
    assert!(heard.both_ways("acp.json-rpc"));
}
