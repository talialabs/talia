//! Errors of Codex: what they mean, and the row a retry shows.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::Value;
use talia_contracts::OrchestrationV2ProviderFailureClass as Class;
use talia_contracts::OrchestrationV2TurnItemStatus as TurnItemStatus;
use talia_model::*;
use talia_prims::datetime::Zone;
use talia_prims::js;
use talia_provider::failure::{FailureInput, FailurePlace, provider_failure, retry_item};

use super::turn::Turn;
use crate::adapter::driver;
use crate::limits;

/// The last error Codex reported without another attempt.
#[derive(Clone, Debug)]
pub(super) struct LatestFailure {
    pub message: String,
    pub code: Option<String>,
    pub info: Value,
    /// It is a rate limit, and only the account says whether that is its quota.
    pub needs_quota_check: bool,
    pub failure: ProviderFailure,
}

/// The attempts Codex makes by itself (`ActiveCodexProviderRetry`).
#[derive(Clone, Debug)]
pub(super) struct Retry {
    pub message: String,
    pub code: Option<String>,
    pub details: Option<String>,
    pub info: Value,
    pub retry: ProviderRetry,
    pub failure: ProviderFailure,
    pub started_at: Timestamp,
    pub ordinal: i64,
    pub id: Option<TurnItemId>,
    /// The row of a run that was tried again stays with the turn that failed.
    pub place: Option<FailurePlace>,
}

/// `codexErrorInfoCode`: a name, or an object whose only key is the name.
pub(super) fn code_of(info: &Value) -> Option<&str> {
    match info {
        Value::String(code) => Some(code),
        Value::Object(fields) => fields.keys().next().map(String::as_str),
        _ => None,
    }
}

/// `codexErrorHttpStatus`.
pub(super) fn http_status(info: &Value) -> Option<i64> {
    info.as_object()?.values().next()?["httpStatusCode"].as_i64()
}

/// The status of the last attempt before Codex gave up.
fn exhaustion_status(info: &Value) -> Option<i64> {
    info["responseTooManyFailedAttempts"]["httpStatusCode"].as_i64()
}

pub(super) fn is_usage_limit(code: Option<&str>, info: &Value) -> bool {
    matches!(code, Some("usageLimitExceeded" | "rateLimitExceeded"))
        || exhaustion_status(info) == Some(429)
}

/// `codexTerminalFailureClass`.
pub(super) fn terminal_class(info: &Value, code: Option<&str>) -> Class {
    if is_usage_limit(code, info) {
        return Class::UsageLimit;
    }
    let transport = [
        "responseStreamDisconnected",
        "responseStreamConnectionFailed",
        "httpConnectionFailed",
    ]
    .iter()
    .find_map(|key| info.get(key));
    if transport.is_some_and(|transport| transport["httpStatusCode"].is_null()) {
        Class::TransportError
    } else {
        Class::ProviderError
    }
}

/// `codexTerminalErrorNeedsEvidence`: it says that it failed, and not why.
pub(super) fn needs_evidence(info: &Value, code: Option<&str>) -> bool {
    code == Some("other")
        || (code == Some("responseTooManyFailedAttempts") && exhaustion_status(info).is_none())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Known {
    message: String,
    usage_limit: bool,
}

static KNOWN: LazyLock<HashMap<String, Known>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/managed_failures.json"))
        .expect("the embedded table is generated and tested")
});

struct Managed {
    code: String,
    message: String,
    usage_limit: bool,
}

fn unwrap_error(value: &Value) -> Value {
    let parsed = match value {
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(parsed) => parsed,
            Err(_) => return value.clone(),
        },
        other => other.clone(),
    };
    match parsed.get("error") {
        Some(error) => error.clone(),
        None => parsed,
    }
}

fn sharing_code(value: &Value) -> Option<String> {
    let error = unwrap_error(value);
    let code = error.get("code").unwrap_or(&error).as_str()?;
    KNOWN.contains_key(code).then(|| code.to_owned())
}

