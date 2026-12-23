//! What a thread stores about a failed turn: upstream's
//! `packages/provider-core/src/server/failure.ts`.
//!
//! A failure's text is shown to the user and synced to other clients, so it
//! never repeats an arbitrary error. The cause chain is searched for an error
//! whose text was written for the user ([`UserFacing`], [`ProcessExited`],
//! [`SignInRequired`], [`HandoffDeliveryUncertain`] and two of
//! [`AdapterError`]); otherwise the innermost adapter error names what went
//! wrong in general words. Whatever text is used, credentials are cut out of
//! it.
//!
//! Upstream recognises the errors of each agent by name. Here an adapter wraps
//! such an error in [`UserFacing`] itself.

use std::error::Error;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use talia_contracts::{
    OrchestrationV2ProviderFailureClass as FailureClass, OrchestrationV2TurnItemError as ErrorItem,
    OrchestrationV2TurnItemStatus as ItemStatus, lit,
};
use talia_model::*;
use talia_prims::{DateTimeUtc, js};
use unicode_segmentation::UnicodeSegmentation;
use url::Url;

use crate::AdapterError;
use crate::error::Cause;

const MAX_MESSAGE: usize = 4_096;
const MAX_CODE: usize = 128;
const DEFAULT_MESSAGE: &str = "Provider turn failed.";
const REQUEST_TOO_LARGE_MESSAGE: &str = "This thread's request is too large for the provider (HTTP 413), so retrying fails the same way. Start a fresh session with /clear, or continue in a new thread.";

/// JavaScript's `\s`.
const S: &str =
    r"[\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";
/// The same characters inside a class.
const S_IN: &str =
    r"\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";
/// JavaScript's `\b` (without the two non-ASCII letters it takes for word
/// characters when a pattern ignores case).
const B: &str = r"(?-u:\b)";
const CREDENTIAL: &str =
    "(?:access[_-]?token|api[_-]?key|authorization|credential|password|secret|token)";

/// An error whose text was written for the user.
pub use crate::error::KnownFailure as UserFacing;

/// The agent answered that it needs a sign-in (`auth_required`, which ACP
/// numbers -32000). Its own text is not shown.
#[derive(Clone, Debug, thiserror::Error)]
#[error("The agent asked for a sign-in.")]
pub struct SignInRequired(#[source] pub Cause);

/// Nobody knows whether the conversation's history reached the agent
/// (`ContextHandoffDeliveryUncertainError`).
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("Historical context delivery is uncertain; replace the native thread before retrying.")]
pub struct HandoffDeliveryUncertain;

/// `ContextHandoffBudgetError`: no room is left for the history.
pub const HANDOFF_BUDGET: &str = "The request leaves too little context for a provider handoff. Shorten the request or use a larger-context model; the current request has not been truncated.";
/// `ContextHandoffBackgroundWorkError`.
pub const HANDOFF_BACKGROUND_WORK: &str = "The target provider still has background work running. Wait for it to finish or stop it before retrying the handoff.";

const SIGN_IN: &str = "The provider needs you to sign in. Sign in from its provider settings or with its own CLI or app, then retry the turn.";
const UNCERTAIN: &str = "T3 could not confirm whether conversation history reached the provider. Retry the turn to recover the session.";

/// The agent's process ended on its own.
#[derive(Clone, Debug, Default, thiserror::Error)]
#[error("The provider process exited.")]
pub struct ProcessExited {
    pub code: Option<i32>,
    /// `SIGKILL`.
    pub signal: Option<String>,
    /// Read for known problems only; never shown.
    pub stderr: Option<String>,
}

#[derive(Clone, Copy)]
struct Category {
    summary: &'static str,
    guidance: &'static str,
}

fn category(error: &AdapterError) -> Option<Category> {
    let (summary, guidance) = match error {
        AdapterError::TurnStart { .. } => (
            "The provider could not start this turn",
            "Retry the turn; if it keeps failing, check the provider setup and server logs.",
        ),
        AdapterError::EventStream { .. } => (
            "The provider event stream closed unexpectedly",
            "Retry the turn; if it keeps failing, check the provider and server logs.",
        ),
        AdapterError::OpenSession { .. } => (
            "The provider session could not be opened",
            "Check that the provider is installed and signed in, then retry the turn.",
        ),
        AdapterError::ResumeThread { .. } => (
            "The provider conversation could not be resumed",
            "Retry the turn; if it keeps failing, check the provider and server logs.",
        ),
        _ => return None,
    };
    Some(Category { summary, guidance })
}

