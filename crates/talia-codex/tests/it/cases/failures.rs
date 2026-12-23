//! How a turn ends that did not go well.

use std::path::Path;

use serde_json::{Value, json};
use talia_provider::{AdapterEvent, Disposition, TerminalStatus, TurnFailure};

use super::{ROOT, ends};
use crate::play::{Play, settle, soon};

// 2606
#[tokio::test]
async fn what_a_turn_leaves_unfinished_ends_with_it() {
    let cases = [
        ("contextCompaction", "compaction", "failed", "failed"),
        ("webSearch", "web_search", "completed", "cancelled"),
        ("webSearch", "web_search", "stop", "interrupted"),
    ];
    for (native, kind, outcome, expected) in cases {
        let mut play = Play::new().await;
        let turn = play.start("go", ROOT.1).await;
        let item = |id: &str| {
            let mut item = json!({ "type": native, "id": id });
            if native == "webSearch" {
                item["query"] = json!("talia");
                item["action"] = Value::Null;
            }
            item
        };
        play.begins_item(ROOT.0, ROOT.1, item("whole")).await;
        play.item(ROOT.0, ROOT.1, item("whole")).await;
        play.begins_item(ROOT.0, ROOT.1, item("unfinished")).await;
        if outcome == "stop" {
            let stop = play.stops(&turn);
            let error = "Interrupt failed";
            soon(play.codex.refuses_with("turn/interrupt", -32000, error)).await;
            soon(stop).await.unwrap().unwrap_err();
        } else {
            let error = json!({
                "message": "Remote item stream disconnected", "codexErrorInfo": "other",
                "additionalDetails": null,
            });
            let error = (outcome == "failed").then_some(error);
            play.ends(ROOT.0, ROOT.1, outcome, json!(error)).await;
        }
        let rows = play.rows(kind).await;
        let states = |id: &str| -> Vec<Value> {
            { rows.iter() }
                .filter(|row| row["nativeItemRef"]["nativeId"] == id)
                .map(|row| row["status"].clone())
                .collect()
        };
        assert_eq!(states("unfinished"), ["running", expected]);
        assert_eq!(states("whole"), ["running", "completed"]);
        let end = match outcome {
            "stop" => "interrupted",
            other => other,
        };
        assert_eq!(ends(&mut play).await, [end]);
        if let TerminalStatus::Failed(failure) = &play.ended().await[0] {
            assert_eq!(failure.failure.message, "Remote item stream disconnected");
        }
    }
}

async fn hook(play: &mut Play, turn: &str, name: &str, status: &str, entries: Value) {
    let run = json!({
        "id": "hook", "eventName": name, "source": "project",
        "sourcePath": "/workspace/.codex/hooks.json", "scope": "turn", "executionMode": "sync",
        "handlerType": "command", "displayOrder": 1, "startedAt": 1, "status": status,
        "statusMessage": null, "completedAt": 1, "durationMs": 16, "entries": entries,
    });
    let params = json!({ "threadId": ROOT.0, "turnId": turn, "run": run });
    play.says("hook/completed", params).await;
}

// 2703
#[tokio::test]
async fn a_turn_a_hook_stopped_says_why() {
    const WHY: &str = "Save a current task checkpoint before compaction.";
    let cases = [
        (ROOT.1, "interrupted", true),
        (ROOT.1, "completed", true),
        ("other", "interrupted", false),
        (ROOT.1, "failed", false),
    ];
    for (turn, status, is_told) in cases {
        let mut play = Play::new().await;
        for native in [ROOT.1, "second"] {
            play.start(native, native).await;
            let entries = json!([
                { "kind": "warning", "text": "Unrelated hook diagnostic" },
                { "kind": "stop", "text": WHY },
            ]);
            hook(&mut play, turn, "preCompact", "stopped", entries).await;
            let end = match native {
                "second" => "interrupted",
                _ => status,
            };
            play.ends(ROOT.0, native, end, Value::Null).await;
        }
        assert_eq!(ends(&mut play).await, [status, "interrupted"]);
        let reasons = play.ended().await.into_iter().map(|end| match end {
            TerminalStatus::Completed { reason }
            | TerminalStatus::Interrupted { reason }
            | TerminalStatus::Cancelled { reason } => reason,
            TerminalStatus::Failed(_) => None,
        });
        let why = is_told.then(|| format!("preCompact hook (project): {WHY}"));
        assert_eq!(reasons.collect::<Vec<_>>(), [why, None]);
    }
}