/// `classifyCodexManagedError`: a failure ChatGPT's own service names.
fn managed(value: &Value) -> Option<Managed> {
    const UNSUPPORTED: &str = "subscription_sharing_unsupported_capability";
    let error = unwrap_error(value);
    let messages: Vec<Value> = match &error {
        Value::String(_) => vec![error.clone()],
        Value::Object(fields) => ["message", "additionalDetails"]
            .iter()
            .filter_map(|key| fields.get(*key))
            .filter(|message| message.is_string())
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    let text = |message: &Value| message.as_str().unwrap_or_default().to_owned();
    let code = sharing_code(&error)
        .or_else(|| messages.iter().find_map(sharing_code))
        .or_else(|| {
            let limit = "has reached their Subscription Sharing usage limit";
            let named = messages.iter().any(|message| text(message).contains(limit));
            named.then(|| "subscription_sharing_usage_limit_exceeded".to_owned())
        })?;
    let known = &KNOWN[&code];
    let all: Vec<String> = messages.iter().map(text).collect();
    let all = all.join(" ");
    let message = if code == UNSUPPORTED && all.contains("tool 'namespace'") {
        "Codex sent a tool namespace that ChatGPT sharing does not support. Use another provider for this request."
    } else if code == UNSUPPORTED && all.contains("additional_tools") {
        "Codex sent an input item that ChatGPT sharing does not support. Use another provider for this request."
    } else {
        &known.message
    };
    Some(Managed {
        message: message.to_owned(),
        usage_limit: known.usage_limit,
        code,
    })
}

/// Whether the failure is a limit of a shared subscription, whose reset the
/// account's allowance does not tell.
pub(super) fn is_sharing_limit(failure: &ProviderFailure) -> bool {
    let code = failure.code.as_ref().map(|code| code.as_str().into());
    code.and_then(|code: Value| managed(&code))
        .is_some_and(|managed| managed.usage_limit)
}

/// `withCodexManagedFailure(makeProviderFailure(..), error)`.
pub(super) fn failure(input: FailureInput<'_>, native: &Value) -> ProviderFailure {
    let mut failure = provider_failure(input);
    if let Some(managed) = managed(native) {
        if let Ok(message) = managed.message.as_str().try_into() {
            failure.message = message;
        }
        failure.code = managed.code.as_str().try_into().ok();
        if managed.usage_limit {
            failure.class = Class::UsageLimit;
        }
    }
    failure
}

/// `failureResetAt`. With `text`, the time in the failure's message counts too.
pub(super) fn reset_at(
    failure: &ProviderFailure,
    snapshot: Option<&Value>,
    text: Option<(Timestamp, &Zone)>,
) -> Option<String> {
    if is_sharing_limit(failure) {
        return None;
    }
    limits::exhausted(snapshot, text.map(|(failed_at, _)| failed_at))
        .and_then(|limit| limit.reset_at)
        .or_else(|| {
            let (failed_at, zone) = text?;
            limits::reset_in_text(failure.message.as_str(), failed_at, zone)
        })
}

/// `parseCodexRetryProgress`: "2/5" of "Reconnecting... 2/5".
fn progress(message: &str) -> Option<(u64, u64)> {
    regex!(OF, r"(?-u:\b)([0-9]+)\s*/\s*([0-9]+)(?-u:\b)");
    let found = OF.captures(message)?;
    let (attempt, max) = (found[1].parse().ok()?, found[2].parse().ok()?);
    (attempt >= 1 && max >= 1).then_some((attempt, max))
}

/// `codexFailureItemKey`: each episode after a recovery has a row of its own.
pub(super) fn failure_key(turn: &Turn) -> String {
    let key = format!("terminal-failure:{}", turn.id);
    match turn.recovered {
        0 => key,
        recovered => format!("{key}:{recovered}"),
    }
}

/// `codexFailureItemId`: `None` for the turn's usual failure row.
pub(super) fn failure_item_id(turn: &Turn) -> Option<TurnItemId> {
    (turn.recovered > 0)
        .then(|| derive::turn_item_from_provider_item(&driver(), &failure_key(turn)))
}

/// The non-blank text, or nothing.
pub(super) fn text_of(value: &Value) -> Option<&str> {
    value.as_str().map(js::trim).filter(|text| !text.is_empty())
}

/// An `error` notification without another attempt.
pub(super) fn latest(error: &Value) -> LatestFailure {
    let info = &error["codexErrorInfo"];
    let code = code_of(info);
    let message = error["message"].as_str().unwrap_or_default();
    LatestFailure {
        message: message.to_owned(),
        code: code.map(str::to_owned),
        info: info.clone(),
        needs_quota_check: false,
        failure: failure(
            FailureInput {
                message: Some(text_of(&error["additionalDetails"]).unwrap_or(message)),
                code,
                class: Some(terminal_class(info, code)),
                ..FailureInput::default()
            },
            error,
        ),
    }
}

/// An `error` notification that announces another attempt.
pub(super) fn retry(
    error: &Value,
    previous: Option<Retry>,
    turn: &mut Turn,
    now: Timestamp,
) -> Option<Retry> {
    let info = &error["codexErrorInfo"];
    let code = code_of(info);
    let message = error["message"].as_str().unwrap_or_default();
    let progress = progress(message);
    let before = previous.as_ref().map_or(0, |it| it.retry.attempt);
    let attempt = progress.map_or(before + 1, |(attempt, _)| attempt);
    let transport =
        code.is_some_and(|code| code.starts_with("http") || code.starts_with("responseStream"));
    let class = if is_usage_limit(code, info) {
        Class::UsageLimit
    } else if transport {
        Class::TransportError
    } else {
        Class::ProviderError
    };
    let details = text_of(&error["additionalDetails"]);
    let failure = failure(
        FailureInput {
            message: Some(details.unwrap_or(message)),
            code,
            class: Some(class),
            retryable: Some(true),
            ..FailureInput::default()
        },
        error,
    );
    let (id, started_at, ordinal, place) = match previous {
        Some(before) => (before.id, before.started_at, before.ordinal, before.place),
        None => {
            let key = failure_key(turn);
            (
                failure_item_id(turn),
                now,
                turn.position(&key, now).ordinal,
                None,
            )
        }
    };
    Some(Retry {
        message: message.to_owned(),
        code: code.map(str::to_owned),
        details: match details {
            Some(_) => error["additionalDetails"].as_str().map(str::to_owned),
            None => Some(message.to_owned()),
        },
        info: info.clone(),
        retry: ProviderRetry {
            attempt,
            // Codex names no limit while it waits for the network.
            max_attempts: progress.map(|(_, max)| max),
            retry_delay_ms: None,
        },
        failure,
        started_at,
        ordinal,
        id,
        place,
    })
}

/// `codexRetryTurnItem`.
pub(super) fn retry_row(
    turn: &Turn,
    retry: &Retry,
    status: TurnItemStatus,
    now: Timestamp,
) -> TurnItem {
    let own = || place(turn, retry.id.clone(), retry.ordinal);
    retry_item(
        retry.place.clone().unwrap_or_else(own),
        retry.failure.clone(),
        retry.retry.clone(),
        status,
        retry.started_at,
        now,
    )
}

pub(super) fn place(turn: &Turn, id: Option<TurnItemId>, ordinal: i64) -> FailurePlace {
    FailurePlace {
        id,
        driver: driver(),
        thread: turn.thread.clone(),
        run: turn.run.clone(),
        node: Some(turn.node.clone()),
        provider_thread: turn.provider_thread.id.clone(),
        provider_turn: turn.id.clone(),
        ordinal: u64::try_from(ordinal).unwrap_or(0),
    }
}
