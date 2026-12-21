//! Request ids, timeouts, cancellation, stdin's lifetime, closing and exits.
//! The clock is paused, so no test waits.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude_cli::handlers::{
    CanUseTool, HandlerError, PermissionResult, ToolPermissionRequest,
};
use talia_claude_cli::{Error, ExitStatus, Options, UserMessage};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::support::{drain, initialize, lock, options, start};

/// Hands each permission request to the test, which answers it.
#[derive(Clone)]
struct Ask(mpsc::UnboundedSender<Asked>);

struct Asked {
    request: ToolPermissionRequest,
    cancel: CancellationToken,
    answer: oneshot::Sender<Option<PermissionResult>>,
}

#[async_trait]
impl CanUseTool for Ask {
    async fn can_use_tool(
        &self,
        request: ToolPermissionRequest,
        cancel: CancellationToken,
    ) -> Result<Option<PermissionResult>, HandlerError> {
        let (answer, receiver) = oneshot::channel();
        let _ = self.0.send(Asked {
            request,
            cancel,
            answer,
        });
        receiver
            .await
            .map_err(|_| HandlerError("dropped".to_owned()))
    }
}

fn asking() -> (Options, mpsc::UnboundedReceiver<Asked>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let mut options = options();
    options.can_use_tool = Some(Arc::new(Ask(sender)));
    (options, receiver)
}

fn permission(id: &str) -> Value {
    json!({"type": "control_request", "request_id": id, "request": {
        "subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "ls"},
        "tool_use_id": "toolu_1",
    }})
}

fn deny() -> PermissionResult {
    PermissionResult::Deny {
        message: "no".to_owned(),
        interrupt: false,
        classification: None,
    }
}

fn result() -> Value {
    json!({"type": "result", "subtype": "success", "is_error": false, "num_turns": 1, "result": ""})
}

