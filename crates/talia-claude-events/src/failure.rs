//! Failures of a turn and the text they show (`provider-core`'s `failure.ts`
//! and the parts of `ClaudeAdapter.ts` that read a `result`).

use regex::Captures;
use serde_json::Value;
use talia_contracts::OrchestrationV2ProviderFailureClass;
use talia_model::{ProviderFailure, ProviderRetry, Timestamp};
use talia_prims::js;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) type Class = OrchestrationV2ProviderFailureClass;

use crate::frames::{ResultFrame, str_of};
use crate::items::{Common, Status, item, item_id, non_blank};
use crate::turn::TurnState;

/// Silence after an attempt, or without an answer, that fails the turn.
pub(crate) const RETRY_BUDGET_MS: i64 = 10 * 60 * 1000;

const MAX_MESSAGE: usize = 4_096;
const MAX_CODE: usize = 128;
const DEFAULT_MESSAGE: &str = "Provider turn failed.";
const REQUEST_TOO_LARGE: &str = "This thread's request is too large for the provider (HTTP 413), so retrying fails the same way. Start a fresh session with /clear, or continue in a new thread.";

macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($pattern).expect("a constant pattern"));
    };
}
pub(crate) use regex;

regex!(
    TOO_LARGE_STATUS,
    r"(?i)^\s*(?:(?:API Error|Error|HTTP|status)(?:\s*:)?\s*)?413\b"
);
regex!(
    TOO_LARGE_REASON,
    r"\b(?:Request Entity|Payload|Content) Too Large\b"
);
regex!(URL, r#"(?i)\bhttps?://[^\s<>"']+"#);
regex!(AUTH_SCHEME, r"(?i)\b(Bearer|Basic)\s+[^\s,;]+");
regex!(
    QUOTED_SECRET,
    r#"(?i)(["'][\w-]*(?:access[_-]?token|api[_-]?key|authorization|credential|password|secret|token)["']\s*:\s*["'])[^"']*(["'])"#
);
regex!(
    PLAIN_SECRET,
    r#"(?i)(^|[^\w-])([\w-]*(?:access[_-]?token|api[_-]?key|authorization|credential|password|secret|token)\b\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,;]+)"#
);
regex!(SECRET_KEY, r"\bsk-[A-Za-z0-9_-]{16,}\b");

fn redact_url(found: &Captures<'_>) -> String {
    let whole = &found[0];
    let candidate = whole.trim_end_matches([')', ',', '.', ';', '!', '?', ']']);
    let trailing = &whole[candidate.len()..];
    let Ok(mut url) = url::Url::parse(candidate) else {
        return "[REDACTED_URL]".to_owned();
    };
    // An http URL always has a host, so these cannot fail.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    format!("{url}{trailing}")
}

fn redact(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|ch| match ch {
            '\0'..='\u{8}' | '\u{b}'..='\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}' => ' ',
            _ => ch,
        })
        .collect();
    let text = URL.replace_all(&text, redact_url);
    let text = AUTH_SCHEME.replace_all(&text, "$1 [REDACTED]");
    let text = QUOTED_SECRET.replace_all(&text, "${1}[REDACTED]$2");
    let text = PLAIN_SECRET.replace_all(&text, "$1${2}[REDACTED]");
    let text = SECRET_KEY.replace_all(&text, "[REDACTED]");
    js::trim(&text).to_owned()
}

fn bounded(text: &str, max: usize) -> String {
    let redacted = redact(text);
    if js::utf16_len(&redacted) <= max {
        return redacted;
    }
    let mut length = 0;
    let mut prefix = String::new();
    for grapheme in redacted.graphemes(true) {
        length += js::utf16_len(grapheme);
        if length > max - 1 {
            break;
        }
        prefix.push_str(grapheme);
    }
    prefix + "…"
}

/// The arguments of `makeProviderFailure`.
#[derive(Clone, Debug)]
pub(crate) struct NewFailure {
    pub class: Class,
    pub message: Option<String>,
    /// What the cause says, used without a message.
    pub known: Option<String>,
    pub code: Option<String>,
    pub retryable: Option<bool>,
    pub reset_at: Option<Timestamp>,
}

impl NewFailure {
    pub fn new(class: Class) -> Self {
        Self {
            class,
            message: None,
            known: None,
            code: None,
            retryable: None,
            reset_at: None,
        }
    }