/// What to do after an agent's CLI exits on its own.
#[must_use]
pub fn process_exit_guidance(output: Option<&str>) -> &'static str {
    static DENIED: LazyLock<Regex> =
        LazyLock::new(|| pattern(&format!("{B}EPERM{B}|Operation not permitted")));
    if output.is_some_and(|output| DENIED.is_match(output)) {
        "It was denied access to a file or folder (EPERM). On macOS, allow T3 Code under System Settings > Privacy & Security > Files and Folders, or move the project out of Desktop, Documents, or Downloads, then retry the turn."
    } else {
        "Check the server logs for the provider's output, then retry the turn."
    }
}

#[derive(Default)]
struct Curated {
    known: Option<String>,
    category: Option<String>,
}

fn curated(cause: Option<&(dyn Error + 'static)>) -> Curated {
    let mut category_seen: Option<Category> = None;
    let mut reason: Option<&'static str> = None;
    let mut known = None;
    let mut next = cause;
    for _ in 0..16 {
        let Some(mut error) = next else { break };
        // A cause is held in an `Arc`, which is an error of its own.
        while let Some(shared) = error.downcast_ref::<Cause>() {
            error = &**shared;
        }
        if let Some(text) = error.downcast_ref::<UserFacing>() {
            known = Some(text.0.clone());
            break;
        }
        if error.is::<SignInRequired>() {
            known = Some(SIGN_IN.to_owned());
            break;
        }
        if error.is::<HandoffDeliveryUncertain>() {
            known = Some(UNCERTAIN.to_owned());
            break;
        }
        if let Some(exited) = error.downcast_ref::<ProcessExited>() {
            let exit = format!("provider process exited{}", exit_status(exited));
            let stage = match category_seen {
                Some(category) => format!("{}: the {exit}", category.summary),
                None => format!("The {exit}"),
            };
            let guidance = process_exit_guidance(exited.stderr.as_deref());
            known = Some(format!("{stage}. {guidance}"));
            break;
        }
        if let Some(adapter) = error.downcast_ref::<AdapterError>() {
            match adapter {
                AdapterError::ThreadInUse { .. } | AdapterError::CompactionUnsupported { .. } => {
                    known = Some(adapter.to_string());
                    break;
                }
                AdapterError::Protocol {
                    reason: Some(typed),
                    ..
                } if category_seen.is_some() => {
                    reason = reason.or(match *typed {
                        "previous_turn_active" => Some("the previous turn is still running"),
                        "attachment_unreadable" => Some("an attachment could not be read"),
                        _ => None,
                    });
                }
                _ => {}
            }
            if let Some(found) = category(adapter) {
                category_seen = Some(found);
                reason = None;
            }
        }
        next = error.source();
    }
    Curated {
        known,
        category: category_seen.map(|Category { summary, guidance }| match reason {
            Some(reason) => format!("{summary}: {reason}. {guidance}"),
            None => format!("{summary}. {guidance}"),
        }),
    }
}

fn exit_status(exited: &ProcessExited) -> String {
    static SIGNAL: LazyLock<Regex> = LazyLock::new(|| pattern("^SIG[A-Z0-9]{1,16}$"));
    match (&exited.signal, exited.code) {
        (Some(signal), _) if SIGNAL.is_match(signal) => format!(" after signal {signal}"),
        (_, Some(code)) => format!(" with code {code}"),
        _ => String::new(),
    }
}

/// The text of an error in the chain that was written for the user. A caller
/// with a message of its own looks here first, so that a known reason is not
/// hidden behind a wrapper's text.
#[must_use]
pub fn known_message(cause: &(dyn Error + 'static)) -> Option<String> {
    curated(Some(cause)).known
}

fn pattern(text: &str) -> Regex {
    // The patterns are constants, and the tests run each of them.
    Regex::new(text).expect("a valid pattern")
}

fn redact_url(found: &str) -> String {
    let candidate = found.trim_end_matches([')', ',', '.', ';', '!', '?']);
    let trailing = &found[candidate.len()..];
    let Ok(mut url) = Url::parse(candidate) else {
        return "[REDACTED_URL]".to_owned();
    };
    // Both only fail for a URL that cannot have credentials.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    format!("{url}{trailing}")
}

fn redact(text: &str) -> String {
    static URLS: LazyLock<Regex> =
        LazyLock::new(|| pattern(&format!(r#"(?i){B}https?://[^{S_IN}<>"']+"#)));
    static SCHEMES: LazyLock<Regex> =
        LazyLock::new(|| pattern(&format!(r"(?i){B}(Bearer|Basic){S}+[^{S_IN},;]+")));
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r#"(?i)(["'][0-9A-Z_-]*{CREDENTIAL}["']{S}*:{S}*["'])[^"']*(["'])"#
        ))
    });
    // Upstream also looks behind for the start of the word. The leftmost match
    // starts there anyway.
    static ASSIGNED: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r#"(?i)([0-9A-Z_-]*{CREDENTIAL}{B}{S}*[:=]{S}*)(?:"[^"]*"|'[^']*'|[^{S_IN},;]+)"#
        ))
    });
    static KEYS: LazyLock<Regex> =
        LazyLock::new(|| pattern(&format!(r"{B}sk-[A-Za-z0-9_-]{{16,}}{B}")));

    let text: String = text
        .chars()
        .map(|character| match character {
            '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}' => ' ',
            other => other,
        })
        .collect();
    let text = URLS.replace_all(&text, |found: &Captures<'_>| redact_url(&found[0]));
    let text = SCHEMES.replace_all(&text, "${1} [REDACTED]");
    let text = QUOTED.replace_all(&text, "${1}[REDACTED]${2}");
    let text = ASSIGNED.replace_all(&text, "${1}[REDACTED]");
    let text = KEYS.replace_all(&text, "[REDACTED]");
    js::trim(&text).to_owned()
}