// 2763, 2805
#[tokio::test]
async fn a_warning_of_a_hook_is_shown_without_its_colours() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    let coloured =
        "\u{1b}[1m\u{1b}[38;2;166;227;161m[catellect]\u{1b}[0m \u{1b}[1mmain*\u{1b}[0m +25 -1 ?3";
    for text in ["Test hook warning", coloured] {
        let entries = json!([{ "kind": "warning", "text": text }]);
        hook(&mut play, ROOT.1, "userPromptSubmit", "completed", entries).await;
    }
    let notices = play.rows("system_notice").await;
    let messages: Vec<_> = notices.iter().map(|row| row["message"].clone()).collect();
    assert_eq!(
        messages,
        ["Test hook warning", "[catellect] main* +25 -1 ?3"]
    );
}

// 4579
#[tokio::test]
async fn an_error_of_an_unknown_kind_fails_the_turn() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    let message = "The 'gpt' model is not supported when using Codex with a ChatGPT account.";
    let error = json!({
        "message": message, "codexErrorInfo": "modelNotFound", "additionalDetails": null,
    });
    play.ends(ROOT.0, ROOT.1, "failed", error).await;
    let [TerminalStatus::Failed(failure)] = &play.ended().await[..] else {
        panic!("it did not fail");
    };
    assert_eq!(failure.failure.message, message);
}

const ALLOWANCE_IS_BACK: &str = "2033-05-19T07:20:00.000Z";

fn exhausted() -> Value {
    json!({
        "limitId": "codex",
        "primary": { "usedPercent": 100, "resetsAt": 2_000_100_000, "windowDurationMins": 300 },
    })
}

/// How the run failed. Codex says this of the account's limits when it is
/// asked for them; `None`: it does not.
async fn failure(play: &mut Play, limits: Option<Value>) -> (TurnFailure, usize) {
    for reads in 0.. {
        if let Some(end) = play.ended().await.pop() {
            let TerminalStatus::Failed(failure) = end else {
                panic!("{end:?}");
            };
            return (*failure, reads);
        }
        let asked = soon(play.codex.request()).await;
        assert_eq!(asked["method"], "account/rateLimits/read");
        let id = &asked["id"];
        let signed_out = json!({ "code": -32600, "message": "Not signed in." });
        let answer = match &limits {
            Some(limits) => json!({ "id": id, "result": limits }),
            None => json!({ "id": id, "error": signed_out }),
        };
        play.codex.say(answer).await;
    }
    unreachable!()
}

async fn error(play: &mut Play, retries: bool, error: Value) {
    let params = json!({
        "threadId": ROOT.0, "turnId": ROOT.1, "willRetry": retries, "error": error,
    });
    play.says("error", params).await;
}

// 4153
#[tokio::test]
async fn an_error_codex_gets_over_is_shown_and_goes() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    let gone =
        |status: Value| json!({ "responseStreamDisconnected": { "httpStatusCode": status } });
    let errors = [
        ("2/5", "The response stream disconnected.", gone(json!(529))),
        (
            "waiting for network",
            "Connection failed: error sending request",
            gone(Value::Null),
        ),
    ];
    for (what, details, info) in errors {
        let told = json!({
            "message": format!("Reconnecting... {what}"),
            "additionalDetails": details, "codexErrorInfo": info,
        });
        error(&mut play, true, told).await;
    }
    play.command(ROOT, "after", "1", "inProgress").await;
    play.command(ROOT, "after", "1", "completed").await;
    play.ends(ROOT.0, ROOT.1, "completed", Value::Null).await;
    let mut rows = play.rows("error").await;
    rows.retain(|row| row.get("retry").is_some());
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["status"], "running");
    assert_eq!(rows[0]["failure"]["code"], "responseStreamDisconnected");
    let retry = json!({ "attempt": 2, "maxAttempts": 5, "retryDelayMs": null });
    assert_eq!(rows[0]["retry"], retry);
    assert_eq!(rows[2]["id"], rows[0]["id"]);
    assert_eq!(rows[2]["status"], "completed");
    assert_eq!(rows[2]["title"], "Provider recovered");
}

// 4221
#[tokio::test]
async fn a_command_the_reviewer_denied_says_why() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    play.command(ROOT, "denied", "1", "inProgress").await;
    let review = json!({
        "threadId": ROOT.0, "turnId": ROOT.1, "reviewId": "review", "targetItemId": "denied",
        "startedAtMs": 1, "completedAtMs": 2, "decisionSource": "agent",
        "action": { "type": "command", "source": "unifiedExec", "command": "rm", "cwd": "/" },
        "review": {
            "status": "denied", "riskLevel": "high", "userAuthorization": "low",
            "rationale": "Deletes a directory of unknown contents.",
        },
    });
    play.says("item/autoApprovalReview/completed", review).await;
    let item = json!({
        "type": "commandExecution", "id": "denied", "command": "rm", "cwd": "/",
        "processId": null, "status": "declined", "commandActions": [],
        "aggregatedOutput": null, "exitCode": null, "durationMs": null,
    });
    play.item(ROOT.0, ROOT.1, item).await;
    let rows = play.latest("command_execution").await;
    assert_eq!(rows[0]["status"], "cancelled");
    assert_eq!(rows[0]["toolNonExecutionKind"], "declined");
    let why = "Auto-review denied this command: Deletes a directory of unknown contents.";
    assert_eq!(rows[0]["output"], why);
}