    pub fn build(self) -> ProviderFailure {
        let too_large = self.message.as_deref().is_some_and(|message| {
            TOO_LARGE_STATUS.is_match(message) || TOO_LARGE_REASON.is_match(message)
        });
        let raw = if too_large {
            REQUEST_TOO_LARGE
        } else {
            self.message
                .as_deref()
                .or(self.known.as_deref())
                .unwrap_or(DEFAULT_MESSAGE)
        };
        ProviderFailure {
            class: self.class,
            message: non_blank(&bounded(raw, MAX_MESSAGE))
                .or_else(|| non_blank(DEFAULT_MESSAGE))
                .expect("the default is not blank"),
            code: self
                .code
                .as_deref()
                .and_then(|code| non_blank(&bounded(code, MAX_CODE))),
            retryable: if too_large {
                Some(false)
            } else {
                self.retryable
            },
            reset_at: self
                .reset_at
                .filter(|_| self.class == Class::UsageLimit)
                .map(|at| Some(at.to_string())),
            verification_url: None,
        }
    }
}

/// `makeProviderRetryTurnItem`.
pub(crate) fn retry_item(
    turn: &TurnState,
    ordinal: u64,
    failure: &ProviderFailure,
    retry: &ProviderRetry,
    status: Status,
    started_at: Timestamp,
    now: Timestamp,
) -> talia_model::TurnItem {
    let title = match status {
        Status::Running => "Provider retry",
        Status::Completed => "Provider recovered",
        Status::Failed if failure.class == Class::UsageLimit => "Usage limit reached",
        Status::Failed => "Provider error",
        Status::Interrupted | Status::Cancelled => "Provider retry stopped",
    };
    let common = Common {
        id: item_id(&format!("terminal-failure:{}", turn.id)),
        native: None,
        ordinal,
        status,
        title: Some(title.to_owned()),
        started_at: Some(started_at),
        completed_at: (status != Status::Running).then_some(now),
        updated_at: now,
        ..turn.common("", now)
    };
    item!(Error, OrchestrationV2TurnItemError, common, {
        failure: failure.clone(),
        retry: Some(Some(retry.clone())),
    })
}

const CONTEXT_WINDOW_FULL: &str = "Claude stopped: the prompt exceeds the model's context window. Run /compact or start a new thread.";

/// `terminalResultError`.
fn terminal_error(reason: Option<&str>, hint: Option<&str>) -> Option<String> {
    let text = match reason? {
        "api_error" => hint.unwrap_or("Claude gave up after repeated API errors."),
        "malformed_tool_use_exhausted" => "Claude gave up after repeated malformed tool calls.",
        "budget_exhausted" => "Claude stopped: the turn's token budget was exhausted.",
        "structured_output_retry_exhausted" => {
            "Claude could not produce the requested structured output."
        }
        "tool_deferred_unavailable" => {
            "Claude could not resume a deferred tool call: the tool is no longer available."
        }
        "turn_setup_failed" => "Claude could not start the turn.",
        // Also means a full context; only evidence of a rate limit gives a hint.
        "blocking_limit" => hint.unwrap_or(CONTEXT_WINDOW_FULL),
        "rapid_refill_breaker" => {
            "Claude stopped: the context refilled too quickly after compaction."
        }
        "prompt_too_long" => CONTEXT_WINDOW_FULL,
        "image_error" => "Claude stopped: an image in the conversation could not be processed.",
        "model_error" => "Claude stopped: the model returned an error.",
        _ => return None,
    };
    Some(text.to_owned())
}

/// `terminalStatusFromResult`.
pub(crate) fn terminal_status(result: &ResultFrame<'_>, hint: Option<&str>) -> Status {
    if result.aborted() {
        return Status::Interrupted;
    }
    if result.success() {
        let failed = matches!(result.api_error_status(), Some(status) if status == 529.0 || status == 429.0)
            || terminal_error(result.terminal_reason(), hint).is_some()
            || (result.is_error() && hint.is_some());
        return if failed {
            Status::Failed
        } else {
            Status::Completed
        };
    }
    let errors = js::to_lower_case(&result.errors().join("\n"));
    if errors.contains("interrupt") {
        Status::Interrupted
    } else if errors.contains("cancel") {
        Status::Cancelled
    } else {
        Status::Failed
    }
}

/// `text.slice(0, end)` that does not cut a character in two.
pub(crate) fn cut(text: &str, end: usize) -> String {
    let mut length = 0;
    text.chars()
        .take_while(|ch| {
            length += ch.len_utf16();
            length <= end
        })
        .collect()
}

regex!(
    GATEWAY_503,
    r#"^API Error: 503 \[[^\]\r\n]+\] \[429\]: \{"type":"error","error":\{"type":"rate_limit_error",[^\r\n]*\} \(reset after (?:(\d+)h ?)?(?:(\d+)m ?)?(?:(\d+)s)?\)"#
);
regex!(
    PROXY_COOLDOWN,
    r"^API Error: Request rejected \(429\) · All credentials for model [^\s()]+ are cooling down(?: via provider [^\s()]+)? \((?:reset|retry) after (?:(\d+)h ?)?(?:(\d+)m ?)?(?:(\d+)s)?\)"
);
regex!(
    PROXY_COOLDOWN_LAST_ERROR,
    r"^API Error: Request rejected \(429\) · All credentials for model [^\s()]+ are cooling down(?: via provider [^\s()]+)? \(last error: (?s:.*)\) \((?:reset|retry) after (?:(\d+)h ?)?(?:(\d+)m ?)?(?:(\d+)s)?\)$"
);
regex!(
    COOLDOWN,
    r"\((?:reset|retry) after (?:(\d+)h ?)?(?:(\d+)m ?)?(?:(\d+)s)?\)"
);