fn bounded(text: &str, limit: usize) -> String {
    let redacted = redact(text);
    if js::utf16_len(&redacted) <= limit {
        return redacted;
    }
    let mut kept = String::new();
    let mut length = 0;
    for grapheme in redacted.graphemes(true) {
        length += js::utf16_len(grapheme);
        if length > limit - 1 {
            break;
        }
        kept.push_str(grapheme);
    }
    kept.push('…');
    kept
}

/// What [`provider_failure`] is made of. Everything is optional.
#[derive(Clone, Copy, Default)]
pub struct FailureInput<'a> {
    pub cause: Option<&'a (dyn Error + 'static)>,
    /// Used instead of anything the cause says.
    pub message: Option<&'a str>,
    pub code: Option<&'a str>,
    /// `unknown` when absent.
    pub class: Option<FailureClass>,
    pub retryable: Option<bool>,
    /// Kept for a usage limit only.
    pub reset_at: Option<&'a str>,
    /// Kept when it is a page of Google's account check.
    pub verification_url: Option<&'a str>,
}

/// `makeProviderFailure`.
#[must_use]
pub fn provider_failure(input: FailureInput<'_>) -> ProviderFailure {
    static STATUS: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"(?i)^{S}*(?:(?:API Error|Error|HTTP|status)(?:{S}*:)?{S}*)?413{B}"
        ))
    });
    static REASON: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            "{B}(?:Request Entity|Payload|Content) Too Large{B}"
        ))
    });
    static VERIFICATION: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"^https://accounts\.google\.com/(?:v3/)?signin/continue\?[^{S_IN}\p{{Cc}}\\#]+$"
        ))
    });

    let too_large = input
        .message
        .is_some_and(|message| STATUS.is_match(message) || REASON.is_match(message));
    let message = if too_large {
        bounded(REQUEST_TOO_LARGE_MESSAGE, MAX_MESSAGE)
    } else if let Some(message) = input.message {
        bounded(message, MAX_MESSAGE)
    } else {
        let curated = curated(input.cause);
        let text = curated.known.or(curated.category);
        bounded(text.as_deref().unwrap_or(DEFAULT_MESSAGE), MAX_MESSAGE)
    };
    let class = input.class.unwrap_or(FailureClass::Unknown);
    let reset_at = input
        .reset_at
        .filter(|_| class == FailureClass::UsageLimit)
        .and_then(DateTimeUtc::parse)
        .map(|at| Some(at.format_iso()));
    let verification_url = input
        .verification_url
        .map(js::trim)
        .filter(|url| js::utf16_len(url) <= MAX_MESSAGE && VERIFICATION.is_match(url))
        .and_then(|url| url.try_into().ok());
    ProviderFailure {
        class,
        message: message
            .as_str()
            .try_into()
            .unwrap_or_else(|_| non_blank(DEFAULT_MESSAGE)),
        code: input
            .code
            .and_then(|code| bounded(code, MAX_CODE).as_str().try_into().ok()),
        retryable: if too_large {
            Some(false)
        } else {
            input.retryable
        },
        reset_at,
        verification_url,
    }
}