// 4280
#[tokio::test]
async fn a_retry_that_stalls_at_a_limit_ends_the_turn() {
    const PLAIN: &str = "exceeded retry limit, last status: 429 Too Many Requests";
    const QUOTA: &str = "You’ve hit your usage limit. Try again at Nov 11th, 2033 3:37 PM.";
    let limits = json!({ "rateLimits": exhausted() });
    let cases = [
        (PLAIN, None, "provider_error", None),
        (PLAIN, Some(limits), "usage_limit", Some(ALLOWANCE_IS_BACK)),
        (QUOTA, None, "usage_limit", Some("2033-11-11T15:38:00.000Z")),
    ];
    for (details, limits, class, reset_at) in cases {
        let mut play = in_utc().await;
        play.start("go", ROOT.1).await;
        for attempt in ["1/5", "2/5"] {
            let told = json!({
                "message": format!("Reconnecting... {attempt}"), "additionalDetails": details,
                "codexErrorInfo": { "responseStreamDisconnected": { "httpStatusCode": 429 } },
            });
            error(&mut play, true, told).await;
            if attempt == "1/5" {
                play.passes(5 * 60_000).await;
            }
        }
        let is_limited = play.seen().await.iter().any(|event| {
            matches!(
                event,
                AdapterEvent::TurnItemUpdated {
                    rate_limited: Some(true),
                    ..
                }
            )
        });
        assert!(is_limited);
        play.passes(4 * 60_000).await;
        assert!(ends(&mut play).await.is_empty());
        play.passes(60_000).await;
        let asked = play.codex.serves(|method, _| match (method, &limits) {
            ("turn/interrupt", _) => Ok(json!({})),
            ("account/rateLimits/read", Some(limits)) => Ok(limits.clone()),
            ("account/rateLimits/read", None) => {
                Err(json!({ "code": -32600, "message": "Not signed in." }))
            }
            (other, _) => panic!("{other}"),
        });
        let asked = asked.await;
        play.ends(ROOT.0, ROOT.1, "interrupted", Value::Null).await;
        let reads = { asked.iter() }.any(|(method, _)| method == "account/rateLimits/read");
        let (failure, _) = failure(&mut play, None).await;
        assert_eq!(json!(failure.failure.class), class);
        assert_eq!(resets(&failure), reset_at.map(str::to_owned));
        assert_eq!(failure.retry.as_ref().unwrap().attempt, 2);
        assert_eq!(failure.rate_limited, Some(true));
        assert_eq!(reads, details == PLAIN);
    }
}

fn resets(failure: &TurnFailure) -> Option<String> {
    let failure = serde_json::to_value(&failure.failure).unwrap();
    failure["resetAt"].as_str().map(str::to_owned)
}

/// The times Codex writes are of the machine's zone.
async fn in_utc() -> Play {
    Play::with(Path::new("/nowhere"), |host| {
        host.process_env = [("TZ".into(), "UTC".into())].into_iter().collect();
    })
    .await
}