/// How the CLIProxyAPI's own cooldown starts, which is of one model.
pub(crate) const PROXY_MODEL_COOLDOWN: &str =
    "API Error: Request rejected (429) · All credentials for model ";

fn cooldown_reset(found: Option<Captures<'_>>, received_at: Timestamp) -> Option<Timestamp> {
    let found = found?;
    let part = |at: usize| -> Option<i64> {
        found
            .get(at)
            .map_or(Some(0), |digits| digits.as_str().parse().ok())
    };
    let seconds = part(1)?
        .checked_mul(3_600)?
        .checked_add(part(2)?.checked_mul(60)?)?
        .checked_add(part(3)?)?;
    let millis = received_at
        .epoch_millis()
        .checked_add(seconds.checked_mul(1_000)?)?;
    (seconds > 0)
        .then(|| Timestamp::from_epoch_millis(millis))
        .flatten()
}

/// `providerFailureFromResult`.
pub(crate) fn from_result(
    result: &ResultFrame<'_>,
    received_at: Timestamp,
    hint: Option<&str>,
    usage_limited: bool,
) -> Option<ProviderFailure> {
    let text = result.text();
    let success = result.success();
    let api_error = result.terminal_reason() == Some("api_error");
    let status = result.api_error_status();
    if hint.is_none() && success && result.is_error() && api_error && status == Some(503.0) {
        let reset_at = cooldown_reset(GATEWAY_503.captures(text), received_at);
        if reset_at.is_some() {
            return Some(
                NewFailure {
                    message: Some("Claude API rate limit reached. Try again later.".to_owned()),
                    code: Some("api_error_429".to_owned()),
                    retryable: Some(true),
                    reset_at,
                    ..NewFailure::new(Class::UsageLimit)
                }
                .build(),
            );
        }
    }
    let rate_limited = success && status == Some(429.0);
    let class = if rate_limited || usage_limited {
        Class::UsageLimit
    } else {
        Class::ProviderError
    };
    let listed = result.user_facing_error();
    let api_message =
        (success && api_error && js::trim(text).starts_with("API Error:")).then(|| {
            let whole = NewFailure {
                message: Some(text.to_owned()),
                ..NewFailure::new(Class::Unknown)
            }
            .build();
            cut(whole.message.as_str(), 500)
        });
    let structured = if success && status == Some(529.0) {
        Some("Claude API is overloaded (529). Try again shortly.".to_owned())
    } else if rate_limited {
        Some("Claude API rate limit reached. Try again later.".to_owned())
    } else {
        terminal_error(result.terminal_reason(), hint.or(api_message.as_deref()))
    };
    if !success {
        return Some(
            NewFailure {
                message: listed
                    .or(structured)
                    .or_else(|| Some(result.errors().join("\n"))),
                code: Some(result.subtype().to_owned()),
                ..NewFailure::new(class)
            }
            .build(),
        );
    }
    if !result.is_error() && structured.is_none() {
        return None;
    }
    let reset_at = (status == Some(429.0) && text.starts_with("API Error:"))
        .then(|| {
            let found = if text.starts_with(PROXY_MODEL_COOLDOWN) {
                PROXY_COOLDOWN
                    .captures(text)
                    .or_else(|| PROXY_COOLDOWN_LAST_ERROR.captures(text))
            } else {
                COOLDOWN.captures(text)
            };
            cooldown_reset(found, received_at)
        })
        .flatten();
    Some(
        NewFailure {
            message: listed
                .or(structured)
                .or_else(|| Some(hint.unwrap_or(text).to_owned())),
            code: Some(match status {
                None => result
                    .terminal_reason()
                    .unwrap_or("sdk_result_error")
                    .to_owned(),
                Some(status) => format!("api_error_{status}"),
            }),
            retryable: matches!(status, Some(status) if status == 429.0 || status == 529.0)
                .then_some(true),
            reset_at,
            ..NewFailure::new(class)
        }
        .build(),
    )
}

