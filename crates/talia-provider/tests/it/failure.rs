//! `failure.rs` against upstream's answers (tests/upstream/record.sh).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_model::{ProviderDriverKind, Timestamp};
use talia_provider::AdapterError;
use talia_provider::failure::*;

type Cause = std::sync::Arc<dyn std::error::Error + Send + Sync>;

/// A plain error of no known type.
#[derive(Debug, thiserror::Error)]
#[error("{text}")]
struct Other {
    text: String,
    #[source]
    cause: Option<Cause>,
}

fn cause(value: &Value) -> Cause {
    let driver = "codex".parse::<ProviderDriverKind>().unwrap();
    let text = value["message"].as_str().unwrap_or_default().to_owned();
    let inner = value.get("cause").map(cause);
    let adapter = match value["_tag"].as_str().unwrap_or_default() {
        "ProviderAdapterTurnStartError" => AdapterError::TurnStart {
            driver,
            thread: "t".parse().unwrap(),
            provider_thread: "p".parse().unwrap(),
            run: "r".parse().unwrap(),
            refused_before_prompt: false,
            cause: inner,
        },
        "ProviderAdapterEventStreamError" => AdapterError::EventStream {
            driver,
            session: "s".parse().unwrap(),
            detached_thread: None,
            raised_by_server: false,
            cause: inner,
        },
        "ProviderAdapterOpenSessionError" => AdapterError::OpenSession {
            driver,
            session: "s".parse().unwrap(),
            requires_sign_in: false,
            cause: inner,
        },
        "ProviderAdapterResumeThreadError" => AdapterError::ResumeThread {
            driver,
            session: "s".parse().unwrap(),
            thread: "p".parse().unwrap(),
            cause: inner,
        },
        "ProviderAdapterThreadInUseError" => AdapterError::ThreadInUse {
            driver,
            thread: "p".parse().unwrap(),
            detail: text,
        },
        "ProviderAdapterProtocolError" => AdapterError::Protocol {
            driver,
            detail: "d".to_owned(),
            reason: match value["reason"].as_str() {
                Some("previous_turn_active") => Some("previous_turn_active"),
                Some("attachment_unreadable") => Some("attachment_unreadable"),
                Some(_) => Some("something else"),
                None => None,
            },
            payload: None,
            cause: inner,
        },
        "ProviderSetupError" => return Arc::new(UserFacing(text)),
        "ContextHandoffBudgetError" => return Arc::new(UserFacing(HANDOFF_BUDGET.to_owned())),
        "ContextHandoffBackgroundWorkError" => {
            return Arc::new(UserFacing(HANDOFF_BACKGROUND_WORK.to_owned()));
        }
        "ContextHandoffDeliveryUncertainError" => return Arc::new(HandoffDeliveryUncertain),
        "ProviderCompactionUnsupportedError" => AdapterError::CompactionUnsupported {
            driver,
            thread: "p".parse().unwrap(),
        },
        // talia-acp says so for this code.
        "AcpRequestError" if value["code"] == -32000 => {
            let answered = Other { text, cause: inner };
            return Arc::new(SignInRequired(Arc::new(answered)));
        }
        "AcpProcessExitedError" | "CodexAppServerProcessExitedError" => {
            return Arc::new(ProcessExited {
                code: value["code"].as_i64().map(|code| code.try_into().unwrap()),
                signal: value["signal"].as_str().map(str::to_owned),
                stderr: value["stderr"].as_str().map(str::to_owned),
            });
        }
        _ => return Arc::new(Other { text, cause: inner }),
    };
    Arc::new(adapter)
}

fn read<T: serde::de::DeserializeOwned>(value: &Value) -> Option<T> {
    (!value.is_null()).then(|| serde_json::from_value(value.clone()).unwrap())
}

fn place(input: &Value) -> FailurePlace {
    FailurePlace {
        id: read(&input["id"]),
        driver: read(&input["driver"]).unwrap(),
        thread: read(&input["threadId"]).unwrap(),
        run: read(&input["runId"]),
        node: read(&input["nodeId"]),
        provider_thread: read(&input["providerThreadId"]).unwrap(),
        provider_turn: read(&input["providerTurnId"]).unwrap(),
        ordinal: input["itemOrdinal"].as_u64().unwrap(),
    }
}

fn answer(case: &Value) -> Value {
    let input = &case["input"];
    let text = |key: &str| input[key].as_str();
    match case["fn"].as_str().unwrap() {
        "makeProviderFailure" => {
            let cause = input.get("cause").map(cause);
            let failure = provider_failure(FailureInput {
                cause: cause.as_ref().map(|cause| cause as _),
                message: text("message"),
                code: text("code"),
                class: read(&input["class"]),
                retryable: input["retryable"].as_bool(),
                reset_at: text("resetAt"),
                verification_url: text("verificationUrl"),
            });
            json!({
                "output": failure,
                "known": cause.and_then(|cause| known_message(&cause)),
            })
        }
        "providerProcessExitGuidance" => json!({
            "output": process_exit_guidance(input.as_str()),
        }),
        "makeProviderFailureTurnItem" => json!({
            "output": failure_item(
                place(input),
                read(&input["failure"]).unwrap(),
                read(&input["retry"]),
                read(&input["retryStartedAt"]),
                read::<Timestamp>(&input["occurredAt"]).unwrap(),
            ),
        }),
        "makeProviderRetryTurnItem" => json!({
            "output": retry_item(
                place(input),
                read(&input["failure"]).unwrap(),
                read(&input["retry"]).unwrap(),
                read(&input["status"]).unwrap(),
                read::<Timestamp>(&input["startedAt"]).unwrap(),
                read::<Timestamp>(&input["updatedAt"]).unwrap(),
            ),
        }),
        other => panic!("unknown function {other}"),
    }
}

#[test]
fn answers_as_upstream() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../upstream/failure.json")).unwrap();
    let mut wrong = Vec::new();
    for case in &cases {
        let mut expected = json!({ "output": case["output"] });
        if let Some(known) = case.get("known") {
            expected["known"] = known.clone();
        }
        let actual = answer(case);
        if actual != expected {
            wrong.push(format!(
                "{} {}\n  upstream {expected}\n  talia    {actual}",
                case["fn"], case["input"]
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ:\n{}",
        wrong.len(),
        cases.len(),
        wrong[..wrong.len().min(12)].join("\n")
    );
}

/// Errors that pass through several `Arc`s are still recognised.
#[test]
fn sees_through_shared_causes() {
    let inner: Cause = Arc::new(UserFacing("Install it first.".to_owned()));
    let outer: Cause = Arc::new(Other {
        text: "outer".to_owned(),
        cause: Some(Arc::new(inner)),
    });
    assert_eq!(known_message(&outer).as_deref(), Some("Install it first."));
}