// 4365
#[tokio::test]
async fn a_failure_is_of_its_kind() {
    let http = |kind: &str, status: Value| json!({ kind: { "httpStatusCode": status } });
    let failed = |message: &str, info: Value| json!({ "message": message, "codexErrorInfo": info });
    const TOO_MANY: &str = "responseTooManyFailedAttempts";
    const GONE: &str = "responseStreamDisconnected";
    const STOPPED: &str = "Provider stopped.";
    let quota = "You’ve hit your usage limit. Try again at Nov 11th, 2033 3:37 PM.";
    let encrypted = r#"{"error":{"type":"invalid_request_error","code":"invalid_encrypted_content","message":"Encrypted content could not be decrypted."},"headers":{"x-codex-turn-state":"dummy-sensitive"},"status":400}"#;
    let details = |status: u16, text: &str| {
        let mut error = failed(STOPPED, http(TOO_MANY, json!(status)));
        error["additionalDetails"] = json!(text);
        Some(error)
    };
    // What came before, how it failed, the class, and what the message has.
    let cases = [
        (
            None,
            failed(quota, json!("usageLimitExceeded")),
            "usage_limit",
            "",
        ),
        (
            details(500, "500 detail"),
            failed(STOPPED, http(TOO_MANY, json!(429))),
            "usage_limit",
            "",
        ),
        (
            details(429, "429 detail"),
            failed(STOPPED, http(TOO_MANY, Value::Null)),
            "usage_limit",
            "429 detail",
        ),
        (
            None,
            failed("Server error", http(TOO_MANY, json!(500))),
            "provider_error",
            "",
        ),
        (
            None,
            failed("Too many requests", http(GONE, json!(429))),
            "provider_error",
            "",
        ),
        (
            None,
            failed("Connection lost.", http(GONE, Value::Null)),
            "transport_error",
            "",
        ),
        (
            None,
            failed(
                "Service unavailable",
                http("httpConnectionFailed", json!(503)),
            ),
            "provider_error",
            "",
        ),
        (
            None,
            failed(encrypted, json!("other")),
            "provider_error",
            "encrypted conversation history",
        ),
    ];
    for (before, last, class, says) in cases {
        let mut play = in_utc().await;
        play.start("go", ROOT.1).await;
        if let Some(before) = before {
            error(&mut play, false, before).await;
        }
        play.ends(ROOT.0, ROOT.1, "failed", last.clone()).await;
        let (failure, _) = failure(&mut play, None).await;
        assert_eq!(json!(failure.failure.class), class, "{last}");
        let message = &failure.failure.message;
        assert!(
            message.contains(says) && !message.contains("dummy-sensitive"),
            "{message}"
        );
        if last["message"] == quota {
            assert_eq!(
                resets(&failure).as_deref(),
                Some("2033-11-11T15:38:00.000Z")
            );
        }
        if last["message"] == "Too many requests" {
            assert_eq!(failure.rate_limited, Some(true));
        }
        if last["message"] == encrypted {
            let code = json!(failure.failure.code);
            assert_eq!(code, "invalid_encrypted_content");
        }
        let is_reusable = play.seen().await.iter().any(|event| {
            matches!(
                event,
                AdapterEvent::TurnTerminal {
                    disposition: Disposition::Reusable,
                    ..
                }
            )
        });
        assert!(is_reusable);
    }
}

// 4504
#[tokio::test]
async fn a_limit_says_when_it_ends_as_soon_as_codex_does() {
    let limit = json!({ "message": "Usage limit reached", "codexErrorInfo": "usageLimitExceeded" });
    let limits = json!({
        "rateLimits": { "limitId": "premium", "primary": { "usedPercent": 100 } },
        "rateLimitsByLimitId": { "codex": exhausted() },
    });

    // Codex is asked.
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    play.ends(ROOT.0, ROOT.1, "failed", limit.clone()).await;
    let (first, reads) = failure(&mut play, Some(limits.clone())).await;
    assert_eq!(reads, 1);
    assert_eq!(json!(first.failure.class), "usage_limit");
    assert_eq!(resets(&first).as_deref(), Some(ALLOWANCE_IS_BACK));

    // It says something newer before it answers.
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    play.ends(ROOT.0, ROOT.1, "failed", limit.clone()).await;
    let id = soon(play.codex.asked("account/rateLimits/read")).await;
    let mut newer = exhausted();
    newer["primary"]["resetsAt"] = json!(2_000_200_000);
    play.says("account/rateLimits/updated", json!({ "rateLimits": newer }))
        .await;
    play.codex.say(json!({ "id": id, "result": limits })).await;
    settle().await;
    let (second, _) = failure(&mut play, None).await;
    assert_eq!(resets(&second).as_deref(), Some("2033-05-20T11:06:40.000Z"));

    // It says so after the turn.
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    play.ends(ROOT.0, ROOT.1, "failed", limit).await;
    let (third, _) = failure(&mut play, None).await;
    assert_eq!(json!(third.failure.class), "usage_limit");
    play.says(
        "account/rateLimits/updated",
        json!({ "rateLimits": exhausted() }),
    )
    .await;
    let rows = play.latest("error").await;
    assert_eq!(
        rows.last().unwrap()["failure"]["resetAt"],
        ALLOWANCE_IS_BACK
    );
}

// 5742
#[tokio::test]
async fn a_command_of_a_failed_turn_fails_before_it() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    play.command(ROOT, "command", "99", "inProgress").await;
    let error = json!({ "message": "provider failed mid-command" });
    play.ends(ROOT.0, ROOT.1, "failed", error).await;
    assert_eq!(ends(&mut play).await, ["failed"]);
    let before = { play.seen().await.iter() }
        .take_while(|event| !matches!(event, AdapterEvent::TurnTerminal { .. }))
        .filter_map(|event| match event {
            AdapterEvent::TurnItemUpdated { item, .. } => serde_json::to_value(&**item).ok(),
            _ => None,
        })
        .any(|row| row["type"] == "command_execution" && row["status"] == "failed");
    assert!(before);
    assert!(!play.runtime.has_background_work(None).await);
}
