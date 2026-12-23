//! What a failed start stores and shows (`makeProviderFailure` and
//! `curatedCauseMessages`, `provider-core/src/server/failure.ts`).

use std::error::Error;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;
use talia_contracts::OrchestrationV2ProviderFailureClass;
use talia_kernel::{Cause, SessionError};
use talia_model::*;
use talia_prims::js;
use talia_provider::failure::UserFacing;
use talia_provider::{AdapterError, KnownFailure};
use unicode_segmentation::UnicodeSegmentation;
use url::Url;

pub(crate) use talia_contracts::OrchestrationV2ProviderFailureClass as Class;

const MAX_MESSAGE: usize = 4_096;
const MAX_CODE: usize = 128;
const DEFAULT_MESSAGE: &str = "Provider turn failed.";
const TOO_LARGE: &str = "This thread's request is too large for the provider (HTTP 413), so retrying fails the same way. Start a fresh session with /clear, or continue in a new thread.";

/// Whether Codex failed over what its native session holds: a history it cannot
/// decrypt, or a recording that is too long. Every later turn there fails too
/// (`classifyCodexManagedError`, `isCodexRejectedAudioInput`).
pub(crate) fn rejects_history(failure: &ProviderFailure) -> bool {
    const ENCRYPTED: &str = "invalid_encrypted_content";
    let code = failure.code.as_ref().map(|code| code.as_str());
    let message = failure.message.as_str();
    // Older records hold the answer of the service as it came.
    let answer = unwrapped(&Value::String(message.to_owned()));
    let names = |value: &Value| {
        let error = unwrapped(value);
        error.get("code").unwrap_or(&error).as_str() == Some(ENCRYPTED)
    };
    let details = ["message", "additionalDetails"];
    code == Some(ENCRYPTED)
        || names(&answer)
        || details
            .iter()
            .any(|key| answer.get(*key).is_some_and(names))
        || (code == Some("badRequest") && message.contains("The audio input is too long"))
        || message.contains(".audio_url': string too long")
}

fn unwrapped(value: &Value) -> Value {
    let parsed = value.as_str().map(serde_json::from_str::<Value>);
    let value = match parsed {
        Some(Ok(parsed)) => parsed,
        _ => value.clone(),
    };
    value.get("error").cloned().unwrap_or(value)
}

/// The error itself, when it is behind a shared [`Cause`].
fn unshared<'a>(error: &'a (dyn Error + 'static)) -> &'a (dyn Error + 'static) {
    match error.downcast_ref::<Cause>() {
        Some(shared) => unshared(&**shared),
        None => error,
    }
}

/// The error underneath, also of the kernel's errors that do not say they have
/// one.
fn source<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a (dyn Error + 'static)> {
    let source = match error.downcast_ref::<SessionError>() {
        // Upstream's session manager wraps the adapter's error.
        Some(SessionError::Adapter(adapter)) => Some(adapter as &'a (dyn Error + 'static)),
        Some(SessionError::Failed { cause, .. }) => cause
            .as_ref()
            .map(|cause| &**cause as &'a (dyn Error + 'static)),
        _ => error.source(),
    };
    source.map(unshared)
}