fn state(state: &str) -> Value {
    json!({"type": "system", "subtype": "session_state_changed", "state": state, "sdk_host_only": true})
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_request_is_not_cancelled_in_the_cli() {
    let (query, mut messages, mut cli) = start(options());
    initialize(&mut cli).await;

    let started = Instant::now();
    let answer = query
        .request_with_timeout(json!({"subtype": "interrupt"}), Duration::from_secs(10))
        .await;
    assert!(matches!(answer, Err(Error::Timeout)));
    assert_eq!(started.elapsed(), Duration::from_secs(10));

    let request = cli.json().await;
    // A late answer is dropped, and the next line is the next request.
    cli.succeed(&request, None).await;
    let next = tokio::spawn({
        let query = query.clone();
        async move { query.get_settings().await }
    });
    let request = cli.json().await;
    assert_eq!(request["request"]["subtype"], "get_settings");
    cli.succeed(&request, Some(json!({"a": 1}))).await;
    assert_eq!(next.await.expect("joins").expect("ok"), json!({"a": 1}));
    cli.exit(0);
    assert!(drain(&mut messages).await.1.is_none());
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_request_tells_the_cli() {
    let (query, _messages, mut cli) = start(options());
    initialize(&mut cli).await;

    let cancel = CancellationToken::new();
    let call = tokio::spawn({
        let (query, cancel) = (query.clone(), cancel.clone());
        async move {
            query
                .request_cancellable(json!({"subtype": "get_context_usage"}), cancel)
                .await
        }
    });
    let request = cli.json().await;
    cancel.cancel();
    assert!(matches!(call.await.expect("joins"), Err(Error::Cancelled)));
    assert_eq!(
        cli.json().await,
        json!({"type": "control_cancel_request", "request_id": request["request_id"]})
    );
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_arrives_before_its_request_is_kept() {
    let (query, mut messages, mut cli) = start(options());
    initialize(&mut cli).await;

    // The next id of `SequentialIds`, answered early.
    cli.write(&json!({"type": "control_response", "response": {
        "subtype": "error", "request_id": "req-2", "error": "too soon",
    }}))
    .await;
    cli.write(&json!({"type": "marker"})).await;
    messages.next().await.expect("the marker").expect("ok");
    let answer = query.get_settings().await;
    assert_eq!(answer.expect_err("refused").to_string(), "too soon");
}

#[tokio::test(start_paused = true)]
async fn a_withdrawn_permission_request_cancels_the_handler() {
    let (options, mut asked) = asking();
    let (_query, _messages, mut cli) = start(options);
    initialize(&mut cli).await;

    cli.write(&permission("p1")).await;
    let ask = asked.recv().await.expect("asked");
    assert_eq!(ask.request.request_id, "p1");
    assert_eq!(ask.request.tool_name, "Bash");
    // Delivered twice while the first is in flight: asked once.
    cli.write(&permission("p1")).await;
    cli.write(&json!({"type": "control_cancel_request", "request_id": "p1"}))
        .await;
    ask.cancel.cancelled().await;
    // The SDK still writes what the callback then returns.
    ask.answer.send(Some(deny())).expect("waiting");
    assert_eq!(cli.json().await["response"]["request_id"], "p1");
    assert!(asked.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn a_failing_handler_answers_with_its_error() {
    let (options, mut asked) = asking();
    let (_query, _messages, mut cli) = start(options);
    initialize(&mut cli).await;

    cli.write(&permission("p1")).await;
    drop(asked.recv().await.expect("asked").answer);
    assert_eq!(
        cli.line().await.expect("a line"),
        r#"{"type":"control_response","response":{"subtype":"error","request_id":"p1","error":"dropped"}}"#
    );
}

#[tokio::test(start_paused = true)]
async fn stdin_stays_open_until_the_cli_is_idle() {
    let (options, _asked) = asking();
    let (query, _messages, mut cli) = start(options);
    initialize(&mut cli).await;

    query.send(UserMessage::text("hi")).expect("sent");
    cli.line().await.expect("the prompt");
    query.end_input();
    assert!(matches!(
        query.send(UserMessage::text("late")),
        Err(Error::Closed)
    ));
    cli.write(&state("running")).await;
    cli.write(&result()).await;

    // Still open: a permission request after the result is answered.
    let early = tokio::time::timeout(Duration::from_secs(5), cli.line()).await;
    assert!(early.is_err(), "stdin closed: {early:?}");
    let started = Instant::now();
    cli.write(&state("idle")).await;
    assert_eq!(cli.line().await, None);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn without_an_idle_stdin_closes_ten_minutes_after_the_result() {
    let (options, _asked) = asking();
    let (query, _messages, mut cli) = start(options);
    initialize(&mut cli).await;

    query.send(UserMessage::text("hi")).expect("sent");
    cli.line().await.expect("the prompt");
    cli.write(&state("running")).await;
    cli.write(&result()).await;
    query.end_input();

    // Waiting for an approval stops the clock.
    cli.write(&state("requires_action")).await;
    tokio::time::sleep(Duration::from_secs(3600)).await;
    let started = Instant::now();
    cli.write(&state("running")).await;
    let closed = tokio::time::timeout(Duration::from_secs(3600), async {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Ok(line) = tokio::time::timeout(Duration::from_millis(1), cli.line()).await {
                return line;
            }
        }
    })
    .await
    .expect("stdin closes");
    assert_eq!(closed, None);
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(600) && waited < Duration::from_secs(603),
        "{waited:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn closing_fails_what_is_pending_and_escalates_to_signals() {
    let (options, mut asked) = asking();
    let (query, mut messages, mut cli) = start(options);
    initialize(&mut cli).await;

    cli.write(&permission("p1")).await;
    let ask = asked.recv().await.expect("asked");
    let pending = tokio::spawn({
        let query = query.clone();
        async move { query.get_settings().await }
    });
    cli.json().await;

    query.close();
    assert!(matches!(pending.await.expect("joins"), Err(Error::Closed)));
    ask.cancel.cancelled().await;
    // Nothing is written for a request that was in flight.
    let _ = ask.answer.send(Some(deny()));
    assert_eq!(cli.line().await, None);
    let (delivered, failure) = drain(&mut messages).await;
    assert!(delivered.is_empty() && failure.is_none());
    assert!(matches!(query.get_settings().await, Err(Error::Closed)));

    assert!(lock(&cli.signals).is_empty());
    tokio::time::sleep(Duration::from_millis(2001)).await;
    assert_eq!(*lock(&cli.signals), ["SIGTERM"]);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(*lock(&cli.signals), ["SIGTERM", "SIGKILL"]);
}

#[tokio::test(start_paused = true)]
async fn dropping_the_query_closes_it() {
    let (query, messages, mut cli) = start(options());
    initialize(&mut cli).await;
    drop(query);
    drop(messages);
    assert_eq!(cli.line().await, None);
}

#[tokio::test(start_paused = true)]
async fn a_failed_exit_fails_initialize_and_the_stream() {
    let (query, mut messages, mut cli) = start(options());
    cli.line().await.expect("initialize");
    cli.exit(2);

    let failure = query.initialization_result().await.expect_err("failed");
    assert_eq!(
        failure.to_string(),
        "Claude Code process exited with code 2"
    );
    let (delivered, failure) = drain(&mut messages).await;
    assert!(delivered.is_empty());
    let status = ExitStatus {
        code: Some(2),
        signal: None,
    };
    assert!(matches!(failure, Some(Error::Exited { status: s, .. }) if s == status));
    assert!(matches!(
        query.send(UserMessage::text("x")),
        Err(Error::Closed)
    ));
}

#[tokio::test(start_paused = true)]
async fn a_line_that_is_not_json_is_skipped() {
    let (_query, mut messages, mut cli) = start(options());
    initialize(&mut cli).await;
    cli.write_raw("npm warn something").await;
    cli.write_raw("").await;
    cli.write_raw("{\"type\":\"assistant\",\"message\":{\"content\":\"a\\ud800\"}}")
        .await;
    cli.exit(0);
    let (delivered, failure) = drain(&mut messages).await;
    assert!(failure.is_none());
    assert_eq!(delivered.len(), 1);
    // Half a surrogate pair is held as talia-json holds it, so it is written
    // back as the same escape.
    let content = &delivered[0]["message"]["content"];
    assert_eq!(talia_json::stringify(content), "\"a\\ud800\"");
}

#[tokio::test(start_paused = true)]
async fn stderr_reaches_the_handler_of_a_scripted_cli() {
    use talia_claude_cli::fake::{Script, ScriptedSpawner, Step};
    use talia_claude_cli::{Query, SequentialIds};

    let spawner = ScriptedSpawner::new();
    spawner.push(
        Script::new()
            .initialize()
            .expect_user()
            .ask("p1", permission("p1")["request"].clone())
            .expect_answer("p1")
            .step(Step::Wait("go".to_owned()))
            .step(Step::Stderr("boom\n".to_owned()))
            .step(Step::Crash(9)),
    );
    let seen = Arc::new(Mutex::new(String::new()));
    let (mut options, mut asked) = asking();
    let sink = Arc::clone(&seen);
    options.on_stderr = Some(Arc::new(move |chunk: &str| lock(&sink).push_str(chunk)));
    let (query, mut messages) =
        Query::start(options, &spawner, Arc::new(SequentialIds::default())).expect("starts");

    query.initialization_result().await.expect("initialized");
    query.send(UserMessage::text("hi")).expect("sent");
    let ask = asked.recv().await.expect("asked");
    ask.answer.send(Some(deny())).expect("waiting");
    spawner.gates.open("go");

    let (_, failure) = drain(&mut messages).await;
    let failure = failure.expect("the crash");
    assert_eq!(
        failure.to_string(),
        "Claude Code process terminated by signal SIGKILL"
    );
    assert!(matches!(failure, Error::Exited { stderr, .. } if stderr == "boom\n"));
    assert_eq!(*lock(&seen), "boom\n");
    assert_eq!(spawner.commands().len(), 1);
    assert!(spawner.lines().iter().any(|l| l.contains("\"deny\"")));
}