fn non_blank(text: &'static str) -> talia_contracts::TrimmedNonEmptyString {
    text.try_into().expect("a constant that is not blank")
}

/// Where a failure's row goes.
#[derive(Clone, Debug)]
pub struct FailurePlace {
    /// The turn's one failure row when absent.
    pub id: Option<TurnItemId>,
    pub driver: ProviderDriverKind,
    pub thread: ThreadId,
    pub run: Option<RunId>,
    pub node: Option<NodeId>,
    pub provider_thread: ProviderThreadId,
    pub provider_turn: ProviderTurnId,
    pub ordinal: u64,
}

impl FailurePlace {
    /// `derive.turnItemFromProviderItem` of `terminal-failure:<turn>`.
    #[must_use]
    pub fn item_id(&self) -> TurnItemId {
        self.id.clone().unwrap_or_else(|| {
            derive::turn_item_from_provider_item(
                &self.driver,
                &format!("terminal-failure:{}", self.provider_turn),
            )
        })
    }

    fn item(
        self,
        failure: ProviderFailure,
        status: ItemStatus,
        updated_at: Timestamp,
    ) -> ErrorItem {
        ErrorItem {
            id: self.item_id(),
            thread_id: self.thread,
            run_id: self.run,
            node_id: self.node,
            provider_thread_id: Some(self.provider_thread),
            provider_turn_id: Some(self.provider_turn),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: self.ordinal,
            status,
            title: Some(error_title(&failure).to_owned()),
            started_at: Some(updated_at),
            completed_at: Some(updated_at),
            updated_at,
            r#type: lit::Error,
            failure,
            retry: None,
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
        }
    }
}

fn error_title(failure: &ProviderFailure) -> &'static str {
    if failure.class == FailureClass::UsageLimit {
        "Usage limit reached"
    } else {
        "Provider error"
    }
}

/// `makeProviderFailureTurnItem`: the row of a failed turn. A turn that failed
/// after retries passes them and when they began.
#[must_use]
pub fn failure_item(
    place: FailurePlace,
    failure: ProviderFailure,
    retry: Option<ProviderRetry>,
    retry_started_at: Option<Timestamp>,
    occurred_at: Timestamp,
) -> TurnItem {
    TurnItem::Error(Box::new(ErrorItem {
        started_at: Some(retry_started_at.unwrap_or(occurred_at)),
        retry: retry.map(Some),
        ..place.item(failure, ItemStatus::Failed, occurred_at)
    }))
}

/// `makeProviderRetryTurnItem`: the row while the agent retries, and after.
#[must_use]
pub fn retry_item(
    place: FailurePlace,
    failure: ProviderFailure,
    retry: ProviderRetry,
    status: ItemStatus,
    started_at: Timestamp,
    updated_at: Timestamp,
) -> TurnItem {
    let title = match status {
        ItemStatus::Completed => "Provider recovered",
        ItemStatus::Failed => error_title(&failure),
        ItemStatus::Interrupted | ItemStatus::Cancelled => "Provider retry stopped",
        _ => "Provider retry",
    };
    TurnItem::Error(Box::new(ErrorItem {
        title: Some(title.to_owned()),
        started_at: Some(started_at),
        completed_at: (status != ItemStatus::Running).then_some(updated_at),
        retry: Some(Some(retry)),
        ..place.item(failure, status, updated_at)
    }))
}

/// Longest an agent may retry before its adapter fails the turn.
pub const RETRY_BUDGET: std::time::Duration = std::time::Duration::from_secs(10 * 60);