/// The text of an error in the chain that was written for the user. Any other
/// text there may hold the agent's output.
pub(crate) fn known_message(error: &(dyn Error + 'static)) -> Option<String> {
    let mut next = Some(unshared(error));
    for _ in 0..16 {
        let error = next?;
        if let Some(known) = error.downcast_ref::<KnownFailure>() {
            return Some(known.0.clone());
        }
        // What an adapter or a sign-in wraps such a text in.
        if let Some(known) = error.downcast_ref::<UserFacing>() {
            return Some(known.0.clone());
        }
        if let Some(
            shown @ (AdapterError::ThreadInUse { .. } | AdapterError::CompactionUnsupported { .. }),
        ) = error.downcast_ref()
        {
            return Some(shown.to_string());
        }
        next = source(error);
    }
    None
}

/// `startFailureMessage`: what was written for the user, else the cause's
/// message, else its own.
pub(crate) fn start_message(error: &(dyn Error + 'static)) -> String {
    let error = unshared(error);
    known_message(error).unwrap_or_else(|| source(error).unwrap_or(error).to_string())
}

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("the pattern is written here")
}

/// A failure with a message that is already for the user, made safe to store.
pub(crate) fn failure(
    class: OrchestrationV2ProviderFailureClass,
    message: &str,
    code: Option<&str>,
) -> ProviderFailure {
    static STATUS: LazyLock<Regex> = LazyLock::new(|| {
        pattern(r"(?i)^\s*(?:(?:API Error|Error|HTTP|status)(?:\s*:)?\s*)?413(?-u:\b)")
    });
    static REASON: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"(?-u:\b)(?:Request Entity|Payload|Content) Too Large(?-u:\b)"));
    let too_large = STATUS.is_match(message) || REASON.is_match(message);
    let message = bounded(if too_large { TOO_LARGE } else { message }, MAX_MESSAGE);
    let non_blank = |text: String| text.try_into().ok();
    ProviderFailure {
        class,
        message: non_blank(message).unwrap_or_else(|| {
            let message = DEFAULT_MESSAGE.to_owned();
            message.try_into().expect("the default is not blank")
        }),
        code: code.and_then(|code| non_blank(bounded(code, MAX_CODE))),
        retryable: too_large.then_some(false),
        reset_at: None,
        verification_url: None,
    }
}

/// Redacted, and cut between graphemes at `max` UTF-16 units.
fn bounded(text: &str, max: usize) -> String {
    let text = redacted(text);
    if js::utf16_len(&text) <= max {
        return text;
    }
    let mut units = 0;
    let kept = text.graphemes(true).take_while(|grapheme| {
        units += js::utf16_len(grapheme);
        units < max
    });
    format!("{}…", kept.collect::<String>())
}

fn redacted(text: &str) -> String {
    static URL: LazyLock<Regex> =
        LazyLock::new(|| pattern(r#"(?i)(?-u:\b)https?://[^\s\u{feff}<>"']+"#));
    static SCHEME: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"(?i)(?-u:\b)(Bearer|Basic)\s+[^\s,;]+"));
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r#"(?i)(["'][0-9A-Za-z_-]*(?:access[_-]?token|api[_-]?key|authorization|credential|password|secret|token)["']\s*:\s*["'])[^"']*(["'])"#,
        )
    });
    // Upstream looks behind for the start of the word; the name is matched with
    // what is before it instead.
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r#"(?i)((?:^|[^0-9A-Za-z_-])[0-9A-Za-z_-]*(?:access[_-]?token|api[_-]?key|authorization|credential|password|secret|token)(?-u:\b)\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,;]+)"#,
        )
    });
    static KEY: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"(?-u:\b)sk-[A-Za-z0-9_-]{16,}(?-u:\b)"));

    let text: String = text
        .chars()
        .map(|ch| match ch {
            '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}' => ' ',
            _ => ch,
        })
        .collect();
    let text = URL.replace_all(&text, |found: &Captures<'_>| redacted_url(&found[0]));
    let text = SCHEME.replace_all(&text, "$1 [REDACTED]");
    let text = QUOTED.replace_all(&text, "$1[REDACTED]$2");
    let text = NAMED.replace_all(&text, "$1[REDACTED]");
    let text = KEY.replace_all(&text, "[REDACTED]");
    js::trim(&text).to_owned()
}

fn redacted_url(found: &str) -> String {
    let bare = found.trim_end_matches([')', ',', '.', ';', '!', '?']);
    let trailing = &found[bare.len()..];
    let Ok(mut url) = Url::parse(bare) else {
        return "[REDACTED_URL]".to_owned();
    };
    // These cannot fail for an http URL with a host.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    format!("{url}{trailing}")
}