/// `providerFailureFromApiRetry`.
pub(crate) fn from_api_retry(message: &Value) -> ProviderFailure {
    let error = str_of(message, "error").unwrap_or_default();
    let status = message.get("error_status").and_then(Value::as_f64);
    NewFailure {
        message: Some(format!("Claude API {}.", error.replace('_', " "))),
        code: Some(match status {
            None => error.to_owned(),
            Some(status) => format!("api_error_{}", status.trunc()),
        }),
        retryable: Some(true),
        ..NewFailure::new(match status {
            Some(429.0) => Class::UsageLimit,
            None => Class::TransportError,
            Some(_) => Class::ProviderError,
        })
    }
    .build()
}

/// `claudeUsageLimitResetAt`, from seconds since the epoch.
pub(crate) fn limit_reset_at(resets_at: Option<&Value>) -> Option<Timestamp> {
    let millis = resets_at?.as_f64()? * 1000.0;
    (millis > 0.0)
        .then(|| Timestamp::from_epoch_millis(millis as i64))
        .flatten()
}

const MAX_LIMIT_WAIT_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;

/// `describeClaudeUsageLimit`. The model a `seven_day_overage_included` limit
/// is for comes from the process side.
pub(crate) fn describe_usage_limit(
    info: &Value,
    now: Timestamp,
    overage_included: Option<&str>,
) -> String {
    let label = match str_of(info, "rateLimitType") {
        Some("seven_day_overage_included") if overage_included.is_some() => {
            overage_included.map(|name| format!("7-day {name}"))
        }
        Some("five_hour") => Some("5-hour".to_owned()),
        Some("seven_day") => Some("7-day".to_owned()),
        Some("seven_day_opus") => Some("7-day Opus".to_owned()),
        Some("seven_day_sonnet") => Some("7-day Sonnet".to_owned()),
        Some("seven_day_overage_included") => Some("7-day model".to_owned()),
        Some("overage") => Some("overage".to_owned()),
        _ => None,
    };
    let wait = info
        .get("resetsAt")
        .and_then(Value::as_f64)
        .map(|resets_at| resets_at * 1000.0 - now.epoch_millis() as f64)
        .filter(|wait| *wait > 0.0 && *wait <= MAX_LIMIT_WAIT_MS)
        .map(|wait| {
            let total = (wait / 60_000.0).ceil() as u64;
            match (total / 60, total % 60) {
                (0, _) => format!("{total}m"),
                (hours, 0) => format!("{hours}h"),
                (hours, minutes) => format!("{hours}h {minutes}m"),
            }
        });
    format!(
        "Claude usage limit reached. This turn is paused until the {}limit resets{}.",
        label.map(|label| label + " ").unwrap_or_default(),
        wait.map(|wait| format!(" in {wait}")).unwrap_or_default(),
    )
}

regex!(
    UNSUPPORTED_VERSION,
    r"^API Error: 400 Claude Code (\d+\.\d+\.\d+) does not support this model; version (\d+\.\d+\.\d+) or newer is required\."
);

fn version(text: &str) -> Option<[u64; 3]> {
    let core = text.trim().trim_start_matches('v');
    let core = core.split(['+', '-']).next()?;
    let mut parts = core.split('.').map(|part| part.parse().ok());
    let version = [
        parts.next()??,
        parts.next().unwrap_or(Some(0))?,
        parts.next().unwrap_or(Some(0))?,
    ];
    parts.next().is_none().then_some(version)
}

/// From this version on a resumed session's token counts include its past.
pub(crate) fn resume_restores_ledger(cli_version: Option<&str>) -> bool {
    cli_version.and_then(version) >= Some([2, 1, 280])
}

/// The version a gateway sent in place of the session's own.
pub(crate) fn rewritten_version(result: &ResultFrame<'_>, session: Option<&str>) -> Option<String> {
    if !result.success() || result.terminal_reason() != Some("api_error") {
        return None;
    }
    let found = UNSUPPORTED_VERSION.captures(js::trim(result.text()))?;
    let session = version(session?)?;
    (version(&found[1])? < session && session >= version(&found[2])?).then(|| found[1].to_owned())
}

/// `claudeAutoModeUnavailableNotice`.
pub(crate) fn auto_mode_notice(disabled_by: Option<&str>) -> String {
    const SWITCH: &str = "Switch this thread to Supervised or Auto-accept edits";
    let whose = match disabled_by {
        Some("managed-settings") => {
            return format!(
                "Asking about each action: your organization's Claude settings turn auto mode off. {SWITCH}."
            );
        }
        Some("user-settings") => "your Claude settings turn",
        Some("project-settings") => "this project's Claude settings turn",
        Some(_) => "Claude's settings turn",
        None => {
            return format!(
                "Asking about each action: Claude's auto mode is unavailable here, and Claude did not say why. Some models have none. {SWITCH}, or try another model."
            );
        }
    };
    format!("Asking about each action: {whose} auto mode off. {SWITCH}, or change the setting.")
}

pub(crate) fn is_usage_limit(failure: &ProviderFailure) -> bool {
    failure.class == Class::UsageLimit
}
